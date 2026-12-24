use crate::acp::agy_env;
use crate::acp::config::{self, AcpConfigOption, LEGACY_MODEL_CONFIG_ID};
use crate::acp::policy_cache::{self, PolicyRuntimeCache};
use crate::acp::protocol::{
    self, AgentCapabilitiesSummary, IncomingMessage, JsonRpcError, ParsedSessionUpdate,
    ParsedUsage,
};
use crate::acp::registry;
use crate::acp::resilience;
use crate::acp::sanitize::{self, StreamingAssistantSanitizer};
use crate::security::{self, CommandRiskLevel, RecordToolAuditInput};
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpLiveTurnSnapshot, AcpLiveTurnToolEvent, AcpPermissionRequestEvent, AcpPlanEntry,
    AcpSessionClosedEvent, AcpSessionUpdateEvent, AcpSlashCommand, AcpSteerStatusEvent,
    AcpTestResult, AgentMemoryItem, AutoStep, EngineId, NativeSwarmSnapshot, PermissionMode,
    SteerStatusPhase, SteeringCapability, StreamItem, ToolCallSummary, TurnMetrics,
};
use crate::workspace::ipc_batcher::{AsyncChunkBatcher, ChunkBatcherConfig};
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch, Notify, RwLock};

pub struct PendingPermission {
    pub session_id: String,
    pub tx: oneshot::Sender<String>,
}

/// Shared caches updated asynchronously by the daemon stdout dispatcher whenever
/// `available_commands_update` or `plan` notifications arrive.
#[derive(Clone, Default)]
pub struct SharedSessionCaches {
    pub commands_by_thread: Arc<RwLock<HashMap<String, Vec<AcpSlashCommand>>>>,
    pub commands_by_engine: Arc<RwLock<HashMap<EngineId, Vec<AcpSlashCommand>>>>,
    pub plans_by_thread: Arc<RwLock<HashMap<String, Vec<AcpPlanEntry>>>>,
    pub native_swarm_by_thread: Arc<RwLock<HashMap<String, NativeSwarmSnapshot>>>,
}

const MAX_COLLECTED_TOOL_LOGS: usize = 64;
const MAX_RECENT_LIVE_TOOL_EVENTS: usize = 60;
const MAX_BRIDGED_QUESTION_KEYS: usize = 256;
const MAX_TRACKED_TOOL_CALL_IDS: usize = 256;
const MAX_TRACKED_ACTIVE_ASYNC_SUBAGENTS: usize = 64;
pub const LIVE_PROGRESS_STREAM_ITEM_ID: &str = "live-progress";
const SUBAGENT_CHECKPOINT_INITIAL_DELAY: Duration = Duration::from_secs(3);
const SUBAGENT_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(8);
pub const CANCEL_GRACE_TIMEOUT: Duration = Duration::from_secs(4);
pub const STEER_PROMPT_REQUIRED_GRACE: Duration = Duration::from_millis(1500);
/// Default per-turn ACP idle timeout when no tool call or native subagent is actively waiting.
pub const DEFAULT_TURN_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// Multiplier applied to `idle_timeout` while waiting on an in-flight tool call or active
/// background native subagent/workflow and the ACP child process remains alive
/// (default 600s -> 1800s / 30 min ceiling).
pub const ACTIVE_WAIT_IDLE_TIMEOUT_MULTIPLIER: u32 = 3;
/// Bounds for non-blocking child-process liveness checks inside `rpc_call_until_idle`.
const IDLE_LIVENESS_POLL_MIN: Duration = Duration::from_millis(25);
const IDLE_LIVENESS_POLL_MAX: Duration = Duration::from_secs(2);
/// Brief grace window when `try_wait` observes process exit before aborting a pending RPC,
/// allowing an already-flushed final JSON-RPC response on stdout to be delivered cleanly.
const CHILD_EXIT_RESPONSE_GRACE: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildExitInfo {
    Code(i32),
    #[cfg(unix)]
    Signal(i32),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MidTurnSteerOutcome {
    /// Successfully injected into the running turn without cancelling it.
    Injected,
    /// `_session/steering` returned `promptRequired` and the active turn exited gracefully
    /// so the caller should run the message as a fresh turn.
    PromptRequired,
    /// Steering failed or `promptRequired` timed out; caller should fall back to cancel + new turn.
    FallbackCancel,
}

#[derive(Debug, Clone)]
struct TrackedSteerEntry {
    message_id: String,
    phase: SteerStatusPhase,
    text_preview: Option<String>,
}

/// Lightweight read-point tracker for mid-turn steered messages:
/// `waiting_read -> read -> answered / not_answered_before_stop`.
#[derive(Default)]
struct SteerReadTracker {
    entries: Vec<TrackedSteerEntry>,
}

impl SteerReadTracker {
    fn register(&mut self, message_id: String, text_preview: Option<String>) -> SteerStatusPhase {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.message_id == message_id) {
            existing.phase = SteerStatusPhase::WaitingRead;
            return existing.phase;
        }
        self.entries.push(TrackedSteerEntry {
            message_id,
            phase: SteerStatusPhase::WaitingRead,
            text_preview,
        });
        SteerStatusPhase::WaitingRead
    }

    fn mark_read_on_model_activity(&mut self) -> Vec<(String, Option<String>)> {
        let mut transitioned = Vec::new();
        for entry in &mut self.entries {
            if entry.phase == SteerStatusPhase::WaitingRead {
                entry.phase = SteerStatusPhase::Read;
                transitioned.push((entry.message_id.clone(), entry.text_preview.clone()));
            }
        }
        transitioned
    }

    fn mark_answered(&mut self, message_id: &str) -> Option<(String, Option<String>)> {
        if let Some(idx) = self.entries.iter().position(|e| e.message_id == message_id) {
            let entry = self.entries.remove(idx);
            return Some((entry.message_id, entry.text_preview));
        }
        None
    }

    fn settle_on_turn_end(
        &mut self,
        cancelled_or_failed: bool,
    ) -> Vec<(String, SteerStatusPhase, Option<String>)> {
        let mut out = Vec::new();
        for entry in self.entries.drain(..) {
            let final_phase = if cancelled_or_failed && entry.phase == SteerStatusPhase::WaitingRead
            {
                SteerStatusPhase::NotAnsweredBeforeStop
            } else {
                SteerStatusPhase::Answered
            };
            out.push((entry.message_id, final_phase, entry.text_preview));
        }
        out
    }

    fn remove(&mut self, message_id: &str) {
        self.entries.retain(|e| e.message_id != message_id);
    }
}

struct InFlightSteerGuard<'a>(&'a AtomicUsize);

impl Drop for InFlightSteerGuard<'_> {
    fn drop(&mut self) {
        let _ = self
            .0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                Some(v.saturating_sub(1))
            });
    }
}

#[derive(Default)]
struct QuestionBridgeState {
    /// Maps `toolCallId` -> explicit tool name seen on initial `tool_call` so partial
    /// `tool_call_update` frames that omit `title`/`name` still resolve properly.
    tool_names: HashMap<String, String>,
    tool_name_order: VecDeque<String>,
    /// Bounded FIFO-evicting set of already-bridged question dedup keys (`id:<tc>` or `anon:<hash>`).
    bridged_keys: HashSet<String>,
    bridged_order: VecDeque<String>,
}

impl QuestionBridgeState {
    fn remember_tool_name(&mut self, tool_call_id: &str, name: &str) {
        let tc = tool_call_id.trim();
        let n = name.trim();
        if tc.is_empty() || n.is_empty() || n == "tool" || n == tc {
            return;
        }
        if !self.tool_names.contains_key(tc) {
            if self.tool_name_order.len() >= MAX_BRIDGED_QUESTION_KEYS {
                if let Some(old) = self.tool_name_order.pop_front() {
                    self.tool_names.remove(&old);
                }
            }
            self.tool_name_order.push_back(tc.to_string());
        }
        self.tool_names.insert(tc.to_string(), n.to_string());
    }

    fn lookup_tool_name(&self, tool_call_id: &str) -> Option<String> {
        self.tool_names.get(tool_call_id.trim()).cloned()
    }

    fn mark_bridged_once(&mut self, key: String) -> bool {
        if self.bridged_keys.contains(&key) {
            return false;
        }
        if self.bridged_order.len() >= MAX_BRIDGED_QUESTION_KEYS {
            if let Some(old) = self.bridged_order.pop_front() {
                self.bridged_keys.remove(&old);
            }
        }
        self.bridged_order.push_back(key.clone());
        self.bridged_keys.insert(key);
        true
    }
}

fn is_terminal_tool_status(status: Option<&str>) -> bool {
    status
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|s| {
            matches!(
                s.as_str(),
                "completed"
                    | "done"
                    | "succeeded"
                    | "success"
                    | "finished"
                    | "failed"
                    | "error"
                    | "cancelled"
                    | "canceled"
                    | "rejected"
                    | "denied"
                    | "aborted"
                    | "interrupted"
                    | "timed_out"
                    | "timeout"
            )
        })
}

fn is_failed_or_cancelled_tool_status(status: Option<&str>) -> bool {
    status
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|s| {
            matches!(
                s.as_str(),
                "failed"
                    | "error"
                    | "cancelled"
                    | "canceled"
                    | "rejected"
                    | "denied"
                    | "aborted"
                    | "interrupted"
                    | "timed_out"
                    | "timeout"
            )
        })
}

fn canonical_tool_leaf(tool_name: &str) -> String {
    let lower = tool_name.trim().to_ascii_lowercase();
    let no_run = lower.strip_prefix("run ").map(str::trim).unwrap_or(&lower);
    let stripped = no_run
        .strip_prefix("default_api:")
        .or_else(|| no_run.strip_prefix("functions."))
        .unwrap_or(no_run);
    stripped
        .rsplit(|c| matches!(c, ':' | '/' | '.'))
        .next()
        .unwrap_or(stripped)
        .trim()
        .to_string()
}

fn is_keel_delegate_tool(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_ascii_lowercase();
    lower == "delegate_task"
        || lower.ends_with(":delegate_task")
        || lower.ends_with("_delegate_task")
        || lower.contains("keel-orchestrator")
        || lower.contains("keel_orchestrator")
}

fn parse_json_object_field<'a>(value: Option<&'a Value>) -> Option<serde_json::Map<String, Value>> {
    match value? {
        Value::Object(map) => Some(map.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') {
                serde_json::from_str::<Value>(trimmed)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_native_swarm_add_call(tool_name: &str, raw_input: Option<&Value>) -> bool {
    if is_keel_delegate_tool(tool_name) || canonical_tool_leaf(tool_name) != "swarm" {
        return false;
    }
    parse_json_object_field(raw_input)
        .and_then(|obj| {
            obj.get("action")
                .and_then(Value::as_str)
                .map(|a| a.trim().eq_ignore_ascii_case("add"))
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
enum PendingSubagentManageAction {
    KillAll,
    Kill(Vec<String>),
}

fn parse_manage_subagents_action(raw_input: Option<&Value>) -> Option<PendingSubagentManageAction> {
    let obj = parse_json_object_field(raw_input)?;
    let action = obj
        .get("Action")
        .or_else(|| obj.get("action"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())?;
    if action == "kill_all" {
        return Some(PendingSubagentManageAction::KillAll);
    }
    if action == "kill" {
        let ids: Vec<String> = obj
            .get("ConversationIds")
            .or_else(|| obj.get("conversationIds"))
            .or_else(|| obj.get("conversation_ids"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if !ids.is_empty() {
            return Some(PendingSubagentManageAction::Kill(ids));
        }
    }
    None
}

fn extract_id_token_from_text(raw_text: &str) -> Option<String> {
    let lower = raw_text.to_ascii_lowercase();
    for key in [
        "conversationid",
        "conversation_id",
        "subagentid",
        "subagent_id",
        "agentid",
        "agent_id",
        "taskid",
        "task_id",
        "workflowid",
        "workflow_id",
    ] {
        let mut search_start = 0;
        while let Some(rel_idx) = lower[search_start..].find(key) {
            let after_key = search_start + rel_idx + key.len();
            if after_key >= raw_text.len() {
                break;
            }
            let rest = &raw_text[after_key..];
            let after_quote =
                rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
            let Some(after_sep) = after_quote
                .strip_prefix(':')
                .or_else(|| after_quote.strip_prefix('='))
            else {
                search_start = after_key;
                continue;
            };
            let val_start = after_sep
                .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
            let token: String = val_start
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            let clean = token.trim_end_matches('.');
            if !clean.is_empty() && clean.len() <= 128 {
                return Some(clean.to_string());
            }
            search_start = after_key;
        }
    }
    None
}

fn extract_async_subagent_handle(
    raw_output: Option<&Value>,
    text: Option<&str>,
) -> Option<String> {
    if let Some(obj) = parse_json_object_field(raw_output) {
        for key in [
            "conversationId",
            "conversation_id",
            "subagentId",
            "subagent_id",
            "agentId",
            "agent_id",
            "taskId",
            "task_id",
            "workflowId",
            "workflow_id",
        ] {
            if let Some(val) = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(val.to_string());
            }
        }
    }
    if let Some(raw_text) = text.map(str::trim).filter(|s| !s.is_empty()) {
        if raw_text.starts_with('{') {
            if let Ok(parsed) = serde_json::from_str::<Value>(raw_text) {
                if let Some(found) = extract_async_subagent_handle(Some(&parsed), None) {
                    return Some(found);
                }
            }
        }
        if let Some(extracted_id) = extract_id_token_from_text(raw_text) {
            return Some(extracted_id);
        }
        let lower = raw_text.to_ascii_lowercase();
        if lower.contains("conversationid")
            || lower.contains("conversation_id")
            || lower.contains("running in the background")
            || lower.contains("running in background")
            || lower.contains("launched in the background")
            || lower.contains("launched in background")
        {
            return Some(format!("text:{}", raw_text.chars().take(48).collect::<String>()));
        }
    }
    None
}

fn is_async_background_subagent_tool(
    tool_name: &str,
    was_tracked_subagent_call: bool,
    raw_input: Option<&Value>,
    raw_output: Option<&Value>,
    text: Option<&str>,
) -> bool {
    if is_keel_delegate_tool(tool_name) {
        return false;
    }
    let leaf = canonical_tool_leaf(tool_name);
    if matches!(leaf.as_str(), "invoke_subagent" | "run_workflow") {
        return true;
    }
    if leaf == "swarm" && (was_tracked_subagent_call || is_native_swarm_add_call(tool_name, raw_input)) {
        return true;
    }
    if matches!(
        leaf.as_str(),
        "spawn_agent" | "run_subagent" | "launch_subagent" | "subagent" | "native_subagent"
    ) {
        return extract_async_subagent_handle(raw_output, text).is_some();
    }
    false
}

/// Per-turn tracker for in-flight tool calls and launched async native subagents/workflows.
///
/// Deduplicates repeated `tool_call_update(in_progress)` frames by `toolCallId` so in-flight
/// counts never leak, and detects both blocking tools and async-launched native subagents
/// (e.g. Antigravity `invoke_subagent` returning `conversationId` while the parent turn waits
/// inside `session/prompt`).
#[derive(Default)]
struct ActiveToolWaitTracker {
    in_flight_ids: HashSet<String>,
    in_flight_order: VecDeque<String>,
    in_flight_anon: usize,
    completed_tool_ids: HashSet<String>,
    completed_tool_order: VecDeque<String>,
    tool_names_by_id: HashMap<String, String>,
    tool_name_order: VecDeque<String>,
    subagent_call_ids: HashSet<String>,
    pending_manage_actions: HashMap<String, PendingSubagentManageAction>,
    active_async_subagents: HashSet<String>,
    async_subagent_seq: u64,
}

impl ActiveToolWaitTracker {
    fn reset(&mut self) {
        self.in_flight_ids.clear();
        self.in_flight_order.clear();
        self.in_flight_anon = 0;
        self.completed_tool_ids.clear();
        self.completed_tool_order.clear();
        self.tool_names_by_id.clear();
        self.tool_name_order.clear();
        self.subagent_call_ids.clear();
        self.pending_manage_actions.clear();
        self.active_async_subagents.clear();
        self.async_subagent_seq = 0;
    }

    fn insert_in_flight_id(&mut self, tc_id: &str) {
        if self.in_flight_ids.contains(tc_id) {
            return;
        }
        while self.in_flight_ids.len() >= MAX_TRACKED_TOOL_CALL_IDS {
            if let Some(old) = self.in_flight_order.pop_front() {
                if self.in_flight_ids.remove(&old) {
                    self.subagent_call_ids.remove(&old);
                    self.pending_manage_actions.remove(&old);
                }
            } else {
                break;
            }
        }
        let owned = tc_id.to_string();
        self.in_flight_order.push_back(owned.clone());
        self.in_flight_ids.insert(owned);
    }

    /// Marks `tc_id` as terminated and returns `true` if this is the first terminal event for it.
    fn mark_completed_id(&mut self, tc_id: &str) -> bool {
        if self.completed_tool_ids.contains(tc_id) {
            return false;
        }
        if self.completed_tool_order.len() >= MAX_TRACKED_TOOL_CALL_IDS {
            if let Some(old) = self.completed_tool_order.pop_front() {
                self.completed_tool_ids.remove(&old);
            }
        }
        let owned = tc_id.to_string();
        self.completed_tool_order.push_back(owned.clone());
        self.completed_tool_ids.insert(owned);
        true
    }

    fn remember_tool_name(&mut self, tool_call_id: &str, tool_name: &str) {
        let tc = tool_call_id.trim();
        let name = tool_name.trim();
        if tc.is_empty() || name.is_empty() || name == "tool" || name == tc {
            return;
        }
        if !self.tool_names_by_id.contains_key(tc) {
            if self.tool_name_order.len() >= MAX_TRACKED_TOOL_CALL_IDS {
                if let Some(old) = self.tool_name_order.pop_front() {
                    self.tool_names_by_id.remove(&old);
                }
            }
            self.tool_name_order.push_back(tc.to_string());
        }
        self.tool_names_by_id.insert(tc.to_string(), name.to_string());
    }

    fn resolve_tool_name(&self, tool_call_id: Option<&str>, tool_name: &str) -> String {
        let trimmed = tool_name.trim();
        let tc = tool_call_id.map(str::trim).unwrap_or("");
        if !trimmed.is_empty() && trimmed != "tool" && trimmed != tc {
            return trimmed.to_string();
        }
        if !tc.is_empty() {
            if let Some(known) = self.tool_names_by_id.get(tc) {
                return known.clone();
            }
        }
        trimmed.to_string()
    }

    fn on_tool_call(
        &mut self,
        tool_call_id: Option<&str>,
        tool_name: &str,
        status: Option<&str>,
        raw_input: Option<&Value>,
        raw_output: Option<&Value>,
        text: Option<&str>,
        is_update: bool,
    ) {
        let tc = tool_call_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(tc_id) = tc {
            self.remember_tool_name(tc_id, tool_name);
        }
        if is_terminal_tool_status(status) {
            self.on_tool_result(tool_call_id, tool_name, status, raw_input, raw_output, text);
            return;
        }
        let effective_name = self.resolve_tool_name(tc, tool_name);
        let leaf = canonical_tool_leaf(&effective_name);
        if let Some(tc_id) = tc {
            // Out-of-order late `tool_call` / `tool_call_update(in_progress)` for an already
            // terminated `toolCallId` MUST NOT resurrect the in-flight counter.
            if self.completed_tool_ids.contains(tc_id) {
                return;
            }
            if leaf == "manage_subagents" {
                if let Some(action) = parse_manage_subagents_action(raw_input) {
                    if self.pending_manage_actions.len() < MAX_TRACKED_TOOL_CALL_IDS {
                        self.pending_manage_actions.insert(tc_id.to_string(), action);
                    }
                }
            }
            self.insert_in_flight_id(tc_id);
            let tracks_subagent = !is_keel_delegate_tool(&effective_name)
                && (matches!(
                    leaf.as_str(),
                    "invoke_subagent"
                        | "run_workflow"
                        | "spawn_agent"
                        | "run_subagent"
                        | "launch_subagent"
                        | "subagent"
                        | "native_subagent"
                ) || is_native_swarm_add_call(&effective_name, raw_input));
            if tracks_subagent {
                self.subagent_call_ids.insert(tc_id.to_string());
            }
        } else if !is_update {
            // Only initial anonymous `tool_call` frames increment `in_flight_anon`; repeated
            // anonymous `tool_call_update(in_progress)` frames must never inflate the counter.
            self.in_flight_anon = self.in_flight_anon.saturating_add(1);
        }
    }

    fn on_tool_result(
        &mut self,
        tool_call_id: Option<&str>,
        tool_name: &str,
        status: Option<&str>,
        raw_input: Option<&Value>,
        raw_output: Option<&Value>,
        text: Option<&str>,
    ) {
        let tc = tool_call_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(tc_id) = tc {
            self.remember_tool_name(tc_id, tool_name);
        }
        let effective_name = self.resolve_tool_name(tc, tool_name);
        let (was_tracked_subagent_call, cached_manage_action, newly_completed) =
            if let Some(tc_id) = tc {
                self.in_flight_ids.remove(tc_id);
                let tracked_sub = self.subagent_call_ids.remove(tc_id);
                let manage_act = self.pending_manage_actions.remove(tc_id);
                let newly_done = self.mark_completed_id(tc_id);
                (tracked_sub, manage_act, newly_done)
            } else {
                self.in_flight_anon = self.in_flight_anon.saturating_sub(1);
                (false, None, true)
            };

        if is_failed_or_cancelled_tool_status(status) {
            return;
        }

        let leaf = canonical_tool_leaf(&effective_name);
        if leaf == "manage_subagents" {
            if let Some(action) = parse_manage_subagents_action(raw_input).or(cached_manage_action)
            {
                match action {
                    PendingSubagentManageAction::KillAll => {
                        self.active_async_subagents.clear();
                    }
                    PendingSubagentManageAction::Kill(ids) => {
                        for cid in ids {
                            self.active_async_subagents.remove(&cid);
                            self.active_async_subagents.retain(|existing| {
                                !(existing.starts_with("text:") && existing.contains(&cid))
                            });
                        }
                    }
                }
            }
            return;
        }

        if newly_completed
            && is_async_background_subagent_tool(
                &effective_name,
                was_tracked_subagent_call,
                raw_input,
                raw_output,
                text,
            )
            && self.active_async_subagents.len() < MAX_TRACKED_ACTIVE_ASYNC_SUBAGENTS
        {
            let key = extract_async_subagent_handle(raw_output, text)
                .or_else(|| tc.map(str::to_string))
                .unwrap_or_else(|| {
                    self.async_subagent_seq = self.async_subagent_seq.wrapping_add(1);
                    format!("async-subagent-{}", self.async_subagent_seq)
                });
            self.active_async_subagents.insert(key);
        }
    }

    fn in_flight_count(&self) -> usize {
        self.in_flight_ids.len().saturating_add(self.in_flight_anon)
    }

    fn has_active_wait(&self) -> bool {
        !self.in_flight_ids.is_empty()
            || self.in_flight_anon > 0
            || !self.active_async_subagents.is_empty()
    }

    fn summary(&self) -> String {
        format!(
            "in_flight_tools={}, active_async_subagents={}",
            self.in_flight_count(),
            self.active_async_subagents.len()
        )
    }
}

#[derive(Debug)]
struct TurnCollector {
    turn_seq: u64,
    text: String,
    sanitizer: StreamingAssistantSanitizer,
    thought: String,
    thought_started_at: Option<Instant>,
    thought_ended_at: Option<Instant>,
    tool_logs: Vec<String>,
    tool_calls: Vec<ToolCallSummary>,
    ignored_meta_tool_call_ids: HashSet<String>,
    author: Option<String>,
    started_at: Instant,
    started_at_ms: i64,
    first_token_at: Option<Instant>,
    last_token_at: Option<Instant>,
    usage: ParsedUsage,
    needs_paragraph_break: bool,
    focus_text: Option<String>,
    active_tool_name: Option<String>,
    total_tool_calls: usize,
    recent_tool_events: VecDeque<AcpLiveTurnToolEvent>,
    progress_version: u64,
}

impl Default for TurnCollector {
    fn default() -> Self {
        Self {
            turn_seq: 0,
            text: String::new(),
            sanitizer: StreamingAssistantSanitizer::new(),
            thought: String::new(),
            thought_started_at: None,
            thought_ended_at: None,
            tool_logs: Vec::new(),
            tool_calls: Vec::new(),
            ignored_meta_tool_call_ids: HashSet::new(),
            author: None,
            started_at: Instant::now(),
            started_at_ms: chrono::Utc::now().timestamp_millis(),
            first_token_at: None,
            last_token_at: None,
            usage: ParsedUsage::default(),
            needs_paragraph_break: false,
            focus_text: None,
            active_tool_name: None,
            total_tool_calls: 0,
            recent_tool_events: VecDeque::new(),
            progress_version: 0,
        }
    }
}

struct AbortTaskOnDrop(Option<tokio::task::AbortHandle>);

impl Drop for AbortTaskOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

fn is_meta_progress_tool_name(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_ascii_lowercase();
    let norm = lower
        .strip_prefix("default_api:")
        .or_else(|| lower.strip_prefix("functions."))
        .unwrap_or(&lower);
    matches!(
        norm,
        "update_steps"
            | "update steps"
            | "updating steps"
            | "update_focus"
            | "update focus"
            | "updating focus"
            | "set_focus"
            | "todo_write"
            | "todowrite"
            | "write_todos"
            | "update_plan"
            | "update plan"
    ) || norm.ends_with(":update_steps")
        || norm.ends_with("_update_steps")
        || norm.ends_with(":update_focus")
        || norm.ends_with("_update_focus")
        || norm.ends_with(":todo_write")
        || norm.ends_with(":update_plan")
}

fn tail_chars(raw: &str, max_chars: usize) -> String {
    let count = raw.chars().count();
    if count <= max_chars {
        raw.to_string()
    } else {
        raw.chars().skip(count - max_chars).collect()
    }
}

fn truncate_inline(raw: &str, max_chars: usize) -> String {
    let single: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = single.chars().count();
    if count <= max_chars {
        single
    } else {
        let mut out: String = single.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn format_elapsed_short(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn extract_latest_excerpt(raw: &str, max_chars: usize) -> Option<String> {
    for line in raw.lines().rev() {
        let trimmed = line
            .trim()
            .trim_start_matches('#')
            .trim()
            .trim_matches('*')
            .trim();
        if trimmed.len() >= 2 {
            return Some(truncate_inline(trimmed, max_chars));
        }
    }
    None
}

fn build_live_progress_stream_item(
    engine: EngineId,
    collector: &TurnCollector,
    plan_entries: &[AcpPlanEntry],
) -> Option<StreamItem> {
    let has_any_signal = !plan_entries.is_empty()
        || collector.total_tool_calls > 0
        || collector.focus_text.is_some()
        || !collector.thought.trim().is_empty()
        || !collector.text.trim().is_empty();
    if !has_any_signal {
        return None;
    }

    let elapsed = format_elapsed_short(collector.started_at.elapsed().as_secs().max(1));
    let mut active_step_title: Option<String> = None;
    let mut done_steps = 0usize;
    for entry in plan_entries {
        let st = entry.status.trim().to_ascii_lowercase();
        if matches!(st.as_str(), "completed" | "done") {
            done_steps += 1;
        } else if active_step_title.is_none()
            && matches!(st.as_str(), "in_progress" | "in-progress" | "running" | "working" | "active")
        {
            let content = entry.content.trim();
            if !content.is_empty() {
                active_step_title = Some(truncate_inline(content, 48));
            }
        }
    }

    let mut head_parts: Vec<String> = vec!["执行中".to_string()];
    if !plan_entries.is_empty() {
        if let Some(ref cur) = active_step_title {
            head_parts.push(format!("阶段 {done_steps}/{}：{cur}", plan_entries.len()));
        } else {
            head_parts.push(format!("阶段 {done_steps}/{}", plan_entries.len()));
        }
    } else if let Some(ref focus) = collector.focus_text {
        head_parts.push(truncate_inline(focus, 48));
    } else if let Some(ref tool) = collector.active_tool_name {
        head_parts.push(format!("正在调用 {}", truncate_inline(tool, 32)));
    }
    if collector.total_tool_calls > 0 {
        head_parts.push(format!("已执行 {} 项操作", collector.total_tool_calls));
    }
    let headline = head_parts.join(" · ");

    let mut steps: Vec<AutoStep> = Vec::new();
    for (idx, entry) in plan_entries.iter().take(6).enumerate() {
        let st = entry.status.trim().to_ascii_lowercase();
        let tag = if matches!(st.as_str(), "completed" | "done") {
            "✓"
        } else if matches!(
            st.as_str(),
            "in_progress" | "in-progress" | "running" | "working" | "active"
        ) {
            "▶"
        } else {
            "○"
        };
        steps.push(AutoStep {
            id: format!("lp-plan-{idx}"),
            actors: vec![engine],
            tag: tag.to_string(),
            summary: truncate_inline(&entry.content, 120),
            time: String::new(),
        });
    }

    let recent_tools: Vec<&AcpLiveTurnToolEvent> = collector
        .recent_tool_events
        .iter()
        .filter(|e| e.kind == "tool_call")
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    for (idx, ev) in recent_tools.into_iter().enumerate() {
        let tag = ev
            .tool_name
            .as_deref()
            .map(|n| truncate_inline(n, 24))
            .unwrap_or_else(|| "操作".to_string());
        steps.push(AutoStep {
            id: format!("lp-tool-{idx}"),
            actors: vec![engine],
            tag,
            summary: truncate_inline(&ev.text, 140),
            time: ev.time.clone(),
        });
    }

    if let Some(excerpt) = extract_latest_excerpt(&collector.thought, 150) {
        steps.push(AutoStep {
            id: "lp-thought".to_string(),
            actors: vec![engine],
            tag: "思考".to_string(),
            summary: excerpt,
            time: String::new(),
        });
    } else if let Some(excerpt) = extract_latest_excerpt(&collector.text, 150) {
        steps.push(AutoStep {
            id: "lp-text".to_string(),
            actors: vec![engine],
            tag: "进展".to_string(),
            summary: excerpt,
            time: String::new(),
        });
    }

    Some(StreamItem::AutoSummary {
        id: LIVE_PROGRESS_STREAM_ITEM_ID.to_string(),
        headline,
        duration: elapsed,
        steps,
    })
}

#[derive(Debug, Clone)]
pub struct PromptTurnOutcome {
    pub text: String,
    pub thought: Option<String>,
    pub thought_sec: Option<u64>,
    pub tool_calls: Option<Vec<ToolCallSummary>>,
    pub metrics: Option<TurnMetrics>,
    pub was_cancelled: bool,
}

fn finalize_turn_artifacts(
    collected: &mut TurnCollector,
    finished_at: Instant,
) -> (Option<String>, Option<u64>, Option<Vec<ToolCallSummary>>) {
    let thought = if collected.thought.trim().is_empty() {
        None
    } else {
        // Redact secrets on the full thought BEFORE truncating to 16,000 chars so credentials
        // straddling the left truncation boundary never leak in plaintext, and normal thoughts
        // (<= 16,000 bytes) avoid an extra `tail_chars` allocation.
        let redacted = security::redact_secrets(&collected.thought).redacted_text;
        let bounded = if redacted.len() > 16_000 {
            tail_chars(&redacted, 16_000)
        } else {
            redacted
        };
        let trimmed = bounded.trim();
        if trimmed.is_empty() {
            None
        } else if trimmed.len() == bounded.len() {
            Some(bounded)
        } else {
            Some(trimmed.to_string())
        }
    };
    let thought_sec = thought.as_ref().map(|_| {
        let start = collected.thought_started_at.unwrap_or(collected.started_at);
        let end = collected.thought_ended_at.unwrap_or(finished_at);
        end.saturating_duration_since(start).as_secs().max(1)
    });
    let tool_calls = if collected.tool_calls.is_empty() {
        None
    } else {
        let mut settled = std::mem::take(&mut collected.tool_calls);
        for call in &mut settled {
            if call.status == "running" {
                call.status = "done".to_string();
            }
            call.tool_name = security::redact_secrets(&call.tool_name).redacted_text;
            if let Some(target) = call.target.take() {
                let safe = security::redact_secrets(&target).redacted_text;
                let trimmed = safe.trim();
                call.target = (!trimmed.is_empty()).then(|| truncate_inline(trimmed, 160));
            }
            if let Some(summary) = call.summary.take() {
                let safe = security::redact_secrets(&summary).redacted_text;
                let trimmed = safe.trim();
                call.summary = (!trimmed.is_empty()).then(|| truncate_inline(trimmed, 140));
            }
        }
        Some(settled)
    };
    (thought, thought_sec, tool_calls)
}

/// Typed error returned when an already-reused ACP session closes before producing any output
/// (text, thought, or tool call), enabling `AcpRouter::send_prompt` to transparently rebuild
/// a fresh session and retry once without surfacing a spurious error to the user.
#[derive(Debug, Clone)]
pub struct AcpSessionClosedBeforeOutput {
    pub session_id: String,
    pub detail: String,
}

impl std::fmt::Display for AcpSessionClosedBeforeOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail)
    }
}

impl std::error::Error for AcpSessionClosedBeforeOutput {}

pub(crate) fn is_stale_session_closed_error(err: &anyhow::Error, client_closed: bool) -> bool {
    if client_closed {
        return true;
    }
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("closed while awaiting")
        || lower.contains("is already closed")
        || lower.contains("closed stdout unexpectedly")
        || lower.contains("writer channel closed")
        || lower.contains("broken pipe")
        || lower.contains("response channel dropped")
}

/// Strip ANSI escape sequences and redact credentials/tokens before emitting backend debug logs.
pub(crate) fn sanitize_debug_log_line(raw: &str) -> String {
    let plain: std::borrow::Cow<'_, str> = if raw.contains('\x1b') || raw.contains('\u{009b}') {
        std::borrow::Cow::Owned(crate::diagnostics::strip_ansi(raw))
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    let redacted = security::redact_secrets(plain.as_ref()).redacted_text;
    let trimmed = redacted.trim();
    if trimmed.len() == redacted.len() {
        redacted
    } else {
        trimmed.to_string()
    }
}

/// Extract optional `pi-acp` startup banner payload (`_meta.piAcp.startupInfo`) from a
/// `session/new` / `session/load` / `session/resume` response so Keel can suppress it if
/// `pi-acp`'s deferred `announce()` races into Turn 1.
pub(crate) fn extract_startup_info_meta(result: &Value) -> Option<String> {
    result
        .get("_meta")
        .and_then(|m| m.get("piAcp").or_else(|| m.get("pi_acp")))
        .and_then(|p| p.get("startupInfo").or_else(|| p.get("startup_info")))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

/// Extract optional out-of-band `pi-acp` notification level (`_meta.piAcp.notify.level`),
/// e.g. `"info"`, `"warning"`, or `"error"`.
pub(crate) fn extract_pi_notify_level(update_obj: &Value) -> Option<&str> {
    update_obj
        .get("_meta")
        .and_then(|m| m.get("piAcp").or_else(|| m.get("pi_acp")))
        .and_then(|p| p.get("notify"))
        .and_then(|n| n.get("level"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Whether ACP `modes` / `session/set_mode` represent Keel execution/permission modes
/// (`default` / `accept-edits` / `auto` / `plan`) for this engine.
///
/// `pi-acp` exposes reasoning effort / thinking levels (`off`..`max`) under ACP `modes` while
/// also exposing `configOptions[id="thought_level"]`. Sending Keel execution modes to `pi-acp`'s
/// `session/set_mode` silently downgrades Pi's thinking level (e.g. `high` -> `low`).
pub(crate) fn engine_uses_modes_for_execution_mode(
    engine: EngineId,
    opts: &[AcpConfigOption],
) -> bool {
    engine != EngineId::Pi || opts.iter().any(|o| o.category == "mode")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StartupInfoFilter {
    PassThrough,
    Dropped,
    StrippedPrefix(String),
}

/// Filter a single incoming `agent_message_chunk` against the cached `_meta.piAcp.startupInfo`
/// banner. Clears `pending` on match, or on mismatch when `clear_on_mismatch` is true (i.e. once
/// real in-turn assistant text begins).
pub(crate) fn filter_pending_startup_info(
    pending: &mut Option<String>,
    raw_chunk: &str,
    clear_on_mismatch: bool,
) -> StartupInfoFilter {
    let Some(expected) = pending.as_deref() else {
        return StartupInfoFilter::PassThrough;
    };
    let expected_trimmed = expected.trim();
    if expected_trimmed.is_empty() {
        *pending = None;
        return StartupInfoFilter::PassThrough;
    }
    if raw_chunk.trim().is_empty() {
        return StartupInfoFilter::PassThrough;
    }

    if raw_chunk == expected || raw_chunk.trim() == expected_trimmed {
        *pending = None;
        return StartupInfoFilter::Dropped;
    }

    if let Some(rest) = raw_chunk.strip_prefix(expected) {
        if expected.ends_with('\n')
            || rest.is_empty()
            || rest.starts_with('\n')
            || rest.starts_with("\r\n")
        {
            *pending = None;
            let rem = rest.trim_start_matches(['\r', '\n']);
            return if rem.is_empty() {
                StartupInfoFilter::Dropped
            } else {
                StartupInfoFilter::StrippedPrefix(rem.to_string())
            };
        }
    }

    let leading_trimmed = raw_chunk.trim_start_matches(['\r', '\n']);
    if let Some(rest) = leading_trimmed.strip_prefix(expected_trimmed) {
        if rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n") {
            *pending = None;
            let rem = rest.trim_start_matches(['\r', '\n']);
            return if rem.is_empty() {
                StartupInfoFilter::Dropped
            } else {
                StartupInfoFilter::StrippedPrefix(rem.to_string())
            };
        }
    }

    if raw_chunk.contains('\r') || expected.contains('\r') {
        let norm_chunk = raw_chunk.replace("\r\n", "\n");
        let norm_expected = expected.replace("\r\n", "\n");
        let norm_expected_trimmed = norm_expected.trim();
        if norm_chunk == norm_expected || norm_chunk.trim() == norm_expected_trimmed {
            *pending = None;
            return StartupInfoFilter::Dropped;
        }
        if let Some(rest) = norm_chunk.strip_prefix(norm_expected.as_str()) {
            if norm_expected.ends_with('\n') || rest.is_empty() || rest.starts_with('\n') {
                *pending = None;
                let rem = rest.trim_start_matches('\n');
                return if rem.is_empty() {
                    StartupInfoFilter::Dropped
                } else {
                    StartupInfoFilter::StrippedPrefix(rem.to_string())
                };
            }
        }
        let norm_leading = norm_chunk.trim_start_matches('\n');
        if let Some(rest) = norm_leading.strip_prefix(norm_expected_trimmed) {
            if rest.is_empty() || rest.starts_with('\n') {
                *pending = None;
                let rem = rest.trim_start_matches('\n');
                return if rem.is_empty() {
                    StartupInfoFilter::Dropped
                } else {
                    StartupInfoFilter::StrippedPrefix(rem.to_string())
                };
            }
        }
    }

    if clear_on_mismatch {
        *pending = None;
    }
    StartupInfoFilter::PassThrough
}

/// Detect ACP `session/prompt` results that completed with an explicit error stopReason
/// (`stopReason: "error"` / `"failed"`) instead of a JSON-RPC error object.
pub(crate) fn extract_stop_reason_error(result: &Value) -> Option<String> {
    fn non_empty_str(v: Option<&Value>) -> Option<&str> {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
    let stop_reason = non_empty_str(result.get("stopReason"))
        .or_else(|| non_empty_str(result.get("stop_reason")))?;
    if !(stop_reason.eq_ignore_ascii_case("error") || stop_reason.eq_ignore_ascii_case("failed")) {
        return None;
    }
    let detail = non_empty_str(result.get("errorMessage"))
        .or_else(|| non_empty_str(result.get("error_message")))
        .or_else(|| {
            result.get("error").and_then(|e| {
                non_empty_str(Some(e)).or_else(|| non_empty_str(e.get("message")))
            })
        })
        .or_else(|| non_empty_str(result.get("message")));
    Some(match detail {
        Some(msg) => format!("ACP 回合执行失败 ({stop_reason}): {msg}"),
        None => format!("ACP 回合异常终止 (stopReason={stop_reason})"),
    })
}

struct TurnGenerationGuard<'a> {
    busy: &'a AtomicBool,
    active_turn_seq: &'a AtomicU64,
    cancelling_turn_seq: &'a AtomicU64,
    turn_settled_notify: &'a Notify,
    active_turn_id: &'a Arc<RwLock<Option<String>>>,
    expected_turn_id: String,
    slot: &'a AcpSessionSlot,
    my_seq: u64,
}

impl Drop for TurnGenerationGuard<'_> {
    fn drop(&mut self) {
        self.slot.active_turn_active.store(false, Ordering::Release);
        match self.slot.active_turn.try_write() {
            Ok(mut guard) => {
                if guard.as_ref().is_some_and(|c| c.turn_seq == self.my_seq) {
                    let _ = guard.take();
                }
            }
            Err(_) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let active_turn = self.slot.active_turn.clone();
                    let my_seq = self.my_seq;
                    handle.spawn(async move {
                        let mut guard = active_turn.write().await;
                        if guard.as_ref().is_some_and(|c| c.turn_seq == my_seq) {
                            let _ = guard.take();
                        }
                    });
                }
            }
        }
        match self.active_turn_id.try_write() {
            Ok(mut guard) => {
                if guard.as_deref() == Some(self.expected_turn_id.as_str()) {
                    *guard = None;
                }
            }
            Err(_) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let active_turn_id = self.active_turn_id.clone();
                    let expected = std::mem::take(&mut self.expected_turn_id);
                    handle.spawn(async move {
                        let mut guard = active_turn_id.write().await;
                        if guard.as_deref() == Some(expected.as_str()) {
                            *guard = None;
                        }
                    });
                }
            }
        }
        self.slot.clear_pending_startup_info();
        self.slot.reset_active_tool_tracker();
        let _ = self.active_turn_seq.compare_exchange(
            self.my_seq,
            0,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        let _ = self.cancelling_turn_seq.compare_exchange(
            self.my_seq,
            0,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        self.busy.store(false, Ordering::SeqCst);
        self.turn_settled_notify.notify_waiters();
    }
}

#[derive(Debug, Clone)]
pub struct ProbedEngineConfig {
    pub acp_session_id: Option<String>,
    pub options: Vec<AcpConfigOption>,
    /// Exact ACP `configOptions` snapshot per model `value`, discovered by fast in-memory
    /// `session/set_config_option` sweeps inside the probe session.
    pub options_by_model: HashMap<String, Vec<AcpConfigOption>>,
}

/// Backwards-compatible launch configuration for single-session `AcpStdioClient::spawn_and_handshake`.
#[derive(Debug, Clone)]
pub struct AcpLaunchConfig {
    pub session_id: String,
    pub thread_id: String,
    pub engine: EngineId,
    pub binary: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub cwd: String,
    pub mcp_url: Option<String>,
    pub bridge_binary: Option<String>,
    pub resume_acp_session_id: Option<String>,
    pub handshake_timeout: Duration,
    pub initial_config_overrides: Vec<(String, String)>,
}

/// Launch configuration for spawning an `AcpDaemonTransport` (either shared multiplexed daemon
/// for `EngineId::Agy` or dedicated 1-process-per-session transport for third-party engines).
#[derive(Debug, Clone)]
pub struct AcpDaemonLaunchConfig {
    pub engine: EngineId,
    pub binary: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub cwd: Option<String>,
    pub mcp_url: Option<String>,
    pub thread_id_env: Option<String>,
    pub handshake_timeout: Duration,
    pub is_shared: bool,
    pub app_data_dir: Option<PathBuf>,
    pub gemini_dir: Option<PathBuf>,
    pub isolated: bool,
}

/// Per-session options passed to `AcpDaemonTransport::open_session`.
#[derive(Debug, Clone)]
pub struct AcpSessionOpenConfig {
    pub session_id: String,
    pub thread_id: String,
    pub cwd: String,
    pub mcp_url: Option<String>,
    pub bridge_binary: Option<String>,
    pub mcp_auth_token: Option<String>,
    pub mcp_data_dir: Option<String>,
    pub resume_acp_session_id: Option<String>,
    pub handshake_timeout: Duration,
    pub initial_config_overrides: Vec<(String, String)>,
    pub initial_mode: Option<String>,
    pub system_prompt_append: Option<String>,
    pub additional_directories: Vec<String>,
    pub prefer_http_mcp: bool,
    pub extra_mcp_servers: Vec<Value>,
}

/// Immutable per-session policy & repository routing context resolved ONCE at `open_session`,
/// eliminating per-tool-call `get_thread` (`stream_json` deserialization), `list_repos`, and `canonicalize`.
#[derive(Debug, Clone, Default)]
pub(crate) struct SessionPolicyContext {
    pub data_dir: Option<PathBuf>,
    pub repo_candidates: Vec<String>,
    pub primary_repo_id: String,
    pub canonical_hook_repo_id: Option<String>,
    pub cwd_path: Option<PathBuf>,
}

static PROCESS_MONOTONIC_EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn monotonic_now_ms() -> u64 {
    let origin = PROCESS_MONOTONIC_EPOCH.get_or_init(Instant::now);
    origin.elapsed().as_millis().min(u64::MAX as u128) as u64
}

/// Per-session routing state registered in `AcpDaemonTransport.sessions` keyed by remote `acp_session_id`.
pub struct AcpSessionSlot {
    pub session_id: String,
    pub thread_id: String,
    pub engine: EngineId,
    pub cwd: String,
    pub config_options: Arc<RwLock<Vec<AcpConfigOption>>>,
    pub available_commands: Arc<RwLock<Vec<AcpSlashCommand>>>,
    pub plan_entries: Arc<RwLock<Vec<AcpPlanEntry>>>,
    pub current_mode: Arc<RwLock<Option<String>>>,
    active_turn: Arc<RwLock<Option<TurnCollector>>>,
    active_turn_active: Arc<AtomicBool>,
    has_pending_startup_info: AtomicBool,
    pending_startup_info: std::sync::Mutex<Option<String>>,
    current_author: Arc<std::sync::Mutex<Option<String>>>,
    delta_batcher: AsyncChunkBatcher,
    replaying_history: Arc<AtomicBool>,
    activity_tx: watch::Sender<u64>,
    last_activity_ms: AtomicU64,
    turn_settled_notify: Arc<Notify>,
    closed: Arc<AtomicBool>,
    events: Arc<dyn EventSink>,
    store: Arc<dyn StoreApi>,
    pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
    caches: SharedSessionCaches,
    question_bridge: Arc<std::sync::Mutex<QuestionBridgeState>>,
    policy_ctx: SessionPolicyContext,
    injected_memory_ids: std::sync::Mutex<HashSet<String>>,
    injected_persona_hash: std::sync::Mutex<Option<u64>>,
    steer_tracker: Arc<std::sync::Mutex<SteerReadTracker>>,
    running_tools: Arc<AtomicUsize>,
    active_tool_tracker: Arc<std::sync::Mutex<ActiveToolWaitTracker>>,
    suppress_ui_events: bool,
}

impl AcpSessionSlot {
    #[allow(clippy::too_many_arguments)]
    fn new(
        session_id: String,
        thread_id: String,
        engine: EngineId,
        cwd: String,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
        suppress_ui_events: bool,
    ) -> Self {
        let policy_ctx = if suppress_ui_events {
            SessionPolicyContext::default()
        } else {
            resolve_session_policy_context(&store, &thread_id, &cwd)
        };
        let (activity_tx, _anchor) = watch::channel(0u64);
        let current_author: Arc<std::sync::Mutex<Option<String>>> =
            Arc::new(std::sync::Mutex::new(None));
        let batch_sid = session_id.clone();
        let batch_tid = thread_id.clone();
        let batch_events = events.clone();
        let batch_author = current_author.clone();
        let delta_batcher = AsyncChunkBatcher::spawn(
            ChunkBatcherConfig::new(Duration::from_millis(16), 16 * 1024).with_leading_edge(true),
            move |key, data| {
                if data.is_empty() {
                    return;
                }
                let kind = if key == "thought" {
                    "thought_delta"
                } else {
                    "text_delta"
                };
                let author = batch_author.lock().ok().and_then(|g| g.clone());
                batch_events.emit_json(
                    "acp:session_update",
                    serde_json::to_value(AcpSessionUpdateEvent {
                        session_id: batch_sid.clone(),
                        thread_id: batch_tid.clone(),
                        engine,
                        kind: kind.to_string(),
                        text: Some(data),
                        tool_name: None,
                        status: None,
                        author,
                        metrics: None,
                    })
                    .unwrap_or(Value::Null),
                );
            },
        );
        Self {
            session_id,
            thread_id,
            engine,
            cwd,
            config_options: Arc::new(RwLock::new(Vec::new())),
            available_commands: Arc::new(RwLock::new(Vec::new())),
            plan_entries: Arc::new(RwLock::new(Vec::new())),
            current_mode: Arc::new(RwLock::new(None)),
            active_turn: Arc::new(RwLock::new(None)),
            active_turn_active: Arc::new(AtomicBool::new(false)),
            has_pending_startup_info: AtomicBool::new(false),
            pending_startup_info: std::sync::Mutex::new(None),
            current_author,
            delta_batcher,
            replaying_history: Arc::new(AtomicBool::new(false)),
            activity_tx,
            last_activity_ms: AtomicU64::new(monotonic_now_ms()),
            turn_settled_notify: Arc::new(Notify::new()),
            closed: Arc::new(AtomicBool::new(false)),
            events,
            store,
            pending_permissions,
            caches,
            question_bridge: Arc::new(std::sync::Mutex::new(QuestionBridgeState::default())),
            policy_ctx,
            injected_memory_ids: std::sync::Mutex::new(HashSet::new()),
            injected_persona_hash: std::sync::Mutex::new(None),
            steer_tracker: Arc::new(std::sync::Mutex::new(SteerReadTracker::default())),
            running_tools: Arc::new(AtomicUsize::new(0)),
            active_tool_tracker: Arc::new(std::sync::Mutex::new(ActiveToolWaitTracker::default())),
            suppress_ui_events,
        }
    }

    fn reset_active_tool_tracker(&self) {
        self.active_tool_tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .reset();
        self.running_tools.store(0, Ordering::SeqCst);
    }

    fn set_pending_startup_info(&self, info: String) {
        if info.trim().is_empty() {
            return;
        }
        let mut guard = self
            .pending_startup_info
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *guard = Some(info);
        self.has_pending_startup_info.store(true, Ordering::Release);
    }

    fn clear_pending_startup_info(&self) {
        if !self.has_pending_startup_info.load(Ordering::Acquire) {
            return;
        }
        let mut guard = self
            .pending_startup_info
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *guard = None;
        self.has_pending_startup_info.store(false, Ordering::Release);
    }

    fn record_tool_call_activity(
        &self,
        tool_call_id: Option<&str>,
        tool_name: &str,
        status: Option<&str>,
        raw_input: Option<&Value>,
        raw_output: Option<&Value>,
        text: Option<&str>,
        is_update: bool,
    ) {
        let count = {
            let mut tracker = self
                .active_tool_tracker
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            tracker.on_tool_call(
                tool_call_id,
                tool_name,
                status,
                raw_input,
                raw_output,
                text,
                is_update,
            );
            tracker.in_flight_count()
        };
        self.running_tools.store(count, Ordering::SeqCst);
    }

    fn record_tool_result_activity(
        &self,
        tool_call_id: Option<&str>,
        tool_name: &str,
        status: Option<&str>,
        raw_input: Option<&Value>,
        raw_output: Option<&Value>,
        text: Option<&str>,
    ) {
        let count = {
            let mut tracker = self
                .active_tool_tracker
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            tracker.on_tool_result(tool_call_id, tool_name, status, raw_input, raw_output, text);
            tracker.in_flight_count()
        };
        self.running_tools.store(count, Ordering::SeqCst);
    }

    fn has_active_wait_work(&self) -> bool {
        self.active_tool_tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .has_active_wait()
    }

    fn active_wait_summary(&self) -> String {
        self.active_tool_tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .summary()
    }

    fn emit_steer_status(&self, message_id: String, phase: SteerStatusPhase, text_preview: Option<String>) {
        if self.suppress_ui_events {
            return;
        }
        self.events.emit_json(
            "acp:steer_status",
            serde_json::to_value(AcpSteerStatusEvent {
                thread_id: self.thread_id.clone(),
                session_id: self.session_id.clone(),
                message_id,
                phase,
                text_preview,
            })
            .unwrap_or(Value::Null),
        );
    }
}

/// RAII lease keeping a shared `AcpDaemonTransport` pinned against idle teardown while an
/// operation (`open_session`, `fork_session`, `probe_config_options_on_transport`) is in flight.
pub struct DaemonOpGuard {
    transport: Arc<AcpDaemonTransport>,
}

impl Drop for DaemonOpGuard {
    fn drop(&mut self) {
        self.transport.in_flight_ops.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Shared multiplexed ACP JSON-RPC 2.0 stdio transport holding one child OS process and routing
/// `session/update` notifications and reverse RPC requests (`session/request_permission`, `fs/*`)
/// by `params["sessionId"]` across concurrent `AcpSessionSlot` handles.
pub struct AcpDaemonTransport {
    pub engine: EngineId,
    pub binary: String,
    pub args: Vec<String>,
    env_fingerprint: Vec<(String, String)>,
    pub pid: Option<u32>,
    pub capabilities: AgentCapabilitiesSummary,
    pub auth_methods: Vec<String>,
    pub app_data_dir: Option<PathBuf>,
    pub gemini_dir: Option<PathBuf>,
    pub isolated: bool,
    pub is_shared: bool,
    writer_tx: mpsc::UnboundedSender<String>,
    next_id: AtomicU64,
    pending_rpc:
        Arc<RwLock<HashMap<u64, oneshot::Sender<std::result::Result<Value, JsonRpcError>>>>>,
    sessions: Arc<RwLock<HashMap<String, Arc<AcpSessionSlot>>>>,
    /// Dedicated fallback slot for 1-process-per-session engines that may omit `sessionId`.
    default_slot: Arc<RwLock<Option<Arc<AcpSessionSlot>>>>,
    /// Brief buffer for notifications arriving between `session/new` response and `register_session`.
    /// Lock order invariant: ALWAYS acquire `sessions` before `early_updates`.
    early_updates: Arc<RwLock<HashMap<String, Vec<Value>>>>,
    child: Arc<RwLock<Option<Child>>>,
    closed: Arc<AtomicBool>,
    /// Set immediately when `shutdown` or idle eviction begins so no new operations can attach
    /// even while existing sessions receive graceful `session/close` RPCs.
    closing: Arc<AtomicBool>,
    /// Count of active in-flight leases (`DaemonOpGuard`) borrowing this transport.
    in_flight_ops: Arc<AtomicUsize>,
    recent_stderr: Arc<RwLock<Vec<String>>>,
}

fn build_env_fingerprint(env: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = env
        .iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| (k.trim().to_string(), v.clone()))
        .collect();
    pairs.sort();
    pairs
}

impl AcpDaemonTransport {
    pub async fn spawn_and_initialize(cfg: AcpDaemonLaunchConfig) -> Result<Arc<Self>> {
        let mut cmd = Command::new(&cfg.binary);
        cmd.args(&cfg.args)
            .env("PATH", registry::augmented_path_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if let Some(ref cwd) = cfg.cwd {
            let cwd_path = PathBuf::from(cwd);
            if cwd_path.is_dir() {
                cmd.current_dir(&cwd_path);
            }
        }

        let effective_env = registry::merge_acp_env(&cfg.env);
        for (k, v) in &effective_env {
            let key = k.trim();
            if !key.is_empty() {
                cmd.env(key, v);
            }
        }

        if let Some(ref url) = cfg.mcp_url {
            cmd.env("KEEL_MCP_URL", url);
        }
        if let Some(ref tid) = cfg.thread_id_env {
            cmd.env("KEEL_THREAD_ID", tid);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn ACP binary '{}'", cfg.binary))?;
        let pid = child.id();

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("failed to open stdin pipe for ACP process"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("failed to open stdout pipe for ACP process"))?;
        let stderr = child.stderr.take();

        let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<String>();
        let pending_rpc: Arc<
            RwLock<HashMap<u64, oneshot::Sender<std::result::Result<Value, JsonRpcError>>>>,
        > = Arc::new(RwLock::new(HashMap::new()));
        let sessions: Arc<RwLock<HashMap<String, Arc<AcpSessionSlot>>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let default_slot: Arc<RwLock<Option<Arc<AcpSessionSlot>>>> = Arc::new(RwLock::new(None));
        let early_updates: Arc<RwLock<HashMap<String, Vec<Value>>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let child_slot = Arc::new(RwLock::new(Some(child)));
        let recent_stderr: Arc<RwLock<Vec<String>>> = Arc::new(RwLock::new(Vec::new()));

        // Dedicated stdin writer task
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = writer_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        // Dedicated stderr drainer task so child never blocks on a full stderr pipe
        if let Some(stderr) = stderr {
            let engine = cfg.engine;
            let recent_stderr_bg = recent_stderr.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        let cleaned = sanitize_debug_log_line(trimmed);
                        if !cleaned.is_empty() {
                            tracing::debug!(
                                engine = engine.as_str(),
                                "acp stderr: {}",
                                cleaned
                            );
                            let mut buf = recent_stderr_bg.write().await;
                            if buf.len() >= 16 {
                                buf.remove(0);
                            }
                            buf.push(cleaned);
                        }
                    }
                }
            });
        }

        // Dedicated stdout NDJSON reader & multiplexed dispatcher task
        {
            let pending_rpc = pending_rpc.clone();
            let sessions = sessions.clone();
            let default_slot = default_slot.clone();
            let early_updates = early_updates.clone();
            let writer_tx = writer_tx.clone();
            let closed = closed.clone();
            let is_shared = cfg.is_shared;
            let engine = cfg.engine;

            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Some(msg) = protocol::parse_incoming(trimmed) else {
                        if tracing::enabled!(tracing::Level::DEBUG) {
                            let cleaned = sanitize_debug_log_line(trimmed);
                            if !cleaned.is_empty() {
                                tracing::debug!(
                                    engine = engine.as_str(),
                                    "ignoring non-JSON-RPC line from ACP stdout: {}",
                                    cleaned
                                );
                            }
                        }
                        continue;
                    };

                    match msg {
                        IncomingMessage::Response { id, result, error } => {
                            let id_num = id
                                .as_u64()
                                .or_else(|| id.as_str().and_then(|s| s.parse::<u64>().ok()));
                            if let Some(req_id) = id_num {
                                let waiter = pending_rpc.write().await.remove(&req_id);
                                if let Some(tx) = waiter {
                                    let outcome = match error {
                                        Some(err) => Err(err),
                                        None => Ok(result.unwrap_or(Value::Null)),
                                    };
                                    let _ = tx.send(outcome);
                                }
                            }
                        }
                        IncomingMessage::Notification { method, params } => {
                            if method == "session/update" {
                                let matched_slot = {
                                    let remote_sid = protocol::extract_session_id(&params);
                                    let map = sessions.read().await;
                                    let found = remote_sid.and_then(|sid| map.get(sid).cloned());
                                    if found.is_some() {
                                        found
                                    } else {
                                        let fallback = if !is_shared && remote_sid.is_none() {
                                            default_slot.read().await.clone()
                                        } else {
                                            None
                                        };
                                        if fallback.is_some() {
                                            fallback
                                        } else {
                                            if remote_sid.is_some() || !is_shared {
                                                let key = remote_sid.unwrap_or("").to_string();
                                                let mut early = early_updates.write().await;
                                                if early.len() < 16 || early.contains_key(&key) {
                                                    let queue = early.entry(key).or_default();
                                                    if queue.len() < 64 {
                                                        queue.push(params);
                                                    }
                                                }
                                            }
                                            continue;
                                        }
                                    }
                                };

                                if let Some(slot) = matched_slot {
                                    dispatch_session_update_to_slot(&slot, &params).await;
                                }
                            }
                        }
                        IncomingMessage::ServerRequest { id, method, params } => {
                            let matched_slot = {
                                let remote_sid = protocol::extract_session_id(&params);
                                let map = sessions.read().await;
                                let by_id = remote_sid.and_then(|sid| map.get(sid).cloned());
                                if by_id.is_some() {
                                    by_id
                                } else if !is_shared && remote_sid.is_none() {
                                    default_slot.read().await.clone()
                                } else if remote_sid.is_none() && map.len() == 1 {
                                    map.values().next().cloned()
                                } else {
                                    None
                                }
                            };

                            let writer_tx = writer_tx.clone();
                            if let Some(slot) = matched_slot {
                                let _ = slot.activity_tx.send_modify(|n| *n = n.wrapping_add(1));
                                tokio::spawn(async move {
                                    let reply = handle_reverse_request(
                                        id,
                                        &method,
                                        params,
                                        &slot.session_id,
                                        &slot.thread_id,
                                        slot.engine,
                                        &slot.cwd,
                                        &slot.policy_ctx,
                                        &slot.store,
                                        &slot.events,
                                        &slot.pending_permissions,
                                    )
                                    .await;
                                    if let Ok(serialized) = serde_json::to_string(&reply) {
                                        let _ = writer_tx.send(serialized);
                                        let _ = slot
                                            .activity_tx
                                            .send_modify(|n| *n = n.wrapping_add(1));
                                    }
                                });
                            } else {
                                let err_reply = protocol::build_error_response(
                                    id,
                                    -32000,
                                    format!(
                                        "Unknown or closed ACP session for reverse request '{method}'"
                                    ),
                                );
                                if let Ok(serialized) = serde_json::to_string(&err_reply) {
                                    let _ = writer_tx.send(serialized);
                                }
                            }
                        }
                    }
                }

                // EOF: mark transport dead, fail all pending RPC calls & close all active sessions
                closed.store(true, Ordering::SeqCst);

                let drained_rpc: Vec<_> = pending_rpc.write().await.drain().collect();
                for (_, tx) in drained_rpc {
                    let _ = tx.send(Err(JsonRpcError {
                        code: -32000,
                        message: "ACP process closed stdout unexpectedly".to_string(),
                        data: None,
                    }));
                }

                let mut drained_slots: Vec<Arc<AcpSessionSlot>> = sessions
                    .write()
                    .await
                    .drain()
                    .map(|(_, slot)| slot)
                    .collect();
                early_updates.write().await.clear();

                if let Some(def) = default_slot.write().await.take() {
                    if !drained_slots.iter().any(|s| s.session_id == def.session_id) {
                        drained_slots.push(def);
                    }
                }

                for slot in drained_slots {
                    slot.delta_batcher.flush_all();
                    cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
                    let was_closed = slot.closed.swap(true, Ordering::SeqCst);
                    let _ = slot.activity_tx.send_modify(|n| *n = n.saturating_add(1));
                    slot.turn_settled_notify.notify_waiters();
                    if !was_closed && !slot.suppress_ui_events {
                        emit_session_closed(
                            &slot.events,
                            &slot.session_id,
                            &slot.thread_id,
                            slot.engine,
                            "process_exited",
                        );
                    }
                }
            });
        }

        let mut transport = Self {
            engine: cfg.engine,
            binary: cfg.binary,
            args: cfg.args,
            env_fingerprint: build_env_fingerprint(&cfg.env),
            pid,
            capabilities: AgentCapabilitiesSummary::default(),
            auth_methods: Vec::new(),
            app_data_dir: cfg.app_data_dir,
            gemini_dir: cfg.gemini_dir,
            isolated: cfg.isolated,
            is_shared: cfg.is_shared,
            writer_tx,
            next_id: AtomicU64::new(1),
            pending_rpc,
            sessions,
            default_slot,
            early_updates,
            child: child_slot,
            closed,
            closing: Arc::new(AtomicBool::new(false)),
            in_flight_ops: Arc::new(AtomicUsize::new(0)),
            recent_stderr,
        };

        let init_result = match transport
            .rpc_call(
                "initialize",
                protocol::build_initialize_params(),
                cfg.handshake_timeout,
            )
            .await
        {
            Ok(val) => val,
            Err(err) => {
                transport.force_kill_quietly().await;
                let stderr_tail =
                    security::redact_secrets(&transport.recent_stderr.read().await.join("\n"))
                        .redacted_text;
                if stderr_tail.is_empty() {
                    return Err(err.context("ACP initialize 握手失败"));
                }
                return Err(anyhow!("ACP initialize 握手失败：{err}\n{stderr_tail}"));
            }
        };

        let caps = protocol::parse_initialize_result(&init_result);
        transport.auth_methods = caps.auth_methods.clone();
        transport.capabilities = caps;

        Ok(Arc::new(transport))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
            || self.closing.load(Ordering::SeqCst)
            || self.writer_tx.is_closed()
    }

    pub fn is_alive(&self) -> bool {
        !self.is_closed()
    }

    pub fn begin_closing(&self) {
        self.closing.store(true, Ordering::SeqCst);
    }

    pub fn in_flight_ops(&self) -> usize {
        self.in_flight_ops.load(Ordering::SeqCst)
    }

    /// Atomically acquire a [`DaemonOpGuard`] lease if this transport is still open.
    /// Returns `None` if the transport has already closed or begun closing.
    pub fn try_acquire_op_guard(self: &Arc<Self>) -> Option<DaemonOpGuard> {
        if self.is_closed() {
            return None;
        }
        self.in_flight_ops.fetch_add(1, Ordering::SeqCst);
        if self.is_closed() {
            self.in_flight_ops.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(DaemonOpGuard {
            transport: self.clone(),
        })
    }

    /// Non-blocking check of whether the underlying OS child process has already exited.
    /// Returns `Some(ChildExitInfo)` once the child has terminated (and marks the transport closed),
    /// or `None` while the child process is still running.
    async fn check_child_exit_status(&self) -> Option<ChildExitInfo> {
        let mut guard = self.child.write().await;
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.closed.store(true, Ordering::SeqCst);
                    if let Some(code) = status.code() {
                        return Some(ChildExitInfo::Code(code));
                    }
                    #[cfg(unix)]
                    {
                        use std::os::unix::process::ExitStatusExt;
                        if let Some(sig) = status.signal() {
                            return Some(ChildExitInfo::Signal(sig));
                        }
                    }
                    return Some(ChildExitInfo::Unknown);
                }
                Ok(None) => return None,
                Err(_) => return None,
            }
        }
        if self.is_closed() {
            Some(ChildExitInfo::Unknown)
        } else {
            None
        }
    }

    pub fn matches_launch_spec(
        &self,
        binary: &str,
        args: &[String],
        env: &HashMap<String, String>,
    ) -> bool {
        self.binary == binary
            && self.args == args
            && self.env_fingerprint == build_env_fingerprint(env)
    }

    pub async fn active_session_count(&self) -> usize {
        if self.is_closed() {
            return 0;
        }
        let map = self.sessions.read().await;
        map.values()
            .filter(|slot| !slot.closed.load(Ordering::SeqCst) && !slot.suppress_ui_events)
            .count()
    }

    /// True if ANY live session slot (including silent config-probe slots with
    /// `suppress_ui_events == true`) is currently registered on this transport.
    pub async fn has_any_session(&self) -> bool {
        let map = self.sessions.read().await;
        map.values().any(|slot| !slot.closed.load(Ordering::SeqCst))
    }

    pub async fn has_pending_rpc(&self) -> bool {
        !self.pending_rpc.read().await.is_empty()
    }

    async fn apply_session_init_metadata(&self, slot: &AcpSessionSlot, val: &Value) {
        let parsed_opts = config::parse_session_config_options(val);
        let allow_mode = engine_uses_modes_for_execution_mode(self.engine, &parsed_opts);
        if !parsed_opts.is_empty() {
            *slot.config_options.write().await = parsed_opts;
        }
        if allow_mode {
            if let Some(mode_id) = protocol::extract_current_mode_id(val) {
                *slot.current_mode.write().await = Some(mode_id);
            }
        }
        if let Some(startup_info) = extract_startup_info_meta(val) {
            slot.set_pending_startup_info(startup_info);
        }
    }

    async fn register_session(&self, acp_session_id: &str, slot: Arc<AcpSessionSlot>) -> bool {
        // Maintain global lock order: `sessions` -> `early_updates` / `default_slot`
        let mut buffered = Vec::new();
        let registered = {
            let mut map = self.sessions.write().await;
            if self.is_closed() {
                false
            } else {
                map.insert(acp_session_id.to_string(), slot.clone());
                {
                    let mut early = self.early_updates.write().await;
                    if let Some(updates) = early.remove(acp_session_id) {
                        buffered.extend(updates);
                    }
                    if !self.is_shared {
                        if let Some(anon_updates) = early.remove("") {
                            buffered.extend(anon_updates);
                        }
                    }
                }
                if !self.is_shared {
                    let mut def = self.default_slot.write().await;
                    if def.is_none() {
                        *def = Some(slot.clone());
                    }
                }
                true
            }
        };
        if !registered {
            slot.closed.store(true, Ordering::SeqCst);
            return false;
        }
        for params in buffered {
            dispatch_session_update_to_slot(&slot, &params).await;
        }
        true
    }

    async fn unregister_session(&self, acp_session_id: &str) {
        let mut map = self.sessions.write().await;
        let removed = map.remove(acp_session_id);
        if !self.is_shared {
            if let Some(rem) = removed {
                let mut def = self.default_slot.write().await;
                if def.as_ref().is_some_and(|d| Arc::ptr_eq(d, &rem)) {
                    *def = (map.len() == 1)
                        .then(|| map.values().next().cloned())
                        .flatten();
                }
            }
        }
    }

    async fn send_json(&self, value: &Value) -> Result<()> {
        let serialized = serde_json::to_string(value)?;
        self.writer_tx
            .send(serialized)
            .map_err(|_| anyhow!("ACP stdin writer channel closed"))
    }

    pub async fn send_notification(&self, method: &str, params: Value) -> Result<()> {
        let payload = protocol::build_notification(method, params);
        self.send_json(&payload).await
    }

    pub async fn rpc_call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending_rpc.write().await.insert(id, tx);

        let payload = protocol::build_request(id, method, params);
        if let Err(err) = self.send_json(&payload).await {
            self.pending_rpc.write().await.remove(&id);
            return Err(err);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(rpc_err))) => Err(anyhow!(
                "ACP RPC '{}' error ({}): {}",
                method,
                rpc_err.code,
                rpc_err.message
            )),
            Ok(Err(_)) => Err(anyhow!("ACP RPC '{}' response channel dropped", method)),
            Err(_) => {
                self.pending_rpc.write().await.remove(&id);
                Err(anyhow!(
                    "ACP RPC '{}' timed out after {}s",
                    method,
                    timeout.as_secs()
                ))
            }
        }
    }

    pub async fn rpc_call_until_idle(
        &self,
        slot: &AcpSessionSlot,
        acp_session_id: &str,
        method: &str,
        params: Value,
        idle_timeout: Duration,
    ) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, mut rx) = oneshot::channel();
        self.pending_rpc.write().await.insert(id, tx);

        let mut activity_rx = slot.activity_tx.subscribe();
        activity_rx.borrow_and_update();

        if slot.closed.load(Ordering::SeqCst) || self.is_closed() {
            self.pending_rpc.write().await.remove(&id);
            return Err(anyhow!(
                "ACP session '{}' closed while awaiting '{}'",
                slot.session_id,
                method
            ));
        }

        let payload = protocol::build_request(id, method, params);
        if let Err(err) = self.send_json(&payload).await {
            self.pending_rpc.write().await.remove(&id);
            return Err(err);
        }

        let mut last_activity = tokio::time::Instant::now();
        let active_wait_ceiling = idle_timeout.saturating_mul(ACTIVE_WAIT_IDLE_TIMEOUT_MULTIPLIER);
        let liveness_step = (idle_timeout / 4)
            .clamp(IDLE_LIVENESS_POLL_MIN, IDLE_LIVENESS_POLL_MAX)
            .min(idle_timeout.max(Duration::from_millis(1)));
        let mut logged_extended_wait = false;

        let deadline = tokio::time::sleep(liveness_step);
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                biased;
                res = &mut rx => {
                    return match res {
                        Ok(Ok(value)) => Ok(value),
                        Ok(Err(rpc_err)) => Err(anyhow!(
                            "ACP RPC '{}' error ({}): {}",
                            method,
                            rpc_err.code,
                            rpc_err.message
                        )),
                        Err(_) => Err(anyhow!("ACP RPC '{}' response channel dropped", method)),
                    };
                }
                Ok(()) = activity_rx.changed() => {
                    if slot.closed.load(Ordering::SeqCst) {
                        self.pending_rpc.write().await.remove(&id);
                        return Err(anyhow!("ACP session '{}' closed while awaiting '{}'", slot.session_id, method));
                    }
                    last_activity = tokio::time::Instant::now();
                    logged_extended_wait = false;
                    deadline.as_mut().reset(last_activity + liveness_step);
                }
                _ = &mut deadline => {
                    if slot.closed.load(Ordering::SeqCst) {
                        self.pending_rpc.write().await.remove(&id);
                        cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
                        return Err(anyhow!(
                            "ACP session '{}' closed while awaiting '{}'",
                            slot.session_id,
                            method
                        ));
                    }
                    if let Some(exit_info) = self.check_child_exit_status().await {
                        // Brief grace so an already-flushed final JSON-RPC response on stdout
                        // still wins over a simultaneous process exit, while ignoring synthetic
                        // stdout-EOF errors so we never lose the real exit code / signal.
                        if let Ok(Ok(rpc_res)) =
                            tokio::time::timeout(CHILD_EXIT_RESPONSE_GRACE, &mut rx).await
                        {
                            match rpc_res {
                                Ok(value) => return Ok(value),
                                Err(rpc_err)
                                    if !(rpc_err.code == -32000
                                        && rpc_err.message.contains("closed stdout unexpectedly")) =>
                                {
                                    return Err(anyhow!(
                                        "ACP RPC '{}' error ({}): {}",
                                        method,
                                        rpc_err.code,
                                        rpc_err.message
                                    ));
                                }
                                Err(_) => {}
                            }
                        }
                        self.pending_rpc.write().await.remove(&id);
                        cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
                        return match exit_info {
                            ChildExitInfo::Code(code) => Err(anyhow!(
                                "ACP process exited unexpectedly (exit code {code}) while awaiting '{method}'"
                            )),
                            #[cfg(unix)]
                            ChildExitInfo::Signal(sig) => Err(anyhow!(
                                "ACP process exited unexpectedly (signal {sig}) while awaiting '{method}'"
                            )),
                            ChildExitInfo::Unknown => Err(anyhow!(
                                "ACP process exited unexpectedly while awaiting '{method}'"
                            )),
                        };
                    }
                    if self.is_closed() {
                        self.pending_rpc.write().await.remove(&id);
                        cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
                        return Err(anyhow!(
                            "ACP session '{}' closed while awaiting '{}'",
                            slot.session_id,
                            method
                        ));
                    }

                    let waiting_for_permission = {
                        let perms = slot.pending_permissions.read().await;
                        perms.values().any(|p| p.session_id == slot.session_id)
                    };
                    if waiting_for_permission {
                        last_activity = tokio::time::Instant::now();
                        deadline.as_mut().reset(last_activity + liveness_step);
                        continue;
                    }

                    let has_active_wait = slot.has_active_wait_work();
                    let effective_timeout = if has_active_wait {
                        active_wait_ceiling
                    } else {
                        idle_timeout
                    };
                    let silent_elapsed = last_activity.elapsed();
                    if silent_elapsed < effective_timeout {
                        if has_active_wait && silent_elapsed >= idle_timeout && !logged_extended_wait {
                            logged_extended_wait = true;
                            let summary = slot.active_wait_summary();
                            tracing::info!(
                                session_id = %slot.session_id,
                                thread_id = %slot.thread_id,
                                method = method,
                                base_idle_secs = idle_timeout.as_secs(),
                                extended_idle_secs = active_wait_ceiling.as_secs(),
                                active_wait = %summary,
                                "Extending ACP idle wait window while active tool or native subagent is running"
                            );
                        }
                        let remaining = effective_timeout.saturating_sub(silent_elapsed);
                        let next_sleep = remaining.min(liveness_step);
                        deadline.as_mut().reset(tokio::time::Instant::now() + next_sleep);
                        continue;
                    }

                    self.pending_rpc.write().await.remove(&id);
                    cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
                    let _ = self
                        .send_notification(
                            "session/cancel",
                            json!({ "sessionId": acp_session_id }),
                        )
                        .await;
                    return Err(anyhow!(
                        "ACP RPC '{}' idle timed out after {}s with no activity",
                        method,
                        effective_timeout.as_secs()
                    ));
                }
            }
        }
    }

    /// Open a new or resumed ACP session on this transport (multiplexed when `self.is_shared`).
    pub async fn open_session(
        self: &Arc<Self>,
        cfg: AcpSessionOpenConfig,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
    ) -> Result<Arc<AcpStdioClient>> {
        if self.is_closed() {
            return Err(anyhow!(
                "ACP transport for {} is closed",
                self.engine.as_str()
            ));
        }

        let slot = Arc::new(AcpSessionSlot::new(
            cfg.session_id.clone(),
            cfg.thread_id.clone(),
            self.engine,
            cfg.cwd.clone(),
            store,
            events,
            pending_permissions,
            caches,
            false,
        ));

        let caps = &self.capabilities;
        let mut resolved_sid: Option<String> = None;
        let mut applied_system_prompt = false;

        // Step 1: Fast `session/resume` (~5ms, zero history replay), falling back to `session/load`
        if let Some(resume_sid) = cfg
            .resume_acp_session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if caps.supports_resume_session {
                if !self.register_session(resume_sid, slot.clone()).await {
                    return Err(anyhow!(
                        "ACP transport for {} closed before session/resume",
                        self.engine.as_str()
                    ));
                }
                let mut resume_params = protocol::build_session_resume_params(
                    resume_sid,
                    &cfg.cwd,
                    &cfg.thread_id,
                    cfg.mcp_url.as_deref(),
                    cfg.bridge_binary.as_deref(),
                    caps.supports_http_mcp,
                    cfg.prefer_http_mcp,
                );
                protocol::apply_keel_mcp_runtime_context(
                    &mut resume_params,
                    cfg.mcp_auth_token.as_deref(),
                    cfg.mcp_data_dir.as_deref(),
                );
                protocol::merge_extra_mcp_servers(&mut resume_params, &cfg.extra_mcp_servers);
                match self
                    .rpc_call("session/resume", resume_params, cfg.handshake_timeout)
                    .await
                {
                    Ok(val) => {
                        self.apply_session_init_metadata(&slot, &val).await;
                        let final_sid = val
                            .get("sessionId")
                            .or_else(|| val.get("session_id"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(resume_sid)
                            .to_string();
                        if final_sid != resume_sid {
                            self.unregister_session(resume_sid).await;
                            if !self.register_session(&final_sid, slot.clone()).await {
                                return Err(anyhow!(
                                    "ACP transport for {} closed during session/resume",
                                    self.engine.as_str()
                                ));
                            }
                        }
                        resolved_sid = Some(final_sid);
                    }
                    Err(err) => {
                        self.unregister_session(resume_sid).await;
                        tracing::info!(
                            thread_id = %cfg.thread_id,
                            resume_sid = %resume_sid,
                            "ACP session/resume fell back to session/load or session/new: {err}"
                        );
                    }
                }
            }

            if resolved_sid.is_none() && caps.supports_load_session {
                slot.replaying_history.store(true, Ordering::SeqCst);
                if !self.register_session(resume_sid, slot.clone()).await {
                    slot.replaying_history.store(false, Ordering::SeqCst);
                    return Err(anyhow!(
                        "ACP transport for {} closed before session/load",
                        self.engine.as_str()
                    ));
                }
                let mut load_params = protocol::build_session_load_params_ext(
                    resume_sid,
                    &cfg.cwd,
                    &cfg.thread_id,
                    cfg.mcp_url.as_deref(),
                    cfg.bridge_binary.as_deref(),
                    caps.supports_http_mcp,
                    cfg.prefer_http_mcp,
                );
                protocol::apply_keel_mcp_runtime_context(
                    &mut load_params,
                    cfg.mcp_auth_token.as_deref(),
                    cfg.mcp_data_dir.as_deref(),
                );
                protocol::merge_extra_mcp_servers(&mut load_params, &cfg.extra_mcp_servers);
                let load_outcome = self
                    .rpc_call("session/load", load_params, cfg.handshake_timeout)
                    .await;
                slot.replaying_history.store(false, Ordering::SeqCst);

                match load_outcome {
                    Ok(val) => {
                        self.apply_session_init_metadata(&slot, &val).await;
                        let final_sid = val
                            .get("sessionId")
                            .or_else(|| val.get("session_id"))
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(resume_sid)
                            .to_string();
                        if final_sid != resume_sid {
                            self.unregister_session(resume_sid).await;
                            if !self.register_session(&final_sid, slot.clone()).await {
                                return Err(anyhow!(
                                    "ACP transport for {} closed during session/load",
                                    self.engine.as_str()
                                ));
                            }
                        }
                        resolved_sid = Some(final_sid);
                    }
                    Err(err) => {
                        self.unregister_session(resume_sid).await;
                        tracing::info!(
                            thread_id = %cfg.thread_id,
                            resume_sid = %resume_sid,
                            "ACP session/load fell back to session/new: {err}"
                        );
                    }
                }
            }
        }

        // Step 2: `session/new` when starting fresh or when resume/load was unavailable
        let acp_session_id = if let Some(sid) = resolved_sid {
            sid
        } else {
            let effective_sys_prompt = if caps.supports_system_prompt_append {
                cfg.system_prompt_append
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            } else {
                None
            };
            let effective_add_dirs: &[String] = if caps.supports_additional_directories {
                &cfg.additional_directories
            } else {
                &[]
            };
            let mut new_params = protocol::build_session_new_params_ext(
                &cfg.cwd,
                &cfg.thread_id,
                cfg.mcp_url.as_deref(),
                cfg.bridge_binary.as_deref(),
                caps.supports_http_mcp,
                cfg.prefer_http_mcp,
                effective_sys_prompt,
                effective_add_dirs,
            );
            protocol::apply_keel_mcp_runtime_context(
                &mut new_params,
                cfg.mcp_auth_token.as_deref(),
                cfg.mcp_data_dir.as_deref(),
            );
            protocol::merge_extra_mcp_servers(&mut new_params, &cfg.extra_mcp_servers);

            let new_result = match self
                .rpc_call("session/new", new_params, cfg.handshake_timeout)
                .await
            {
                Ok(val) => val,
                Err(err) => {
                    if !self.is_shared {
                        self.force_kill_quietly().await;
                    }
                    let stderr_tail =
                        security::redact_secrets(&self.recent_stderr.read().await.join("\n"))
                            .redacted_text;
                    if stderr_tail.is_empty() {
                        return Err(err.context("ACP session/new 创建会话失败"));
                    }
                    return Err(anyhow!("ACP session/new 创建会话失败：{err}\n{stderr_tail}"));
                }
            };

            if effective_sys_prompt.is_some() {
                applied_system_prompt = true;
            }

            self.apply_session_init_metadata(&slot, &new_result).await;

            let sid = new_result
                .get("sessionId")
                .or_else(|| new_result.get("session_id"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    anyhow!("ACP session/new response missing sessionId: {}", new_result)
                })?;

            if !self.register_session(&sid, slot.clone()).await {
                return Err(anyhow!(
                    "ACP transport for {} closed while registering session",
                    self.engine.as_str()
                ));
            }
            sid
        };

        let turn_settled_notify = slot.turn_settled_notify.clone();
        let client = Arc::new(AcpStdioClient {
            session_id: cfg.session_id,
            thread_id: cfg.thread_id,
            engine: self.engine,
            cwd: cfg.cwd,
            pid: self.pid,
            acp_session_id,
            capabilities: self.capabilities.clone(),
            config_options: slot.config_options.clone(),
            transport: self.clone(),
            slot,
            prompt_lock: tokio::sync::Mutex::new(()),
            busy: Arc::new(AtomicBool::new(false)),
            turn_counter: AtomicU64::new(1),
            active_turn_seq: AtomicU64::new(0),
            cancelling_turn_seq: AtomicU64::new(0),
            turn_settled_notify,
            active_turn_id: Arc::new(RwLock::new(None)),
            in_flight_steers: Arc::new(AtomicUsize::new(0)),
            applied_system_prompt: AtomicBool::new(applied_system_prompt),
        });

        // Step 3: Best-effort apply native session mode (`session/set_mode`)
        if let Some(ref desired_mode) = cfg
            .initial_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let opts = client.get_config_options().await;
            let mode_opt = opts.iter().find(|o| o.category == "mode");
            let cur_mode = client.get_current_mode().await;
            let supports_live_mode = self.engine == EngineId::Agy
                || mode_opt.is_some()
                || (cur_mode.is_some()
                    && engine_uses_modes_for_execution_mode(self.engine, &opts));
            if supports_live_mode {
                let choices = mode_opt.map(|o| o.options.as_slice()).unwrap_or(&[]);
                let resolved_mode =
                    super::resolve_acp_mode_for_canonical(desired_mode, choices);
                if cur_mode.as_deref() != Some(resolved_mode.as_str()) {
                    let _ = client
                        .set_mode(&resolved_mode, Duration::from_secs(5))
                        .await;
                }
            }
        }

        // Step 4: Best-effort apply saved per-engine preferences (model FIRST, then effort)
        for (config_id, value) in &cfg.initial_config_overrides {
            let _ = client
                .apply_config_override(config_id, value, Duration::from_secs(8))
                .await;
        }

        if self.is_closed() {
            self.unregister_session(&client.acp_session_id).await;
            return Err(anyhow!(
                "ACP transport for {} closed while initializing session",
                self.engine.as_str()
            ));
        }

        Ok(client)
    }

    /// Fork an existing ACP session (`session/fork`) into a brand-new `AcpStdioClient` on this transport.
    #[allow(clippy::too_many_arguments)]
    pub async fn fork_session(
        self: &Arc<Self>,
        source_acp_session_id: &str,
        new_session_id: String,
        target_thread_id: String,
        cwd: String,
        mcp_url: Option<&str>,
        bridge_binary: Option<&str>,
        prefer_http_mcp: bool,
        extra_mcp_servers: &[Value],
        timeout: Duration,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
    ) -> Result<Arc<AcpStdioClient>> {
        self.fork_session_with_mcp_context(
            source_acp_session_id,
            new_session_id,
            target_thread_id,
            cwd,
            mcp_url,
            bridge_binary,
            None,
            None,
            prefer_http_mcp,
            extra_mcp_servers,
            timeout,
            store,
            events,
            pending_permissions,
            caches,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fork_session_with_mcp_context(
        self: &Arc<Self>,
        source_acp_session_id: &str,
        new_session_id: String,
        target_thread_id: String,
        cwd: String,
        mcp_url: Option<&str>,
        bridge_binary: Option<&str>,
        mcp_auth_token: Option<&str>,
        mcp_data_dir: Option<&str>,
        prefer_http_mcp: bool,
        extra_mcp_servers: &[Value],
        timeout: Duration,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
    ) -> Result<Arc<AcpStdioClient>> {
        if self.is_closed() {
            return Err(anyhow!(
                "ACP transport for {} is closed",
                self.engine.as_str()
            ));
        }
        if !self.capabilities.supports_fork_session {
            return Err(anyhow!(
                "{} 不支持原生 ACP session/fork。",
                self.engine.as_str()
            ));
        }

        let mut params = protocol::build_session_fork_params(
            source_acp_session_id,
            &cwd,
            &target_thread_id,
            mcp_url,
            bridge_binary,
            self.capabilities.supports_http_mcp,
            prefer_http_mcp,
        );
        protocol::apply_keel_mcp_runtime_context(&mut params, mcp_auth_token, mcp_data_dir);
        protocol::merge_extra_mcp_servers(&mut params, extra_mcp_servers);
        let result = self.rpc_call("session/fork", params, timeout).await?;
        let new_acp_sid = result
            .get("sessionId")
            .or_else(|| result.get("session_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("ACP session/fork response missing sessionId: {}", result))?;

        let slot = Arc::new(AcpSessionSlot::new(
            new_session_id.clone(),
            target_thread_id.clone(),
            self.engine,
            cwd.clone(),
            store,
            events,
            pending_permissions,
            caches,
            false,
        ));
        self.apply_session_init_metadata(&slot, &result).await;

        if !self.register_session(&new_acp_sid, slot.clone()).await {
            return Err(anyhow!(
                "ACP transport for {} closed while registering forked session",
                self.engine.as_str()
            ));
        }

        let turn_settled_notify = slot.turn_settled_notify.clone();
        Ok(Arc::new(AcpStdioClient {
            session_id: new_session_id,
            thread_id: target_thread_id,
            engine: self.engine,
            cwd,
            pid: self.pid,
            acp_session_id: new_acp_sid,
            capabilities: self.capabilities.clone(),
            config_options: slot.config_options.clone(),
            transport: self.clone(),
            slot,
            prompt_lock: tokio::sync::Mutex::new(()),
            busy: Arc::new(AtomicBool::new(false)),
            turn_counter: AtomicU64::new(1),
            active_turn_seq: AtomicU64::new(0),
            cancelling_turn_seq: AtomicU64::new(0),
            turn_settled_notify,
            active_turn_id: Arc::new(RwLock::new(None)),
            in_flight_steers: Arc::new(AtomicUsize::new(0)),
            applied_system_prompt: AtomicBool::new(false),
        }))
    }

    /// Run a fast (~21ms) config probe on an already-warm shared transport without spawning
    /// a throwaway OS process or killing the daemon afterwards.
    #[allow(clippy::too_many_arguments)]
    pub async fn probe_config_options_on_transport(
        &self,
        cwd: &str,
        preferred_model: Option<(&str, &str)>,
        sweep_all_models: bool,
        timeout: Duration,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
    ) -> Result<ProbedEngineConfig> {
        if self.is_closed() {
            return Err(anyhow!(
                "ACP transport for {} is closed",
                self.engine.as_str()
            ));
        }

        let effective_cwd = if cwd.trim().is_empty() { "." } else { cwd };
        let new_params = json!({
            "cwd": effective_cwd,
            "mcpServers": [],
        });
        let new_res = self.rpc_call("session/new", new_params, timeout).await?;

        let acp_session_id = new_res
            .get("sessionId")
            .or_else(|| new_res.get("session_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Register a silent slot briefly so async `available_commands_update` populates the engine cache
        if let Some(ref sid) = acp_session_id {
            let probe_slot = Arc::new(AcpSessionSlot::new(
                format!("probe-{}", uuid::Uuid::new_v4()),
                "probe".to_string(),
                self.engine,
                effective_cwd.to_string(),
                store,
                events,
                pending_permissions,
                caches,
                true,
            ));
            let _ = self.register_session(sid, probe_slot).await;
        }

        let initial_options = config::parse_session_config_options(&new_res);
        let mut options = initial_options.clone();
        let mut options_by_model: HashMap<String, Vec<AcpConfigOption>> = HashMap::new();

        if let Some(model_opt) = initial_options
            .iter()
            .find(|o| o.category == "model")
            .cloned()
        {
            let initial_model_val = model_opt.current_value.trim().to_string();
            if !initial_model_val.is_empty() {
                options_by_model.insert(initial_model_val.clone(), initial_options.clone());
            }

            if let Some(ref sid) = acp_session_id {
                if model_opt.id != LEGACY_MODEL_CONFIG_ID && !model_opt.options.is_empty() {
                    let mut probe_queue: Vec<String> = Vec::new();
                    let preferred_val = preferred_model
                        .filter(|(pid, _)| *pid == model_opt.id)
                        .map(|(_, pv)| pv.trim())
                        .filter(|pv| {
                            !pv.is_empty() && model_opt.options.iter().any(|c| c.value == *pv)
                        });

                    if let Some(pv) = preferred_val {
                        if pv != initial_model_val {
                            probe_queue.push(pv.to_string());
                        }
                    }

                    if sweep_all_models {
                        for choice in &model_opt.options {
                            if choice.value != initial_model_val
                                && !probe_queue.iter().any(|v| v == &choice.value)
                            {
                                probe_queue.push(choice.value.clone());
                            }
                        }
                    }

                    let sweep_start = Instant::now();
                    let sweep_budget = Duration::from_millis(2500);
                    let mut last_switched_model = initial_model_val.clone();

                    for (idx, target_model) in probe_queue.iter().enumerate() {
                        if idx > 0 && sweep_start.elapsed() >= sweep_budget {
                            break;
                        }
                        let per_call_timeout =
                            if idx == 0 && preferred_val == Some(target_model.as_str()) {
                                Duration::from_secs(5)
                            } else {
                                Duration::from_millis(800)
                            };
                        match self
                            .rpc_call(
                                "session/set_config_option",
                                protocol::build_set_config_option_params(
                                    sid,
                                    &model_opt.id,
                                    target_model,
                                ),
                                per_call_timeout,
                            )
                            .await
                        {
                            Ok(set_res) => {
                                let updated = config::parse_session_config_options(&set_res);
                                if !updated.is_empty() {
                                    options_by_model.insert(target_model.clone(), updated);
                                }
                                last_switched_model = target_model.clone();
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                if msg.contains("-32601") || msg.contains("closed stdout") {
                                    break;
                                }
                            }
                        }
                    }

                    let target_active = preferred_val
                        .filter(|pv| options_by_model.contains_key(*pv))
                        .unwrap_or(initial_model_val.as_str());

                    if !target_active.is_empty()
                        && last_switched_model != target_active
                        && sweep_start.elapsed() < Duration::from_secs(4)
                    {
                        let _ = self
                            .rpc_call(
                                "session/set_config_option",
                                protocol::build_set_config_option_params(
                                    sid,
                                    &model_opt.id,
                                    target_active,
                                ),
                                Duration::from_millis(800),
                            )
                            .await;
                    }

                    if let Some(active_opts) = options_by_model.get(target_active) {
                        options = active_opts.clone();
                    }
                }
            }
        }

        if let Some(ref sid) = acp_session_id {
            if self.capabilities.supports_session_close && !self.is_closed() {
                let _ = self
                    .rpc_call(
                        "session/close",
                        json!({ "sessionId": sid }),
                        Duration::from_millis(1200),
                    )
                    .await;
            }
            self.unregister_session(sid).await;
        }

        Ok(ProbedEngineConfig {
            acp_session_id,
            options,
            options_by_model,
        })
    }

    /// Gracefully close one session on this transport. For shared daemons, sends `session/close`
    /// without killing the shared daemon process; for dedicated transports, terminates the child.
    pub async fn close_session(
        &self,
        slot: &AcpSessionSlot,
        acp_session_id: &str,
        reason: &str,
    ) -> Result<()> {
        slot.delta_batcher.flush_all();
        let already_closed = slot.closed.swap(true, Ordering::SeqCst);
        let _ = slot.activity_tx.send_modify(|n| *n = n.saturating_add(1));
        slot.turn_settled_notify.notify_waiters();
        cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
        crate::commands::plan_qa::cancel_structured_question_waiters_for_thread(&slot.thread_id);

        if !acp_session_id.is_empty() {
            self.unregister_session(acp_session_id).await;
        }

        if !already_closed
            && !self.is_closed()
            && self.capabilities.supports_session_close
            && !acp_session_id.is_empty()
        {
            let _ = self
                .rpc_call(
                    "session/close",
                    json!({ "sessionId": acp_session_id }),
                    Duration::from_millis(1200),
                )
                .await;
        }

        if !self.is_shared {
            self.force_kill_quietly().await;
        }

        if !already_closed && !slot.suppress_ui_events {
            emit_session_closed(
                &slot.events,
                &slot.session_id,
                &slot.thread_id,
                slot.engine,
                reason,
            );
        }

        Ok(())
    }

    /// Explicitly tear down the transport and terminate its OS process.
    pub async fn shutdown(&self) {
        self.begin_closing();
        let active_sids: Vec<(String, Arc<AcpSessionSlot>)> = self
            .sessions
            .write()
            .await
            .drain()
            .collect();

        for (sid, slot) in &active_sids {
            slot.delta_batcher.flush_all();
            cancel_session_permissions(&slot.pending_permissions, &slot.session_id, &slot.events).await;
            if !self.closed.load(Ordering::SeqCst)
                && !self.writer_tx.is_closed()
                && self.capabilities.supports_session_close
                && !sid.is_empty()
            {
                let _ = self
                    .rpc_call(
                        "session/close",
                        json!({ "sessionId": sid }),
                        Duration::from_millis(600),
                    )
                    .await;
            }
            let was_closed = slot.closed.swap(true, Ordering::SeqCst);
            let _ = slot.activity_tx.send_modify(|n| *n = n.saturating_add(1));
            slot.turn_settled_notify.notify_waiters();
            if !was_closed && !slot.suppress_ui_events {
                emit_session_closed(
                    &slot.events,
                    &slot.session_id,
                    &slot.thread_id,
                    slot.engine,
                    "daemon_shutdown",
                );
            }
        }

        self.force_kill_quietly().await;
    }

    async fn force_kill_quietly(&self) {
        self.begin_closing();
        self.closed.store(true, Ordering::SeqCst);
        let child = self.child.write().await.take();
        if let Some(mut child) = child {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_millis(1000), child.wait()).await;
        }
    }

    /// Best-effort synchronous process termination for app-exit and `Drop` paths where
    /// an async runtime may not be available.
    pub fn force_kill_sync(&self) {
        self.begin_closing();
        self.closed.store(true, Ordering::SeqCst);
        for attempt in 0..24 {
            if let Ok(mut guard) = self.child.try_write() {
                if let Some(mut child) = guard.take() {
                    let _ = child.start_kill();
                }
                return;
            }
            if attempt < 8 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

pub struct AcpStdioClient {
    pub session_id: String,
    pub thread_id: String,
    pub engine: EngineId,
    pub cwd: String,
    pub pid: Option<u32>,
    pub acp_session_id: String,
    pub capabilities: AgentCapabilitiesSummary,
    pub config_options: Arc<RwLock<Vec<AcpConfigOption>>>,
    transport: Arc<AcpDaemonTransport>,
    slot: Arc<AcpSessionSlot>,
    prompt_lock: tokio::sync::Mutex<()>,
    busy: Arc<AtomicBool>,
    turn_counter: AtomicU64,
    active_turn_seq: AtomicU64,
    cancelling_turn_seq: AtomicU64,
    turn_settled_notify: Arc<Notify>,
    active_turn_id: Arc<RwLock<Option<String>>>,
    in_flight_steers: Arc<AtomicUsize>,
    applied_system_prompt: AtomicBool,
}

impl AcpStdioClient {
    /// Spawn a dedicated 1-process-per-session ACP client and perform the full initialize +
    /// session/resume|load|new handshake. Preserves backwards compatibility for non-`Agy` engines
    /// and direct tests.
    pub async fn spawn_and_handshake(
        cfg: AcpLaunchConfig,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
    ) -> Result<Arc<Self>> {
        let extra_mcp_servers = crate::acp::load_enabled_external_mcp_servers(&store);
        Self::spawn_and_handshake_with_caches(
            cfg,
            None,
            None,
            Vec::new(),
            false,
            extra_mcp_servers,
            store,
            events,
            pending_permissions,
            SharedSessionCaches::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_and_handshake_with_caches(
        cfg: AcpLaunchConfig,
        initial_mode: Option<String>,
        system_prompt_append: Option<String>,
        additional_directories: Vec<String>,
        prefer_http_mcp: bool,
        extra_mcp_servers: Vec<Value>,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
    ) -> Result<Arc<Self>> {
        Self::spawn_and_handshake_with_mcp_context(
            cfg,
            initial_mode,
            system_prompt_append,
            additional_directories,
            prefer_http_mcp,
            extra_mcp_servers,
            None,
            None,
            store,
            events,
            pending_permissions,
            caches,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_and_handshake_with_mcp_context(
        cfg: AcpLaunchConfig,
        initial_mode: Option<String>,
        system_prompt_append: Option<String>,
        additional_directories: Vec<String>,
        prefer_http_mcp: bool,
        extra_mcp_servers: Vec<Value>,
        mcp_auth_token: Option<String>,
        explicit_mcp_data_dir: Option<String>,
        store: Arc<dyn StoreApi>,
        events: Arc<dyn EventSink>,
        pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
        caches: SharedSessionCaches,
    ) -> Result<Arc<Self>> {
        let mut env = cfg.env;
        if let Some(ref dir) = explicit_mcp_data_dir {
            if !dir.trim().is_empty() && !env.contains_key("KEEL_DATA_DIR") {
                env.insert("KEEL_DATA_DIR".to_string(), dir.clone());
            }
        }
        if !env.contains_key("KEEL_DATA_DIR") {
            if let Ok(settings) = store.get_settings() {
                let raw_dir = settings.data_dir.trim();
                if !raw_dir.is_empty() && !raw_dir.starts_with('~') {
                    let candidate = PathBuf::from(raw_dir);
                    if candidate.is_dir() {
                        env.insert("KEEL_DATA_DIR".to_string(), raw_dir.to_string());
                    }
                }
            }
        }
        let resolved_mcp_data_dir = explicit_mcp_data_dir
            .filter(|s| !s.trim().is_empty())
            .or_else(|| env.get("KEEL_DATA_DIR").cloned());
        let transport = AcpDaemonTransport::spawn_and_initialize(AcpDaemonLaunchConfig {
            engine: cfg.engine,
            binary: cfg.binary,
            args: cfg.args,
            env,
            cwd: Some(cfg.cwd.clone()),
            mcp_url: cfg.mcp_url.clone(),
            thread_id_env: Some(cfg.thread_id.clone()),
            handshake_timeout: cfg.handshake_timeout,
            is_shared: false,
            app_data_dir: None,
            gemini_dir: None,
            isolated: false,
        })
        .await?;

        transport
            .open_session(
                AcpSessionOpenConfig {
                    session_id: cfg.session_id,
                    thread_id: cfg.thread_id,
                    cwd: cfg.cwd,
                    mcp_url: cfg.mcp_url,
                    bridge_binary: cfg.bridge_binary,
                    mcp_auth_token,
                    mcp_data_dir: resolved_mcp_data_dir,
                    resume_acp_session_id: cfg.resume_acp_session_id,
                    handshake_timeout: cfg.handshake_timeout,
                    initial_config_overrides: cfg.initial_config_overrides,
                    initial_mode,
                    system_prompt_append,
                    additional_directories,
                    prefer_http_mcp,
                    extra_mcp_servers,
                },
                store,
                events,
                pending_permissions,
                caches,
            )
            .await
    }

    pub fn transport(&self) -> &Arc<AcpDaemonTransport> {
        &self.transport
    }

    /// Consume the one-shot flag indicating whether this session's initial Turn-1 system prompt
    /// instructions were natively injected via `_meta.antigravity.systemPrompt.append`.
    pub fn take_applied_system_prompt(&self) -> bool {
        self.applied_system_prompt.swap(false, Ordering::SeqCst)
    }

    /// Filter out memory items whose IDs have already been injected into this live ACP session,
    /// avoiding redundant `[Keel 3-Tier Cross-Project Memory Context]` blocks on Turns 2..N.
    pub fn filter_uninjected_memories(&self, memories: Vec<AgentMemoryItem>) -> Vec<AgentMemoryItem> {
        if memories.is_empty() {
            return memories;
        }
        let Ok(guard) = self.slot.injected_memory_ids.lock() else {
            return memories;
        };
        if guard.is_empty() {
            return memories;
        }
        memories
            .into_iter()
            .filter(|m| !guard.contains(&m.id))
            .collect()
    }

    /// Record memory IDs as injected into this live ACP session (call after prompt succeeds).
    pub fn mark_memories_injected(&self, ids: impl IntoIterator<Item = String>) {
        if let Ok(mut guard) = self.slot.injected_memory_ids.lock() {
            guard.extend(ids);
        }
    }

    /// Clear recorded injected memory IDs (e.g., after `/compact` or `/clear` truncates context).
    pub fn clear_injected_memories(&self) {
        if let Ok(mut guard) = self.slot.injected_memory_ids.lock() {
            guard.clear();
        }
    }

    /// Returns `true` iff this live ACP session has already received the exact persistent persona
    /// block identified by `fingerprint` (via `systemPrompt.append` or an earlier turn's prefix).
    pub fn has_injected_persona_hash(&self, fingerprint: u64) -> bool {
        self.slot
            .injected_persona_hash
            .lock()
            .ok()
            .and_then(|g| *g)
            == Some(fingerprint)
    }

    /// Record the persistent persona fingerprint as already injected into this live ACP session.
    pub fn mark_persona_hash_injected(&self, fingerprint: u64) {
        if let Ok(mut guard) = self.slot.injected_persona_hash.lock() {
            *guard = Some(fingerprint);
        }
    }

    /// Clear the recorded persona fingerprint (e.g., after `/clear` or `/reset`).
    pub fn clear_injected_persona_hash(&self) {
        if let Ok(mut guard) = self.slot.injected_persona_hash.lock() {
            *guard = None;
        }
    }

    /// Best-effort apply a single `(config_id_or_category, value)` override against this live
    /// client, resolving category aliases (e.g. `"effort"` -> `"thought_level"` / `"reasoning_effort"`,
    /// `"model"` -> `"model"` / `"__legacy_model__"`) without mutating global preferences.
    pub async fn apply_config_override(
        &self,
        config_id: &str,
        value: &str,
        timeout: Duration,
    ) -> bool {
        let target_id: Option<String> = {
            let current = self.config_options.read().await;
            if current.is_empty() {
                Some(config_id.to_string())
            } else {
                let target_cat = config::normalize_category(None, config_id);
                let matched = current
                    .iter()
                    .find(|o| o.id == config_id)
                    .or_else(|| current.iter().find(|o| o.category == target_cat));
                if let Some(opt) = matched {
                    if opt.current_value == value {
                        None
                    } else if !opt.options.is_empty()
                        && !opt.options.iter().any(|c| c.value == value)
                    {
                        tracing::debug!(
                            session_id = %self.session_id,
                            config_id = %opt.id,
                            value = %value,
                            "Skipping ACP config override not present in available choices"
                        );
                        None
                    } else {
                        Some(opt.id.clone())
                    }
                } else {
                    None
                }
            }
        };

        if let Some(effective_id) = target_id {
            match self.set_config_option(&effective_id, value, timeout).await {
                Ok(_) => return true,
                Err(err) => {
                    tracing::debug!(
                        session_id = %self.session_id,
                        config_id = %effective_id,
                        value = %value,
                        "Best-effort ACP config override skipped: {err}"
                    );
                }
            }
        }
        false
    }

    pub fn is_closed(&self) -> bool {
        self.slot.closed.load(Ordering::SeqCst) || self.transport.is_closed()
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub fn active_turn_seq(&self) -> u64 {
        self.active_turn_seq.load(Ordering::SeqCst)
    }

    pub fn cancelling_turn_seq(&self) -> Option<u64> {
        let seq = self.cancelling_turn_seq.load(Ordering::SeqCst);
        if seq != 0 && self.active_turn_seq.load(Ordering::SeqCst) == seq {
            Some(seq)
        } else {
            None
        }
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancelling_turn_seq().is_some()
    }

    pub fn touch_activity(&self) {
        self.slot
            .last_activity_ms
            .store(monotonic_now_ms(), Ordering::Relaxed);
        let _ = self.slot.activity_tx.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Monotonic elapsed duration since the last observed ACP activity on this session.
    pub fn idle_duration(&self) -> Duration {
        let last = self.slot.last_activity_ms.load(Ordering::Relaxed);
        let now = monotonic_now_ms();
        Duration::from_millis(now.saturating_sub(last))
    }

    pub async fn active_turn_id(&self) -> Option<String> {
        self.active_turn_id.read().await.clone()
    }

    /// Non-blocking fail-safe check used under the `sessions` write lock during idle reaping:
    /// returns `true` if `active_turn_id` is `Some` OR currently write-locked (turn starting/ending).
    pub fn has_active_turn_id_nonblocking(&self) -> bool {
        self.active_turn_id
            .try_read()
            .map(|g| g.is_some())
            .unwrap_or(true)
    }

    pub fn in_flight_steer_count(&self) -> usize {
        self.in_flight_steers.load(Ordering::SeqCst)
    }

    pub async fn effective_steering_capability(&self) -> SteeringCapability {
        if self.capabilities.steering_capability != SteeringCapability::QueueOnly {
            return self.capabilities.steering_capability;
        }
        let cmds = self.slot.available_commands.read().await;
        if cmds
            .iter()
            .any(|c| c.name.trim().trim_start_matches('/').eq_ignore_ascii_case("steer"))
        {
            return SteeringCapability::SlashSteerCommand;
        }
        SteeringCapability::QueueOnly
    }

    pub async fn get_config_options(&self) -> Vec<AcpConfigOption> {
        self.config_options.read().await.clone()
    }

    pub async fn get_available_commands(&self) -> Vec<AcpSlashCommand> {
        self.slot.available_commands.read().await.clone()
    }

    pub async fn get_plan_entries(&self) -> Vec<AcpPlanEntry> {
        self.slot.plan_entries.read().await.clone()
    }

    /// Return an O(1) in-memory snapshot of the currently active ACP turn (text, thought,
    /// focus, total/recent tool operations, and live plan entries) so mid-run UI opens or
    /// reloads never lose live subagent progress.
    pub async fn get_live_turn_snapshot(&self) -> Option<AcpLiveTurnSnapshot> {
        if !self.slot.active_turn_active.load(Ordering::Acquire) {
            return None;
        }
        let turn_guard = self.slot.active_turn.read().await;
        let collector = turn_guard.as_ref()?;
        let plan_entries = self.slot.plan_entries.read().await.clone();
        let active_seq = self.active_turn_seq.load(Ordering::SeqCst);
        let is_cancelling =
            active_seq != 0 && self.cancelling_turn_seq.load(Ordering::SeqCst) == active_seq;
        let phase = if is_cancelling {
            "cancelling"
        } else if collector.active_tool_name.is_some() {
            "tool"
        } else if !collector.text.trim().is_empty() {
            "streaming"
        } else {
            "thinking"
        };
        let ttft_ms = collector
            .first_token_at
            .map(|ft| ft.saturating_duration_since(collector.started_at).as_millis() as u64);

        Some(AcpLiveTurnSnapshot {
            thread_id: self.thread_id.clone(),
            session_id: self.session_id.clone(),
            engine: self.engine,
            author: collector.author.clone(),
            started_at_ms: collector.started_at_ms,
            ttft_ms,
            phase: phase.to_string(),
            text: tail_chars(&collector.text, 32_000),
            thought: tail_chars(&collector.thought, 8_000),
            focus_text: collector.focus_text.clone(),
            active_tool_name: collector.active_tool_name.clone(),
            total_tool_calls: collector.total_tool_calls,
            recent_tool_events: collector.recent_tool_events.iter().cloned().collect(),
            plan_entries,
        })
    }

    pub async fn get_current_mode(&self) -> Option<String> {
        if let Some(mode) = self.slot.current_mode.read().await.clone() {
            return Some(mode);
        }
        self.config_options
            .read()
            .await
            .iter()
            .find(|o| o.category == "mode" && !o.current_value.trim().is_empty())
            .map(|o| o.current_value.clone())
    }

    /// Switch the live ACP execution mode via `session/set_mode` (falling back to
    /// `session/set_config_option` for `"mode"` if the agent doesn't implement `session/set_mode`).
    pub async fn set_mode(&self, mode_id: &str, timeout: Duration) -> Result<()> {
        if self.is_closed() {
            return Err(anyhow!("ACP session '{}' is already closed", self.session_id));
        }
        {
            let opts = self.config_options.read().await;
            if !engine_uses_modes_for_execution_mode(self.engine, &opts) {
                return Err(anyhow!(
                    "{} 不支持通过 session/set_mode 切换执行模式（思考档位请通过 thought_level 配置项调整）",
                    self.engine.display_name()
                ));
            }
        }
        let params = protocol::build_set_mode_params(&self.acp_session_id, mode_id);
        match self.rpc_call("session/set_mode", params, timeout).await {
            Ok(_) => {
                *self.slot.current_mode.write().await = Some(mode_id.to_string());
                let mut opts = self.config_options.write().await;
                if let Some(mode_opt) = opts.iter_mut().find(|o| o.category == "mode") {
                    mode_opt.current_value = mode_id.to_string();
                }
                Ok(())
            }
            Err(err) => {
                let err_msg = err.to_string();
                if err_msg.contains("-32601") {
                    let mode_cfg_id = self
                        .config_options
                        .read()
                        .await
                        .iter()
                        .find(|o| o.category == "mode")
                        .map(|o| o.id.clone());
                    if let Some(cfg_id) = mode_cfg_id {
                        self.set_config_option(&cfg_id, mode_id, timeout).await?;
                        *self.slot.current_mode.write().await = Some(mode_id.to_string());
                        return Ok(());
                    }
                }
                Err(err)
            }
        }
    }

    pub async fn set_config_option(
        &self,
        config_id: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<Vec<AcpConfigOption>> {
        if self.is_closed() {
            return Err(anyhow!("ACP session '{}' is already closed", self.session_id));
        }

        if config_id == LEGACY_MODEL_CONFIG_ID {
            let params = protocol::build_set_model_params(&self.acp_session_id, value);
            self.rpc_call("session/set_model", params, timeout).await?;
            let mut guard = self.config_options.write().await;
            config::update_option_value(&mut guard, config_id, value);
            return Ok(guard.clone());
        }

        let params =
            protocol::build_set_config_option_params(&self.acp_session_id, config_id, value);
        let result = self
            .rpc_call("session/set_config_option", params, timeout)
            .await?;
        let updated = config::parse_session_config_options(&result);

        let mut guard = self.config_options.write().await;
        if !updated.is_empty() {
            *guard = updated;
        } else {
            config::update_option_value(&mut guard, config_id, value);
        }
        if config::normalize_category(None, config_id) == "mode" {
            *self.slot.current_mode.write().await = Some(value.to_string());
        }
        Ok(guard.clone())
    }

    pub async fn rpc_call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.transport.rpc_call(method, params, timeout).await
    }

    pub async fn rpc_call_until_idle(
        &self,
        method: &str,
        params: Value,
        idle_timeout: Duration,
    ) -> Result<Value> {
        self.transport
            .rpc_call_until_idle(&self.slot, &self.acp_session_id, method, params, idle_timeout)
            .await
    }

    pub async fn send_notification(&self, method: &str, params: Value) -> Result<()> {
        self.transport.send_notification(method, params).await
    }

    pub async fn prompt(
        &self,
        text: &str,
        author: Option<String>,
        timeout: Duration,
    ) -> Result<String> {
        self.prompt_with_images(text, &[], author, timeout)
            .await
            .map(|outcome| outcome.text)
    }

    pub async fn prompt_with_images(
        &self,
        text: &str,
        images: &[protocol::PromptImageBlock],
        author: Option<String>,
        timeout: Duration,
    ) -> Result<PromptTurnOutcome> {
        let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
        self.prompt_with_images_and_turn_id(text, images, author, Some(turn_id), timeout)
            .await
    }

    pub async fn prompt_with_images_and_turn_id(
        &self,
        text: &str,
        images: &[protocol::PromptImageBlock],
        author: Option<String>,
        turn_id: Option<String>,
        timeout: Duration,
    ) -> Result<PromptTurnOutcome> {
        self.prompt_with_images_and_turn_id_opts(text, images, author, turn_id, timeout, false)
            .await
    }

    pub async fn prompt_with_images_and_turn_id_opts(
        &self,
        text: &str,
        images: &[protocol::PromptImageBlock],
        author: Option<String>,
        turn_id: Option<String>,
        timeout: Duration,
        suppress_stale_close_error_events: bool,
    ) -> Result<PromptTurnOutcome> {
        // Strictly serialize main turns per ACP session so concurrent main turns never clobber `active_turn`.
        // Mid-turn steering for `ConcurrentPrompt`/`ExtensionSteer`/`SlashSteerCommand` bypasses this lock
        // via `steer_mid_turn(...)` over the multiplexed `AcpDaemonTransport`.
        let _turn_guard = self.prompt_lock.lock().await;
        self.touch_activity();

        if self.is_closed() {
            return Err(anyhow::Error::new(AcpSessionClosedBeforeOutput {
                session_id: self.session_id.clone(),
                detail: format!("ACP session '{}' is already closed", self.session_id),
            }));
        }

        let effective_turn_id = turn_id.unwrap_or_else(|| format!("turn-{}", uuid::Uuid::new_v4()));
        *self.active_turn_id.write().await = Some(effective_turn_id.clone());
        self.slot.reset_active_tool_tracker();

        let mut my_seq = self.turn_counter.fetch_add(1, Ordering::SeqCst);
        if my_seq == 0 {
            my_seq = self.turn_counter.fetch_add(1, Ordering::SeqCst);
        }
        self.active_turn_seq.store(my_seq, Ordering::SeqCst);
        self.busy.store(true, Ordering::SeqCst);
        let _gen_guard = TurnGenerationGuard {
            busy: &self.busy,
            active_turn_seq: &self.active_turn_seq,
            cancelling_turn_seq: &self.cancelling_turn_seq,
            turn_settled_notify: &self.turn_settled_notify,
            active_turn_id: &self.active_turn_id,
            expected_turn_id: effective_turn_id,
            slot: &self.slot,
            my_seq,
        };

        let prompt_started_at = Instant::now();
        let prompt_started_at_ms = chrono::Utc::now().timestamp_millis();
        let (active_model, active_effort) = self.current_model_and_effort_labels().await;

        {
            let mut turn = self.slot.active_turn.write().await;
            *turn = Some(TurnCollector {
                turn_seq: my_seq,
                text: String::new(),
                sanitizer: StreamingAssistantSanitizer::new(),
                thought: String::new(),
                thought_started_at: None,
                thought_ended_at: None,
                tool_logs: Vec::new(),
                tool_calls: Vec::new(),
                ignored_meta_tool_call_ids: HashSet::new(),
                author: author.clone(),
                started_at: prompt_started_at,
                started_at_ms: prompt_started_at_ms,
                first_token_at: None,
                last_token_at: None,
                usage: ParsedUsage::default(),
                needs_paragraph_break: false,
                focus_text: None,
                active_tool_name: None,
                total_tool_calls: 0,
                recent_tool_events: VecDeque::new(),
                progress_version: 0,
            });
            self.slot.active_turn_active.store(true, Ordering::Release);
        }
        *self
            .slot
            .current_author
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = author.clone();

        // Low-write-amplification throttled live progress checkpointing into `threads.stream_json`
        // for running delegated subagent threads so mid-run DB/UI inspection never sees a black box.
        let is_subagent_thread = !self.slot.suppress_ui_events
            && (self.thread_id.starts_with("sub-")
                || self
                    .slot
                    .store
                    .get_thread(&self.thread_id)
                    .ok()
                    .flatten()
                    .and_then(|t| t.thread_source)
                    .as_deref()
                    == Some("subagent"));
        let _checkpoint_guard = if is_subagent_thread {
            let slot_bg = self.slot.clone();
            let tid_bg = self.thread_id.clone();
            let engine_bg = self.engine;
            let handle = tokio::spawn(async move {
                tokio::time::sleep(SUBAGENT_CHECKPOINT_INITIAL_DELAY).await;
                let mut last_ver: u64 = 0;
                let mut last_plan_sig: usize = 0;
                let mut last_flush_at = Instant::now() - SUBAGENT_CHECKPOINT_INTERVAL;
                let mut interval = tokio::time::interval(SUBAGENT_CHECKPOINT_INTERVAL);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    let maybe_item = {
                        let turn_guard = slot_bg.active_turn.read().await;
                        let Some(collector) = turn_guard.as_ref() else {
                            break;
                        };
                        let plans = slot_bg.plan_entries.read().await;
                        let plan_sig = plans.len()
                            ^ plans
                                .iter()
                                .filter(|p| {
                                    matches!(
                                        p.status.trim().to_ascii_lowercase().as_str(),
                                        "completed" | "done" | "in_progress" | "running"
                                    )
                                })
                                .count()
                                .wrapping_mul(31);
                        let changed = collector.progress_version != last_ver
                            || plan_sig != last_plan_sig
                            || last_flush_at.elapsed() >= Duration::from_secs(30);
                        if !changed {
                            None
                        } else {
                            let item = build_live_progress_stream_item(engine_bg, collector, &plans);
                            if item.is_some() {
                                last_ver = collector.progress_version;
                                last_plan_sig = plan_sig;
                                last_flush_at = Instant::now();
                            }
                            item
                        }
                    };
                    if let Some(item) = maybe_item {
                        let store_bg = slot_bg.store.clone();
                        let tid_write = tid_bg.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = store_bg.upsert_live_progress_stream_item(&tid_write, Some(item));
                        })
                        .await;
                    }
                }
            });
            AbortTaskOnDrop(Some(handle.abort_handle()))
        } else {
            AbortTaskOnDrop(None)
        };

        // Notify UI immediately with real sessionId so Stop/working status binds before TTFT arrives.
        self.slot.events.emit_json(
            "acp:session_update",
            serde_json::to_value(AcpSessionUpdateEvent {
                session_id: self.session_id.clone(),
                thread_id: self.thread_id.clone(),
                engine: self.engine,
                kind: "status".to_string(),
                text: None,
                tool_name: None,
                status: Some("working".to_string()),
                author: author.clone(),
                metrics: None,
            })
            .unwrap_or(Value::Null),
        );

        let effective_images = if self.capabilities.supports_image_prompt {
            images
        } else {
            &[]
        };
        let params = protocol::build_session_prompt_params_with_images(
            &self.acp_session_id,
            text,
            effective_images,
        );
        let rpc_outcome = self
            .rpc_call_until_idle("session/prompt", params, timeout)
            .await;

        // Stop periodic subagent checkpointing immediately and strip the transient checkpoint
        // before returning so the settled turn never leaves a stale `"live-progress"` row.
        drop(_checkpoint_guard);
        if is_subagent_thread {
            let store_clean = self.slot.store.clone();
            let tid_clean = self.thread_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = store_clean.upsert_live_progress_stream_item(&tid_clean, None);
            })
            .await;
        }

        let finished_at = Instant::now();
        let mut collected = {
            let mut turn = self.slot.active_turn.write().await;
            self.slot.active_turn_active.store(false, Ordering::Release);
            turn.take().unwrap_or_default()
        };
        self.slot.clear_pending_startup_info();

        // Finalize streaming sanitizer before draining the delta batcher so benign held suffixes
        // flush while any unclosed `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` / wake block is dropped.
        let flushed_tail = collected.sanitizer.finish();
        if !flushed_tail.is_empty() {
            let mut sep: Option<&'static str> = None;
            if collected.needs_paragraph_break && !flushed_tail.trim().is_empty() {
                if !collected.text.trim().is_empty() {
                    if !flushed_tail.starts_with('\n') {
                        if !collected.text.ends_with('\n') {
                            sep = Some("\n\n");
                        } else if !collected.text.ends_with("\n\n") {
                            sep = Some("\n");
                        }
                    } else if !flushed_tail.starts_with("\n\n")
                        && !collected.text.ends_with('\n')
                    {
                        sep = Some("\n");
                    }
                }
                collected.needs_paragraph_break = false;
            }
            if let Some(s) = sep {
                collected.text.push_str(s);
                self.slot.delta_batcher.push("text", s);
            }
            collected.text.push_str(&flushed_tail);
            self.slot.delta_batcher.push("text", &flushed_tail);
        }
        if collected.sanitizer.stripped_any() {
            collected.text = sanitize::trim_edge_blank_lines(&collected.text);
        }

        // Always drain any coalesced text/thought deltas BEFORE emitting `done` or `error`.
        self.slot.delta_batcher.flush_all();
        *self.active_turn_id.write().await = None;
        self.touch_activity();
        self.slot.reset_active_tool_tracker();

        // Normalize explicit error stopReason responses (`stopReason: "error" | "failed"`)
        // through the unified error path so the UI never hangs or shows an empty turn.
        let rpc_outcome = match rpc_outcome {
            Ok(result) => match extract_stop_reason_error(&result) {
                Some(err_msg) => Err(anyhow!(err_msg)),
                None => Ok(result),
            },
            Err(err) => Err(err),
        };

        match rpc_outcome {
            Ok(result) => {
                let stop_reason = result
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let was_cancelled = stop_reason.as_deref() == Some("cancelled")
                    || self.cancelling_turn_seq.load(Ordering::SeqCst) == my_seq;
                let settled_steers = self
                    .slot
                    .steer_tracker
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .settle_on_turn_end(was_cancelled);
                for (msg_id, phase, preview) in settled_steers {
                    self.slot.emit_steer_status(msg_id, phase, preview);
                }
                let final_text = if !collected.text.trim().is_empty() {
                    std::mem::take(&mut collected.text)
                } else if let Some(fallback) = extract_prompt_fallback_text(&result)
                    .map(|s| sanitize::sanitize_assistant_text(&s))
                    .filter(|s| !s.trim().is_empty())
                {
                    fallback
                } else {
                    String::new()
                };

                let (thought, thought_sec, tool_calls) =
                    finalize_turn_artifacts(&mut collected, finished_at);

                let mut usage = collected.usage;
                if let Some(prompt_usage) = protocol::parse_prompt_usage(&result) {
                    usage.merge_from(&prompt_usage);
                }
                let metrics = compute_turn_metrics(
                    collected.started_at,
                    collected.first_token_at,
                    collected.last_token_at,
                    finished_at,
                    &usage,
                    active_model,
                    active_effort,
                );

                self.slot.events.emit_json(
                    "acp:session_update",
                    serde_json::to_value(AcpSessionUpdateEvent {
                        session_id: self.session_id.clone(),
                        thread_id: self.thread_id.clone(),
                        engine: self.engine,
                        kind: "done".to_string(),
                        text: None,
                        tool_name: None,
                        status: stop_reason.or_else(|| Some("end_turn".to_string())),
                        author,
                        metrics: Some(metrics.clone()),
                    })
                    .unwrap_or(Value::Null),
                );

                Ok(PromptTurnOutcome {
                    text: final_text,
                    thought,
                    thought_sec,
                    tool_calls,
                    metrics: Some(metrics),
                    was_cancelled,
                })
            }
            Err(err) => {
                let settled_steers = self
                    .slot
                    .steer_tracker
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .settle_on_turn_end(true);
                for (msg_id, phase, preview) in settled_steers {
                    self.slot.emit_steer_status(msg_id, phase, preview);
                }

                let was_cancelled = self.cancelling_turn_seq.load(Ordering::SeqCst) == my_seq;
                if was_cancelled {
                    let (thought, thought_sec, tool_calls) =
                        finalize_turn_artifacts(&mut collected, finished_at);
                    let metrics = compute_turn_metrics(
                        collected.started_at,
                        collected.first_token_at,
                        collected.last_token_at,
                        finished_at,
                        &collected.usage,
                        active_model,
                        active_effort,
                    );
                    self.slot.events.emit_json(
                        "acp:session_update",
                        serde_json::to_value(AcpSessionUpdateEvent {
                            session_id: self.session_id.clone(),
                            thread_id: self.thread_id.clone(),
                            engine: self.engine,
                            kind: "done".to_string(),
                            text: None,
                            tool_name: None,
                            status: Some("cancelled".to_string()),
                            author,
                            metrics: Some(metrics.clone()),
                        })
                        .unwrap_or(Value::Null),
                    );
                    return Ok(PromptTurnOutcome {
                        text: collected.text,
                        thought,
                        thought_sec,
                        tool_calls,
                        metrics: Some(metrics),
                        was_cancelled: true,
                    });
                }

                let has_partial = resilience::has_preservable_partial_output(
                    &collected.text,
                    Some(&collected.thought),
                    &collected.tool_logs,
                );
                if suppress_stale_close_error_events
                    && !has_partial
                    && is_stale_session_closed_error(&err, self.is_closed())
                {
                    return Err(anyhow::Error::new(AcpSessionClosedBeforeOutput {
                        session_id: self.session_id.clone(),
                        detail: err.to_string(),
                    }));
                }

                let raw_stderr_tail = self.transport.recent_stderr.read().await.join("\n");
                let redacted_stderr_tail = security::redact_secrets(&raw_stderr_tail).redacted_text;
                let stderr_tail_opt = (!redacted_stderr_tail.trim().is_empty())
                    .then_some(redacted_stderr_tail.as_str());
                let raw_err_str = err.to_string();
                let redacted_err_str = security::redact_secrets(&raw_err_str).redacted_text;

                let is_ephemeral_thread = self.thread_id.starts_with("side:")
                    || self.thread_id.contains("::swarm::")
                    || self.thread_id.starts_with("review::")
                    || self.thread_id.starts_with("titlegen::");

                let mut turn_err = resilience::classify_acp_error(
                    &redacted_err_str,
                    None,
                    stderr_tail_opt,
                    has_partial && !is_ephemeral_thread,
                );

                let mut partial_saved = false;
                if has_partial && !is_ephemeral_thread {
                    let safe_partial_text =
                        security::redact_secrets(&collected.text).redacted_text;
                    let safe_thought = (!collected.thought.trim().is_empty())
                        .then(|| security::redact_secrets(&collected.thought).redacted_text);
                    let safe_logs: Vec<String> = collected
                        .tool_logs
                        .iter()
                        .map(|line| security::redact_secrets(line).redacted_text)
                        .collect();
                    let partial_item = resilience::build_interrupted_stream_item_for_engine(
                        self.engine,
                        author.clone(),
                        &safe_partial_text,
                        safe_thought.as_deref(),
                        &safe_logs,
                        &turn_err,
                    );
                    match self
                        .slot
                        .store
                        .append_stream_item(&self.thread_id, partial_item)
                    {
                        Ok(()) => {
                            partial_saved = true;
                        }
                        Err(save_err) => {
                            tracing::debug!(
                                thread_id = %self.thread_id,
                                "Skipped persisting interrupted partial stream item: {save_err}"
                            );
                        }
                    }
                }

                if turn_err.partial_saved != partial_saved {
                    turn_err = resilience::classify_acp_error(
                        &redacted_err_str,
                        None,
                        stderr_tail_opt,
                        partial_saved,
                    );
                }

                self.slot.events.emit_json(
                    "acp:turn_error",
                    json!({
                        "threadId": self.thread_id,
                        "sessionId": self.session_id,
                        "engine": self.engine,
                        "error": turn_err,
                    }),
                );

                self.slot.events.emit_json(
                    "acp:session_update",
                    serde_json::to_value(AcpSessionUpdateEvent {
                        session_id: self.session_id.clone(),
                        thread_id: self.thread_id.clone(),
                        engine: self.engine,
                        kind: "error".to_string(),
                        text: Some(redacted_err_str),
                        tool_name: None,
                        status: Some("error".to_string()),
                        author,
                        metrics: None,
                    })
                    .unwrap_or(Value::Null),
                );
                Err(err)
            }
        }
    }

    async fn current_model_and_effort_labels(&self) -> (Option<String>, Option<String>) {
        let opts = self.config_options.read().await;
        let pick_label = |category: &str| -> Option<String> {
            opts.iter().find(|o| o.category == category).and_then(|o| {
                let cur = o.current_value.trim();
                if cur.is_empty() {
                    return None;
                }
                o.options
                    .iter()
                    .find(|c| c.value == cur)
                    .map(|c| c.name.clone())
                    .or_else(|| Some(cur.to_string()))
            })
        };
        (pick_label("model"), pick_label("effort"))
    }

    /// Deliver a mid-turn steer message over the live multiplexed transport without taking
    /// `prompt_lock` (and without cancelling the active turn) according to the session's
    /// `SteeringCapability`.
    pub async fn steer_mid_turn(
        &self,
        message_id: &str,
        text: &str,
        images: &[protocol::PromptImageBlock],
        timeout: Duration,
    ) -> Result<MidTurnSteerOutcome> {
        if self.is_closed() {
            return Err(anyhow!("ACP session '{}' is already closed", self.session_id));
        }

        let cap = self.effective_steering_capability().await;
        if cap == SteeringCapability::QueueOnly {
            return Ok(MidTurnSteerOutcome::FallbackCancel);
        }

        self.in_flight_steers.fetch_add(1, Ordering::SeqCst);
        let _steer_guard = InFlightSteerGuard(&self.in_flight_steers);

        let preview = {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.chars().take(60).collect::<String>())
            }
        };

        let initial_phase = self
            .slot
            .steer_tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .register(message_id.to_string(), preview.clone());
        self.slot
            .emit_steer_status(message_id.to_string(), initial_phase, preview.clone());

        let effective_images = if self.capabilities.supports_image_prompt {
            images
        } else {
            &[]
        };

        match cap {
            SteeringCapability::ConcurrentPrompt => {
                let params = protocol::build_session_prompt_params_with_images(
                    &self.acp_session_id,
                    text,
                    effective_images,
                );
                match self.rpc_call_until_idle("session/prompt", params, timeout).await {
                    Ok(_) => {
                        if let Some((mid, prev)) = self
                            .slot
                            .steer_tracker
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .mark_answered(message_id)
                        {
                            self.slot
                                .emit_steer_status(mid, SteerStatusPhase::Answered, prev);
                        }
                        Ok(MidTurnSteerOutcome::Injected)
                    }
                    Err(err) => {
                        self.slot
                            .steer_tracker
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .remove(message_id);
                        Err(err)
                    }
                }
            }
            SteeringCapability::ExtensionSteer => {
                let params = protocol::build_session_prompt_params_with_images(
                    &self.acp_session_id,
                    text,
                    effective_images,
                );
                match self.rpc_call("_session/steering", params, Duration::from_secs(15)).await {
                    Ok(val) => {
                        let outcome_str = val
                            .get("outcome")
                            .and_then(Value::as_str)
                            .unwrap_or("injected")
                            .to_ascii_lowercase();
                        match outcome_str.as_str() {
                            "injected" | "ok" | "accepted" => Ok(MidTurnSteerOutcome::Injected),
                            "promptrequired" | "prompt_required" => {
                                // Wait for currently running tools to finish + 1500ms grace for
                                // the active turn to wind down naturally before falling back to cancel.
                                let tools_deadline = Instant::now() + Duration::from_secs(15);
                                while self.is_busy()
                                    && self.slot.running_tools.load(Ordering::SeqCst) > 0
                                    && Instant::now() < tools_deadline
                                {
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                }
                                let grace_deadline = Instant::now() + STEER_PROMPT_REQUIRED_GRACE;
                                while self.is_busy() && Instant::now() < grace_deadline {
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                }
                                self.slot
                                    .steer_tracker
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .remove(message_id);
                                if !self.is_busy() {
                                    Ok(MidTurnSteerOutcome::PromptRequired)
                                } else {
                                    Ok(MidTurnSteerOutcome::FallbackCancel)
                                }
                            }
                            _ => {
                                self.slot
                                    .steer_tracker
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .remove(message_id);
                                Ok(MidTurnSteerOutcome::FallbackCancel)
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            session_id = %self.session_id,
                            "ACP _session/steering failed (falling back to cancel): {err}"
                        );
                        self.slot
                            .steer_tracker
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .remove(message_id);
                        Ok(MidTurnSteerOutcome::FallbackCancel)
                    }
                }
            }
            SteeringCapability::SlashSteerCommand => {
                let trimmed = text.trim();
                if trimmed.is_empty() || trimmed.starts_with('/') {
                    self.slot
                        .steer_tracker
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(message_id);
                    return Ok(MidTurnSteerOutcome::FallbackCancel);
                }
                let steer_cmd = format!("/steer {trimmed}");
                let params = protocol::build_session_prompt_params_with_images(
                    &self.acp_session_id,
                    &steer_cmd,
                    &[],
                );
                match self.rpc_call_until_idle("session/prompt", params, timeout).await {
                    Ok(_) => {
                        if let Some((mid, prev)) = self
                            .slot
                            .steer_tracker
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .mark_answered(message_id)
                        {
                            self.slot
                                .emit_steer_status(mid, SteerStatusPhase::Answered, prev);
                        }
                        Ok(MidTurnSteerOutcome::Injected)
                    }
                    Err(err) => {
                        self.slot
                            .steer_tracker
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .remove(message_id);
                        Err(err)
                    }
                }
            }
            SteeringCapability::QueueOnly => Ok(MidTurnSteerOutcome::FallbackCancel),
        }
    }

    /// Send `session/cancel` for the currently active turn generation (if any), returning
    /// `Some((turn_seq, already_cancelling))` when an active turn was running.
    pub async fn cancel_for_turn(&self) -> Result<Option<(u64, bool)>> {
        if self.is_closed() {
            return Ok(None);
        }
        let seq = self.active_turn_seq.load(Ordering::SeqCst);
        let result = if seq != 0 {
            let prev = self.cancelling_turn_seq.swap(seq, Ordering::SeqCst);
            Some((seq, prev == seq))
        } else {
            None
        };
        cancel_session_permissions(&self.slot.pending_permissions, &self.session_id, &self.slot.events).await;
        // Guard against a race where the cancelled turn settled during permission cleanup and a
        // newer turn (`active_turn_seq != seq`) already started on this same session.
        let still_same_turn = seq == 0 || self.active_turn_seq.load(Ordering::SeqCst) == seq;
        if still_same_turn && !self.is_closed() {
            self.send_notification(
                "session/cancel",
                json!({
                    "sessionId": self.acp_session_id
                }),
            )
            .await?;
        }
        Ok(result)
    }

    pub async fn cancel(&self) -> Result<()> {
        self.cancel_for_turn().await.map(|_| ())
    }

    /// Wait event-driven until `target_seq` settles (or session closes), or `grace` expires.
    /// ONLY recycles the session if `active_turn_seq` STILL matches the exact `target_seq`,
    /// completely eliminating ABA races against subsequent turns started on the same client.
    /// Returns `true` iff this call actually recycled the stuck session.
    pub async fn wait_turn_settled_or_recycle(&self, target_seq: u64, grace: Duration) -> bool {
        if target_seq == 0
            || self.is_closed()
            || self.active_turn_seq.load(Ordering::SeqCst) != target_seq
        {
            return false;
        }

        let sleep = tokio::time::sleep(grace);
        tokio::pin!(sleep);

        loop {
            let notified = self.turn_settled_notify.notified();
            tokio::pin!(notified);
            // Register waiter before re-checking state so zero wakeups can be missed.
            notified.as_mut().enable();

            if self.is_closed() || self.active_turn_seq.load(Ordering::SeqCst) != target_seq {
                return false;
            }

            tokio::select! {
                _ = &mut notified => {
                    if self.is_closed() || self.active_turn_seq.load(Ordering::SeqCst) != target_seq {
                        return false;
                    }
                }
                _ = &mut sleep => {
                    break;
                }
            }
        }

        if self.active_turn_seq.load(Ordering::SeqCst) == target_seq && !self.is_closed() {
            tracing::warn!(
                session_id = %self.session_id,
                thread_id = %self.thread_id,
                engine = %self.engine.as_str(),
                turn_seq = target_seq,
                "ACP session did not settle within {}ms after session/cancel; recycling session",
                grace.as_millis()
            );
            let _ = self.close("cancel_timeout_recycle").await;
            return true;
        }
        false
    }

    /// Cancel the active turn and wait up to `grace` (default 4s) for that exact turn generation
    /// to settle; if the engine remains unresponsive, recycle the stuck session/process cleanly.
    /// Returns `true` if a recycle was required.
    pub async fn cancel_with_grace_timeout(&self, grace: Duration) -> Result<bool> {
        let Some((target_seq, _)) = self.cancel_for_turn().await? else {
            return Ok(false);
        };
        Ok(self.wait_turn_settled_or_recycle(target_seq, grace).await)
    }

    pub async fn close(&self, reason: &str) -> Result<()> {
        self.transport
            .close_session(&self.slot, &self.acp_session_id, reason)
            .await
    }

    /// Run a real, isolated ACP JSON-RPC 2.0 `initialize` handshake against any binary/args/env,
    /// returning parsed agent capabilities, auth hints, latency, and stderr diagnostics.
    pub async fn probe_initialize(
        binary: &str,
        args: &[String],
        env: &HashMap<String, String>,
        cwd: Option<&str>,
        timeout: Duration,
    ) -> AcpTestResult {
        let started = Instant::now();
        let mut cmd = Command::new(binary);
        cmd.args(args)
            .env("PATH", registry::augmented_path_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(dir);
            if p.is_dir() {
                cmd.current_dir(p);
            }
        }
        let effective_env = registry::merge_acp_env(env);
        for (k, v) in &effective_env {
            let key = k.trim();
            if !key.is_empty() {
                cmd.env(key, v);
            }
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                return AcpTestResult {
                    ok: false,
                    command: binary.to_string(),
                    args: args.to_vec(),
                    latency_ms: started.elapsed().as_millis() as u64,
                    protocol_version: None,
                    agent_name: None,
                    agent_version: None,
                    supports_http_mcp: false,
                    supports_load_session: false,
                    auth_methods: vec![],
                    error: Some(format!("无法启动命令 `{binary}`：{err}")),
                    stderr: None,
                };
            }
        };

        let mut stdin = match child.stdin.take() {
            Some(s) => s,
            None => {
                let _ = child.start_kill();
                return AcpTestResult {
                    ok: false,
                    command: binary.to_string(),
                    args: args.to_vec(),
                    latency_ms: started.elapsed().as_millis() as u64,
                    protocol_version: None,
                    agent_name: None,
                    agent_version: None,
                    supports_http_mcp: false,
                    supports_load_session: false,
                    auth_methods: vec![],
                    error: Some("无法打开子进程 stdin 管道".to_string()),
                    stderr: None,
                };
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let stderr_buf: Arc<RwLock<Vec<String>>> = Arc::new(RwLock::new(Vec::new()));
        if let Some(stderr) = stderr {
            let buf = stderr_buf.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        let mut guard = buf.write().await;
                        if guard.len() < 16 {
                            guard.push(trimmed.to_string());
                        }
                    }
                }
            });
        }

        let payload = protocol::build_request(1, "initialize", protocol::build_initialize_params());
        let wire = match serde_json::to_string(&payload) {
            Ok(s) => format!("{s}\n"),
            Err(err) => {
                let _ = child.start_kill();
                return AcpTestResult {
                    ok: false,
                    command: binary.to_string(),
                    args: args.to_vec(),
                    latency_ms: started.elapsed().as_millis() as u64,
                    protocol_version: None,
                    agent_name: None,
                    agent_version: None,
                    supports_http_mcp: false,
                    supports_load_session: false,
                    auth_methods: vec![],
                    error: Some(err.to_string()),
                    stderr: None,
                };
            }
        };

        if let Err(err) = stdin.write_all(wire.as_bytes()).await {
            let _ = child.start_kill();
            let err_tail = stderr_buf.read().await.join("\n");
            return AcpTestResult {
                ok: false,
                command: binary.to_string(),
                args: args.to_vec(),
                latency_ms: started.elapsed().as_millis() as u64,
                protocol_version: None,
                agent_name: None,
                agent_version: None,
                supports_http_mcp: false,
                supports_load_session: false,
                auth_methods: vec![],
                error: Some(format!("写入 ACP initialize 请求失败：{err}")),
                stderr: if err_tail.is_empty() {
                    None
                } else {
                    Some(err_tail)
                },
            };
        }
        let _ = stdin.flush().await;

        let read_outcome = async {
            let Some(stdout) = stdout else {
                return Err(anyhow!("无法打开子进程 stdout 管道"));
            };
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(IncomingMessage::Response { id, result, error }) =
                    protocol::parse_incoming(trimmed)
                {
                    let id_num = id
                        .as_u64()
                        .or_else(|| id.as_str().and_then(|s| s.parse::<u64>().ok()));
                    if id_num == Some(1) {
                        if let Some(err) = error {
                            return Err(anyhow!(
                                "ACP initialize 返回错误 ({})：{}",
                                err.code,
                                err.message
                            ));
                        }
                        return Ok(result.unwrap_or(Value::Null));
                    }
                }
            }
            Err(anyhow!("进程在完成 ACP initialize 握手前已退出"))
        };

        let result = tokio::time::timeout(timeout, read_outcome).await;
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_millis(600), child.wait()).await;

        let stderr_text =
            security::redact_secrets(&stderr_buf.read().await.join("\n")).redacted_text;
        let stderr_opt = if stderr_text.is_empty() {
            None
        } else {
            Some(stderr_text)
        };
        let latency_ms = started.elapsed().as_millis() as u64;

        match result {
            Ok(Ok(val)) => {
                let caps = protocol::parse_initialize_result(&val);
                AcpTestResult {
                    ok: true,
                    command: binary.to_string(),
                    args: args.to_vec(),
                    latency_ms,
                    protocol_version: caps.protocol_version,
                    agent_name: caps.agent_name,
                    agent_version: caps.agent_version,
                    supports_http_mcp: caps.supports_http_mcp,
                    supports_load_session: caps.supports_load_session,
                    auth_methods: caps.auth_methods,
                    error: None,
                    stderr: stderr_opt,
                }
            }
            Ok(Err(err)) => AcpTestResult {
                ok: false,
                command: binary.to_string(),
                args: args.to_vec(),
                latency_ms,
                protocol_version: None,
                agent_name: None,
                agent_version: None,
                supports_http_mcp: false,
                supports_load_session: false,
                auth_methods: vec![],
                error: Some(err.to_string()),
                stderr: stderr_opt,
            },
            Err(_) => AcpTestResult {
                ok: false,
                command: binary.to_string(),
                args: args.to_vec(),
                latency_ms,
                protocol_version: None,
                agent_name: None,
                agent_version: None,
                supports_http_mcp: false,
                supports_load_session: false,
                auth_methods: vec![],
                error: Some(format!(
                    "ACP initialize 握手超时（{}s）。请确认该命令支持 ACP stdio 协议。",
                    timeout.as_secs()
                )),
                stderr: stderr_opt,
            },
        }
    }

    /// Run a lightweight, isolated ACP `initialize` + `session/new` probe for non-pooled engines,
    /// optionally sweeping available models inside the same probe session, followed by `session/close` + kill.
    pub async fn probe_config_options(
        binary: &str,
        args: &[String],
        env: &HashMap<String, String>,
        cwd: &str,
        preferred_model: Option<(&str, &str)>,
        sweep_all_models: bool,
        timeout: Duration,
    ) -> Result<ProbedEngineConfig> {
        let mut cmd = Command::new(binary);
        cmd.args(args)
            .env("PATH", registry::augmented_path_env())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let effective_cwd = if cwd.trim().is_empty() { "." } else { cwd };
        let cwd_path = PathBuf::from(effective_cwd);
        if cwd_path.is_dir() {
            cmd.current_dir(&cwd_path);
        }
        let effective_env = registry::merge_acp_env(env);
        for (k, v) in &effective_env {
            let key = k.trim();
            if !key.is_empty() {
                cmd.env(key, v);
            }
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn ACP config probe '{binary}'"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("ACP config probe missing stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("ACP config probe missing stdout"))?;

        let stderr_buf: Arc<RwLock<Vec<String>>> = Arc::new(RwLock::new(Vec::new()));
        if let Some(stderr) = child.stderr.take() {
            let buf = stderr_buf.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        let mut guard = buf.write().await;
                        if guard.len() < 12 {
                            guard.push(trimmed.to_string());
                        }
                    }
                }
            });
        }

        let mut stdout_lines = BufReader::new(stdout).lines();

        async fn probe_rpc(
            stdin: &mut tokio::process::ChildStdin,
            stdout_lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
            id: u64,
            method: &str,
            params: Value,
            timeout: Duration,
        ) -> Result<Value> {
            let req = protocol::build_request(id, method, params);
            let wire = format!("{}\n", serde_json::to_string(&req)?);
            stdin.write_all(wire.as_bytes()).await?;
            stdin.flush().await?;

            let read_fut = async {
                while let Ok(Some(line)) = stdout_lines.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(IncomingMessage::Response {
                        id: resp_id,
                        result,
                        error,
                    }) = protocol::parse_incoming(trimmed)
                    {
                        let id_num = resp_id
                            .as_u64()
                            .or_else(|| resp_id.as_str().and_then(|s| s.parse::<u64>().ok()));
                        if id_num == Some(id) {
                            if let Some(err) = error {
                                return Err(anyhow!(
                                    "ACP probe '{}' error ({}): {}",
                                    method,
                                    err.code,
                                    err.message
                                ));
                            }
                            return Ok(result.unwrap_or(Value::Null));
                        }
                    }
                }
                Err(anyhow!("ACP probe process exited before '{method}' response"))
            };

            tokio::time::timeout(timeout, read_fut)
                .await
                .map_err(|_| anyhow!("ACP probe '{}' timed out after {}s", method, timeout.as_secs()))?
        }

        let outcome: Result<ProbedEngineConfig> = async {
            let init_res = probe_rpc(
                &mut stdin,
                &mut stdout_lines,
                1,
                "initialize",
                protocol::build_initialize_params(),
                timeout,
            )
            .await?;
            let caps = protocol::parse_initialize_result(&init_res);

            let new_params = json!({
                "cwd": effective_cwd,
                "mcpServers": [],
            });
            let new_res = probe_rpc(
                &mut stdin,
                &mut stdout_lines,
                2,
                "session/new",
                new_params,
                timeout,
            )
            .await?;

            let acp_session_id = new_res
                .get("sessionId")
                .or_else(|| new_res.get("session_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let initial_options = config::parse_session_config_options(&new_res);
            let mut options = initial_options.clone();
            let mut options_by_model: HashMap<String, Vec<AcpConfigOption>> = HashMap::new();
            let mut next_rpc_id = 3u64;

            if let Some(model_opt) = initial_options
                .iter()
                .find(|o| o.category == "model")
                .cloned()
            {
                let initial_model_val = model_opt.current_value.trim().to_string();
                if !initial_model_val.is_empty() {
                    options_by_model.insert(initial_model_val.clone(), initial_options.clone());
                }

                if let Some(ref sid) = acp_session_id {
                    if model_opt.id != LEGACY_MODEL_CONFIG_ID && !model_opt.options.is_empty() {
                        let mut probe_queue: Vec<String> = Vec::new();
                        let preferred_val = preferred_model
                            .filter(|(pid, _)| *pid == model_opt.id)
                            .map(|(_, pv)| pv.trim())
                            .filter(|pv| {
                                !pv.is_empty() && model_opt.options.iter().any(|c| c.value == *pv)
                            });

                        if let Some(pv) = preferred_val {
                            if pv != initial_model_val {
                                probe_queue.push(pv.to_string());
                            }
                        }

                        if sweep_all_models {
                            for choice in &model_opt.options {
                                if choice.value != initial_model_val
                                    && !probe_queue.iter().any(|v| v == &choice.value)
                                {
                                    probe_queue.push(choice.value.clone());
                                }
                            }
                        }

                        let sweep_start = Instant::now();
                        let sweep_budget = Duration::from_millis(2500);
                        let mut last_switched_model = initial_model_val.clone();

                        for (idx, target_model) in probe_queue.iter().enumerate() {
                            if idx > 0 && sweep_start.elapsed() >= sweep_budget {
                                break;
                            }
                            let per_call_timeout =
                                if idx == 0 && preferred_val == Some(target_model.as_str()) {
                                    Duration::from_secs(5)
                                } else {
                                    Duration::from_millis(800)
                                };
                            let rpc_id = next_rpc_id;
                            next_rpc_id += 1;

                            match probe_rpc(
                                &mut stdin,
                                &mut stdout_lines,
                                rpc_id,
                                "session/set_config_option",
                                protocol::build_set_config_option_params(
                                    sid,
                                    &model_opt.id,
                                    target_model,
                                ),
                                per_call_timeout,
                            )
                            .await
                            {
                                Ok(set_res) => {
                                    let updated = config::parse_session_config_options(&set_res);
                                    if !updated.is_empty() {
                                        options_by_model.insert(target_model.clone(), updated);
                                    }
                                    last_switched_model = target_model.clone();
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    if msg.contains("-32601") || msg.contains("process exited") {
                                        break;
                                    }
                                }
                            }
                        }

                        let target_active = preferred_val
                            .filter(|pv| options_by_model.contains_key(*pv))
                            .unwrap_or(initial_model_val.as_str());

                        if !target_active.is_empty()
                            && last_switched_model != target_active
                            && sweep_start.elapsed() < Duration::from_secs(4)
                        {
                            let rpc_id = next_rpc_id;
                            next_rpc_id += 1;
                            let _ = probe_rpc(
                                &mut stdin,
                                &mut stdout_lines,
                                rpc_id,
                                "session/set_config_option",
                                protocol::build_set_config_option_params(
                                    sid,
                                    &model_opt.id,
                                    target_active,
                                ),
                                Duration::from_millis(800),
                            )
                            .await;
                        }

                        if let Some(active_opts) = options_by_model.get(target_active) {
                            options = active_opts.clone();
                        }
                    }
                }
            }

            if caps.supports_session_close {
                if let Some(ref sid) = acp_session_id {
                    let rpc_id = next_rpc_id;
                    let _ = probe_rpc(
                        &mut stdin,
                        &mut stdout_lines,
                        rpc_id,
                        "session/close",
                        json!({ "sessionId": sid }),
                        Duration::from_millis(1200),
                    )
                    .await;
                }
            }

            Ok(ProbedEngineConfig {
                acp_session_id,
                options,
                options_by_model,
            })
        }
        .await;

        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_millis(800), child.wait()).await;

        match outcome {
            Ok(res) => Ok(res),
            Err(err) => {
                let tail =
                    security::redact_secrets(&stderr_buf.read().await.join("\n")).redacted_text;
                if tail.is_empty() {
                    Err(err)
                } else {
                    Err(anyhow!("{err}\n{tail}"))
                }
            }
        }
    }
}

fn is_orchestration_tool_name(tool_name: &str) -> bool {
    let lower = tool_name.to_lowercase();
    lower == "swarm"
        || lower.ends_with(":swarm")
        || lower == "swarm_wait"
        || lower.ends_with(":swarm_wait")
        || lower == "post_message"
        || lower.ends_with(":post_message")
        || lower == "post_board"
        || lower.ends_with(":post_board")
        || lower == "board_post"
        || lower.ends_with(":board_post")
        || lower == "read_board"
        || lower.ends_with(":read_board")
        || lower == "board_read"
        || lower.ends_with(":board_read")
        || lower == "invoke_subagent"
        || lower.ends_with(":invoke_subagent")
        || lower == "update_steps"
        || lower.ends_with(":update_steps")
}

fn build_in_memory_question_set(
    thread_id: &str,
    title: &str,
    context_markdown: Option<&str>,
    questions: Vec<crate::commands::plan_qa::StructuredQuestionItem>,
) -> crate::commands::plan_qa::StructuredQuestionSet {
    let clean_title = title.trim();
    let final_title = if clean_title.is_empty() {
        "需要你的选择".to_string()
    } else {
        clean_title.to_string()
    };
    let clean_ctx = context_markdown
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    crate::commands::plan_qa::StructuredQuestionSet {
        id: format!("sqs-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        thread_id: thread_id.trim().to_string(),
        title: final_title,
        context_markdown: clean_ctx,
        questions,
        answers: None,
        status: "pending".to_string(),
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        answered_at: None,
        delivered_in_turn: None,
        todo_id: None,
        surface: Some("chat_dock".to_string()),
    }
}

async fn maybe_bridge_native_question_tool_call(
    slot: &AcpSessionSlot,
    update_obj: &Value,
    tool_call_id: Option<&str>,
    tool_name: &str,
    status: Option<&str>,
    raw_input: Option<&Value>,
) {
    let explicit_alt_name = update_obj
        .get("toolName")
        .or_else(|| update_obj.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let remembered_name = {
        let mut guard = slot
            .question_bridge
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(tc_id) = tool_call_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(alt) = explicit_alt_name {
                guard.remember_tool_name(tc_id, alt);
            } else {
                guard.remember_tool_name(tc_id, tool_name);
            }
            guard.lookup_tool_name(tc_id)
        } else {
            None
        }
    };

    if slot.suppress_ui_events
        || slot.replaying_history.load(Ordering::SeqCst)
        || slot.thread_id.trim().is_empty()
    {
        return;
    }
    if matches!(status, Some("cancelled") | Some("canceled")) {
        return;
    }

    // Never duplicate Keel's own MCP `ask_user_questions` tool under any namespace/alias.
    if protocol::is_keel_mcp_ask_user_questions_tool(tool_name)
        || explicit_alt_name.is_some_and(protocol::is_keel_mcp_ask_user_questions_tool)
        || remembered_name
            .as_deref()
            .is_some_and(protocol::is_keel_mcp_ask_user_questions_tool)
    {
        return;
    }

    let extracted = protocol::extract_questions_from_tool_call(tool_name, raw_input)
        .or_else(|| {
            explicit_alt_name
                .and_then(|alt| protocol::extract_questions_from_tool_call(alt, raw_input))
        })
        .or_else(|| {
            remembered_name
                .as_deref()
                .and_then(|rem| protocol::extract_questions_from_tool_call(rem, raw_input))
        });

    let Some((title, items)) = extracted else {
        return;
    };

    let dedup_key = if let Some(tc_id) = tool_call_id.map(str::trim).filter(|s| !s.is_empty()) {
        format!("id:{tc_id}")
    } else {
        let digest = Sha256::digest(
            serde_json::to_vec(&(&title, &items)).unwrap_or_else(|_| title.as_bytes().to_vec()),
        );
        format!("anon:{}", &hex::encode(digest)[..16])
    };

    let is_first = {
        let mut guard = slot
            .question_bridge
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.mark_bridged_once(dedup_key)
    };
    if !is_first {
        return;
    }

    let context_md = protocol::extract_question_context_markdown(raw_input);
    let data_dir_opt = crate::acp::resolve_store_data_dir(&slot.store)
        .filter(|d| d.join("keel.db").is_file());

    let saved_set = if let Some(data_dir) = data_dir_opt {
        let tid = slot.thread_id.clone();
        let title_db = title.clone();
        let ctx_db = context_md.clone();
        let items_db = items.clone();
        match tokio::task::spawn_blocking(move || {
            crate::commands::plan_qa::create_structured_question_set(
                &data_dir,
                &tid,
                &title_db,
                ctx_db.as_deref(),
                items_db,
            )
        })
        .await
        {
            Ok(Ok(set)) => set,
            Ok(Err(err)) => {
                tracing::warn!(
                    thread_id = %slot.thread_id,
                    "failed to persist bridged ask_question set into SQLite; falling back to in-memory event: {err}"
                );
                build_in_memory_question_set(&slot.thread_id, &title, context_md.as_deref(), items)
            }
            Err(err) => {
                tracing::warn!(
                    thread_id = %slot.thread_id,
                    "join error persisting bridged ask_question set: {err}"
                );
                build_in_memory_question_set(&slot.thread_id, &title, context_md.as_deref(), items)
            }
        }
    } else {
        build_in_memory_question_set(&slot.thread_id, &title, context_md.as_deref(), items)
    };

    slot.events.emit_json(
        "qa:questions_created",
        json!({
            "threadId": slot.thread_id,
            "questionSet": saved_set,
        }),
    );
}

async fn dispatch_session_update_to_slot(slot: &AcpSessionSlot, params: &Value) {
    slot.last_activity_ms
        .store(monotonic_now_ms(), Ordering::Relaxed);
    let _ = slot.activity_tx.send_modify(|n| *n = n.wrapping_add(1));

    let update_obj = params.get("update").unwrap_or(params);
    let pushed_opts = config::parse_session_config_options(update_obj);
    if !pushed_opts.is_empty() {
        *slot.config_options.write().await = pushed_opts;
    }

    let Some(mut parsed) = protocol::parse_session_update(params) else {
        return;
    };

    match parsed {
        ParsedSessionUpdate::AvailableCommands(commands) => {
            *slot.available_commands.write().await = commands.clone();
            slot.caches
                .commands_by_engine
                .write()
                .await
                .insert(slot.engine, commands.clone());
            if !slot.suppress_ui_events {
                slot.caches
                    .commands_by_thread
                    .write()
                    .await
                    .insert(slot.thread_id.clone(), commands.clone());
                slot.events.emit_json(
                    "acp:commands_updated",
                    json!({
                        "threadId": slot.thread_id,
                        "engine": slot.engine,
                        "commands": commands,
                    }),
                );
            }
            return;
        }
        ParsedSessionUpdate::Plan(entries) => {
            *slot.plan_entries.write().await = entries.clone();
            if let Some(collector) = slot.active_turn.write().await.as_mut() {
                collector.progress_version = collector.progress_version.wrapping_add(1);
            }
            if !slot.suppress_ui_events {
                slot.caches
                    .plans_by_thread
                    .write()
                    .await
                    .insert(slot.thread_id.clone(), entries.clone());
                slot.events.emit_json(
                    "acp:plan_updated",
                    json!({
                        "threadId": slot.thread_id,
                        "sessionId": slot.session_id,
                        "engine": slot.engine,
                        "entries": entries,
                    }),
                );
            }
            return;
        }
        ParsedSessionUpdate::Status(ref status) if status.starts_with("mode:") => {
            let mode = status.trim_start_matches("mode:").trim();
            if mode.is_empty() {
                return;
            }
            let allow_mode = {
                let mut opts = slot.config_options.write().await;
                if engine_uses_modes_for_execution_mode(slot.engine, &opts) {
                    if let Some(mode_opt) = opts.iter_mut().find(|o| o.category == "mode") {
                        mode_opt.current_value = mode.to_string();
                    }
                    true
                } else {
                    if let Some(effort_opt) = opts.iter_mut().find(|o| {
                        o.category == "effort" && o.options.iter().any(|c| c.value == mode)
                    }) {
                        effort_opt.current_value = mode.to_string();
                    }
                    false
                }
            };
            if allow_mode {
                *slot.current_mode.write().await = Some(mode.to_string());
            } else {
                return;
            }
        }
        ParsedSessionUpdate::ToolCall {
            ref tool_call_id,
            ref tool_name,
            ref status,
            ref text,
            ref raw_input,
            ref raw_output,
            ..
        }
        | ParsedSessionUpdate::ToolResult {
            ref tool_call_id,
            ref tool_name,
            ref status,
            ref text,
            ref raw_input,
            ref raw_output,
            ..
        } => {
            let is_result = matches!(parsed, ParsedSessionUpdate::ToolResult { .. });
            let is_tool_update = update_obj
                .get("sessionUpdate")
                .or_else(|| update_obj.get("type"))
                .and_then(Value::as_str)
                .is_some_and(|k| k == "tool_call_update");
            if !slot.replaying_history.load(Ordering::SeqCst) {
                if is_result {
                    slot.record_tool_result_activity(
                        tool_call_id.as_deref(),
                        tool_name,
                        status.as_deref(),
                        raw_input.as_ref(),
                        raw_output.as_ref(),
                        text.as_deref(),
                    );
                } else {
                    slot.record_tool_call_activity(
                        tool_call_id.as_deref(),
                        tool_name,
                        status.as_deref(),
                        raw_input.as_ref(),
                        raw_output.as_ref(),
                        text.as_deref(),
                        is_tool_update,
                    );
                }
            }
            if let Some(entries) = protocol::extract_plan_entries_from_tool_call(
                tool_name,
                raw_input.as_ref(),
                raw_output.as_ref(),
            ) {
                *slot.plan_entries.write().await = entries.clone();
                if let Some(collector) = slot.active_turn.write().await.as_mut() {
                    collector.progress_version = collector.progress_version.wrapping_add(1);
                }
                if !slot.suppress_ui_events && !slot.replaying_history.load(Ordering::SeqCst) {
                    slot.caches
                        .plans_by_thread
                        .write()
                        .await
                        .insert(slot.thread_id.clone(), entries.clone());
                    slot.events.emit_json(
                        "acp:plan_updated",
                        json!({
                            "threadId": slot.thread_id,
                            "sessionId": slot.session_id,
                            "engine": slot.engine,
                            "entries": entries,
                        }),
                    );
                }
            }
            if let Some(focus_text) =
                protocol::extract_focus_from_tool_call(tool_name, raw_input.as_ref())
            {
                if let Some(collector) = slot.active_turn.write().await.as_mut() {
                    collector.focus_text = Some(focus_text.clone());
                    collector.progress_version = collector.progress_version.wrapping_add(1);
                }
                if !slot.suppress_ui_events && !slot.replaying_history.load(Ordering::SeqCst) {
                    let author = slot
                        .current_author
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    slot.events.emit_json(
                        "acp:session_update",
                        serde_json::to_value(AcpSessionUpdateEvent {
                            session_id: slot.session_id.clone(),
                            thread_id: slot.thread_id.clone(),
                            engine: slot.engine,
                            kind: "status".to_string(),
                            text: Some(focus_text),
                            tool_name: None,
                            status: Some("focus".to_string()),
                            author,
                            metrics: None,
                        })
                        .unwrap_or(Value::Null),
                    );
                }
            }
            maybe_bridge_native_question_tool_call(
                slot,
                update_obj,
                tool_call_id.as_deref(),
                tool_name,
                status.as_deref(),
                raw_input.as_ref(),
            )
            .await;

            // Observe Antigravity native `/swarm` tool calls & plan.json writes for real-time Swarm panel updates.
            if !slot.suppress_ui_events && !slot.thread_id.trim().is_empty() {
                let effective_tool_name = if tool_name.trim().is_empty() || tool_name == "tool" {
                    tool_call_id
                        .as_deref()
                        .and_then(|tc_id| {
                            slot.question_bridge
                                .lock()
                                .ok()
                                .and_then(|g| g.lookup_tool_name(tc_id))
                        })
                        .unwrap_or_else(|| tool_name.clone())
                } else {
                    tool_name.clone()
                };
                let updated = {
                    let mut cache = slot.caches.native_swarm_by_thread.write().await;
                    let entry = cache.entry(slot.thread_id.clone()).or_default();
                    let changed = agy_env::apply_native_swarm_tool_activity(
                        entry,
                        &effective_tool_name,
                        is_result,
                        raw_input.as_ref(),
                        raw_output.as_ref(),
                        text.as_deref(),
                    );
                    if !entry.active {
                        cache.remove(&slot.thread_id);
                    }
                    changed
                };
                if updated && !slot.replaying_history.load(Ordering::SeqCst) {
                    slot.events.emit_json(
                        "acp:native_swarm_updated",
                        json!({
                            "threadId": slot.thread_id,
                            "sessionId": slot.session_id,
                            "engine": slot.engine,
                        }),
                    );
                }
            }
        }
        _ => {}
    }

    if slot.suppress_ui_events || slot.replaying_history.load(Ordering::SeqCst) {
        return;
    }

    // Fire best-effort non-blocking `PostToolUse` lifecycle hooks when a tool call finishes.
    // Fast-path: check pre-resolved session context & cached hook registry without touching SQLite
    // or spawning a background task when zero PostToolUse hooks match.
    if let ParsedSessionUpdate::ToolResult {
        ref tool_name,
        ref raw_input,
        ref text,
        ..
    } = parsed
    {
        if let Some(ref data_dir) = slot.policy_ctx.data_dir {
            let repo_id = slot.policy_ctx.canonical_hook_repo_id.as_deref();
            let cached_matching = match PolicyRuntimeCache::global()
                .try_enabled_lifecycle_hooks_cached(data_dir, "PostToolUse", repo_id)
            {
                Some(Ok(hooks)) => {
                    let matched: Vec<_> = hooks
                        .into_iter()
                        .filter(|h| {
                            crate::acp::hooks_runner::hook_matcher_matches(
                                &h.matcher,
                                Some(tool_name.as_str()),
                            )
                        })
                        .collect();
                    if matched.is_empty() {
                        None
                    } else {
                        Some(Some(matched))
                    }
                }
                Some(Err(_)) => None,
                None => Some(None), // cold miss #1: populate off the stdout reader loop
            };

            if let Some(preloaded_opt) = cached_matching {
                let input_preview = raw_input
                    .as_ref()
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .or_else(|| text.clone());
                let hook_ctx = crate::acp::hooks_runner::HookExecutionContext {
                    data_dir: data_dir.clone(),
                    thread_id: slot.thread_id.clone(),
                    repo_id: slot.policy_ctx.canonical_hook_repo_id.clone(),
                    repo_path: slot.policy_ctx.cwd_path.clone(),
                    event: "PostToolUse".to_string(),
                    tool_name: Some(tool_name.clone()),
                    tool_input_preview: input_preview,
                };
                let events_bg = slot.events.clone();
                tokio::spawn(async move {
                    if let Some(preloaded) = preloaded_opt {
                        let _ = crate::acp::hooks_runner::execute_preloaded_lifecycle_hooks(
                            &hook_ctx,
                            &preloaded,
                            Some(events_bg.as_ref()),
                        )
                        .await;
                    } else {
                        let _ = crate::acp::hooks_runner::execute_lifecycle_hooks(
                            &hook_ctx,
                            Some(events_bg.as_ref()),
                        )
                        .await;
                    }
                });
            }
        }
    }

    // Filter out-of-band `pi-acp` notifications, cached startupInfo banners, and off-turn
    // assistant text/thought chunks BEFORE advancing steer trackers or emitting to the UI.
    let has_active_turn = slot.active_turn_active.load(Ordering::Acquire);
    match &mut parsed {
        ParsedSessionUpdate::TextDelta(raw_text) => {
            let pi_notify_level = extract_pi_notify_level(update_obj);
            if let Some(level) = pi_notify_level {
                if !level.eq_ignore_ascii_case("error") {
                    if tracing::enabled!(tracing::Level::DEBUG) {
                        let cleaned = sanitize_debug_log_line(raw_text);
                        tracing::debug!(
                            engine = slot.engine.as_str(),
                            level = level,
                            "dropping non-error pi-acp notification chunk: {}",
                            truncate_inline(&cleaned, 120)
                        );
                    }
                    return;
                }
            }
            if slot.has_pending_startup_info.load(Ordering::Acquire) {
                let clear_on_mismatch = has_active_turn && pi_notify_level.is_none();
                let filter_res = {
                    let mut guard = slot
                        .pending_startup_info
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    let res =
                        filter_pending_startup_info(&mut guard, raw_text, clear_on_mismatch);
                    if guard.is_none() {
                        slot.has_pending_startup_info.store(false, Ordering::Release);
                    }
                    res
                };
                match filter_res {
                    StartupInfoFilter::Dropped => {
                        if tracing::enabled!(tracing::Level::DEBUG) {
                            let cleaned = sanitize_debug_log_line(raw_text);
                            tracing::debug!(
                                engine = slot.engine.as_str(),
                                "filtered ACP startupInfo banner chunk ({} chars): {}",
                                cleaned.chars().count(),
                                truncate_inline(&cleaned, 120)
                            );
                        }
                        return;
                    }
                    StartupInfoFilter::StrippedPrefix(remainder) => {
                        tracing::debug!(
                            engine = slot.engine.as_str(),
                            "stripped leading ACP startupInfo banner prefix"
                        );
                        *raw_text = remainder;
                    }
                    StartupInfoFilter::PassThrough => {}
                }
            }
            if !has_active_turn {
                if tracing::enabled!(tracing::Level::DEBUG) {
                    let cleaned = sanitize_debug_log_line(raw_text);
                    if !cleaned.is_empty() {
                        tracing::debug!(
                            engine = slot.engine.as_str(),
                            "dropping off-turn ACP TextDelta without active prompt turn: {}",
                            truncate_inline(&cleaned, 120)
                        );
                    }
                }
                return;
            }
        }
        ParsedSessionUpdate::ThoughtDelta(raw_thought) => {
            if !has_active_turn {
                if tracing::enabled!(tracing::Level::DEBUG) {
                    let cleaned = sanitize_debug_log_line(raw_thought);
                    if !cleaned.is_empty() {
                        tracing::debug!(
                            engine = slot.engine.as_str(),
                            "dropping off-turn ACP ThoughtDelta without active prompt turn: {}",
                            truncate_inline(&cleaned, 120)
                        );
                    }
                }
                return;
            }
            if !raw_thought.is_empty() {
                slot.clear_pending_startup_info();
            }
        }
        ParsedSessionUpdate::ToolCall { .. } => {
            if has_active_turn {
                slot.clear_pending_startup_info();
            }
        }
        _ => {}
    }

    // Advance SteerReadTracker and running tool counter on live model activity.
    match &parsed {
        ParsedSessionUpdate::TextDelta(chunk) if !chunk.is_empty() => {
            let became_read = slot
                .steer_tracker
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .mark_read_on_model_activity();
            for (msg_id, preview) in became_read {
                slot.emit_steer_status(msg_id, SteerStatusPhase::Read, preview);
            }
        }
        ParsedSessionUpdate::ThoughtDelta(chunk) if !chunk.is_empty() => {
            let became_read = slot
                .steer_tracker
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .mark_read_on_model_activity();
            for (msg_id, preview) in became_read {
                slot.emit_steer_status(msg_id, SteerStatusPhase::Read, preview);
            }
        }
        ParsedSessionUpdate::ToolCall { .. } => {
            let became_read = slot
                .steer_tracker
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .mark_read_on_model_activity();
            for (msg_id, preview) in became_read {
                slot.emit_steer_status(msg_id, SteerStatusPhase::Read, preview);
            }
        }
        ParsedSessionUpdate::ToolResult { .. } => {}
        _ => {}
    }

    handle_session_update(
        parsed,
        &slot.session_id,
        &slot.thread_id,
        slot.engine,
        &slot.active_turn,
        &slot.delta_batcher,
        &slot.events,
    )
    .await;
}

fn extract_prompt_fallback_text(result: &Value) -> Option<String> {
    if let Some(text) = result.get("text").and_then(Value::as_str) {
        if !text.trim().is_empty() {
            return Some(text.to_string());
        }
    }
    if let Some(content) = result.get("content") {
        if let Some(text) = content.as_str() {
            if !text.trim().is_empty() {
                return Some(text.to_string());
            }
        }
        if let Some(arr) = content.as_array() {
            let joined: String = arr
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            if !joined.trim().is_empty() {
                return Some(joined);
            }
        }
    }
    None
}

/// Resolve total input token pool (uncached + cached read + cached write) from `ParsedUsage`.
///
/// Disambiguates:
/// - **Exclusive `input_tokens`** (e.g. AGY `agy acp`, Anthropic Messages API), where
///   `input_tokens` counts only uncached input and `total_tokens ≈ input + output + cached_read + cached_write`;
/// - **Inclusive `input_tokens`** (e.g. OpenAI / Codex / normalized ACP adapters), where
///   `input_tokens` already includes cached tokens and `total_tokens ≈ input + output`.
pub fn resolve_total_input_tokens(usage: &ParsedUsage) -> Option<u64> {
    let input = usage.input_tokens?;
    let cached_read = usage.cached_read_tokens.unwrap_or(0);
    let cached_write = usage.cached_write_tokens.unwrap_or(0);
    let cached_total = cached_read.saturating_add(cached_write);

    if cached_total == 0 {
        return Some(input);
    }

    // 1. Definite exclusive semantics: cached tokens alone exceed reported `input_tokens`
    //    (also handles 100% cache hit where `input == 0 && cached_read > 0`).
    if cached_total > input {
        return Some(input.saturating_add(cached_total));
    }

    // 2. When `total_tokens` is reported, compare inclusive vs exclusive arithmetic invariants.
    //    Guard against unrelated/cumulative `total_tokens` by requiring the exclusive sum to fit
    //    both within 25% of `cached_total` and within 5% of `total_tokens`.
    if let Some(total) = usage.total_tokens {
        let output = usage.output_tokens.unwrap_or(0);
        let thought = usage.thought_tokens.unwrap_or(0);

        let inc_a = input.saturating_add(output);
        let inc_b = inc_a.saturating_add(thought);
        let inc_err = total.abs_diff(inc_a).min(total.abs_diff(inc_b));

        let exc_a = inc_a.saturating_add(cached_total);
        let exc_b = exc_a.saturating_add(thought);
        let exc_err = total.abs_diff(exc_a).min(total.abs_diff(exc_b));

        if exc_err < inc_err
            && exc_err <= cached_total / 4
            && u128::from(exc_err) * 20 <= u128::from(total.max(1))
        {
            return Some(input.saturating_add(cached_total));
        }
    }

    // 3. Default to inclusive when `cached_total <= input` and `total_tokens` doesn't indicate exclusive.
    Some(input)
}

pub fn compute_cache_hit_rate(
    input_tokens: Option<u64>,
    cached_read_tokens: Option<u64>,
) -> Option<f64> {
    let (Some(input), Some(cached_read)) = (input_tokens, cached_read_tokens) else {
        return None;
    };
    let denom = if cached_read > input {
        input.saturating_add(cached_read)
    } else {
        input
    };
    if denom == 0 {
        return None;
    }
    let pct = ((cached_read as f64 / denom as f64) * 100.0).clamp(0.0, 100.0);
    Some((pct * 10.0).round() / 10.0)
}

pub fn compute_cache_hit_rate_for_usage(usage: &ParsedUsage) -> Option<f64> {
    let cached_read = usage.cached_read_tokens?;
    let denom = resolve_total_input_tokens(usage)?;
    if denom == 0 {
        return None;
    }
    let pct = ((cached_read as f64 / denom as f64) * 100.0).clamp(0.0, 100.0);
    Some((pct * 10.0).round() / 10.0)
}

pub fn compute_turn_metrics(
    started_at: Instant,
    first_token_at: Option<Instant>,
    last_token_at: Option<Instant>,
    finished_at: Instant,
    usage: &ParsedUsage,
    model: Option<String>,
    effort: Option<String>,
) -> TurnMetrics {
    let duration_ms = finished_at.saturating_duration_since(started_at).as_millis() as u64;
    let ttft_ms =
        first_token_at.map(|ft| ft.saturating_duration_since(started_at).as_millis() as u64);

    let tps = usage.output_tokens.filter(|&n| n > 0).map(|out_tokens| {
        let gen_secs = match (first_token_at, last_token_at) {
            (Some(ft), Some(lt))
                if lt.saturating_duration_since(ft) >= Duration::from_millis(100) =>
            {
                lt.saturating_duration_since(ft).as_secs_f64()
            }
            (Some(ft), _)
                if finished_at.saturating_duration_since(ft) >= Duration::from_millis(100) =>
            {
                finished_at.saturating_duration_since(ft).as_secs_f64()
            }
            _ => (duration_ms.max(100) as f64) / 1000.0,
        };
        let raw = out_tokens as f64 / gen_secs.max(0.1);
        (raw * 10.0).round() / 10.0
    });

    let cache_hit_rate = compute_cache_hit_rate_for_usage(usage);

    TurnMetrics {
        ttft_ms,
        duration_ms: Some(duration_ms),
        tps,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cached_read_tokens: usage.cached_read_tokens,
        cached_write_tokens: usage.cached_write_tokens,
        thought_tokens: usage.thought_tokens,
        total_tokens: usage.total_tokens,
        cache_hit_rate,
        context_used: usage.context_used,
        context_size: usage.context_size,
        model,
        effort,
    }
}

async fn handle_session_update(
    parsed: ParsedSessionUpdate,
    session_id: &str,
    thread_id: &str,
    engine: EngineId,
    active_turn: &Arc<RwLock<Option<TurnCollector>>>,
    delta_batcher: &AsyncChunkBatcher,
    events: &Arc<dyn EventSink>,
) {
    if matches!(
        parsed,
        ParsedSessionUpdate::UserMessageDelta(_)
            | ParsedSessionUpdate::AvailableCommands(_)
            | ParsedSessionUpdate::Plan(_)
    ) {
        return;
    }
    let (
        author,
        prepended_text_sep,
        sanitized_text_delta,
        had_collector,
        suppress_session_update,
        redacted_tool_update,
    ) = {
        let mut turn = active_turn.write().await;
        if let Some(collector) = turn.as_mut() {
            let mut sep: Option<&'static str> = None;
            let mut safe_delta: Option<String> = None;
            let mut suppress_update = false;
            let mut redacted_tool: Option<(String, Option<String>)> = None;
            match &parsed {
                ParsedSessionUpdate::TextDelta(chunk) => {
                    if !chunk.is_empty() {
                        let now = Instant::now();
                        if collector.first_token_at.is_none() {
                            collector.first_token_at = Some(now);
                        }
                        collector.last_token_at = Some(now);
                    }
                    let clean = collector.sanitizer.push(chunk);
                    if !clean.is_empty() {
                        if collector.needs_paragraph_break && !clean.trim().is_empty() {
                            if !collector.text.trim().is_empty() {
                                if !clean.starts_with('\n') {
                                    if !collector.text.ends_with('\n') {
                                        sep = Some("\n\n");
                                    } else if !collector.text.ends_with("\n\n") {
                                        sep = Some("\n");
                                    }
                                } else if !clean.starts_with("\n\n")
                                    && !collector.text.ends_with('\n')
                                {
                                    // `clean` carries a single deferred `\n` from before the tool call;
                                    // add one more `\n` so the paragraph break stays a full `\n\n`.
                                    sep = Some("\n");
                                }
                            }
                            collector.needs_paragraph_break = false;
                        }
                        if let Some(s) = sep {
                            collector.text.push_str(s);
                        }
                        collector.text.push_str(&clean);
                        if !clean.trim().is_empty() {
                            if collector.thought_started_at.is_some()
                                && collector.thought_ended_at.is_none()
                            {
                                collector.thought_ended_at = Some(Instant::now());
                            }
                            collector.active_tool_name = None;
                            collector.progress_version = collector.progress_version.wrapping_add(1);
                        }
                        safe_delta = Some(clean);
                    }
                }
                ParsedSessionUpdate::ThoughtDelta(chunk) => {
                    collector.thought.push_str(chunk);
                    if !chunk.trim().is_empty() {
                        collector.progress_version = collector.progress_version.wrapping_add(1);
                    }
                    if !chunk.is_empty() {
                        let now = Instant::now();
                        if collector.first_token_at.is_none() {
                            collector.first_token_at = Some(now);
                        }
                        collector.last_token_at = Some(now);
                        if collector.thought_started_at.is_none() {
                            collector.thought_started_at = Some(now);
                        }
                        collector.thought_ended_at = None;
                    }
                }
                ParsedSessionUpdate::ToolCall {
                    tool_call_id,
                    tool_name,
                    status,
                    text,
                    ..
                } => {
                    if collector.thought_started_at.is_some()
                        && collector.thought_ended_at.is_none()
                    {
                        collector.thought_ended_at = Some(Instant::now());
                    }
                    if !collector.text.trim().is_empty() {
                        collector.needs_paragraph_break = true;
                    }
                    let tc_id = tool_call_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let is_ignored_meta = is_meta_progress_tool_name(tool_name)
                        || tc_id.is_some_and(|id| collector.ignored_meta_tool_call_ids.contains(id));
                    if is_ignored_meta {
                        if let Some(id) = tc_id {
                            if collector.ignored_meta_tool_call_ids.len() < 256 {
                                collector.ignored_meta_tool_call_ids.insert(id.to_string());
                            }
                        }
                        if !is_meta_progress_tool_name(tool_name) {
                            suppress_update = true;
                        }
                    } else {
                        let existing_idx = tc_id.and_then(|id| {
                            collector.tool_calls.iter().rposition(|c| c.id == id)
                        });
                        if existing_idx.is_none() {
                            collector.total_tool_calls =
                                collector.total_tool_calls.saturating_add(1);
                        }
                        let safe_tool_name = security::redact_secrets(tool_name).redacted_text;
                        collector.active_tool_name = Some(safe_tool_name.clone());
                        collector.progress_version = collector.progress_version.wrapping_add(1);
                        let now_hms = chrono::Local::now().format("%H:%M:%S").to_string();
                        // Redact secrets BEFORE truncation so tokens spanning the truncation
                        // boundary never escape `redact_secrets` with a raw prefix intact.
                        let safe_target = text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && *s != tool_name.as_str())
                            .map(|raw| security::redact_secrets(raw).redacted_text)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty() && *s != safe_tool_name);
                        let truncated_target =
                            safe_target.as_deref().map(|t| truncate_inline(t, 160));
                        redacted_tool = Some((safe_tool_name.clone(), truncated_target.clone()));
                        let event_text = match safe_target.as_deref() {
                            Some(t) => format!("{safe_tool_name}: {t}"),
                            None => safe_tool_name.clone(),
                        };
                        if collector.recent_tool_events.len() >= MAX_RECENT_LIVE_TOOL_EVENTS {
                            collector.recent_tool_events.pop_front();
                        }
                        collector.recent_tool_events.push_back(AcpLiveTurnToolEvent {
                            kind: "tool_call".to_string(),
                            tool_name: Some(safe_tool_name.clone()),
                            text: truncate_inline(&event_text, 180),
                            time: now_hms.clone(),
                        });
                        if let Some(idx) = existing_idx {
                            let call = &mut collector.tool_calls[idx];
                            if (call.tool_name == "tool"
                                || tc_id.is_some_and(|id| call.tool_name == id))
                                && safe_tool_name != "tool"
                                && tc_id != Some(safe_tool_name.as_str())
                            {
                                call.tool_name = safe_tool_name;
                            }
                            if let Some(t) = truncated_target {
                                call.target = Some(t);
                            }
                            call.time = Some(now_hms);
                        } else if collector.tool_calls.len() < MAX_COLLECTED_TOOL_LOGS {
                            collector.tool_calls.push(ToolCallSummary {
                                id: tc_id
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("tc-{}", collector.total_tool_calls)),
                                tool_name: safe_tool_name,
                                target: truncated_target,
                                status: "running".to_string(),
                                summary: None,
                                duration_ms: None,
                                time: Some(now_hms),
                            });
                        }
                    }
                    if collector.tool_logs.len() < MAX_COLLECTED_TOOL_LOGS {
                        let status_part = status
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| format!(" ({s})"))
                            .unwrap_or_default();
                        let text_part = text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| format!(": {s}"))
                            .unwrap_or_default();
                        collector
                            .tool_logs
                            .push(format!("[tool_call] {tool_name}{status_part}{text_part}"));
                    }
                }
                ParsedSessionUpdate::ToolResult {
                    tool_call_id,
                    tool_name,
                    status,
                    text,
                    ..
                } => {
                    if !collector.text.trim().is_empty() {
                        collector.needs_paragraph_break = true;
                    }
                    let tc_id = tool_call_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let is_ignored_meta = is_meta_progress_tool_name(tool_name)
                        || tc_id.is_some_and(|id| collector.ignored_meta_tool_call_ids.contains(id));
                    if is_ignored_meta {
                        if let Some(id) = tc_id {
                            if collector.ignored_meta_tool_call_ids.len() < 256 {
                                collector.ignored_meta_tool_call_ids.insert(id.to_string());
                            }
                        }
                        if !is_meta_progress_tool_name(tool_name) {
                            suppress_update = true;
                        }
                    } else {
                        let safe_tool_name = security::redact_secrets(tool_name).redacted_text;
                        collector.active_tool_name = None;
                        collector.progress_version = collector.progress_version.wrapping_add(1);
                        let now_hms = chrono::Local::now().format("%H:%M:%S").to_string();
                        // Redact secrets BEFORE truncation so boundary secrets never escape.
                        let summary_opt = text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|raw| security::redact_secrets(raw).redacted_text)
                            .and_then(|safe| {
                                let trimmed = safe.trim();
                                (!trimmed.is_empty()).then(|| truncate_inline(trimmed, 140))
                            });
                        redacted_tool = Some((safe_tool_name.clone(), summary_opt.clone()));
                        let event_text = match summary_opt.as_deref() {
                            Some(t) => format!("{safe_tool_name} → {t}"),
                            None => format!("{safe_tool_name} 完成"),
                        };
                        if collector.recent_tool_events.len() >= MAX_RECENT_LIVE_TOOL_EVENTS {
                            collector.recent_tool_events.pop_front();
                        }
                        collector.recent_tool_events.push_back(AcpLiveTurnToolEvent {
                            kind: "tool_result".to_string(),
                            tool_name: Some(safe_tool_name.clone()),
                            text: event_text,
                            time: now_hms.clone(),
                        });
                        let settled_status = if status.as_deref().is_some_and(|s| {
                            matches!(
                                s.trim().to_ascii_lowercase().as_str(),
                                "error"
                                    | "failed"
                                    | "rejected"
                                    | "denied"
                                    | "cancelled"
                                    | "canceled"
                                    | "aborted"
                                    | "interrupted"
                                    | "timed_out"
                                    | "timeout"
                            )
                        }) {
                            "error"
                        } else {
                            "done"
                        };
                        let mut matched = false;
                        if let Some(id) = tc_id {
                            if let Some(call) =
                                collector.tool_calls.iter_mut().rev().find(|c| c.id == id)
                            {
                                if (call.tool_name == "tool" || call.tool_name == id)
                                    && safe_tool_name != "tool"
                                    && safe_tool_name != id
                                {
                                    call.tool_name = safe_tool_name.clone();
                                }
                                call.status = settled_status.to_string();
                                if summary_opt.is_some() {
                                    call.summary = summary_opt.clone();
                                }
                                call.time = Some(now_hms.clone());
                                matched = true;
                            }
                        }
                        if !matched {
                            for call in collector.tool_calls.iter_mut().rev() {
                                if call.tool_name == safe_tool_name && call.status == "running" {
                                    call.status = settled_status.to_string();
                                    if summary_opt.is_some() {
                                        call.summary = summary_opt.clone();
                                    }
                                    call.time = Some(now_hms.clone());
                                    matched = true;
                                    break;
                                }
                            }
                        }
                        if !matched && collector.tool_calls.len() < MAX_COLLECTED_TOOL_LOGS {
                            collector.tool_calls.push(ToolCallSummary {
                                id: tc_id
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("tc-r-{}", collector.tool_calls.len() + 1)),
                                tool_name: safe_tool_name,
                                target: None,
                                status: settled_status.to_string(),
                                summary: summary_opt,
                                duration_ms: None,
                                time: Some(now_hms),
                            });
                        }
                    }
                    if collector.tool_logs.len() < MAX_COLLECTED_TOOL_LOGS {
                        let status_part = status
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| format!(" ({s})"))
                            .unwrap_or_default();
                        let text_part = text
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| format!(": {s}"))
                            .unwrap_or_default();
                        collector
                            .tool_logs
                            .push(format!("[tool_result] {tool_name}{status_part}{text_part}"));
                    }
                }
                ParsedSessionUpdate::UsageUpdate(usage) => {
                    collector.usage.merge_from(usage);
                }
                _ => {}
            }
            (
                collector.author.clone(),
                sep,
                safe_delta,
                true,
                suppress_update,
                redacted_tool,
            )
        } else {
            (None, None, None, false, false, None)
        }
    };

    // Coalesce high-frequency streaming text/thought deltas over a 16ms window while preserving
    // strict FIFO ordering whenever switching streams or before tool/status/usage events.
    match parsed {
        ParsedSessionUpdate::TextDelta(_) => {
            if !had_collector {
                return;
            }
            let Some(emit_text) = sanitized_text_delta else {
                return;
            };
            delta_batcher.flush_key("thought");
            if let Some(sep) = prepended_text_sep {
                delta_batcher.push("text", sep);
            }
            delta_batcher.push("text", &emit_text);
            return;
        }
        ParsedSessionUpdate::ThoughtDelta(text) => {
            if !had_collector {
                return;
            }
            delta_batcher.flush_key("text");
            delta_batcher.push("thought", &text);
            return;
        }
        _ => {
            delta_batcher.flush_all();
        }
    }

    let mut extra_tool_activity: Option<Value> = None;

    let event = match parsed {
        ParsedSessionUpdate::UserMessageDelta(_)
        | ParsedSessionUpdate::AvailableCommands(_)
        | ParsedSessionUpdate::Plan(_)
        | ParsedSessionUpdate::TextDelta(_)
        | ParsedSessionUpdate::ThoughtDelta(_) => return,
        ParsedSessionUpdate::ToolCall {
            tool_call_id,
            tool_name,
            status,
            text,
            raw_input,
            raw_output,
            auto_review,
        } => {
            if is_orchestration_tool_name(&tool_name)
                || raw_input.is_some()
                || raw_output.is_some()
                || auto_review.is_some()
            {
                extra_tool_activity = Some(json!({
                    "sessionId": session_id,
                    "threadId": thread_id,
                    "engine": engine,
                    "kind": "tool_call",
                    "toolCallId": tool_call_id,
                    "toolName": tool_name,
                    "status": status,
                    "text": text,
                    "rawInput": raw_input,
                    "rawOutput": raw_output,
                    "autoReview": auto_review,
                }));
            }
            if suppress_session_update {
                if let Some(activity) = extra_tool_activity {
                    events.emit_json("acp:tool_activity", activity);
                }
                return;
            }
            let (emit_tool_name, emit_text) = match redacted_tool_update {
                Some((safe_name, safe_txt)) => (safe_name, safe_txt),
                None => (
                    security::redact_secrets(&tool_name).redacted_text,
                    text.map(|t| security::redact_secrets(&t).redacted_text),
                ),
            };
            AcpSessionUpdateEvent {
                session_id: session_id.to_string(),
                thread_id: thread_id.to_string(),
                engine,
                kind: "tool_call".to_string(),
                text: emit_text,
                tool_name: Some(emit_tool_name),
                status,
                author,
                metrics: None,
            }
        }
        ParsedSessionUpdate::ToolResult {
            tool_call_id,
            tool_name,
            status,
            text,
            raw_input,
            raw_output,
            auto_review,
        } => {
            if is_orchestration_tool_name(&tool_name)
                || raw_input.is_some()
                || raw_output.is_some()
                || auto_review.is_some()
            {
                extra_tool_activity = Some(json!({
                    "sessionId": session_id,
                    "threadId": thread_id,
                    "engine": engine,
                    "kind": "tool_result",
                    "toolCallId": tool_call_id,
                    "toolName": tool_name,
                    "status": status,
                    "text": text,
                    "rawInput": raw_input,
                    "rawOutput": raw_output,
                    "autoReview": auto_review,
                }));
            }
            if suppress_session_update {
                if let Some(activity) = extra_tool_activity {
                    events.emit_json("acp:tool_activity", activity);
                }
                return;
            }
            let (emit_tool_name, emit_text) = match redacted_tool_update {
                Some((safe_name, safe_txt)) => (safe_name, safe_txt),
                None => (
                    security::redact_secrets(&tool_name).redacted_text,
                    text.map(|t| security::redact_secrets(&t).redacted_text),
                ),
            };
            AcpSessionUpdateEvent {
                session_id: session_id.to_string(),
                thread_id: thread_id.to_string(),
                engine,
                kind: "tool_result".to_string(),
                text: emit_text,
                tool_name: Some(emit_tool_name),
                status,
                author,
                metrics: None,
            }
        }
        ParsedSessionUpdate::UsageUpdate(usage) => {
            let cache_hit_rate = compute_cache_hit_rate_for_usage(&usage);
            AcpSessionUpdateEvent {
                session_id: session_id.to_string(),
                thread_id: thread_id.to_string(),
                engine,
                kind: "usage".to_string(),
                text: None,
                tool_name: None,
                status: None,
                author,
                metrics: Some(TurnMetrics {
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cached_read_tokens: usage.cached_read_tokens,
                    cached_write_tokens: usage.cached_write_tokens,
                    thought_tokens: usage.thought_tokens,
                    total_tokens: usage.total_tokens,
                    cache_hit_rate,
                    context_used: usage.context_used,
                    context_size: usage.context_size,
                    ..Default::default()
                }),
            }
        }
        ParsedSessionUpdate::Status(status) => {
            if let Some(focus) = status.strip_prefix("focus:") {
                let clean = focus.trim().to_string();
                AcpSessionUpdateEvent {
                    session_id: session_id.to_string(),
                    thread_id: thread_id.to_string(),
                    engine,
                    kind: "status".to_string(),
                    text: Some(clean),
                    tool_name: None,
                    status: Some("focus".to_string()),
                    author,
                    metrics: None,
                }
            } else {
                AcpSessionUpdateEvent {
                    session_id: session_id.to_string(),
                    thread_id: thread_id.to_string(),
                    engine,
                    kind: "status".to_string(),
                    text: Some(status.clone()),
                    tool_name: None,
                    status: Some(status),
                    author,
                    metrics: None,
                }
            }
        }
    };

    events.emit_json(
        "acp:session_update",
        serde_json::to_value(event).unwrap_or(Value::Null),
    );
    if let Some(activity) = extra_tool_activity {
        events.emit_json("acp:tool_activity", activity);
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_reverse_request(
    id: Value,
    method: &str,
    params: Value,
    session_id: &str,
    thread_id: &str,
    engine: EngineId,
    cwd: &str,
    policy_ctx: &SessionPolicyContext,
    store: &Arc<dyn StoreApi>,
    events: &Arc<dyn EventSink>,
    pending_permissions: &Arc<RwLock<HashMap<String, PendingPermission>>>,
) -> Value {
    match method {
        "session/request_permission" => {
            let parsed = protocol::parse_permission_request(&params);
            let cache = PolicyRuntimeCache::global();

            // Track N: 4-level risk classification + cached per-repo sandbox/hard-guard policy + async audit log.
            let risk_assess = security::classify_tool_call(&parsed.tool_name, &parsed.command_text);
            let data_dir_opt = policy_ctx.data_dir.as_deref();
            let repo_candidates = &policy_ctx.repo_candidates;
            let primary_repo_id = &policy_ctx.primary_repo_id;
            let sandbox_policy = cache.effective_sandbox_policy(data_dir_opt, repo_candidates);
            let hard_blocked_destructive = security::should_hard_block_destructive(
                &risk_assess,
                sandbox_policy.hard_block_destructive_in_full_access,
            );
            let audit_summary = if parsed.command_text.trim().is_empty() {
                parsed.title.clone()
            } else {
                format!("{}: {}", parsed.title, parsed.command_text)
            };

            // 1. Evaluate cached SQLite permission rules FIRST (deny always overrides allow,
            //    even when permission_mode is AutoEdits or FullAccess).
            if let Some(data_dir) = data_dir_opt {
                let rule_decision = cache.evaluate_permission_rules(
                    data_dir,
                    repo_candidates,
                    &parsed.tool_name,
                    &parsed.command_text,
                );
                if rule_decision.as_deref() == Some("deny") {
                    enqueue_permission_audit(
                        Some(data_dir),
                        RecordToolAuditInput {
                            id: None,
                            thread_id: thread_id.to_string(),
                            repo_id: primary_repo_id.clone(),
                            engine: engine.as_str().to_string(),
                            tool_name: parsed.tool_name.clone(),
                            risk_level: risk_assess.level.as_str().to_string(),
                            decision: "denied".to_string(),
                            decision_source: "rule".to_string(),
                            summary: audit_summary.clone(),
                            sandboxed: sandbox_policy.enabled,
                            created_at: None,
                        },
                    );
                    let reject_option = protocol::pick_auto_reject_option(&parsed.options)
                        .unwrap_or_else(|| "cancelled".to_string());
                    events.emit_json(
                        "acp:session_update",
                        serde_json::to_value(AcpSessionUpdateEvent {
                            session_id: session_id.to_string(),
                            thread_id: thread_id.to_string(),
                            engine,
                            kind: "status".to_string(),
                            text: Some(format!("已按权限规则拒绝：{}", parsed.title)),
                            tool_name: Some(parsed.title.clone()),
                            status: Some("rule_denied".to_string()),
                            author: None,
                            metrics: None,
                        })
                        .unwrap_or(Value::Null),
                    );
                    return protocol::build_response(
                        id,
                        protocol::build_permission_response(&reject_option),
                    );
                }

                // 1b. Execute matching `PreToolUse` lifecycle hooks BEFORE any allow rule,
                //     auto-approve mode, or manual approval prompt (zero spawns/SQLite when 0 hooks).
                let hook_input_preview = if parsed.command_text.trim().is_empty() {
                    Some(parsed.title.clone())
                } else {
                    Some(parsed.command_text.clone())
                };
                let hook_ctx = crate::acp::hooks_runner::HookExecutionContext {
                    data_dir: data_dir.to_path_buf(),
                    thread_id: thread_id.to_string(),
                    repo_id: policy_ctx.canonical_hook_repo_id.clone(),
                    repo_path: policy_ctx.cwd_path.clone(),
                    event: "PreToolUse".to_string(),
                    tool_name: Some(parsed.tool_name.clone()),
                    tool_input_preview: hook_input_preview,
                };
                let hook_outcome = crate::acp::hooks_runner::execute_lifecycle_hooks(
                    &hook_ctx,
                    Some(events.as_ref()),
                )
                .await;
                if hook_outcome.blocked {
                    let block_reason = hook_outcome
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let hook_audit_summary = match block_reason {
                        Some(reason) => format!("{audit_summary} [PreToolUse blocked: {reason}]"),
                        None => format!("{audit_summary} [PreToolUse blocked]"),
                    };
                    enqueue_permission_audit(
                        Some(data_dir),
                        RecordToolAuditInput {
                            id: None,
                            thread_id: thread_id.to_string(),
                            repo_id: primary_repo_id.clone(),
                            engine: engine.as_str().to_string(),
                            tool_name: parsed.tool_name.clone(),
                            risk_level: risk_assess.level.as_str().to_string(),
                            decision: "denied".to_string(),
                            decision_source: "lifecycle_hook".to_string(),
                            summary: hook_audit_summary,
                            sandboxed: sandbox_policy.enabled,
                            created_at: None,
                        },
                    );
                    let reject_option = protocol::pick_auto_reject_option(&parsed.options)
                        .unwrap_or_else(|| "cancelled".to_string());
                    let status_text = match block_reason {
                        Some(reason) => {
                            format!("已由生命周期钩子拦截：{}（{reason}）", parsed.title)
                        }
                        None => format!("已由生命周期钩子拦截：{}", parsed.title),
                    };
                    events.emit_json(
                        "acp:session_update",
                        serde_json::to_value(AcpSessionUpdateEvent {
                            session_id: session_id.to_string(),
                            thread_id: thread_id.to_string(),
                            engine,
                            kind: "status".to_string(),
                            text: Some(status_text),
                            tool_name: Some(parsed.title.clone()),
                            status: Some("hook_blocked".to_string()),
                            author: None,
                            metrics: None,
                        })
                        .unwrap_or(Value::Null),
                    );
                    return protocol::build_response(
                        id,
                        protocol::build_permission_response(&reject_option),
                    );
                }

                if rule_decision.as_deref() == Some("allow") {
                    if let Some(allow_option) = protocol::pick_auto_allow_option(&parsed.options) {
                        enqueue_permission_audit(
                            Some(data_dir),
                            RecordToolAuditInput {
                                id: None,
                                thread_id: thread_id.to_string(),
                                repo_id: primary_repo_id.clone(),
                                engine: engine.as_str().to_string(),
                                tool_name: parsed.tool_name.clone(),
                                risk_level: risk_assess.level.as_str().to_string(),
                                decision: "allowed".to_string(),
                                decision_source: "rule".to_string(),
                                summary: audit_summary.clone(),
                                sandboxed: sandbox_policy.enabled,
                                created_at: None,
                            },
                        );
                        events.emit_json(
                            "acp:session_update",
                            serde_json::to_value(AcpSessionUpdateEvent {
                                session_id: session_id.to_string(),
                                thread_id: thread_id.to_string(),
                                engine,
                                kind: "status".to_string(),
                                text: Some(format!("已按权限规则放行：{}", parsed.title)),
                                tool_name: Some(parsed.title.clone()),
                                status: Some("auto_approved".to_string()),
                                author: None,
                                metrics: None,
                            })
                            .unwrap_or(Value::Null),
                        );
                        return protocol::build_response(
                            id,
                            protocol::build_permission_response(&allow_option),
                        );
                    }
                }
            }

            let perm_mode = cache.effective_permission_mode(data_dir_opt, store);

            let is_destructive = parsed.is_destructive
                || risk_assess.level == CommandRiskLevel::DestructiveOrPrivilege
                || risk_assess.requires_hard_confirmation;

            // Enforce Track N destructive hard-guard EVEN in FullAccess / AutoEdits modes.
            let should_auto_approve = if hard_blocked_destructive {
                false
            } else {
                match perm_mode {
                    PermissionMode::FullAccess => true,
                    PermissionMode::AutoEdits => !is_destructive,
                    PermissionMode::Supervised => false,
                }
            };

            if should_auto_approve {
                if let Some(option_id) = protocol::pick_auto_allow_option(&parsed.options) {
                    enqueue_permission_audit(
                        data_dir_opt,
                        RecordToolAuditInput {
                            id: None,
                            thread_id: thread_id.to_string(),
                            repo_id: primary_repo_id.clone(),
                            engine: engine.as_str().to_string(),
                            tool_name: parsed.tool_name.clone(),
                            risk_level: risk_assess.level.as_str().to_string(),
                            decision: "allowed".to_string(),
                            decision_source: "auto".to_string(),
                            summary: audit_summary.clone(),
                            sandboxed: sandbox_policy.enabled,
                            created_at: None,
                        },
                    );
                    events.emit_json(
                        "acp:session_update",
                        serde_json::to_value(AcpSessionUpdateEvent {
                            session_id: session_id.to_string(),
                            thread_id: thread_id.to_string(),
                            engine,
                            kind: "status".to_string(),
                            text: Some(format!("已自动确认：{}", parsed.title)),
                            tool_name: Some(parsed.title.clone()),
                            status: Some("auto_approved".to_string()),
                            author: None,
                            metrics: None,
                        })
                        .unwrap_or(Value::Null),
                    );
                    return protocol::build_response(
                        id,
                        protocol::build_permission_response(&option_id),
                    );
                }
            }

            let escalated_by_hard_guard = hard_blocked_destructive
                && matches!(
                    perm_mode,
                    PermissionMode::FullAccess | PermissionMode::AutoEdits
                );
            if escalated_by_hard_guard {
                enqueue_permission_audit(
                    data_dir_opt,
                    RecordToolAuditInput {
                        id: None,
                        thread_id: thread_id.to_string(),
                        repo_id: primary_repo_id.clone(),
                        engine: engine.as_str().to_string(),
                        tool_name: parsed.tool_name.clone(),
                        risk_level: risk_assess.level.as_str().to_string(),
                        decision: "prompted".to_string(),
                        decision_source: "hard_guard".to_string(),
                        summary: audit_summary.clone(),
                        sandboxed: sandbox_policy.enabled,
                        created_at: None,
                    },
                );
            }

            let request_id = format!("perm-{}", uuid::Uuid::new_v4());
            let (tx, rx) = oneshot::channel::<String>();
            pending_permissions.write().await.insert(
                request_id.clone(),
                PendingPermission {
                    session_id: session_id.to_string(),
                    tx,
                },
            );

            let safe_description = {
                let base = security::redact_secrets(&parsed.description).redacted_text;
                if escalated_by_hard_guard && !risk_assess.summary.trim().is_empty() {
                    if base.trim().is_empty() {
                        format!("[高危操作硬拦截] {}", risk_assess.summary)
                    } else {
                        format!("[高危操作硬拦截] {}\n{}", risk_assess.summary, base)
                    }
                } else {
                    base
                }
            };

            let options_for_audit = parsed.options.clone();
            events.emit_json(
                "acp:permission_request",
                serde_json::to_value(AcpPermissionRequestEvent {
                    request_id: request_id.clone(),
                    session_id: session_id.to_string(),
                    thread_id: thread_id.to_string(),
                    engine,
                    title: security::redact_secrets(&parsed.title).redacted_text,
                    description: safe_description,
                    options: parsed.options,
                })
                .unwrap_or(Value::Null),
            );

            let chosen = match tokio::time::timeout(Duration::from_secs(3600), rx).await {
                Ok(Ok(option_id)) => option_id,
                _ => {
                    pending_permissions.write().await.remove(&request_id);
                    "cancelled".to_string()
                }
            };
            events.on_permission_resolved(&request_id);

            let final_decision = classify_chosen_permission_outcome(&chosen, &options_for_audit);
            enqueue_permission_audit(
                data_dir_opt,
                RecordToolAuditInput {
                    id: None,
                    thread_id: thread_id.to_string(),
                    repo_id: primary_repo_id.clone(),
                    engine: engine.as_str().to_string(),
                    tool_name: parsed.tool_name,
                    risk_level: risk_assess.level.as_str().to_string(),
                    decision: final_decision.to_string(),
                    decision_source: "manual".to_string(),
                    summary: audit_summary,
                    sandboxed: sandbox_policy.enabled,
                    created_at: None,
                },
            );

            protocol::build_response(id, protocol::build_permission_response(&chosen))
        }
        "fs/read_text_file" => match handle_fs_read(cwd, &params).await {
            Ok(content) => protocol::build_response(id, json!({ "content": content })),
            Err(err) => protocol::build_error_response(id, -32000, err.to_string()),
        },
        "fs/write_text_file" => match handle_fs_write(cwd, &params).await {
            Ok(()) => protocol::build_response(id, json!({})),
            Err(err) => protocol::build_error_response(id, -32000, err.to_string()),
        },
        other => {
            protocol::build_error_response(id, -32601, format!("Method not supported: {other}"))
        }
    }
}

fn enqueue_permission_audit(data_dir: Option<&Path>, input: RecordToolAuditInput) {
    if let Some(dir) = data_dir {
        policy_cache::enqueue_tool_audit(dir.to_path_buf(), input);
    }
}

fn classify_chosen_permission_outcome(
    chosen_option_id: &str,
    options: &[crate::types::AcpPermissionOption],
) -> &'static str {
    let lower = chosen_option_id.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "cancelled" || lower == "canceled" {
        return "denied";
    }
    if let Some(opt) = options.iter().find(|o| o.id == chosen_option_id) {
        if let Some(kind) = opt.kind.as_deref() {
            let k = kind.to_ascii_lowercase();
            if k.contains("allow") {
                return "allowed";
            }
            if k.contains("reject") || k.contains("deny") {
                return "denied";
            }
        }
    }
    if lower.contains("reject") || lower.contains("deny") {
        "denied"
    } else {
        "allowed"
    }
}

/// Resolves `data_dir`, `repo_candidates`, `primary_repo_id`, `canonical_hook_repo_id`, and
/// `cwd_path` in ONE pass at session creation so tool-call hot paths do zero SQLite/FS reads.
fn resolve_session_policy_context(
    store: &Arc<dyn StoreApi>,
    thread_id: &str,
    cwd: &str,
) -> SessionPolicyContext {
    let data_dir =
        crate::acp::resolve_store_data_dir(store).filter(|d| d.join("keel.db").is_file());
    let repos = store.list_repos().unwrap_or_default();
    let thread = store.get_thread(thread_id).ok().flatten();

    let mut repo_candidates: Vec<String> = Vec::new();
    let mut push_unique = |val: &str| {
        let trimmed = val.trim();
        if !trimmed.is_empty()
            && !trimmed.eq_ignore_ascii_case("global")
            && !repo_candidates.iter().any(|c| c == trimmed)
        {
            repo_candidates.push(trimmed.to_string());
        }
    };

    let mut canonical_hook_repo_id: Option<String> = None;
    let mut hook_fallback: Option<String> = None;

    if let Some(ref t) = thread {
        let repo_key = t.repo.trim();
        if !repo_key.is_empty() && !repo_key.eq_ignore_ascii_case("global") {
            push_unique(repo_key);
            let is_free = repo_key.eq_ignore_ascii_case("free") || repo_key == "自由空间";
            if let Some(matched) = repos
                .iter()
                .find(|r| r.id == repo_key || r.name == repo_key)
            {
                push_unique(&matched.id);
                push_unique(&matched.name);
                if !is_free {
                    canonical_hook_repo_id = Some(matched.id.clone());
                }
            } else if !is_free {
                hook_fallback = Some(repo_key.to_string());
            }
        }
    }

    let trimmed_cwd = cwd.trim();
    let cwd_path = if trimmed_cwd.is_empty() {
        None
    } else {
        let canon_cwd = std::fs::canonicalize(trimmed_cwd)
            .unwrap_or_else(|_| PathBuf::from(trimmed_cwd));
        for repo in &repos {
            let repo_path = crate::workspace::path_guard::expand_tilde(&repo.path);
            let canon_repo = std::fs::canonicalize(&repo_path).unwrap_or(repo_path);
            if canon_cwd.starts_with(&canon_repo) {
                push_unique(&repo.id);
                push_unique(&repo.name);
                if canonical_hook_repo_id.is_none() {
                    canonical_hook_repo_id = Some(repo.id.clone());
                }
            }
        }
        Some(PathBuf::from(trimmed_cwd))
    };

    if canonical_hook_repo_id.is_none() {
        canonical_hook_repo_id = hook_fallback;
    }

    let primary_repo_id = repo_candidates.first().cloned().unwrap_or_default();

    SessionPolicyContext {
        data_dir,
        repo_candidates,
        primary_repo_id,
        canonical_hook_repo_id,
        cwd_path,
    }
}

fn validate_session_fs_path(
    cwd: &str,
    raw_path: &str,
    allow_missing_leaf: bool,
) -> Result<PathBuf> {
    let trimmed_cwd = cwd.trim();
    if trimmed_cwd.is_empty() {
        return Err(anyhow!(
            "access denied: ACP session has no workspace cwd configured"
        ));
    }
    let allowed_roots = [PathBuf::from(trimmed_cwd)];
    crate::workspace::path_guard::validate_workspace_path(
        &allowed_roots,
        raw_path,
        allow_missing_leaf,
    )
    .map_err(|e| anyhow!(e))
}

async fn handle_fs_read(cwd: &str, params: &Value) -> Result<String> {
    let raw_path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("fs/read_text_file missing 'path'"))?;
    let target = validate_session_fs_path(cwd, raw_path, false)?;
    let content = tokio::fs::read_to_string(&target)
        .await
        .with_context(|| format!("failed to read '{}'", target.display()))?;

    let start_line = params.get("line").and_then(Value::as_u64);
    let limit = params.get("limit").and_then(Value::as_u64);

    if start_line.is_none() && limit.is_none() {
        return Ok(content);
    }

    let skip = start_line.unwrap_or(1).saturating_sub(1) as usize;
    let lines: Vec<&str> = content.lines().collect();
    if skip >= lines.len() {
        return Ok(String::new());
    }
    let slice = match limit {
        Some(lim) => {
            let end = (skip + lim as usize).min(lines.len());
            &lines[skip..end]
        }
        None => &lines[skip..],
    };
    Ok(slice.join("\n"))
}

async fn handle_fs_write(cwd: &str, params: &Value) -> Result<()> {
    let raw_path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("fs/write_text_file missing 'path'"))?;
    let content = params
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("fs/write_text_file missing 'content'"))?;

    let target = validate_session_fs_path(cwd, raw_path, true)?;
    if target.is_dir() {
        return Err(anyhow!(
            "access denied: cannot overwrite directory '{}'",
            target.display()
        ));
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }
    tokio::fs::write(&target, content)
        .await
        .with_context(|| format!("failed to write '{}'", target.display()))?;
    Ok(())
}

async fn cancel_session_permissions(
    pending_permissions: &Arc<RwLock<HashMap<String, PendingPermission>>>,
    session_id: &str,
    events: &Arc<dyn EventSink>,
) {
    let mut map = pending_permissions.write().await;
    let keys: Vec<String> = map
        .iter()
        .filter(|(_, p)| p.session_id == session_id)
        .map(|(k, _)| k.clone())
        .collect();
    for key in keys {
        if let Some(pending) = map.remove(&key) {
            let _ = pending.tx.send("cancelled".to_string());
        }
    }
    events.on_session_permissions_cleared(session_id);
}

fn emit_session_closed(
    events: &Arc<dyn EventSink>,
    session_id: &str,
    thread_id: &str,
    engine: EngineId,
    reason: &str,
) {
    events.emit_json(
        "acp:session_closed",
        serde_json::to_value(AcpSessionClosedEvent {
            session_id: session_id.to_string(),
            thread_id: thread_id.to_string(),
            engine,
            reason: reason.to_string(),
        })
        .unwrap_or(Value::Null),
    );
}

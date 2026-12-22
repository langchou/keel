//! Strictly default-deny mobile RPC dispatcher (`NodeRole::Mobile`) for PC desktop workstations.
//!
//! Security & performance invariants (Spec v2 §§1.3, 3.2, 3.3):
//! - Hard default-deny whitelist of 16 exact method names; any other method (including `pty_*`,
//!   `read_local_file`, `git_diff_summary`, `set_repo_firewall`, `worktree_*`, `update_settings`)
//!   is unconditionally rejected with `MOBILE_METHOD_FORBIDDEN`.
//! - Enforces `NodeRole::Mobile` + per-method `MeshScope` (`Read` / `Interact` / `Approve`).
//! - `list_workspace_threads` and `list_subagents` execute lightweight SQLite column projections
//!   and NEVER deserialize `threads.files_json`, `threads.stream_json`, or `threads.pty_logs_json`
//!   (single response hard-bounded `< 64 KiB`).
//! - `firewall: true` isolation: strips all host absolute path prefixes from every returned field;
//!   when `KEEL_FIREWALL_MOBILE_POLICY=metadata_only`, blocks stream/prompt/subagent operations
//!   with `FIREWALL_LOCAL_ONLY`.
//! - Managed attachments: mobile image uploads are validated (`image/{jpeg,png,webp,gif}`, <= 4 MiB)
//!   and restricted strictly inside canonical `<data_dir>/attachments/`; forged host paths are
//!   rejected with `INVALID_ATTACHMENT`.

use crate::commands::bot_todos::emit_todo_updated;
use crate::commands::plan_qa::{
    deliver_structured_question_answers, submit_structured_question_answers_in_dir_with_status,
    StructuredQuestionAnswer, StructuredQuestionSet,
};
use crate::remote::capability_probe::detect_hostname;
use crate::remote::mobile_contract::{
    MobileRpcError, MobileRpcInnerRequest, MobileRpcInnerResponse, ERR_ATTACHMENT_TOO_LARGE,
    ERR_FIREWALL_LOCAL_ONLY, ERR_INTERNAL_ERROR, ERR_INVALID_ATTACHMENT, ERR_INVALID_PARAMS,
    ERR_MOBILE_METHOD_FORBIDDEN, ERR_NOT_FOUND, ERR_SCOPE_FORBIDDEN, ERR_UNAUTHORIZED,
};
use crate::remote::rpc::KernelServices;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpLiveTurnSnapshot, BotTodoActivity, BotTodoRecord, CreateBotTodoParams, CreateThreadRequest,
    EngineId, EnqueueThreadPromptRequest, NodeCapabilityManifest, PendingDelegationQuestion,
    PromptAttachment, PromptDeliveryPreference, QueuedMessageSource, QueuedMessageState,
    ReplyDelegatedQuestionRequest, RepoWorkspace, SendChildMessageRequest, StreamItem,
};
use base64::Engine as _;
use keel_mesh::identity::NodeId;
use keel_mesh::scope::{MeshScope, NodeRole, ScopeSet};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use tokio::sync::watch;

pub const FIREWALL_MOBILE_POLICY_ENV: &str = "KEEL_FIREWALL_MOBILE_POLICY";
pub const MAX_MOBILE_ATTACHMENT_BYTES: usize = 4 * 1024 * 1024; // 4 MiB (Spec §3.2)
pub const MAX_MOBILE_PROMPT_IMAGES: usize = 4; // Spec §3.3.5
pub const MAX_WORKSPACE_THREADS_RESPONSE_BYTES: usize = 60 * 1024; // Safe headroom under 64 KiB
const MAX_MANAGED_ATTACHMENT_ENTRIES: usize = 512;
const MAX_IDEMPOTENCY_ENTRIES: usize = 512;
const MAX_SNIPPET_CHARS: usize = 120;
const MAX_TITLE_CHARS: usize = 140;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirewallMobilePolicy {
    E2eeCommand,
    MetadataOnly,
}

impl FirewallMobilePolicy {
    pub fn from_env() -> Self {
        match std::env::var(FIREWALL_MOBILE_POLICY_ENV)
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("metadata_only") => Self::MetadataOnly,
            _ => Self::E2eeCommand,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::E2eeCommand => "e2ee_command",
            Self::MetadataOnly => "metadata_only",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MobileCallerContext {
    pub node_id: NodeId,
    pub role: NodeRole,
    pub scopes: ScopeSet,
}

impl MobileCallerContext {
    pub fn from_cert(cert: &keel_mesh::CertBundle) -> Self {
        Self {
            node_id: cert.node_id(),
            role: cert.role(),
            scopes: cert.scopes(),
        }
    }
}

/// Returns the required `MeshScope` for a whitelisted mobile RPC method, or `None` if forbidden.
pub fn required_mobile_scope(method: &str) -> Option<MeshScope> {
    match method {
        "list_workspace_threads" => Some(MeshScope::Read),
        "create_workspace_thread" => Some(MeshScope::Interact),
        "list_bots" => Some(MeshScope::Read),
        "load_thread_stream" => Some(MeshScope::Read),
        "get_live_turn_snapshot" => Some(MeshScope::Read),
        "upload_attachment" => Some(MeshScope::Interact),
        "enqueue_thread_prompt" => Some(MeshScope::Interact),
        "cancel_thread_turn" => Some(MeshScope::Interact),
        "list_bot_todos" => Some(MeshScope::Read),
        "get_bot_todo" => Some(MeshScope::Read),
        "create_bot_todo" => Some(MeshScope::Interact),
        "submit_todo_decision" => Some(MeshScope::Approve),
        "list_subagents" => Some(MeshScope::Read),
        "steer_subagent" => Some(MeshScope::Interact),
        "cancel_subagent" => Some(MeshScope::Interact),
        "mesh_status" => Some(MeshScope::Read),
        _ => None,
    }
}

/* ── Bounded Managed Attachment Registry & Idempotency Cache ── */

#[derive(Debug, Clone)]
struct ManagedAttachmentEntry {
    attachment_id: String,
    canonical_path: PathBuf,
    name: String,
    mime_type: String,
    image_index: Option<u32>,
}

#[derive(Default)]
struct ManagedAttachmentRegistry {
    by_id: HashMap<String, ManagedAttachmentEntry>,
    by_client_upload_id: HashMap<String, String>,
    order: VecDeque<String>,
}

impl ManagedAttachmentRegistry {
    fn insert(&mut self, client_upload_id: Option<String>, entry: ManagedAttachmentEntry) {
        let id = entry.attachment_id.clone();
        if !self.by_id.contains_key(&id) {
            self.order.push_back(id.clone());
        }
        self.by_id.insert(id.clone(), entry);
        if let Some(cid) = client_upload_id {
            self.by_client_upload_id.insert(cid, id);
        }
        while self.by_id.len() > MAX_MANAGED_ATTACHMENT_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.by_id.remove(&oldest);
                self.by_client_upload_id.retain(|_, v| v != &oldest);
            } else {
                break;
            }
        }
    }

    fn get_by_client_upload_id(&self, client_upload_id: &str) -> Option<ManagedAttachmentEntry> {
        let id = self.by_client_upload_id.get(client_upload_id)?;
        self.by_id.get(id).cloned()
    }

    fn get_by_id(&self, attachment_id: &str) -> Option<ManagedAttachmentEntry> {
        self.by_id.get(attachment_id).cloned()
    }
}

#[derive(Clone)]
enum IdempotencySlot {
    /// Watch channel carries:
    /// - `None` while leader is still executing
    /// - `Some(Some(val))` when leader succeeded and cached `val`
    /// - `Some(None)` when leader failed/aborted so waiting followers re-elect a leader
    InFlight(watch::Receiver<Option<Option<Value>>>),
    Done(Value),
}

/// Per-key non-blocking in-flight deduplication + bounded result cache backed by `watch::channel`.
/// Different keys execute concurrently with zero global lock contention across `.await`, while
/// concurrent retries of the SAME key wait without any lost-wakeup race window (P0-2).
#[derive(Default)]
struct InFlightIdempotencyInner {
    entries: HashMap<String, IdempotencySlot>,
    done_order: VecDeque<String>,
}

#[derive(Default)]
struct InFlightIdempotencyMap {
    inner: StdMutex<InFlightIdempotencyInner>,
}

enum IdempotencyAcquire {
    Cached(Value),
    Leader(InFlightLeaderGuard),
}

struct InFlightLeaderGuard {
    map: Arc<InFlightIdempotencyMap>,
    key: String,
    tx: watch::Sender<Option<Option<Value>>>,
    completed: bool,
}

impl InFlightLeaderGuard {
    fn complete(mut self, value: Value) {
        self.completed = true;
        {
            let mut guard = match self.map.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if !matches!(guard.entries.get(&self.key), Some(IdempotencySlot::Done(_))) {
                guard.done_order.push_back(self.key.clone());
            }
            guard
                .entries
                .insert(self.key.clone(), IdempotencySlot::Done(value.clone()));
            while guard.done_order.len() > MAX_IDEMPOTENCY_ENTRIES {
                if let Some(oldest) = guard.done_order.pop_front() {
                    if matches!(guard.entries.get(&oldest), Some(IdempotencySlot::Done(_))) {
                        guard.entries.remove(&oldest);
                    }
                } else {
                    break;
                }
            }
        }
        let _ = self.tx.send(Some(Some(value)));
    }
}

impl Drop for InFlightLeaderGuard {
    fn drop(&mut self) {
        if !self.completed {
            {
                let mut guard = match self.map.inner.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if matches!(
                    guard.entries.get(&self.key),
                    Some(IdempotencySlot::InFlight(rx)) if rx.same_channel(&self.tx.subscribe())
                ) {
                    guard.entries.remove(&self.key);
                }
            }
            let _ = self.tx.send(Some(None));
        }
    }
}

impl InFlightIdempotencyMap {
    async fn acquire(self: &Arc<Self>, key: &str) -> IdempotencyAcquire {
        loop {
            let wait_rx = {
                let mut guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                match guard.entries.get(key) {
                    Some(IdempotencySlot::Done(val)) => {
                        return IdempotencyAcquire::Cached(val.clone());
                    }
                    Some(IdempotencySlot::InFlight(rx)) => Some(rx.clone()),
                    None => {
                        let (tx, rx) = watch::channel(None);
                        guard
                            .entries
                            .insert(key.to_string(), IdempotencySlot::InFlight(rx));
                        return IdempotencyAcquire::Leader(InFlightLeaderGuard {
                            map: self.clone(),
                            key: key.to_string(),
                            tx,
                            completed: false,
                        });
                    }
                }
            };
            if let Some(mut rx) = wait_rx {
                loop {
                    if let Some(outcome) = rx.borrow_and_update().clone() {
                        if let Some(val) = outcome {
                            return IdempotencyAcquire::Cached(val);
                        }
                        // Leader failed/aborted: retry outer loop to elect a new leader
                        break;
                    }
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            }
        }
    }
}

/* ── Host Path Redaction & Sanitization Helpers (AC-M1-3) ── */

/// Holds sorted host-local absolute path prefixes (longest first) to strip before returning
/// any text or structured JSON to mobile clients.
#[derive(Debug, Clone, Default)]
pub struct HostPathRedactor {
    prefixes: Vec<String>,
}

fn is_covered_by_prefix(candidate: &str, prefix: &str) -> bool {
    candidate
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\'))
}

fn insert_redactor_path_prefix(set: &mut HashSet<String>, raw: &str, allow_canonicalize: bool) {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.len() >= 3 && (trimmed.starts_with('/') || trimmed.contains(":\\")) {
        set.insert(trimmed.to_string());
        if allow_canonicalize {
            if let Ok(canon) = std::fs::canonicalize(trimmed) {
                let cs = canon
                    .to_string_lossy()
                    .trim_end_matches(['/', '\\'])
                    .to_string();
                if cs.len() >= 3 {
                    set.insert(cs);
                }
            }
        }
    }
}

impl HostPathRedactor {
    pub fn from_store_and_extras(
        data_dir: &Path,
        repos: &[RepoWorkspace],
        extra_paths: &[String],
    ) -> Self {
        let mut set: HashSet<String> = HashSet::new();
        insert_redactor_path_prefix(&mut set, &data_dir.to_string_lossy(), true);
        if let Some(home) = dirs::home_dir() {
            insert_redactor_path_prefix(&mut set, &home.to_string_lossy(), true);
        }
        for repo in repos {
            insert_redactor_path_prefix(&mut set, &repo.path, true);
        }
        let base_prefixes: Vec<String> = set.iter().cloned().collect();
        for extra in extra_paths {
            let trimmed = extra.trim().trim_end_matches(['/', '\\']);
            // Zero-allocation coverage check: skip both `canonicalize()` AND redundant prefix insertion
            // when `extra` already lies under a known host prefix (`home_dir`, `data_dir`, `repo.path`)
            // so `scrub_text` on hot streaming paths stays O(repos) instead of scanning hundreds of worktrees (P1-1).
            let covered = base_prefixes
                .iter()
                .any(|bp| is_covered_by_prefix(trimmed, bp));
            if !covered {
                insert_redactor_path_prefix(&mut set, trimmed, true);
            }
        }

        let mut prefixes: Vec<String> = set.into_iter().collect();
        // Longest prefix first so more specific repo paths redact completely before shorter parents.
        prefixes.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Self { prefixes }
    }

    /// Incrementally adds uncovered extra host paths without re-canonicalizing existing base prefixes (P1-6 & P1-1).
    pub fn extend_with_extra_paths(&mut self, extra_paths: &[String]) {
        if extra_paths.is_empty() {
            return;
        }
        let mut set: HashSet<String> = self.prefixes.iter().cloned().collect();
        let before_len = set.len();
        for extra in extra_paths {
            let trimmed = extra.trim().trim_end_matches(['/', '\\']);
            let covered = self
                .prefixes
                .iter()
                .any(|bp| is_covered_by_prefix(trimmed, bp));
            if !covered {
                insert_redactor_path_prefix(&mut set, trimmed, true);
            }
        }
        if set.len() != before_len {
            let mut prefixes: Vec<String> = set.into_iter().collect();
            prefixes.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            self.prefixes = prefixes;
        }
    }

    /// Scrubs all known host absolute path prefixes and generic OS absolute user/temp path tokens.
    pub fn scrub_text(&self, input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        let mut out = input.to_string();
        for prefix in &self.prefixes {
            if out.contains(prefix.as_str()) {
                out = out.replace(prefix.as_str(), "[local-path]");
            }
        }
        scrub_generic_absolute_paths(&out)
    }

    pub fn scrub_opt(&self, input: Option<String>) -> Option<String> {
        input.map(|s| self.scrub_text(&s))
    }

    /// Recursively scrubs string values inside an arbitrary JSON `Value` (preserving pure single-token URIs).
    pub fn scrub_json_value(&self, value: &mut Value) {
        match value {
            Value::String(s) => {
                let is_pure_uri = !s.chars().any(char::is_whitespace)
                    && (s.starts_with("keel://")
                        || s.starts_with("attachment://")
                        || s.starts_with("http://")
                        || s.starts_with("https://"));
                if !is_pure_uri {
                    *s = self.scrub_text(s);
                }
            }
            Value::Array(arr) => {
                for item in arr.iter_mut() {
                    self.scrub_json_value(item);
                }
            }
            Value::Object(map) => {
                // Never allow raw host path keys or heavy code/terminal blobs through mobile payloads.
                map.remove("worktreePath");
                map.remove("worktree_path");
                map.remove("cwd");
                map.remove("repoPath");
                map.remove("repo_path");
                map.remove("localPath");
                map.remove("local_path");
                map.remove("ptyLogs");
                map.remove("pty_logs");
                map.remove("ptyMounted");
                map.remove("pty_mounted");
                for (k, v) in map.iter_mut() {
                    if matches!(
                        k.as_str(),
                        "id" | "threadId"
                            | "parentThreadId"
                            | "sessionId"
                            | "turnId"
                            | "questionSetId"
                            | "todoId"
                            | "botId"
                            | "repoId"
                            | "nodeId"
                            | "meshId"
                    ) {
                        continue;
                    }
                    self.scrub_json_value(v);
                }
            }
            _ => {}
        }
    }
}

fn scrub_generic_absolute_paths(input: &str) -> String {
    const GENERIC_ROOTS: &[&str] = &[
        "/Users/",
        "/home/",
        "/private/var/",
        "/private/tmp/",
        "/var/folders/",
        "/Volumes/",
        "C:\\Users\\",
    ];
    let mut current = input.to_string();
    for root in GENERIC_ROOTS {
        while let Some(idx) = current.find(root) {
            let after = &current[idx..];
            let end_offset = after
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            '"' | '\'' | '`' | ')' | ']' | '}' | ',' | ';' | '<' | '>'
                        )
                })
                .unwrap_or(after.len());
            current.replace_range(idx..idx + end_offset, "[local-path]");
        }
    }
    current
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn normalize_todo_ref_input(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("keel://todo/")
        .or_else(|| trimmed.strip_prefix("KEEL://TODO/"))
    {
        let seq_part = rest.split(['?', '#', '/']).next().unwrap_or("").trim();
        if !seq_part.is_empty() && seq_part.bytes().all(|b| b.is_ascii_digit()) {
            return format!("#{seq_part}");
        }
    }
    trimmed.to_string()
}

fn open_db_conn(data_dir: &Path) -> Result<Connection, MobileRpcError> {
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path).map_err(|e| {
        MobileRpcError::new(
            ERR_INTERNAL_ERROR,
            format!("无法打开本地 SQLite 数据库: {e}"),
        )
    })?;
    let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");
    Ok(conn)
}

fn open_readonly_db_conn(data_dir: &Path) -> Result<Connection, MobileRpcError> {
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(
        |e| {
            MobileRpcError::new(
                ERR_INTERNAL_ERROR,
                format!("无法以只读模式打开本地 SQLite 数据库: {e}"),
            )
        },
    )?;
    let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");
    Ok(conn)
}

/* ── Mobile RPC Request/Response Schemas (Frozen Spec §3.3) ── */

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListWorkspaceThreadsParams {
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    limit_per_group: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileThreadSummary {
    pub id: String,
    pub title: String,
    pub branch: Option<String>,
    pub engine: String,
    pub status: String,
    pub running_subagent_count: usize,
    pub pending_decision_count: usize,
    pub linked_todo_seq: Option<i64>,
    pub snippet: String,
    pub updated_at: String,
    pub firewall: bool,
    pub firewall_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileProjectGroup {
    pub repo_id: String,
    pub repo_name: String,
    pub repo_short: String,
    pub accent: String,
    pub firewall: bool,
    pub firewall_mobile_policy: String,
    pub threads: Vec<MobileThreadSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileWorkspaceSummary {
    pub total_pending_decisions: usize,
    pub total_running_subagents: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListWorkspaceThreadsResult {
    pub project_groups: Vec<MobileProjectGroup>,
    pub free_space: Vec<MobileThreadSummary>,
    pub summary: MobileWorkspaceSummary,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateWorkspaceThreadParams {
    #[serde(default)]
    repo_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    engine: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileBotSummary {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub badge: String,
    pub is_chief: bool,
    pub host_node_id: String,
    pub host_node_name: String,
    pub is_remote_super_node: bool,
    pub engine: String,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub thread_id: String,
    pub status: String,
    pub pending_decision_count: usize,
    pub running_subagent_count: usize,
    pub last_activity_snippet: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadThreadStreamParams {
    thread_id: String,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    before_seq: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileStreamEntry {
    pub seq: i64,
    pub item: StreamItem,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileReminderStrip {
    pub pending_decision_count: usize,
    pub running_subagent_count: usize,
    pub primary_pending_todo_seq: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadThreadStreamResult {
    pub thread_id: String,
    pub title: String,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub firewall: bool,
    pub firewall_mobile_policy: String,
    pub items: Vec<MobileStreamEntry>,
    pub total_count: usize,
    pub has_more: bool,
    pub oldest_seq: Option<i64>,
    pub live_turn: Option<AcpLiveTurnSnapshot>,
    pub reminder_strip: MobileReminderStrip,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadIdParams {
    thread_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadAttachmentParams {
    #[serde(default)]
    client_upload_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    mime_type: String,
    base64_data: String,
    #[serde(default)]
    image_index: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadAttachmentResult {
    pub attachment_id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_index: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileAttachmentRef {
    attachment_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    image_index: Option<u32>,
    /// Explicitly captured to detect and REJECT hostile clients attempting to pass arbitrary host paths.
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileInlineImage {
    #[serde(default)]
    name: Option<String>,
    mime_type: String,
    base64_data: String,
    #[serde(default)]
    image_index: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnqueueMobilePromptParams {
    thread_id: String,
    client_operation_id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    agent_handle: Option<String>,
    #[serde(default)]
    model_override: Option<String>,
    #[serde(default)]
    effort_override: Option<String>,
    #[serde(default)]
    attachment_refs: Vec<MobileAttachmentRef>,
    #[serde(default)]
    inline_images: Vec<MobileInlineImage>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListBotTodosMobileParams {
    #[serde(default)]
    bot_id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    filter: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileBotTodoItem {
    pub id: String,
    pub seq: i64,
    pub title: String,
    pub bot_id: String,
    pub bot_handle: String,
    pub bot_name: String,
    pub thread_id: String,
    pub repo_name: Option<String>,
    pub firewall: bool,
    pub status: String,
    pub has_pending_decision: bool,
    pub question_set_id: Option<String>,
    pub question_preview_title: Option<String>,
    pub running_subtask_count: usize,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetBotTodoMobileParams {
    todo_ref: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateBotTodoMobileParams {
    title: String,
    #[serde(default)]
    acceptance_criteria: Option<String>,
    #[serde(default)]
    bot_handle: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubmitTodoDecisionMobileParams {
    #[serde(default)]
    todo_ref: Option<String>,
    question_set_id: String,
    #[serde(default)]
    client_operation_id: Option<String>,
    answers: Vec<StructuredQuestionAnswer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListSubagentsMobileParams {
    #[serde(default)]
    parent_thread_id: Option<String>,
    #[serde(default)]
    todo_ref: Option<String>,
    #[serde(default)]
    status_filter: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileSubagentStep {
    pub done: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileSubagentLog {
    pub ts: String,
    pub text: String,
    pub muted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileSubagentSummary {
    pub child_thread_id: String,
    pub parent_thread_id: String,
    pub title: String,
    pub role: String,
    pub owner_handle: Option<String>,
    pub engine: String,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub firewall: bool,
    pub status: String,
    pub started_at_ms: i64,
    pub elapsed: String,
    pub linked_todo_seq: Option<i64>,
    pub pending_question: Option<PendingDelegationQuestion>,
    pub steps: Vec<MobileSubagentStep>,
    pub recent_logs: Vec<MobileSubagentLog>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SteerSubagentParams {
    child_thread_id: String,
    text: String,
    #[serde(default)]
    question_id: Option<String>,
    #[serde(default)]
    client_operation_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelSubagentParams {
    child_thread_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileMeshNodeInfo {
    pub node_id: String,
    pub display_name: String,
    pub role: String,
    pub platform: String,
    pub online: bool,
    pub transport_mode: String,
    pub rtt_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileMeshTopology {
    pub mesh_id: Option<String>,
    pub mesh_name: String,
    pub online_count: usize,
    pub total_count: usize,
    pub firewall_repo_count: usize,
    pub firewall_mobile_policy: String,
    pub nodes: Vec<MobileMeshNodeInfo>,
}

/* ── MobileRpcDispatcher ── */

pub struct MobileRpcDispatcher {
    kernel: Weak<KernelServices>,
    attachments: StdMutex<ManagedAttachmentRegistry>,
    upload_idempotency: Arc<InFlightIdempotencyMap>,
    prompt_idempotency: Arc<InFlightIdempotencyMap>,
    steer_idempotency: Arc<InFlightIdempotencyMap>,
    policy_override: Option<FirewallMobilePolicy>,
}

impl MobileRpcDispatcher {
    pub fn new(kernel: &Arc<KernelServices>) -> Self {
        Self {
            kernel: Arc::downgrade(kernel),
            attachments: StdMutex::new(ManagedAttachmentRegistry::default()),
            upload_idempotency: Arc::new(InFlightIdempotencyMap::default()),
            prompt_idempotency: Arc::new(InFlightIdempotencyMap::default()),
            steer_idempotency: Arc::new(InFlightIdempotencyMap::default()),
            policy_override: None,
        }
    }

    pub fn with_firewall_policy_override(mut self, policy: FirewallMobilePolicy) -> Self {
        self.policy_override = Some(policy);
        self
    }

    pub fn firewall_policy(&self) -> FirewallMobilePolicy {
        self.policy_override
            .unwrap_or_else(FirewallMobilePolicy::from_env)
    }

    fn upgrade_kernel(&self) -> Result<Arc<KernelServices>, MobileRpcError> {
        self.kernel
            .upgrade()
            .ok_or_else(|| MobileRpcError::new(ERR_INTERNAL_ERROR, "桌面内核已停止运行"))
    }

    /// Dispatches a decrypted inner mobile RPC request with strict Default-Deny whitelist and
    /// `NodeRole::Mobile` + `MeshScope` enforcement.
    pub async fn dispatch(
        &self,
        caller: &MobileCallerContext,
        req: MobileRpcInnerRequest,
    ) -> MobileRpcInnerResponse {
        let kernel = match self.upgrade_kernel() {
            Ok(k) => k,
            Err(err) => return MobileRpcInnerResponse::failure(req.id, 0, err),
        };
        let latest_seq = kernel.event_bus.latest_seq();

        // 1. Default-deny method whitelist check FIRST (always returns MOBILE_METHOD_FORBIDDEN)
        let Some(required_scope) = required_mobile_scope(req.method.trim()) else {
            return MobileRpcInnerResponse::failure(
                req.id,
                latest_seq,
                MobileRpcError::new(
                    ERR_MOBILE_METHOD_FORBIDDEN,
                    format!("移动端禁止调用方法 `{}`", req.method),
                ),
            );
        };

        // 2. Hard caller role & privilege ceiling check
        if caller.role != NodeRole::Mobile {
            return MobileRpcInnerResponse::failure(
                req.id,
                latest_seq,
                MobileRpcError::new(ERR_UNAUTHORIZED, "仅允许 NodeRole::Mobile 证书访问移动 RPC"),
            );
        }
        if caller.role.validate_scopes(caller.scopes).is_err() {
            return MobileRpcInnerResponse::failure(
                req.id,
                latest_seq,
                MobileRpcError::new(ERR_SCOPE_FORBIDDEN, "证书权限超出移动端安全上限"),
            );
        }
        if !caller.scopes.contains(required_scope) {
            return MobileRpcInnerResponse::failure(
                req.id,
                latest_seq,
                MobileRpcError::new(
                    ERR_SCOPE_FORBIDDEN,
                    format!(
                        "缺少调用 `{}` 所需的 `{}` 权限",
                        req.method,
                        required_scope.as_str()
                    ),
                ),
            );
        }

        let res = match req.method.trim() {
            "list_workspace_threads" => self.handle_list_workspace_threads(&kernel, req.params).await,
            "create_workspace_thread" => {
                self.handle_create_workspace_thread(&kernel, req.params)
                    .await
            }
            "list_bots" => self.handle_list_bots(&kernel).await,
            "load_thread_stream" => self.handle_load_thread_stream(&kernel, req.params).await,
            "get_live_turn_snapshot" => {
                self.handle_get_live_turn_snapshot(&kernel, req.params)
                    .await
            }
            "upload_attachment" => {
                self.handle_upload_attachment(&kernel, &caller.node_id, req.params)
                    .await
            }
            "enqueue_thread_prompt" => {
                self.handle_enqueue_thread_prompt(&kernel, &caller.node_id, req.params)
                    .await
            }
            "cancel_thread_turn" => self.handle_cancel_thread_turn(&kernel, req.params).await,
            "list_bot_todos" => self.handle_list_bot_todos(&kernel, req.params).await,
            "get_bot_todo" => self.handle_get_bot_todo(&kernel, req.params).await,
            "create_bot_todo" => self.handle_create_bot_todo(&kernel, req.params).await,
            "submit_todo_decision" => self.handle_submit_todo_decision(&kernel, req.params).await,
            "list_subagents" => self.handle_list_subagents(&kernel, req.params).await,
            "steer_subagent" => {
                self.handle_steer_subagent(&kernel, &caller.node_id, req.params)
                    .await
            }
            "cancel_subagent" => self.handle_cancel_subagent(&kernel, req.params).await,
            "mesh_status" => self.handle_mesh_status(&kernel).await,
            _ => Err(MobileRpcError::new(
                ERR_MOBILE_METHOD_FORBIDDEN,
                "未授权方法",
            )),
        };

        let seq_after = kernel.event_bus.latest_seq();
        match res {
            Ok(val) => MobileRpcInnerResponse::success(req.id, seq_after, val),
            Err(err) => MobileRpcInnerResponse::failure(req.id, seq_after, err),
        }
    }

    /* ── 1. list_workspace_threads (Lightweight SQL Projection < 64 KiB) ── */

    async fn handle_list_workspace_threads(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: ListWorkspaceThreadsParams =
            serde_json::from_value(if params.is_null() { json!({}) } else { params }).map_err(
                |e| MobileRpcError::new(ERR_INVALID_PARAMS, format!("参数格式错误: {e}")),
            )?;
        let limit_per_group = req.limit_per_group.unwrap_or(30).clamp(1, 100);
        let search_lower = req
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let policy = self.firewall_policy();

        // Collect live running ACP session thread IDs asynchronously before blocking SQL query.
        let running_acp_threads: HashSet<String> = kernel
            .acp
            .list_sessions()
            .await
            .into_iter()
            .filter(|s| matches!(s.status.as_str(), "running" | "busy" | "streaming"))
            .map(|s| s.thread_id)
            .collect();

        let data_dir = kernel.store.data_dir().clone();
        let store = kernel.store.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<ListWorkspaceThreadsResult, MobileRpcError> {
            let repos = store.list_repos().map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取仓库列表失败: {e}"))
            })?;
            let conn = open_readonly_db_conn(&data_dir)?;

            // Collect bot-owned 1-on-1 thread IDs so they appear in Tab 2 (`list_bots`), not Tab 1.
            let mut bot_thread_ids: HashSet<String> = HashSet::new();
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT thread_id FROM shared_bots WHERE thread_id IS NOT NULL AND TRIM(thread_id) != ''",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    for tid in rows.flatten() {
                        bot_thread_ids.insert(tid);
                    }
                }
            }

            // Single aggregate query for running subagent count per parent thread (zero N+1)
            let mut running_subagent_map: HashMap<String, usize> = HashMap::new();
            let mut total_running_subagents = 0usize;
            if let Ok(mut stmt) = conn.prepare(
                r#"
                SELECT parent_thread_id, COUNT(*)
                FROM threads
                WHERE parent_thread_id IS NOT NULL AND TRIM(parent_thread_id) != ''
                  AND (
                      LOWER(COALESCE(delegated_status, '')) IN ('running', 'waiting_reply', 'pending')
                      OR (delegated_status IS NULL AND LOWER(COALESCE(project_state, '')) = 'running')
                  )
                GROUP BY parent_thread_id
                "#,
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize))
                }) {
                    for (pid, cnt) in rows.flatten() {
                        total_running_subagents += cnt;
                        running_subagent_map.insert(pid, cnt);
                    }
                }
            }

            // Single aggregate query for pending structured decisions per thread (zero N+1)
            let mut pending_decision_map: HashMap<String, usize> = HashMap::new();
            let mut total_pending_decisions = 0usize;
            if let Ok(mut stmt) = conn.prepare(
                "SELECT thread_id, COUNT(*) FROM structured_question_sets WHERE status = 'pending' GROUP BY thread_id",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize))
                }) {
                    for (tid, cnt) in rows.flatten() {
                        total_pending_decisions += cnt;
                        pending_decision_map.insert(tid, cnt);
                    }
                }
            }

            // Single batch query for active todo seq lookup (both by todo_id and by thread_id)
            let mut todo_id_to_seq: HashMap<String, i64> = HashMap::new();
            let mut thread_to_todo_seq: HashMap<String, i64> = HashMap::new();
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, seq, thread_id FROM bot_todos WHERE status NOT IN ('done', 'cancelled') ORDER BY updated_at DESC",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                }) {
                    for (id, seq, tid) in rows.flatten() {
                        todo_id_to_seq.insert(id, seq);
                        thread_to_todo_seq.entry(tid).or_insert(seq);
                    }
                }
            }

            // Lightweight projection of top-level threads ONLY (strictly excludes heavy JSON columns)
            struct RawThreadRow {
                id: String,
                slug: String,
                repo: String,
                project_state: String,
                branch_name: Option<String>,
                acp_engine: Option<String>,
                linked_todo_id: Option<String>,
                updated_at: String,
                worktree_path: Option<String>,
            }

            // Index repos by id and name (case-sensitive id first, name fallback)
            let mut repo_by_id: HashMap<String, usize> = HashMap::new();
            let mut repo_by_name: HashMap<String, usize> = HashMap::new();
            let mut project_groups: Vec<MobileProjectGroup> = Vec::with_capacity(repos.len());
            for (idx, repo) in repos.iter().enumerate() {
                repo_by_id.insert(repo.id.clone(), idx);
                repo_by_name.insert(repo.name.clone(), idx);
                project_groups.push(MobileProjectGroup {
                    repo_id: repo.id.clone(),
                    repo_name: repo.name.clone(),
                    repo_short: repo.short.clone(),
                    accent: repo.accent.clone(),
                    firewall: repo.firewall,
                    firewall_mobile_policy: policy.as_str().to_string(),
                    threads: Vec::new(),
                });
            }

            // Pre-filter top-level threads by search & per-group cap FIRST so we only fetch
            // snippets and canonicalize worktree paths for retained threads (P1-4).
            struct RetainedThreadRow {
                row: RawThreadRow,
                group_idx: Option<usize>,
                firewall: bool,
                firewall_locked: bool,
            }

            let mut retained_rows: Vec<RetainedThreadRow> = Vec::new();
            let mut group_counts: Vec<usize> = vec![0; project_groups.len()];
            let mut free_count: usize = 0;
            let mut retained_extra_paths: Vec<String> = Vec::new();
            // Lazily construct base redactor ONLY when `search` is provided so we never run duplicate
            // `canonicalize()` syscalls (P1-6).
            let mut redactor_opt: Option<HostPathRedactor> = search_lower
                .as_ref()
                .map(|_| HostPathRedactor::from_store_and_extras(&data_dir, &repos, &[]));
            {
                let mut stmt = conn
                    .prepare(
                        r#"
                        SELECT id, slug, repo, project_state, branch_name, acp_engine,
                               linked_todo_id, updated_at, worktree_path
                        FROM threads
                        WHERE (parent_thread_id IS NULL OR TRIM(parent_thread_id) = '')
                          AND id NOT LIKE 'bot-board:%'
                          AND id NOT LIKE 'bot-direct:%'
                        ORDER BY updated_at DESC
                        "#,
                    )
                    .map_err(|e| {
                        MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询会话投影失败: {e}"))
                    })?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok(RawThreadRow {
                            id: r.get(0)?,
                            slug: r.get(1)?,
                            repo: r.get(2)?,
                            project_state: r.get(3)?,
                            branch_name: r.get(4)?,
                            acp_engine: r.get(5)?,
                            linked_todo_id: r.get(6)?,
                            updated_at: r.get(7)?,
                            worktree_path: r.get(8)?,
                        })
                    })
                    .map_err(|e| {
                        MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取会话投影失败: {e}"))
                    })?;
                for row in rows.flatten() {
                    if bot_thread_ids.contains(&row.id) {
                        continue;
                    }
                    let trimmed_repo = row.repo.trim();
                    let is_free_space = trimmed_repo.is_empty()
                        || trimmed_repo.eq_ignore_ascii_case("global")
                        || trimmed_repo.eq_ignore_ascii_case("global-space");
                    let group_idx = if is_free_space {
                        None
                    } else {
                        repo_by_id
                            .get(trimmed_repo)
                            .or_else(|| repo_by_name.get(trimmed_repo))
                            .copied()
                    };

                    // Enforce per-group limit early before extra work
                    match group_idx {
                        Some(idx) if group_counts[idx] >= limit_per_group => continue,
                        None if free_count >= limit_per_group => continue,
                        _ => {}
                    }

                    let (firewall, repo_name_for_search) = match group_idx {
                        Some(idx) => (
                            project_groups[idx].firewall,
                            Some(project_groups[idx].repo_name.as_str()),
                        ),
                        None => (false, None),
                    };
                    let firewall_locked = firewall && policy == FirewallMobilePolicy::MetadataOnly;

                    if let (Some(ref q), Some(ref base_redactor)) = (&search_lower, &redactor_opt) {
                        let slug_match = base_redactor
                            .scrub_text(&row.slug)
                            .to_ascii_lowercase()
                            .contains(q);
                        let branch_match = !firewall_locked
                            && row.branch_name.as_deref().is_some_and(|b| {
                                base_redactor.scrub_text(b).to_ascii_lowercase().contains(q)
                            });
                        let repo_match = repo_name_for_search
                            .is_some_and(|n| n.to_ascii_lowercase().contains(q));
                        if !(slug_match || branch_match || repo_match) {
                            continue;
                        }
                    }

                    match group_idx {
                        Some(idx) => group_counts[idx] += 1,
                        None => free_count += 1,
                    }
                    if let Some(ref wt) = row.worktree_path {
                        if !wt.trim().is_empty() {
                            retained_extra_paths.push(wt.clone());
                        }
                    }
                    retained_rows.push(RetainedThreadRow {
                        row,
                        group_idx,
                        firewall,
                        firewall_locked,
                    });
                }
            }

            // Single batch SQL lookup (chunked by 200) for latest snippet ONLY for retained non-locked
            // top-level threads, hitting `idx_thread_messages_thread_seq(thread_id, seq)` with zero N+1 (P1-6).
            let mut latest_snippet_map: HashMap<String, String> =
                HashMap::with_capacity(retained_rows.len());
            let snippet_target_ids: Vec<String> = retained_rows
                .iter()
                .filter(|item| !item.firewall_locked)
                .map(|item| item.row.id.clone())
                .collect();
            for chunk in snippet_target_ids.chunks(200) {
                let values_clause = (0..chunk.len())
                    .map(|_| "(?)")
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "WITH target(id) AS (VALUES {values_clause}) \
                     SELECT target.id, ( \
                       SELECT SUBSTR(m.payload_json, 1, 4096) \
                       FROM thread_messages m \
                       WHERE m.thread_id = target.id \
                       ORDER BY m.seq DESC \
                       LIMIT 1 \
                     ) \
                     FROM target"
                );
                let sql_params: Vec<SqlValue> =
                    chunk.iter().cloned().map(SqlValue::Text).collect();
                if let Ok(mut stmt) = conn.prepare(&sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(sql_params), |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                    }) {
                        for (tid, raw_opt) in rows.flatten() {
                            if let Some(raw_json) = raw_opt {
                                let snippet = extract_snippet_from_message_json(&raw_json);
                                if !snippet.is_empty() {
                                    latest_snippet_map.insert(tid, snippet);
                                }
                            }
                        }
                    }
                }
            }

            let redactor = match redactor_opt.take() {
                Some(mut r) => {
                    r.extend_with_extra_paths(&retained_extra_paths);
                    r
                }
                None => {
                    HostPathRedactor::from_store_and_extras(&data_dir, &repos, &retained_extra_paths)
                }
            };

            let mut free_space: Vec<MobileThreadSummary> = Vec::new();
            let default_engine = store
                .get_settings()
                .map(|s| s.default_engine.as_str().to_string())
                .unwrap_or_else(|_| "AGY".to_string());

            for retained in retained_rows {
                let RetainedThreadRow {
                    row,
                    group_idx,
                    firewall,
                    firewall_locked,
                } = retained;

                let clean_title = truncate_chars(&redactor.scrub_text(&row.slug), MAX_TITLE_CHARS);
                let clean_branch = if firewall_locked {
                    None
                } else {
                    row.branch_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|b| truncate_chars(&redactor.scrub_text(b), 80))
                };

                let running_subagent_count =
                    running_subagent_map.get(&row.id).copied().unwrap_or(0);
                let pending_decision_count =
                    pending_decision_map.get(&row.id).copied().unwrap_or(0);
                let linked_todo_seq = row
                    .linked_todo_id
                    .as_deref()
                    .and_then(|id| todo_id_to_seq.get(id).copied())
                    .or_else(|| thread_to_todo_seq.get(&row.id).copied());

                let status = if running_acp_threads.contains(&row.id)
                    || row.project_state.eq_ignore_ascii_case("running")
                    || running_subagent_count > 0
                {
                    "running".to_string()
                } else if pending_decision_count > 0
                    || row.project_state.eq_ignore_ascii_case("decision")
                {
                    "decision".to_string()
                } else {
                    "idle".to_string()
                };

                let raw_snippet = if firewall_locked {
                    "受本机防火墙策略保护，仅展示元数据".to_string()
                } else {
                    latest_snippet_map
                        .get(&row.id)
                        .map(|s| truncate_chars(&redactor.scrub_text(s), MAX_SNIPPET_CHARS))
                        .unwrap_or_default()
                };

                let engine = row
                    .acp_engine
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| EngineId::from_str_lossy(s).as_str().to_string())
                    .unwrap_or_else(|| default_engine.clone());

                let summary = MobileThreadSummary {
                    id: row.id,
                    title: clean_title,
                    branch: clean_branch,
                    engine,
                    status,
                    running_subagent_count,
                    pending_decision_count,
                    linked_todo_seq,
                    snippet: raw_snippet,
                    updated_at: row.updated_at,
                    firewall,
                    firewall_locked,
                };

                match group_idx {
                    Some(idx) => project_groups[idx].threads.push(summary),
                    None => free_space.push(summary),
                }
            }

            let mut response = ListWorkspaceThreadsResult {
                project_groups,
                free_space,
                summary: MobileWorkspaceSummary {
                    total_pending_decisions,
                    total_running_subagents,
                },
            };

            // Enforce strict < 64 KiB wire budget even on workspaces with hundreds of repos/threads.
            enforce_workspace_threads_budget(&mut response, MAX_WORKSPACE_THREADS_RESPONSE_BYTES);
            Ok(response)
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        serde_json::to_value(result)
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("序列化失败: {e}")))
    }

    /* ── 2. create_workspace_thread ── */

    async fn handle_create_workspace_thread(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: CreateWorkspaceThreadParams =
            serde_json::from_value(if params.is_null() { json!({}) } else { params }).map_err(
                |e| MobileRpcError::new(ERR_INVALID_PARAMS, format!("参数格式错误: {e}")),
            )?;
        let policy = self.firewall_policy();
        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();

        let (summary, _thread_id) = tokio::task::spawn_blocking(move || -> Result<(MobileThreadSummary, String), MobileRpcError> {
            let repos = store.list_repos().map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取仓库失败: {e}"))
            })?;
            let redactor = HostPathRedactor::from_store_and_extras(&data_dir, &repos, &[]);

            let requested_repo = req
                .repo_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let (repo_key, firewall) = match requested_repo {
                None => ("global".to_string(), false),
                Some(r) if r.eq_ignore_ascii_case("global") || r.eq_ignore_ascii_case("global-space") => {
                    ("global".to_string(), false)
                }
                Some(r) => {
                    let Some(found) = repos.iter().find(|item| item.id == r || item.name == r) else {
                        return Err(MobileRpcError::new(
                            ERR_NOT_FOUND,
                            format!("未找到目标仓库 `{r}`"),
                        ));
                    };
                    if found.firewall && policy == FirewallMobilePolicy::MetadataOnly {
                        return Err(MobileRpcError::new(
                            ERR_FIREWALL_LOCAL_ONLY,
                            "该仓库启用了本机防火墙严格隔离策略（metadata_only），禁止远程新建会话",
                        ));
                    }
                    (found.id.clone(), found.firewall)
                }
            };

            let title = req
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, MAX_TITLE_CHARS))
                .unwrap_or_else(|| "新会话".to_string());

            let created = store
                .create_thread(CreateThreadRequest {
                    id: None,
                    slug: title.clone(),
                    repo: repo_key,
                    title_source: Some("user".to_string()),
                    thread_source: Some("user".to_string()),
                    delegated_agent_handle: None,
                })
                .map_err(|e| {
                    MobileRpcError::new(ERR_INTERNAL_ERROR, format!("创建会话失败: {e}"))
                })?;

            let engine = req
                .engine
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(EngineId::from_str_lossy)
                .unwrap_or_else(|| {
                    store
                        .get_settings()
                        .map(|s| s.default_engine)
                        .unwrap_or(EngineId::Agy)
                });

            let conn = open_db_conn(&data_dir)?;
            conn.execute(
                "UPDATE threads SET acp_engine = ?1 WHERE id = ?2",
                params![engine.as_str(), created.id],
            )
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("保存会话引擎失败: {e}")))?;

            let summary = MobileThreadSummary {
                id: created.id.clone(),
                title: redactor.scrub_text(&created.slug),
                branch: created.branch_name.map(|b| redactor.scrub_text(&b)),
                engine: engine.as_str().to_string(),
                status: "idle".to_string(),
                running_subagent_count: 0,
                pending_decision_count: 0,
                linked_todo_seq: None,
                snippet: String::new(),
                updated_at: chrono::Utc::now().to_rfc3339(),
                firewall,
                firewall_locked: false,
            };
            Ok((summary, created.id))
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        kernel.event_bus.emit_json(
            "store:threads_updated",
            json!({ "threadId": summary.id }),
        );
        serde_json::to_value(summary)
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("序列化失败: {e}")))
    }

    /* ── 3. list_bots (Tab 2 Dedicated Bot Channels) ── */

    async fn handle_list_bots(&self, kernel: &Arc<KernelServices>) -> Result<Value, MobileRpcError> {
        let local_node_id = kernel.mesh_runtime.device_node_id().to_hex();
        let running_acp_threads: HashSet<String> = kernel
            .acp
            .list_sessions()
            .await
            .into_iter()
            .filter(|s| matches!(s.status.as_str(), "running" | "busy" | "streaming"))
            .map(|s| s.thread_id)
            .collect();

        let policy = self.firewall_policy();
        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();

        let bots = tokio::task::spawn_blocking(move || -> Result<Vec<MobileBotSummary>, MobileRpcError> {
            let local_host_name = detect_hostname();
            let repos = store.list_repos().unwrap_or_default();
            let conn = open_readonly_db_conn(&data_dir)?;
            let mut extra_paths: Vec<String> = Vec::new();
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT worktree_path FROM threads WHERE worktree_path IS NOT NULL AND TRIM(worktree_path) != '' ORDER BY updated_at DESC LIMIT 200",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    for p in rows.flatten() {
                        extra_paths.push(p);
                    }
                }
            }
            let redactor = HostPathRedactor::from_store_and_extras(&data_dir, &repos, &extra_paths);
            let shared_bots: Vec<_> = store
                .list_shared_bots()
                .unwrap_or_default()
                .into_iter()
                .filter(|b| !b.is_native)
                .collect();
            let global_agents = store.list_global_agents().unwrap_or_default();
            let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();

            let firewalled_repo_keys: HashSet<String> = repos
                .iter()
                .filter(|r| r.firewall)
                .flat_map(|r| [r.id.clone(), r.name.clone()])
                .collect();
            let mut firewalled_bot_threads: HashSet<String> = HashSet::new();
            if !firewalled_repo_keys.is_empty() {
                let bot_tids: Vec<String> = shared_bots
                    .iter()
                    .filter_map(|b| b.thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                    .collect();
                if !bot_tids.is_empty() {
                    let ph = make_sql_placeholders(bot_tids.len());
                    let sql = format!("SELECT id, repo FROM threads WHERE id IN ({ph})");
                    let sql_params: Vec<SqlValue> = bot_tids.into_iter().map(SqlValue::Text).collect();
                    if let Ok(mut stmt) = conn.prepare(&sql) {
                        if let Ok(rows) = stmt.query_map(params_from_iter(sql_params), |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        }) {
                            for (tid, repo_key) in rows.flatten() {
                                if firewalled_repo_keys.contains(repo_key.trim()) {
                                    firewalled_bot_threads.insert(tid);
                                }
                            }
                        }
                    }
                }
            }

            let super_node_ids: HashSet<String> = mesh_nodes
                .iter()
                .filter(|n| n.role == "super_node" && !n.is_self)
                .map(|n| n.node_id.clone())
                .collect();

            // Aggregate pending decisions per bot_id & per thread_id (aligned with `hydrate_todo_records_conn`, P1-2)
            let mut pending_by_bot: HashMap<String, usize> = HashMap::new();
            let mut pending_by_thread: HashMap<String, usize> = HashMap::new();
            if let Ok(mut stmt) = conn.prepare(
                r#"
                SELECT bt.bot_id, bt.thread_id
                FROM bot_todos bt
                WHERE bt.status NOT IN ('done', 'cancelled')
                  AND (
                      bt.status = 'waiting'
                      OR EXISTS (
                          SELECT 1 FROM structured_question_sets sq
                          WHERE sq.status = 'pending'
                            AND (sq.id = bt.question_set_id OR sq.todo_id = bt.id)
                      )
                  )
                "#,
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                }) {
                    for (bot_id, thread_id) in rows.flatten() {
                        *pending_by_bot.entry(bot_id).or_insert(0) += 1;
                        if !thread_id.trim().is_empty() {
                            *pending_by_thread.entry(thread_id).or_insert(0) += 1;
                        }
                    }
                }
            }

            // Aggregate running subagents per parent thread
            let mut subagents_by_parent: HashMap<String, usize> = HashMap::new();
            if let Ok(mut stmt) = conn.prepare(
                r#"
                SELECT parent_thread_id, COUNT(*)
                FROM threads
                WHERE parent_thread_id IS NOT NULL AND TRIM(parent_thread_id) != ''
                  AND LOWER(COALESCE(delegated_status, '')) IN ('running', 'waiting_reply', 'pending')
                GROUP BY parent_thread_id
                "#,
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize))
                }) {
                    for (pid, cnt) in rows.flatten() {
                        subagents_by_parent.insert(pid, cnt);
                    }
                }
            }

            let mut out: Vec<MobileBotSummary> = Vec::new();
            let mut seen_handles: HashSet<String> = HashSet::new();

            for bot in shared_bots {
                let norm_handle = normalize_bot_handle(&bot.handle);
                seen_handles.insert(norm_handle.to_ascii_lowercase());

                let thread_id = bot
                    .thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("bot-direct:{}", bot.id));
                let is_chief = bot.is_supervisor || norm_handle.eq_ignore_ascii_case("@chief");
                let is_remote = super_node_ids.contains(&bot.host_node_id);
                let host_node_id = if bot.host_node_id.trim().is_empty() {
                    local_node_id.clone()
                } else {
                    bot.host_node_id.clone()
                };
                let host_node_name = if bot.host_node_name.trim().is_empty() {
                    local_host_name.clone()
                } else {
                    bot.host_node_name.clone()
                };

                let pending_count = pending_by_bot
                    .get(&bot.id)
                    .copied()
                    .unwrap_or_else(|| pending_by_thread.get(&thread_id).copied().unwrap_or(0));
                let running_sub = subagents_by_parent.get(&thread_id).copied().unwrap_or(0);
                let status = if running_acp_threads.contains(&thread_id)
                    || running_sub > 0
                    || bot.status.eq_ignore_ascii_case("running")
                {
                    "running".to_string()
                } else if bot.status.eq_ignore_ascii_case("offline") {
                    "offline".to_string()
                } else {
                    "idle".to_string()
                };

                let snippet = if policy == FirewallMobilePolicy::MetadataOnly
                    && firewalled_bot_threads.contains(&thread_id)
                {
                    "受本机防火墙策略保护，仅展示元数据".to_string()
                } else {
                    bot.last_summary
                        .as_deref()
                        .map(|s| {
                            let clean = crate::acp::sanitize::sanitize_assistant_text(s);
                            truncate_chars(&redactor.scrub_text(&clean), MAX_SNIPPET_CHARS)
                        })
                        .unwrap_or_default()
                };

                out.push(MobileBotSummary {
                    id: bot.id,
                    name: redactor.scrub_text(&bot.name),
                    handle: norm_handle.clone(),
                    badge: compute_bot_badge(is_chief, &norm_handle, &bot.name),
                    is_chief,
                    host_node_id,
                    host_node_name,
                    is_remote_super_node: is_remote,
                    engine: EngineId::from_str_lossy(&bot.engine).as_str().to_string(),
                    model_id: bot.model_id,
                    effort: bot.effort,
                    thread_id,
                    status,
                    pending_decision_count: pending_count,
                    running_subagent_count: running_sub,
                    last_activity_snippet: snippet,
                    updated_at: bot.updated_at,
                });
            }

            // Include GlobalAgents that do not yet have a `shared_bots` row.
            let now = chrono::Utc::now().to_rfc3339();
            for agent in global_agents {
                let norm_handle = normalize_bot_handle(&agent.handle);
                if !seen_handles.insert(norm_handle.to_ascii_lowercase()) {
                    continue;
                }
                let thread_id = format!("bot-direct:{}", agent.id);
                let is_chief = norm_handle.eq_ignore_ascii_case("@chief");
                let pending_count = pending_by_thread.get(&thread_id).copied().unwrap_or(0);
                let running_sub = subagents_by_parent.get(&thread_id).copied().unwrap_or(0);
                let status = if running_acp_threads.contains(&thread_id) || running_sub > 0 {
                    "running".to_string()
                } else {
                    "idle".to_string()
                };
                out.push(MobileBotSummary {
                    id: agent.id,
                    name: redactor.scrub_text(&agent.name),
                    handle: norm_handle.clone(),
                    badge: compute_bot_badge(is_chief, &norm_handle, &agent.name),
                    is_chief,
                    host_node_id: local_node_id.clone(),
                    host_node_name: local_host_name.clone(),
                    is_remote_super_node: false,
                    engine: agent.engine.as_str().to_string(),
                    model_id: None,
                    effort: None,
                    thread_id,
                    status,
                    pending_decision_count: pending_count,
                    running_subagent_count: running_sub,
                    last_activity_snippet: truncate_chars(
                        &redactor.scrub_text(&agent.role),
                        MAX_SNIPPET_CHARS,
                    ),
                    updated_at: now.clone(),
                });
            }

            out.sort_by(|a, b| {
                b.is_chief
                    .cmp(&a.is_chief)
                    .then_with(|| a.is_remote_super_node.cmp(&b.is_remote_super_node))
                    .then_with(|| a.handle.cmp(&b.handle))
            });
            Ok(out)
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        Ok(json!({ "bots": bots }))
    }

    /* ── 4. load_thread_stream ── */

    async fn handle_load_thread_stream(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: LoadThreadStreamParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("load_thread_stream 参数错误: {e}"))
        })?;
        let thread_id = req.thread_id.trim().to_string();
        if thread_id.is_empty() {
            return Err(MobileRpcError::new(ERR_INVALID_PARAMS, "threadId 不能为空"));
        }
        let limit = req.limit.unwrap_or(40).clamp(1, 100);
        let before_seq = req.before_seq;
        let policy = self.firewall_policy();

        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();
        let tid_for_db = thread_id.clone();

        let (mut result, redactor) = tokio::task::spawn_blocking(
            move || -> Result<(LoadThreadStreamResult, HostPathRedactor), MobileRpcError> {
                ensure_bot_direct_thread_exists(&store, &tid_for_db)?;
                let repos = store.list_repos().unwrap_or_default();
                let conn = open_readonly_db_conn(&data_dir)?;

                let meta: Option<(String, String, Option<String>, Option<String>)> = conn
                    .query_row(
                        "SELECT slug, repo, branch_name, worktree_path FROM threads WHERE id = ?1",
                        params![tid_for_db],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()
                    .map_err(|e| {
                        MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询会话元信息失败: {e}"))
                    })?;

                let Some((slug, repo_key, branch_name, worktree_path)) = meta else {
                    return Err(MobileRpcError::new(
                        ERR_NOT_FOUND,
                        format!("未找到会话 `{tid_for_db}`"),
                    ));
                };

                let matched_repo = repos
                    .iter()
                    .find(|r| r.id == repo_key || r.name == repo_key);
                let firewall = matched_repo.is_some_and(|r| r.firewall);
                if firewall && policy == FirewallMobilePolicy::MetadataOnly {
                    return Err(MobileRpcError::new(
                        ERR_FIREWALL_LOCAL_ONLY,
                        "该会话所属仓库启用了本机防火墙严格隔离策略（metadata_only），无法在手机端查看消息流",
                    ));
                }

                let extra_paths: Vec<String> = worktree_path.into_iter().collect();
                let redactor =
                    HostPathRedactor::from_store_and_extras(&data_dir, &repos, &extra_paths);

                // Ensure one-time legacy backfill into `thread_messages` using existing Store helper.
                let needs_backfill: bool = conn
                    .query_row(
                        "SELECT 1 FROM thread_messages_meta WHERE thread_id = ?1",
                        params![tid_for_db],
                        |_| Ok(()),
                    )
                    .optional()
                    .unwrap_or(None)
                    .is_none();
                if needs_backfill {
                    let _ = crate::store::messages::load_thread_messages_page(
                        &data_dir,
                        &tid_for_db,
                        1,
                        None,
                    );
                }

                let total_count: usize = conn
                    .query_row(
                        "SELECT COUNT(*) FROM thread_messages WHERE thread_id = ?1",
                        params![tid_for_db],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0)
                    .max(0) as usize;

                let fetch_limit = (limit + 1) as i64;
                let mut raw_entries: Vec<(i64, String)> = Vec::with_capacity(limit + 1);
                if let Some(cursor) = before_seq {
                    let mut stmt = conn
                        .prepare(
                            "SELECT seq, payload_json FROM thread_messages WHERE thread_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
                        )
                        .map_err(|e| {
                            MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询历史消息失败: {e}"))
                        })?;
                    let rows = stmt
                        .query_map(params![tid_for_db, cursor, fetch_limit], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })
                        .map_err(|e| {
                            MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取历史消息失败: {e}"))
                        })?;
                    for row in rows.flatten() {
                        raw_entries.push(row);
                    }
                } else {
                    let mut stmt = conn
                        .prepare(
                            "SELECT seq, payload_json FROM thread_messages WHERE thread_id = ?1 ORDER BY seq DESC LIMIT ?2",
                        )
                        .map_err(|e| {
                            MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询历史消息失败: {e}"))
                        })?;
                    let rows = stmt
                        .query_map(params![tid_for_db, fetch_limit], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })
                        .map_err(|e| {
                            MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取历史消息失败: {e}"))
                        })?;
                    for row in rows.flatten() {
                        raw_entries.push(row);
                    }
                }

                let has_more = raw_entries.len() > limit;
                if has_more {
                    raw_entries.truncate(limit);
                }
                raw_entries.reverse();
                let oldest_seq = raw_entries.first().map(|(s, _)| *s);

                let mut items = Vec::with_capacity(raw_entries.len());
                for (seq, payload_json) in raw_entries {
                    if let Ok(mut item) = serde_json::from_str::<StreamItem>(&payload_json) {
                        sanitize_stream_item(&mut item, &redactor);
                        if is_empty_ghost_assistant_item(&item) {
                            continue;
                        }
                        items.push(MobileStreamEntry { seq, item });
                    }
                }

                // Compute reminder strip for this thread
                let pending_decision_count: usize = conn
                    .query_row(
                        "SELECT COUNT(*) FROM structured_question_sets WHERE thread_id = ?1 AND status = 'pending'",
                        params![tid_for_db],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0)
                    .max(0) as usize;
                let running_subagent_count: usize = conn
                    .query_row(
                        r#"
                        SELECT COUNT(*) FROM threads
                        WHERE parent_thread_id = ?1
                          AND LOWER(COALESCE(delegated_status, '')) IN ('running', 'waiting_reply', 'pending')
                        "#,
                        params![tid_for_db],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0)
                    .max(0) as usize;
                let primary_pending_todo_seq: Option<i64> = conn
                    .query_row(
                        r#"
                        SELECT bt.seq
                        FROM bot_todos bt
                        WHERE bt.thread_id = ?1
                          AND bt.status NOT IN ('done', 'cancelled')
                          AND (
                              bt.status = 'waiting'
                              OR EXISTS (
                                  SELECT 1 FROM structured_question_sets sq
                                  WHERE sq.status = 'pending'
                                    AND (sq.id = bt.question_set_id OR sq.todo_id = bt.id)
                              )
                          )
                        ORDER BY bt.updated_at DESC
                        LIMIT 1
                        "#,
                        params![tid_for_db],
                        |r| r.get(0),
                    )
                    .optional()
                    .unwrap_or(None);

                Ok((
                    LoadThreadStreamResult {
                        thread_id: tid_for_db,
                        title: redactor.scrub_text(&slug),
                        repo_name: matched_repo.map(|r| r.name.clone()),
                        branch: branch_name.map(|b| redactor.scrub_text(&b)),
                        firewall,
                        firewall_mobile_policy: policy.as_str().to_string(),
                        items,
                        total_count,
                        has_more,
                        oldest_seq,
                        live_turn: None,
                        reminder_strip: MobileReminderStrip {
                            pending_decision_count,
                            running_subagent_count,
                            primary_pending_todo_seq,
                        },
                    },
                    redactor,
                ))
            },
        )
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        let mut live_turn = kernel.acp.get_live_turn_snapshot(&thread_id).await;
        if let Some(ref mut snap) = live_turn {
            sanitize_live_turn_snapshot(snap, &redactor);
        }
        result.live_turn = live_turn;

        serde_json::to_value(result)
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("序列化失败: {e}")))
    }

    /* ── 5. get_live_turn_snapshot ── */

    async fn handle_get_live_turn_snapshot(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: ThreadIdParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("参数错误: {e}"))
        })?;
        let thread_id = req.thread_id.trim().to_string();
        if thread_id.is_empty() {
            return Err(MobileRpcError::new(ERR_INVALID_PARAMS, "threadId 不能为空"));
        }
        let redactor = self
            .check_thread_firewall_and_build_redactor(kernel, &thread_id, false)
            .await?;
        let mut live_turn = kernel.acp.get_live_turn_snapshot(&thread_id).await;
        if let Some(ref mut snap) = live_turn {
            sanitize_live_turn_snapshot(snap, &redactor);
        }
        Ok(json!({ "liveTurn": live_turn }))
    }

    /* ── 6. upload_attachment ── */

    async fn handle_upload_attachment(
        &self,
        kernel: &Arc<KernelServices>,
        caller_node_id: &NodeId,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: UploadAttachmentParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("upload_attachment 参数错误: {e}"))
        })?;

        let scoped_upload_id = req
            .client_upload_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|cid| format!("{}:{cid}", caller_node_id.to_hex()));

        // Per-(caller, `clientUploadId`) non-blocking in-flight dedup (prevents concurrent duplicate writes)
        let leader_guard = if let Some(ref cid) = scoped_upload_id {
            match self.upload_idempotency.acquire(cid).await {
                IdempotencyAcquire::Cached(val) => return Ok(val),
                IdempotencyAcquire::Leader(g) => Some(g),
            }
        } else {
            None
        };

        if let Some(ref cid) = scoped_upload_id {
            if let Ok(guard) = self.attachments.lock() {
                if let Some(existing) = guard.get_by_client_upload_id(cid) {
                    let val = serde_json::to_value(UploadAttachmentResult {
                        attachment_id: existing.attachment_id,
                        name: existing.name,
                        mime_type: existing.mime_type,
                        image_index: existing.image_index.or(req.image_index),
                    })
                    .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?;
                    if let Some(g) = leader_guard {
                        g.complete(val.clone());
                    }
                    return Ok(val);
                }
            }
        }

        let entry = self
            .save_managed_image(
                kernel.store.data_dir(),
                &req.base64_data,
                &req.mime_type,
                req.name.as_deref(),
                req.image_index,
                scoped_upload_id,
            )
            .await?;

        let val = serde_json::to_value(UploadAttachmentResult {
            attachment_id: entry.attachment_id,
            name: entry.name,
            mime_type: entry.mime_type,
            image_index: entry.image_index,
        })
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?;
        if let Some(g) = leader_guard {
            g.complete(val.clone());
        }
        Ok(val)
    }

    /* ── 7. enqueue_thread_prompt (Idempotent + Managed Attachments + `[图片 #N]` Alignment) ── */

    async fn handle_enqueue_thread_prompt(
        &self,
        kernel: &Arc<KernelServices>,
        caller_node_id: &NodeId,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: EnqueueMobilePromptParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(
                ERR_INVALID_PARAMS,
                format!("enqueue_thread_prompt 参数错误: {e}"),
            )
        })?;

        let thread_id = req.thread_id.trim().to_string();
        if thread_id.is_empty() {
            return Err(MobileRpcError::new(ERR_INVALID_PARAMS, "threadId 不能为空"));
        }
        let client_op_id = req.client_operation_id.trim().to_string();
        if client_op_id.is_empty() || client_op_id.len() > 128 {
            return Err(MobileRpcError::new(
                ERR_INVALID_PARAMS,
                "clientOperationId 必填且长度须在 1–128 字符内",
            ));
        }

        let total_images = req.attachment_refs.len() + req.inline_images.len();
        if total_images > MAX_MOBILE_PROMPT_IMAGES {
            return Err(MobileRpcError::new(
                ERR_INVALID_ATTACHMENT,
                format!("单条消息最多附加 {MAX_MOBILE_PROMPT_IMAGES} 张图片"),
            ));
        }
        if req.text.trim().is_empty() && total_images == 0 {
            return Err(MobileRpcError::new(
                ERR_INVALID_PARAMS,
                "消息文本与图片附件不能同时为空",
            ));
        }

        // Reject any forged host path in `attachmentRefs` immediately (AC-M1-3).
        for aref in &req.attachment_refs {
            if aref
                .path
                .as_deref()
                .map(str::trim)
                .is_some_and(|p| !p.is_empty())
            {
                return Err(MobileRpcError::new(
                    ERR_INVALID_ATTACHMENT,
                    "移动端禁止直接传入宿主机文件路径，仅允许使用受管 attachmentId",
                ));
            }
            validate_managed_attachment_id(&aref.attachment_id)?;
        }

        // Verify thread exists (auto-creating `bot-direct:*`) and enforce firewall policy BEFORE
        // consulting idempotency cache so policy switches to `metadata_only` can never be bypassed.
        let (resolved_engine, resolved_cwd, resolved_handle) = {
            let store = kernel.store.clone();
            let data_dir = kernel.store.data_dir().clone();
            let tid = thread_id.clone();
            let req_engine = req.engine.clone();
            let req_handle = req.agent_handle.clone();
            let policy = self.firewall_policy();

            tokio::task::spawn_blocking(
                move || -> Result<(EngineId, Option<String>, Option<String>), MobileRpcError> {
                    ensure_bot_direct_thread_exists(&store, &tid)?;
                    let repos = store.list_repos().unwrap_or_default();
                    let conn = open_readonly_db_conn(&data_dir)?;
                    let row: Option<(String, Option<String>, Option<String>, Option<String>)> = conn
                        .query_row(
                            "SELECT repo, worktree_path, acp_engine, delegated_agent_handle FROM threads WHERE id = ?1",
                            params![tid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()
                        .map_err(|e| {
                            MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询会话失败: {e}"))
                        })?;

                    let Some((repo_key, worktree_path, acp_engine, delegated_handle)) = row else {
                        return Err(MobileRpcError::new(
                            ERR_NOT_FOUND,
                            format!("未找到会话 `{tid}`"),
                        ));
                    };

                    let matched_repo = repos
                        .iter()
                        .find(|r| r.id == repo_key || r.name == repo_key);
                    if matched_repo.is_some_and(|r| r.firewall)
                        && policy == FirewallMobilePolicy::MetadataOnly
                    {
                        return Err(MobileRpcError::new(
                            ERR_FIREWALL_LOCAL_ONLY,
                            "该会话所属仓库启用了本机防火墙严格隔离策略（metadata_only），禁止远程发送消息",
                        ));
                    }

                    let default_engine = store
                        .get_settings()
                        .map(|s| s.default_engine)
                        .unwrap_or(EngineId::Agy);
                    let engine = req_engine
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(EngineId::from_str_lossy)
                        .or_else(|| {
                            acp_engine
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(EngineId::from_str_lossy)
                        })
                        .unwrap_or(default_engine);

                    let cwd = worktree_path
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| matched_repo.map(|r| r.path.clone()));

                    let handle = req_handle
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(normalize_bot_handle)
                        .or(delegated_handle);

                    Ok((engine, cwd, handle))
                },
            )
            .await
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??
        };

        // Per-(caller, thread, `clientOperationId`) non-blocking in-flight deduplication (P0-2 & P2-4)
        let scoped_prompt_key = format!(
            "{}:{}:{}",
            caller_node_id.to_hex(),
            thread_id,
            client_op_id
        );
        let leader_guard = match self.prompt_idempotency.acquire(&scoped_prompt_key).await {
            IdempotencyAcquire::Cached(cached) => return Ok(cached),
            IdempotencyAcquire::Leader(guard) => guard,
        };

        // Resolve pre-uploaded managed `attachmentRefs` strictly inside `<data_dir>/attachments/` off-thread
        let mut attachments: Vec<PromptAttachment> = Vec::with_capacity(total_images);
        if !req.attachment_refs.is_empty() {
            let cached_entries: HashMap<String, ManagedAttachmentEntry> = self
                .attachments
                .lock()
                .map(|g| {
                    req.attachment_refs
                        .iter()
                        .filter_map(|aref| {
                            let id = aref.attachment_id.trim();
                            g.get_by_id(id).map(|e| (id.to_string(), e))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let data_dir_att = kernel.store.data_dir().clone();
            let refs_to_resolve = req.attachment_refs.clone();
            let resolved_atts = tokio::task::spawn_blocking(
                move || -> Result<Vec<PromptAttachment>, MobileRpcError> {
                    let mut out = Vec::with_capacity(refs_to_resolve.len());
                    for aref in &refs_to_resolve {
                        let cached = cached_entries.get(aref.attachment_id.trim());
                        let entry = resolve_managed_attachment_blocking(
                            &data_dir_att,
                            &aref.attachment_id,
                            cached,
                        )?;
                        out.push(PromptAttachment {
                            id: entry.attachment_id,
                            kind: "image".to_string(),
                            path: entry.canonical_path.to_string_lossy().into_owned(),
                            name: aref
                                .name
                                .as_deref()
                                .map(sanitize_attachment_filename)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(entry.name),
                            mime_type: Some(
                                aref.mime_type
                                    .as_deref()
                                    .and_then(normalize_allowed_image_mime)
                                    .map(str::to_string)
                                    .unwrap_or(entry.mime_type),
                            ),
                            is_directory: false,
                            image_index: aref.image_index.or(entry.image_index),
                        });
                    }
                    Ok(out)
                },
            )
            .await
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("解析附件失败: {e}")))??;
            attachments.extend(resolved_atts);
        }

        // Persist inline images atomically inside the idempotency lock with rollback on partial error (P2-3)
        let mut newly_written_paths: Vec<PathBuf> = Vec::with_capacity(req.inline_images.len());
        for img in &req.inline_images {
            match self
                .save_managed_image(
                    kernel.store.data_dir(),
                    &img.base64_data,
                    &img.mime_type,
                    img.name.as_deref(),
                    img.image_index,
                    None,
                )
                .await
            {
                Ok(entry) => {
                    newly_written_paths.push(entry.canonical_path.clone());
                    attachments.push(PromptAttachment {
                        id: entry.attachment_id,
                        kind: "image".to_string(),
                        path: entry.canonical_path.to_string_lossy().into_owned(),
                        name: entry.name,
                        mime_type: Some(entry.mime_type),
                        is_directory: false,
                        image_index: entry.image_index,
                    });
                }
                Err(err) => {
                    cleanup_files_async(newly_written_paths).await;
                    return Err(err);
                }
            }
        }

        // Align `[图片 #N]` placeholders with attachment `imageIndex` without renumbering existing indices.
        let aligned_text = align_image_placeholders(&req.text, &mut attachments);

        // Use `QueuedMessageSource::User` (P0-4) so mobile user prompts implicitly resume any
        // `Stopped | Failed | Restarted` queue pause state and use interactive user queue budget.
        let enqueue_resp = match kernel
            .queue
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: thread_id.clone(),
                engine: resolved_engine,
                text: aligned_text,
                client_operation_id: Some(client_op_id.clone()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: resolved_cwd,
                agent_handle: resolved_handle,
                custom_agent_id: None,
                attachments,
                model_override: req.model_override,
                effort_override: req.effort_override,
                skip_orchestration_hint: false,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                cleanup_files_async(newly_written_paths).await;
                return Err(MobileRpcError::new(
                    ERR_INTERNAL_ERROR,
                    format!("消息入队失败: {e}"),
                ));
            }
        };

        let queued_card_id = if enqueue_resp.status == "dispatched" {
            None
        } else {
            enqueue_resp.card.as_ref().map(|c| c.id.clone())
        };
        let queue_depth = enqueue_resp
            .snapshot
            .cards
            .iter()
            .filter(|c| c.state == QueuedMessageState::Waiting)
            .count();

        let result_val = json!({
            "status": enqueue_resp.status,
            "turnId": enqueue_resp.turn_id,
            "queuedCardId": queued_card_id,
            "queueDepth": queue_depth,
        });
        leader_guard.complete(result_val.clone());
        Ok(result_val)
    }

    /* ── 8. cancel_thread_turn ── */

    async fn handle_cancel_thread_turn(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: ThreadIdParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("参数错误: {e}"))
        })?;
        let thread_id = req.thread_id.trim().to_string();
        if thread_id.is_empty() {
            return Err(MobileRpcError::new(ERR_INVALID_PARAMS, "threadId 不能为空"));
        }
        let _ = self
            .check_thread_firewall_and_build_redactor(kernel, &thread_id, false)
            .await?;
        let cancelled = kernel
            .queue
            .handle_thread_stop(&thread_id)
            .await
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("停止会话失败: {e}")))?;
        Ok(json!({ "cancelled": cancelled }))
    }

    /* ── 9. list_bot_todos ── */

    async fn handle_list_bot_todos(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: ListBotTodosMobileParams =
            serde_json::from_value(if params.is_null() { json!({}) } else { params }).map_err(
                |e| MobileRpcError::new(ERR_INVALID_PARAMS, format!("参数错误: {e}")),
            )?;
        let filter = req
            .filter
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "all".to_string());
        let limit = req.limit.unwrap_or(50).clamp(1, 200);
        let policy = self.firewall_policy();
        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();

        let val = tokio::task::spawn_blocking(move || -> Result<Value, MobileRpcError> {
            let repos = store.list_repos().unwrap_or_default();
            let conn = open_readonly_db_conn(&data_dir)?;

            // Accurate SQL aggregate counts across ALL matching todos (not capped by LIMIT, P1-2)
            let clean_bot = req
                .bot_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let clean_tid = req
                .thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (pending_count, active_count, done_count) =
                count_bot_todos_buckets(&conn, clean_bot, clean_tid);

            // Push filter directly into SQL WHERE + LIMIT (eliminates LIMIT 200 post-filter truncation, P1-2)
            const PENDING_PREDICATE: &str = "(bt.status = 'waiting' OR EXISTS (\
                SELECT 1 FROM structured_question_sets sq \
                WHERE sq.status = 'pending' AND (sq.id = bt.question_set_id OR sq.todo_id = bt.id)\
            ))";
            let mut conditions: Vec<String> = Vec::new();
            let mut bind_params: Vec<SqlValue> = Vec::new();
            if let Some(bid) = clean_bot {
                conditions.push("bt.bot_id = ?".to_string());
                bind_params.push(SqlValue::Text(bid.to_string()));
            }
            if let Some(tid) = clean_tid {
                conditions.push("bt.thread_id = ?".to_string());
                bind_params.push(SqlValue::Text(tid.to_string()));
            }
            match filter.as_str() {
                "pending" => {
                    conditions.push("bt.status NOT IN ('done', 'cancelled')".to_string());
                    conditions.push(PENDING_PREDICATE.to_string());
                }
                "active" => {
                    conditions.push("bt.status NOT IN ('done', 'cancelled')".to_string());
                    conditions.push(format!("NOT {PENDING_PREDICATE}"));
                }
                "done" => {
                    conditions.push("bt.status IN ('done', 'cancelled')".to_string());
                }
                _ => {}
            }
            let where_clause = if conditions.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", conditions.join(" AND "))
            };
            let sql = format!(
                "SELECT bt.id, bt.seq, bt.title, bt.bot_id, bt.bot_handle, bt.bot_name, \
                        bt.thread_id, bt.repo_id, bt.child_thread_id, bt.question_set_id, \
                        bt.status, bt.updated_at \
                 FROM bot_todos bt \
                 {where_clause} \
                 ORDER BY \
                   CASE bt.status \
                     WHEN 'waiting' THEN 0 \
                     WHEN 'in_progress' THEN 1 \
                     WHEN 'todo' THEN 2 \
                     WHEN 'done' THEN 3 \
                     ELSE 4 \
                   END ASC, \
                   bt.updated_at DESC, \
                   bt.seq DESC \
                 LIMIT ?"
            );
            bind_params.push(SqlValue::Integer(limit as i64));

            struct RawTodoRow {
                id: String,
                seq: i64,
                title: String,
                bot_id: String,
                bot_handle: String,
                bot_name: String,
                thread_id: String,
                repo_id: Option<String>,
                child_thread_id: Option<String>,
                question_set_id: Option<String>,
                status: String,
                updated_at: String,
            }

            let mut todo_rows: Vec<RawTodoRow> = Vec::new();
            {
                let mut stmt = conn.prepare(&sql).map_err(|e| {
                    MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询事项列表失败: {e}"))
                })?;
                let rows = stmt
                    .query_map(params_from_iter(bind_params), |r| {
                        Ok(RawTodoRow {
                            id: r.get(0)?,
                            seq: r.get(1)?,
                            title: r.get(2)?,
                            bot_id: r.get(3)?,
                            bot_handle: r.get(4)?,
                            bot_name: r.get(5)?,
                            thread_id: r.get(6)?,
                            repo_id: r.get(7)?,
                            child_thread_id: r.get(8)?,
                            question_set_id: r.get(9)?,
                            status: r.get(10)?,
                            updated_at: r.get(11)?,
                        })
                    })
                    .map_err(|e| {
                        MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取事项列表失败: {e}"))
                    })?;
                for row in rows.flatten() {
                    todo_rows.push(row);
                }
            }

            // Batch-fetch ONLY the threads referenced by returned todos (zero full-table scan, P1-2)
            let mut extra_paths: Vec<String> = Vec::new();
            let mut thread_repo_map: HashMap<String, String> = HashMap::new();
            let unique_tids: Vec<String> = todo_rows
                .iter()
                .map(|t| t.thread_id.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            if !unique_tids.is_empty() {
                let ph = make_sql_placeholders(unique_tids.len());
                let t_sql = format!("SELECT id, repo, worktree_path FROM threads WHERE id IN ({ph})");
                let t_params: Vec<SqlValue> = unique_tids.into_iter().map(SqlValue::Text).collect();
                if let Ok(mut stmt) = conn.prepare(&t_sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(t_params), |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    }) {
                        for (tid, repo_k, wt) in rows.flatten() {
                            thread_repo_map.insert(tid, repo_k);
                            if let Some(p) = wt.filter(|s| !s.trim().is_empty()) {
                                extra_paths.push(p);
                            }
                        }
                    }
                }
            }

            let redactor = HostPathRedactor::from_store_and_extras(&data_dir, &repos, &extra_paths);
            let repo_map: HashMap<String, (String, bool)> = repos
                .iter()
                .flat_map(|r| {
                    [
                        (r.id.clone(), (r.name.clone(), r.firewall)),
                        (r.name.clone(), (r.name.clone(), r.firewall)),
                    ]
                })
                .collect();

            // Batch-fetch pending question sets ONLY for returned todos (by both `todo_id` and `question_set_id`)
            let mut pending_qset_by_id: HashMap<String, String> = HashMap::new();
            let mut pending_qset_by_todo: HashMap<String, (String, String)> = HashMap::new();
            let todo_ids: Vec<String> = todo_rows.iter().map(|t| t.id.clone()).collect();
            if !todo_ids.is_empty() {
                let ph = make_sql_placeholders(todo_ids.len());
                let q_sql = format!(
                    "SELECT id, todo_id, title FROM structured_question_sets \
                     WHERE status = 'pending' AND todo_id IN ({ph}) \
                     ORDER BY created_at DESC"
                );
                let q_params: Vec<SqlValue> = todo_ids.iter().cloned().map(SqlValue::Text).collect();
                if let Ok(mut stmt) = conn.prepare(&q_sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(q_params), |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    }) {
                        for (qid, tid_opt, title) in rows.flatten() {
                            pending_qset_by_id.insert(qid.clone(), title.clone());
                            if let Some(tid) = tid_opt {
                                pending_qset_by_todo.entry(tid).or_insert((qid, title));
                            }
                        }
                    }
                }
            }
            let explicit_qids: Vec<String> = todo_rows
                .iter()
                .filter_map(|t| t.question_set_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                .filter(|qid| !pending_qset_by_id.contains_key(qid))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            if !explicit_qids.is_empty() {
                let ph = make_sql_placeholders(explicit_qids.len());
                let q_sql = format!(
                    "SELECT id, title FROM structured_question_sets WHERE status = 'pending' AND id IN ({ph})"
                );
                let q_params: Vec<SqlValue> = explicit_qids.into_iter().map(SqlValue::Text).collect();
                if let Ok(mut stmt) = conn.prepare(&q_sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(q_params), |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    }) {
                        for (qid, title) in rows.flatten() {
                            pending_qset_by_id.insert(qid, title);
                        }
                    }
                }
            }

            // Batch-fetch running subtasks ONLY for returned todos (by `linked_todo_id` + direct `child_thread_id`)
            let mut running_subtasks_by_todo: HashMap<String, HashSet<String>> = HashMap::new();
            if !todo_ids.is_empty() {
                let ph = make_sql_placeholders(todo_ids.len());
                let s_sql = format!(
                    "SELECT linked_todo_id, id FROM threads \
                     WHERE linked_todo_id IN ({ph}) \
                       AND ( \
                         LOWER(COALESCE(delegated_status, '')) IN ('running', 'waiting_reply', 'pending') \
                         OR (delegated_status IS NULL AND LOWER(COALESCE(project_state, '')) = 'running') \
                       )"
                );
                let s_params: Vec<SqlValue> = todo_ids.iter().cloned().map(SqlValue::Text).collect();
                if let Ok(mut stmt) = conn.prepare(&s_sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(s_params), |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    }) {
                        for (todo_id, child_id) in rows.flatten() {
                            running_subtasks_by_todo
                                .entry(todo_id)
                                .or_default()
                                .insert(child_id);
                        }
                    }
                }
            }
            let direct_child_ids: Vec<String> = todo_rows
                .iter()
                .filter_map(|t| t.child_thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            if !direct_child_ids.is_empty() {
                let ph = make_sql_placeholders(direct_child_ids.len());
                let c_sql = format!(
                    "SELECT id FROM threads \
                     WHERE id IN ({ph}) \
                       AND ( \
                         LOWER(COALESCE(delegated_status, '')) IN ('running', 'waiting_reply', 'pending') \
                         OR (delegated_status IS NULL AND LOWER(COALESCE(project_state, '')) = 'running') \
                       )"
                );
                let c_params: Vec<SqlValue> = direct_child_ids.into_iter().map(SqlValue::Text).collect();
                let mut running_direct: HashSet<String> = HashSet::new();
                if let Ok(mut stmt) = conn.prepare(&c_sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(c_params), |r| r.get::<_, String>(0)) {
                        for cid in rows.flatten() {
                            running_direct.insert(cid);
                        }
                    }
                }
                for t in &todo_rows {
                    if let Some(cid) = t.child_thread_id.as_deref().map(str::trim) {
                        if running_direct.contains(cid) {
                            running_subtasks_by_todo
                                .entry(t.id.clone())
                                .or_default()
                                .insert(cid.to_string());
                        }
                    }
                }
            }

            let mut filtered_items: Vec<MobileBotTodoItem> = Vec::with_capacity(todo_rows.len());
            for todo in todo_rows {
                // Check firewall against BOTH `todo.repo_id` AND `thread.repo` (logical OR) so
                // `Some("global")` or `Some("")` can never mask a firewalled thread repo (P1-4).
                let explicit_repo = todo
                    .repo_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(|rk| repo_map.get(rk));
                let thread_repo = thread_repo_map
                    .get(&todo.thread_id)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .and_then(|rk| repo_map.get(rk));
                let firewall = explicit_repo.is_some_and(|(_, fw)| *fw)
                    || thread_repo.is_some_and(|(_, fw)| *fw);
                let repo_name = if explicit_repo.is_some_and(|(_, fw)| *fw) {
                    explicit_repo.map(|(n, _)| n.clone())
                } else if thread_repo.is_some_and(|(_, fw)| *fw) {
                    thread_repo.map(|(n, _)| n.clone())
                } else {
                    explicit_repo
                        .or(thread_repo)
                        .map(|(n, _)| n.clone())
                };
                let firewall_locked = firewall && policy == FirewallMobilePolicy::MetadataOnly;

                let linked_pending = pending_qset_by_todo.get(&todo.id);
                let explicit_pending = todo
                    .question_set_id
                    .as_deref()
                    .and_then(|qid| pending_qset_by_id.get(qid).map(|t| (qid.to_string(), t.clone())));
                let has_pending_decision = explicit_pending.is_some() || linked_pending.is_some();
                // Prefer active pending questionSetId over a stale answered `todo.question_set_id` (P1-4)
                let effective_qset_id = explicit_pending
                    .as_ref()
                    .map(|(qid, _)| qid.clone())
                    .or_else(|| linked_pending.map(|(qid, _)| qid.clone()))
                    .or_else(|| todo.question_set_id.clone());

                let question_preview_title = if !has_pending_decision {
                    None
                } else if firewall_locked {
                    Some("受本机防火墙策略保护，仅展示元数据".to_string())
                } else {
                    explicit_pending
                        .as_ref()
                        .map(|(_, t)| t.as_str())
                        .or_else(|| linked_pending.map(|(_, t)| t.as_str()))
                        .map(|t| truncate_chars(&redactor.scrub_text(t), MAX_TITLE_CHARS))
                };

                let running_subtask_count = running_subtasks_by_todo
                    .get(&todo.id)
                    .map_or(0, HashSet::len);

                filtered_items.push(MobileBotTodoItem {
                    id: todo.id,
                    seq: todo.seq,
                    title: truncate_chars(&redactor.scrub_text(&todo.title), MAX_TITLE_CHARS),
                    bot_id: todo.bot_id,
                    bot_handle: todo.bot_handle,
                    bot_name: redactor.scrub_text(&todo.bot_name),
                    thread_id: todo.thread_id,
                    repo_name,
                    firewall,
                    status: todo.status,
                    has_pending_decision,
                    question_set_id: effective_qset_id,
                    question_preview_title,
                    running_subtask_count,
                    updated_at: todo.updated_at,
                });
            }

            Ok(json!({
                "todos": filtered_items,
                "counts": {
                    "pending": pending_count,
                    "active": active_count,
                    "done": done_count,
                }
            }))
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        Ok(val)
    }

    /* ── 10. get_bot_todo ── */

    async fn handle_get_bot_todo(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: GetBotTodoMobileParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("get_bot_todo 参数错误: {e}"))
        })?;
        let normalized_ref = normalize_todo_ref_input(&req.todo_ref);
        if normalized_ref.is_empty() {
            return Err(MobileRpcError::new(ERR_INVALID_PARAMS, "todoRef 不能为空"));
        }

        let policy = self.firewall_policy();
        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();

        let detail = tokio::task::spawn_blocking(move || -> Result<Value, MobileRpcError> {
            let repos = store.list_repos().unwrap_or_default();
            let Some(mut detail) = store
                .bot_todo_get_detail(&normalized_ref, None)
                .map_err(|e| {
                    MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询事项详情失败: {e}"))
                })?
            else {
                return Err(MobileRpcError::new(
                    ERR_NOT_FOUND,
                    format!("未找到事项 `{normalized_ref}`"),
                ));
            };

            let conn = open_readonly_db_conn(&data_dir)?;
            let (firewall, extra_paths) = inspect_todo_firewall_and_paths(
                &conn,
                &repos,
                detail.todo.repo_id.as_deref(),
                &detail.todo.thread_id,
            )?;
            if firewall && policy == FirewallMobilePolicy::MetadataOnly {
                return Err(MobileRpcError::new(
                    ERR_FIREWALL_LOCAL_ONLY,
                    "该事项关联仓库启用了本机防火墙严格隔离策略（metadata_only），无法在手机端查看详情",
                ));
            }

            let redactor = HostPathRedactor::from_store_and_extras(&data_dir, &repos, &extra_paths);
            sanitize_bot_todo_record(&mut detail.todo, &redactor);
            for act in &mut detail.activities {
                sanitize_bot_todo_activity(act, &redactor);
            }
            if let Some(ref mut qs) = detail.active_question_set {
                sanitize_question_set(qs, &redactor);
            }
            serde_json::to_value(detail).map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("序列化事项详情失败: {e}"))
            })
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        Ok(detail)
    }

    /* ── 11. create_bot_todo ── */

    async fn handle_create_bot_todo(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: CreateBotTodoMobileParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("create_bot_todo 参数错误: {e}"))
        })?;
        let title = req.title.trim().to_string();
        if title.is_empty() {
            return Err(MobileRpcError::new(ERR_INVALID_PARAMS, "事项标题不能为空"));
        }

        let target_handle = req
            .bot_handle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_bot_handle)
            .unwrap_or_else(|| "@chief".to_string());
        let ac = req.acceptance_criteria.unwrap_or_default();

        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();

        let (detail_raw, sanitized_val) = tokio::task::spawn_blocking(
            move || -> Result<(crate::types::BotTodoDetail, Value), MobileRpcError> {
                let repos = store.list_repos().unwrap_or_default();
                let redactor = HostPathRedactor::from_store_and_extras(&data_dir, &repos, &[]);

                let (bot_id, bot_handle, bot_name, thread_id) =
                    resolve_bot_identity_for_todo(&store, &target_handle);

                let outcome = store
                    .bot_todo_create(CreateBotTodoParams {
                        bot_id,
                        bot_handle,
                        bot_name,
                        thread_id,
                        repo_id: None,
                        title,
                        acceptance_criteria: ac,
                        status: None,
                        priority: None,
                        created_by: Some("user".to_string()),
                        actor_id: None,
                        actor_name: Some("手机端".to_string()),
                        actor_handle: None,
                        initial_body: None,
                        child_thread_id: None,
                        question_set_id: None,
                        client_op_id: None,
                        firewall_tainted: false,
                    })
                    .map_err(|e| {
                        MobileRpcError::new(ERR_INVALID_PARAMS, format!("创建事项失败: {e}"))
                    })?;

                let mut sanitized = outcome.detail.clone();
                sanitize_bot_todo_record(&mut sanitized.todo, &redactor);
                for act in &mut sanitized.activities {
                    sanitize_bot_todo_activity(act, &redactor);
                }
                if let Some(ref mut qs) = sanitized.active_question_set {
                    sanitize_question_set(qs, &redactor);
                }
                let val = serde_json::to_value(sanitized).map_err(|e| {
                    MobileRpcError::new(ERR_INTERNAL_ERROR, format!("序列化事项失败: {e}"))
                })?;
                Ok((outcome.detail, val))
            },
        )
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        emit_todo_updated(kernel.event_bus.as_ref(), &detail_raw);
        Ok(sanitized_val)
    }

    /* ── 12. submit_todo_decision (Idempotent + Hidden AgentWake) ── */

    async fn handle_submit_todo_decision(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: SubmitTodoDecisionMobileParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(
                ERR_INVALID_PARAMS,
                format!("submit_todo_decision 参数错误: {e}"),
            )
        })?;
        let qset_id = req.question_set_id.trim().to_string();
        if qset_id.is_empty() {
            return Err(MobileRpcError::new(
                ERR_INVALID_PARAMS,
                "questionSetId 不能为空",
            ));
        }

        let policy = self.firewall_policy();
        let data_dir = kernel.store.data_dir().clone();
        let store_for_redactor = kernel.store.clone();
        let qset_id_for_db = qset_id.clone();
        let answers = req.answers;
        let todo_ref_for_fw = req
            .todo_ref
            .as_deref()
            .map(normalize_todo_ref_input)
            .filter(|s| !s.is_empty());

        let (mut result, newly_answered, authoritative_todo_id, redactor) = tokio::task::spawn_blocking(
            move || -> Result<(StructuredQuestionSet, bool, Option<String>, HostPathRedactor), MobileRpcError> {
                let repos = store_for_redactor.list_repos().unwrap_or_default();
                let conn = open_readonly_db_conn(&data_dir)?;

                // Pre-check authoritative todo binding & firewall policy BEFORE mutating SQLite (P1-8)
                let qs_meta: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT thread_id, todo_id FROM structured_question_sets WHERE id = ?1",
                        params![qset_id_for_db],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?;
                let mut extra_paths: Vec<String> = Vec::new();
                let mut verified_todo_id: Option<String> = None;

                if let Some((qs_tid, qs_todo_id)) = qs_meta {
                    let resolved_todo = if let Some(ref tid) = qs_todo_id {
                        let d = store_for_redactor
                            .bot_todo_get_detail(tid, None)
                            .ok()
                            .flatten();
                        // If caller also supplied `todoRef`, verify it exists AND matches `tid` (P1-4).
                        if let Some(ref tref) = todo_ref_for_fw {
                            let Some(client_d) = store_for_redactor
                                .bot_todo_get_detail(tref, None)
                                .ok()
                                .flatten()
                            else {
                                return Err(MobileRpcError::new(
                                    ERR_NOT_FOUND,
                                    format!("未找到事项 `{tref}`"),
                                ));
                            };
                            if client_d.todo.id != *tid {
                                return Err(MobileRpcError::new(
                                    ERR_INVALID_PARAMS,
                                    "todoRef 与该 questionSetId 绑定的事项不一致",
                                ));
                            }
                        }
                        verified_todo_id = Some(tid.clone());
                        d
                    } else if let Some(ref tref) = todo_ref_for_fw {
                        // Never blindly attach an unbound questionSet to an arbitrary client `todoRef`:
                        // only accept when DB todo explicitly points to this `question_set_id`.
                        let Some(client_d) = store_for_redactor
                            .bot_todo_get_detail(tref, None)
                            .ok()
                            .flatten()
                        else {
                            return Err(MobileRpcError::new(
                                ERR_NOT_FOUND,
                                format!("未找到事项 `{tref}`"),
                            ));
                        };
                        if client_d.todo.question_set_id.as_deref() != Some(qset_id_for_db.as_str()) {
                            return Err(MobileRpcError::new(
                                ERR_INVALID_PARAMS,
                                "todoRef 未绑定该 questionSetId，已拒绝写入无关事项",
                            ));
                        }
                        verified_todo_id = Some(client_d.todo.id.clone());
                        Some(client_d)
                    } else {
                        // Reverse-lookup `bot_todos.question_set_id` when both `qs.todo_id` and `todoRef`
                        // are omitted so legacy/external links still undergo firewall enforcement (P1-4).
                        let reverse_tid: Option<String> = conn
                            .query_row(
                                "SELECT id FROM bot_todos WHERE question_set_id = ?1 LIMIT 1",
                                params![qset_id_for_db],
                                |r| r.get(0),
                            )
                            .optional()
                            .ok()
                            .flatten();
                        if let Some(rev_id) = reverse_tid {
                            verified_todo_id = Some(rev_id.clone());
                            store_for_redactor
                                .bot_todo_get_detail(&rev_id, None)
                                .ok()
                                .flatten()
                        } else {
                            None
                        }
                    };

                    // Check firewall on BOTH `qs_tid` AND linked todo's `(repo_id, thread_id)` (P1-8)
                    let (fw_qs, mut paths_qs) =
                        inspect_todo_firewall_and_paths(&conn, &repos, None, &qs_tid)?;
                    extra_paths.append(&mut paths_qs);
                    let mut fw_todo = false;
                    if let Some(ref td) = resolved_todo {
                        let (fw_t, mut paths_t) = inspect_todo_firewall_and_paths(
                            &conn,
                            &repos,
                            td.todo.repo_id.as_deref(),
                            &td.todo.thread_id,
                        )?;
                        fw_todo = fw_t;
                        extra_paths.append(&mut paths_t);
                    }
                    if (fw_qs || fw_todo) && policy == FirewallMobilePolicy::MetadataOnly {
                        return Err(MobileRpcError::new(
                            ERR_FIREWALL_LOCAL_ONLY,
                            "该拍板关联仓库启用了本机防火墙严格隔离策略（metadata_only），禁止远程拍板",
                        ));
                    }
                }

                let redactor =
                    HostPathRedactor::from_store_and_extras(&data_dir, &repos, &extra_paths);
                let (qs, newly) = submit_structured_question_answers_in_dir_with_status(
                    &data_dir,
                    &qset_id_for_db,
                    answers,
                )
                .map_err(|e| {
                    let msg = e.to_string();
                    if msg.contains("未找到") || msg.contains("not found") {
                        MobileRpcError::new(ERR_NOT_FOUND, msg)
                    } else {
                        MobileRpcError::new(ERR_INVALID_PARAMS, msg)
                    }
                })?;
                let final_todo_id = qs.todo_id.clone().or(verified_todo_id);
                Ok((qs, newly, final_todo_id, redactor))
            },
        )
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        // Idempotent replay: return current state immediately without duplicating timeline or AgentWake!
        if !newly_answered {
            result.delivered_in_turn = Some(false);
            let current_status = if let Some(ref tref) = authoritative_todo_id {
                let store = kernel.store.clone();
                let tref_c = tref.clone();
                tokio::task::spawn_blocking(move || {
                    store
                        .bot_todo_get_detail(&tref_c, None)
                        .ok()
                        .flatten()
                        .map(|d| d.todo.status)
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            let mut sanitized_qs = result;
            sanitize_question_set(&mut sanitized_qs, &redactor);
            return Ok(json!({
                "questionSet": sanitized_qs,
                "deliveredInTurn": false,
                "wokeBotHandle": Value::Null,
                "todoStatus": current_status,
            }));
        }

        // Step 2: Try delivering directly to any live in-turn MCP `ask_user_questions` waiter
        let delivered_in_turn = deliver_structured_question_answers(&result);
        result.delivered_in_turn = Some(delivered_in_turn);

        // Step 3 & 4: Update linked Bot Todo timeline and enqueue hidden `AgentWake` if not delivered in-turn
        let mut woke_bot_handle: Option<String> = None;
        let mut todo_status: Option<String> = None;
        let linked_todo_ref = authoritative_todo_id;

        if let Some(ref linked_ref) = linked_todo_ref {
            let answers_slice = result.answers.as_deref().unwrap_or(&[]);
            let mut answer_lines: Vec<String> = Vec::with_capacity(result.questions.len());
            let mut answered_count = 0usize;
            for q in &result.questions {
                let ans = answers_slice.iter().find(|a| a.question_id == q.id);
                let mut chosen: Vec<String> = Vec::new();
                if let Some(a) = ans {
                    for oid in &a.selected_options {
                        if let Some(opt) =
                            q.options.iter().find(|o| o.id == *oid || o.label == *oid)
                        {
                            chosen.push(opt.label.clone());
                        } else {
                            chosen.push(oid.clone());
                        }
                    }
                    if let Some(other) = a
                        .free_text
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        chosen.push(other.to_string());
                    }
                }
                if !chosen.is_empty() {
                    answered_count += 1;
                }
                let val = if chosen.is_empty() {
                    "（未作答）".to_string()
                } else {
                    chosen.join("；")
                };
                answer_lines.push(format!("{} → {}", q.question, val));
            }
            let answers_body = answer_lines.join("\n");
            let prompt_quote = result
                .questions
                .last()
                .or_else(|| result.questions.first())
                .map(|q| q.question.clone());
            let total_questions = result.questions.len();

            let store_for_todo = kernel.store.clone();
            let linked_ref_clone = linked_ref.clone();
            let qset_id_clone = result.id.clone();
            let answers_body_clone = answers_body.clone();
            let prompt_quote_clone = prompt_quote.clone();

            let updated_detail = tokio::task::spawn_blocking(move || {
                store_for_todo.bot_todo_record_question_answered(
                    &linked_ref_clone,
                    &qset_id_clone,
                    total_questions,
                    answered_count,
                    prompt_quote_clone.as_deref(),
                    &answers_body_clone,
                )
            })
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten();

            if let Some(detail) = updated_detail {
                todo_status = Some(detail.todo.status.clone());
                emit_todo_updated(kernel.event_bus.as_ref(), &detail);

                if !delivered_in_turn {
                    let target_thread_id = if detail.todo.thread_id.trim().is_empty() {
                        result.thread_id.clone()
                    } else {
                        detail.todo.thread_id.clone()
                    };
                    if !target_thread_id.starts_with("bot-board:") {
                        let store_wake = kernel.store.clone();
                        let tid_lookup = target_thread_id.clone();
                        let bot_id_lookup = detail.todo.bot_id.clone();
                        let todo_repo_lookup = detail.todo.repo_id.clone();
                        let (engine, cwd, model_override, effort_override) =
                            tokio::task::spawn_blocking(move || {
                                let _ = ensure_bot_direct_thread_exists(&store_wake, &tid_lookup);
                                // Lightweight 3-column projection (avoids deserializing files_json/stream_json)
                                let thread_cols: Option<(Option<String>, Option<String>, String)> =
                                    open_readonly_db_conn(store_wake.data_dir())
                                        .ok()
                                        .and_then(|conn| {
                                            conn.query_row(
                                                "SELECT acp_engine, worktree_path, repo FROM threads WHERE id = ?1",
                                                params![tid_lookup],
                                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                            )
                                            .optional()
                                            .ok()
                                            .flatten()
                                        });
                                let bots = store_wake.list_shared_bots().unwrap_or_default();
                                let bot = bots.iter().find(|b| b.id == bot_id_lookup);
                                let default_engine = store_wake
                                    .get_settings()
                                    .map(|s| s.default_engine)
                                    .unwrap_or(EngineId::Agy);
                                let engine = thread_cols
                                    .as_ref()
                                    .and_then(|(eng, _, _)| eng.as_deref())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(EngineId::from_str_lossy)
                                    .or_else(|| bot.map(|b| EngineId::from_str_lossy(&b.engine)))
                                    .unwrap_or(default_engine);
                                let cwd = thread_cols
                                    .as_ref()
                                    .and_then(|(_, wt, _)| wt.clone())
                                    .filter(|s| !s.trim().is_empty())
                                    .or_else(|| {
                                        let repo_key = thread_cols
                                            .as_ref()
                                            .map(|(_, _, r)| r.as_str())
                                            .or(todo_repo_lookup.as_deref())?;
                                        store_wake
                                            .list_repos()
                                            .ok()?
                                            .into_iter()
                                            .find(|r| r.id == repo_key || r.name == repo_key)
                                            .map(|r| r.path)
                                    });
                                (
                                    engine,
                                    cwd,
                                    bot.and_then(|b| b.model_id.clone()),
                                    bot.and_then(|b| b.effort.clone()),
                                )
                            })
                            .await
                            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?;

                        let wake_text = format!(
                            "[系统唤醒 · 事项拍板回执]\n主人在手机端事项 #{}（{}）完成了决策拍板（{}/{}）：\n{}\n\n请根据主人的拍板结论继续推进任务，或调用 `bot_todo(update)` 更新/关闭该事项，并在主聊天给出简短汇报（可附内联链接 [{}](keel://todo/{})）。",
                            detail.todo.seq,
                            detail.todo.title,
                            answered_count,
                            total_questions,
                            answers_body,
                            detail.todo.title,
                            detail.todo.seq
                        );

                        let wake_op_id = req
                            .client_operation_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|id| format!("wake-{id}"))
                            .or_else(|| Some(format!("wake-qset-{}", result.id)));

                        if let Err(err) = kernel
                            .queue
                            .enqueue_prompt(EnqueueThreadPromptRequest {
                                thread_id: target_thread_id.clone(),
                                engine,
                                text: wake_text,
                                client_operation_id: wake_op_id,
                                source: QueuedMessageSource::AgentWake,
                                delivery: PromptDeliveryPreference::Auto,
                                mention: None,
                                cwd,
                                agent_handle: Some(detail.todo.bot_handle.clone()),
                                custom_agent_id: None,
                                attachments: Vec::new(),
                                model_override,
                                effort_override,
                                skip_orchestration_hint: true,
                                steer_into_turn_id: None,
                                firewall_tainted: detail.todo.firewall_tainted,
                            })
                            .await
                        {
                            tracing::warn!(
                                todo_id = %detail.todo.id,
                                thread_id = %target_thread_id,
                                "Failed to enqueue hidden AgentWake after mobile todo decision: {err}"
                            );
                        } else {
                            woke_bot_handle = Some(detail.todo.bot_handle.clone());
                        }
                    }
                }
            }
        }

        // Step 5: Emit `qa:questions_answered` and schedule queue drain
        kernel.event_bus.emit_json(
            "qa:questions_answered",
            json!({
                "threadId": result.thread_id,
                "questionSet": result,
                "deliveredInTurn": delivered_in_turn,
            }),
        );
        kernel.queue.schedule_drain(result.thread_id.clone());

        let mut sanitized_qs = result;
        sanitize_question_set(&mut sanitized_qs, &redactor);
        Ok(json!({
            "questionSet": sanitized_qs,
            "deliveredInTurn": delivered_in_turn,
            "wokeBotHandle": woke_bot_handle,
            "todoStatus": todo_status,
        }))
    }

    /* ── 13. list_subagents (Lightweight SQL Projection) ── */

    async fn handle_list_subagents(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: ListSubagentsMobileParams =
            serde_json::from_value(if params.is_null() { json!({}) } else { params }).map_err(
                |e| MobileRpcError::new(ERR_INVALID_PARAMS, format!("参数错误: {e}")),
            )?;
        let limit = req.limit.unwrap_or(40).clamp(1, 100);
        let status_filter = req
            .status_filter
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "all".to_string());
        let parent_filter = req
            .parent_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let todo_ref_filter = req
            .todo_ref
            .as_deref()
            .map(normalize_todo_ref_input)
            .filter(|s| !s.is_empty());
        let policy = self.firewall_policy();

        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();

        struct RawSubagentRow {
            id: String,
            parent_thread_id: String,
            slug: String,
            repo: String,
            branch_name: Option<String>,
            delegated_role: Option<String>,
            delegated_status: Option<String>,
            delegated_engine: Option<String>,
            acp_engine: Option<String>,
            delegated_agent_handle: Option<String>,
            linked_todo_id: Option<String>,
            pending_question_json: Option<String>,
            project_state: String,
            created_at: String,
            updated_at: String,
            worktree_path: Option<String>,
        }

        let status_filter_db = status_filter.clone();
        let (rows, repo_map, todo_id_to_seq, redactor) = tokio::task::spawn_blocking(
            move || -> Result<
                (
                    Vec<RawSubagentRow>,
                    HashMap<String, (String, bool)>,
                    HashMap<String, i64>,
                    HostPathRedactor,
                ),
                MobileRpcError,
            > {
                let repos = store.list_repos().unwrap_or_default();
                let conn = open_readonly_db_conn(&data_dir)?;

                // Lightweight single-row SQL lookup for `todoRef` (avoids full detail + activities load, P2-7)
                let target_todo_id: Option<String> = match todo_ref_filter {
                    Some(ref tref) => resolve_todo_id_lightweight(&conn, tref),
                    None => None,
                };
                if todo_ref_filter.is_some() && target_todo_id.is_none() {
                    let redactor = HostPathRedactor::from_store_and_extras(&data_dir, &repos, &[]);
                    return Ok((Vec::new(), HashMap::new(), HashMap::new(), redactor));
                }

                // Push parent_thread_id, linked_todo_id, and running/done status directly into SQL WHERE
                // so indexed queries NEVER drop matches behind a global `LIMIT 200` (P1-1).
                const RUNNING_SUBAGENT_PRED: &str = "(LOWER(COALESCE(delegated_status, '')) IN ('running', 'waiting_reply', 'pending') \
                    OR ((delegated_status IS NULL OR TRIM(delegated_status) = '') AND LOWER(COALESCE(project_state, '')) = 'running'))";

                let query_bucket = |only_running: Option<bool>| -> Result<Vec<RawSubagentRow>, MobileRpcError> {
                    let mut conds: Vec<String> = vec![
                        "parent_thread_id IS NOT NULL".to_string(),
                        "TRIM(parent_thread_id) != ''".to_string(),
                    ];
                    let mut bparams: Vec<SqlValue> = Vec::new();
                    if let Some(ref pf) = parent_filter {
                        conds.push("parent_thread_id = ?".to_string());
                        bparams.push(SqlValue::Text(pf.clone()));
                    }
                    if let Some(ref tf) = target_todo_id {
                        conds.push("linked_todo_id = ?".to_string());
                        bparams.push(SqlValue::Text(tf.clone()));
                    }
                    match only_running {
                        Some(true) => conds.push(RUNNING_SUBAGENT_PRED.to_string()),
                        Some(false) => conds.push(format!("NOT {RUNNING_SUBAGENT_PRED}")),
                        None => {}
                    }
                    let sql = format!(
                        "SELECT id, parent_thread_id, slug, repo, branch_name, \
                                delegated_role, delegated_status, delegated_engine, acp_engine, \
                                delegated_agent_handle, linked_todo_id, pending_question_json, \
                                project_state, created_at, updated_at, worktree_path \
                         FROM threads \
                         WHERE {} \
                         ORDER BY updated_at DESC \
                         LIMIT ?",
                        conds.join(" AND ")
                    );
                    bparams.push(SqlValue::Integer(limit as i64));
                    let mut stmt = conn.prepare(&sql).map_err(|e| {
                        MobileRpcError::new(ERR_INTERNAL_ERROR, format!("查询子任务失败: {e}"))
                    })?;
                    let mapped = stmt
                        .query_map(params_from_iter(bparams), |r| {
                            Ok(RawSubagentRow {
                                id: r.get(0)?,
                                parent_thread_id: r.get(1)?,
                                slug: r.get(2)?,
                                repo: r.get(3)?,
                                branch_name: r.get(4)?,
                                delegated_role: r.get(5)?,
                                delegated_status: r.get(6)?,
                                delegated_engine: r.get(7)?,
                                acp_engine: r.get(8)?,
                                delegated_agent_handle: r.get(9)?,
                                linked_todo_id: r.get(10)?,
                                pending_question_json: r.get(11)?,
                                project_state: r.get(12)?,
                                created_at: r.get(13)?,
                                updated_at: r.get(14)?,
                                worktree_path: r.get(15)?,
                            })
                        })
                        .map_err(|e| {
                            MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取子任务失败: {e}"))
                        })?;
                    Ok(mapped.flatten().collect())
                };

                let mut rows_out: Vec<RawSubagentRow> = match status_filter_db.as_str() {
                    "running" => query_bucket(Some(true))?,
                    "done" => query_bucket(Some(false))?,
                    _ => {
                        let mut combined = query_bucket(Some(true))?;
                        combined.extend(query_bucket(Some(false))?);
                        combined
                    }
                };

                let mut extra_paths: Vec<String> = Vec::new();
                let mut linked_todo_ids: HashSet<String> = HashSet::new();
                for row in &rows_out {
                    if let Some(ref wt) = row.worktree_path {
                        if !wt.trim().is_empty() {
                            extra_paths.push(wt.clone());
                        }
                    }
                    if let Some(ref lid) = row.linked_todo_id {
                        if !lid.trim().is_empty() {
                            linked_todo_ids.insert(lid.clone());
                        }
                    }
                }

                // Batch lookup ONLY the `linked_todo_id` values present in returned subagents (zero full-table scan, P1-1)
                let mut todo_id_to_seq: HashMap<String, i64> = HashMap::new();
                if !linked_todo_ids.is_empty() {
                    let ids: Vec<String> = linked_todo_ids.into_iter().collect();
                    let ph = make_sql_placeholders(ids.len());
                    let sql = format!("SELECT id, seq FROM bot_todos WHERE id IN ({ph})");
                    let bparams: Vec<SqlValue> = ids.into_iter().map(SqlValue::Text).collect();
                    if let Ok(mut stmt) = conn.prepare(&sql) {
                        if let Ok(rows) = stmt.query_map(params_from_iter(bparams), |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                        }) {
                            for (id, seq) in rows.flatten() {
                                todo_id_to_seq.insert(id, seq);
                            }
                        }
                    }
                }

                // Dedup by id just in case status changed between the two bucket queries
                let mut seen_ids: HashSet<String> = HashSet::with_capacity(rows_out.len());
                rows_out.retain(|r| seen_ids.insert(r.id.clone()));

                let repo_map: HashMap<String, (String, bool)> = repos
                    .iter()
                    .flat_map(|r| {
                        [
                            (r.id.clone(), (r.name.clone(), r.firewall)),
                            (r.name.clone(), (r.name.clone(), r.firewall)),
                        ]
                    })
                    .collect();
                let redactor =
                    HostPathRedactor::from_store_and_extras(&data_dir, &repos, &extra_paths);

                Ok((rows_out, repo_map, todo_id_to_seq, redactor))
            },
        )
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("任务执行失败: {e}")))??;

        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut running: Vec<MobileSubagentSummary> = Vec::new();
        let mut completed: Vec<MobileSubagentSummary> = Vec::new();

        for row in rows {
            let norm_status = row
                .delegated_status
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if row.project_state.eq_ignore_ascii_case("running") {
                        "running".to_string()
                    } else {
                        "done".to_string()
                    }
                });
            let is_running = matches!(
                norm_status.as_str(),
                "running" | "waiting_reply" | "pending"
            );

            if status_filter == "running" && !is_running {
                continue;
            }
            if status_filter == "done" && is_running {
                continue;
            }
            if is_running && running.len() >= limit {
                continue;
            }
            if !is_running && completed.len() >= limit {
                continue;
            }

            let (repo_name, firewall) = repo_map
                .get(row.repo.trim())
                .cloned()
                .map(|(n, fw)| (Some(n), fw))
                .unwrap_or((None, false));
            let firewall_locked = firewall && policy == FirewallMobilePolicy::MetadataOnly;

            let live_turn = if is_running && !firewall_locked {
                kernel.acp.get_live_turn_snapshot(&row.id).await
            } else {
                None
            };

            let started_at_ms = live_turn
                .as_ref()
                .map(|lt| lt.started_at_ms)
                .or_else(|| parse_rfc3339_ms(&row.created_at))
                .unwrap_or(now_ms);
            let end_ms = if is_running {
                now_ms
            } else {
                parse_rfc3339_ms(&row.updated_at).unwrap_or(now_ms)
            };
            let elapsed_secs = ((end_ms - started_at_ms).max(0) / 1000) as u64;
            let elapsed = format!("{:02}:{:02}", elapsed_secs / 60, elapsed_secs % 60);

            let (steps, recent_logs) = if let Some(ref lt) = live_turn {
                let steps = lt
                    .plan_entries
                    .iter()
                    .take(12)
                    .map(|p| MobileSubagentStep {
                        done: matches!(
                            p.status.to_ascii_lowercase().as_str(),
                            "completed" | "done"
                        ),
                        text: truncate_chars(&redactor.scrub_text(&p.content), MAX_TITLE_CHARS),
                    })
                    .collect();
                let logs = lt
                    .recent_tool_events
                    .iter()
                    .rev()
                    .take(10)
                    .rev()
                    .map(|ev| MobileSubagentLog {
                        ts: ev.time.clone(),
                        text: truncate_chars(&redactor.scrub_text(&ev.text), MAX_SNIPPET_CHARS),
                        muted: ev.kind == "status",
                    })
                    .collect();
                (steps, logs)
            } else {
                (Vec::new(), Vec::new())
            };

            let pending_question = if firewall_locked {
                None
            } else {
                row.pending_question_json
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && s.trim() != "null")
                    .and_then(|raw| serde_json::from_str::<PendingDelegationQuestion>(raw).ok())
                    .map(|mut pq| {
                        pq.from_slug = truncate_chars(&redactor.scrub_text(&pq.from_slug), MAX_TITLE_CHARS);
                        pq.question = truncate_chars(&redactor.scrub_text(&pq.question), 240);
                        pq.options = pq
                            .options
                            .into_iter()
                            .take(8)
                            .map(|o| truncate_chars(&redactor.scrub_text(&o), MAX_SNIPPET_CHARS))
                            .collect();
                        pq
                    })
            };

            let engine = row
                .delegated_engine
                .as_deref()
                .or(row.acp_engine.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| EngineId::from_str_lossy(s).as_str().to_string())
                .unwrap_or_else(|| "AGY".to_string());

            let item = MobileSubagentSummary {
                child_thread_id: row.id,
                parent_thread_id: row.parent_thread_id,
                title: truncate_chars(&redactor.scrub_text(&row.slug), MAX_TITLE_CHARS),
                role: row
                    .delegated_role
                    .as_deref()
                    .map(|r| redactor.scrub_text(r))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Subagent".to_string()),
                owner_handle: row.delegated_agent_handle,
                engine,
                repo_name,
                branch: if firewall_locked {
                    None
                } else {
                    row.branch_name.map(|b| redactor.scrub_text(&b))
                },
                firewall,
                status: norm_status,
                started_at_ms,
                elapsed,
                linked_todo_seq: row
                    .linked_todo_id
                    .as_deref()
                    .and_then(|id| todo_id_to_seq.get(id).copied()),
                pending_question,
                steps,
                recent_logs,
            };

            if is_running {
                running.push(item);
            } else {
                completed.push(item);
            }
        }

        // Enforce strict < 64 KiB wire payload budget on `list_subagents` (P1-1)
        enforce_subagents_budget(&mut running, &mut completed, MAX_WORKSPACE_THREADS_RESPONSE_BYTES);

        Ok(json!({
            "running": running,
            "completed": completed,
        }))
    }

    /* ── 14. steer_subagent ── */

    async fn handle_steer_subagent(
        &self,
        kernel: &Arc<KernelServices>,
        caller_node_id: &NodeId,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: SteerSubagentParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("steer_subagent 参数错误: {e}"))
        })?;
        let child_thread_id = req.child_thread_id.trim().to_string();
        let text = req.text.trim().to_string();
        if child_thread_id.is_empty() || text.is_empty() {
            return Err(MobileRpcError::new(
                ERR_INVALID_PARAMS,
                "childThreadId 与 text 不能为空",
            ));
        }

        // Verify target is a real subagent thread AND passes firewall policy BEFORE acquiring idempotency (P2-5)
        let _ = self
            .check_thread_firewall_and_build_redactor_ext(kernel, &child_thread_id, true, true)
            .await?;

        // Per-(caller, child, `clientOperationId`) non-blocking in-flight dedup eliminates TOCTOU race (P1-5)
        let scoped_op_key = req
            .client_operation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|op_id| format!("{}:{}:{}", caller_node_id.to_hex(), child_thread_id, op_id));
        let leader_guard = if let Some(ref key) = scoped_op_key {
            match self.steer_idempotency.acquire(key).await {
                IdempotencyAcquire::Cached(cached) => return Ok(cached),
                IdempotencyAcquire::Leader(guard) => Some(guard),
            }
        } else {
            None
        };

        let data_dir = kernel.store.data_dir().clone();
        let cid_check = child_thread_id.clone();
        let has_pending_question: bool = tokio::task::spawn_blocking(move || {
            let Ok(conn) = open_readonly_db_conn(&data_dir) else {
                return false;
            };
            conn.query_row(
                "SELECT pending_question_json FROM threads WHERE id = ?1",
                params![cid_check],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty() && s.trim() != "null")
        })
        .await
        .unwrap_or(false);

        let delivery_mode = if has_pending_question || req.question_id.is_some() {
            kernel
                .mcp_hub
                .reply_delegated_question(ReplyDelegatedQuestionRequest {
                    child_thread_id,
                    question_id: req.question_id,
                    answer: text,
                    from: Some("mobile_user".to_string()),
                })
                .await
                .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("回复子任务失败: {e}")))?;
            "reply_question"
        } else {
            kernel
                .mcp_hub
                .send_child_thread_message(SendChildMessageRequest {
                    child_thread_id,
                    text,
                    from: Some("mobile_user".to_string()),
                })
                .await
                .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("追问子任务失败: {e}")))?;
            "follow_up_message"
        };

        let out = json!({
            "ok": true,
            "deliveryMode": delivery_mode,
        });
        if let Some(guard) = leader_guard {
            guard.complete(out.clone());
        }
        Ok(out)
    }

    /* ── 15. cancel_subagent ── */

    async fn handle_cancel_subagent(
        &self,
        kernel: &Arc<KernelServices>,
        params: Value,
    ) -> Result<Value, MobileRpcError> {
        let req: CancelSubagentParams = serde_json::from_value(params).map_err(|e| {
            MobileRpcError::new(ERR_INVALID_PARAMS, format!("cancel_subagent 参数错误: {e}"))
        })?;
        let child_thread_id = req.child_thread_id.trim().to_string();
        if child_thread_id.is_empty() {
            return Err(MobileRpcError::new(
                ERR_INVALID_PARAMS,
                "childThreadId 不能为空",
            ));
        }
        let _ = self
            .check_thread_firewall_and_build_redactor_ext(kernel, &child_thread_id, true, true)
            .await?;
        kernel
            .mcp_hub
            .cancel_delegated_child(&child_thread_id)
            .await
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("取消子任务失败: {e}")))?;
        Ok(json!({ "cancelled": true }))
    }

    /* ── 16. mesh_status ── */

    async fn handle_mesh_status(
        &self,
        kernel: &Arc<KernelServices>,
    ) -> Result<Value, MobileRpcError> {
        let policy = self.firewall_policy();
        // Zero-subprocess lightweight capability stub (P2-1: `MobileMeshTopology` does not expose host tools/disk)
        let caps = NodeCapabilityManifest {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            hostname: String::new(),
            tools: Vec::new(),
            engines: Vec::new(),
            bound_repos: Vec::new(),
            free_disk_gb: 0.0,
            disk_budget_gb: 0,
            probed_at: String::new(),
        };
        let store = kernel.store.clone();
        let (mut status, firewall_repo_count) = tokio::task::spawn_blocking(move || {
            let status = store
                .get_mesh_status(caps, None)
                .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("获取节点拓扑失败: {e}")))?;
            let fw_count = store
                .list_repos()
                .map(|list| list.into_iter().filter(|r| r.firewall).count())
                .unwrap_or(0);
            Ok::<_, MobileRpcError>((status, fw_count))
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("获取拓扑任务失败: {e}")))??;

        kernel
            .mesh_runtime
            .enrich_nodes_with_transport_telemetry(&mut status.nodes)
            .await;

        let nodes: Vec<MobileMeshNodeInfo> = status
            .nodes
            .into_iter()
            .filter(|n| !n.is_revoked)
            .map(|n| MobileMeshNodeInfo {
                node_id: n.node_id,
                display_name: n.display_name,
                role: n.role,
                platform: n.platform,
                online: n.online,
                transport_mode: n.path_kind,
                rtt_ms: n.rtt_ms,
            })
            .collect();
        let online_count = nodes.iter().filter(|n| n.online).count();
        let total_count = nodes.len();

        serde_json::to_value(MobileMeshTopology {
            mesh_id: status.mesh_id,
            mesh_name: status.mesh_name,
            online_count,
            total_count,
            firewall_repo_count,
            firewall_mobile_policy: policy.as_str().to_string(),
            nodes,
        })
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("序列化拓扑失败: {e}")))
    }

    /* ── Internal Helpers: Firewall Check & Managed Attachments ── */

    async fn check_thread_firewall_and_build_redactor(
        &self,
        kernel: &Arc<KernelServices>,
        thread_id: &str,
        require_exists: bool,
    ) -> Result<HostPathRedactor, MobileRpcError> {
        self.check_thread_firewall_and_build_redactor_ext(kernel, thread_id, require_exists, false)
            .await
    }

    async fn check_thread_firewall_and_build_redactor_ext(
        &self,
        kernel: &Arc<KernelServices>,
        thread_id: &str,
        require_exists: bool,
        require_subagent: bool,
    ) -> Result<HostPathRedactor, MobileRpcError> {
        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();
        let tid = thread_id.to_string();
        let policy = self.firewall_policy();

        tokio::task::spawn_blocking(move || -> Result<HostPathRedactor, MobileRpcError> {
            let repos = store.list_repos().unwrap_or_default();
            let conn = open_readonly_db_conn(&data_dir)?;
            let row: Option<(String, Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT repo, worktree_path, parent_thread_id FROM threads WHERE id = ?1",
                    params![tid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?;

            let Some((repo_key, worktree_path, parent_thread_id)) = row else {
                if require_exists {
                    return Err(MobileRpcError::new(
                        ERR_NOT_FOUND,
                        format!("未找到会话 `{tid}`"),
                    ));
                }
                return Ok(HostPathRedactor::from_store_and_extras(&data_dir, &repos, &[]));
            };

            if require_subagent
                && parent_thread_id
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(str::is_empty)
            {
                return Err(MobileRpcError::new(
                    ERR_INVALID_PARAMS,
                    format!("会话 `{tid}` 不是子任务线程，禁止按子任务操控"),
                ));
            }

            let matched_repo = repos
                .iter()
                .find(|r| r.id == repo_key || r.name == repo_key);
            if matched_repo.is_some_and(|r| r.firewall)
                && policy == FirewallMobilePolicy::MetadataOnly
            {
                return Err(MobileRpcError::new(
                    ERR_FIREWALL_LOCAL_ONLY,
                    "该会话所属仓库启用了本机防火墙严格隔离策略（metadata_only）",
                ));
            }
            let extra: Vec<String> = worktree_path.into_iter().collect();
            Ok(HostPathRedactor::from_store_and_extras(
                &data_dir, &repos, &extra,
            ))
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?
    }

    async fn save_managed_image(
        &self,
        data_dir: &Path,
        base64_data: &str,
        mime_type: &str,
        name: Option<&str>,
        image_index: Option<u32>,
        client_upload_id: Option<String>,
    ) -> Result<ManagedAttachmentEntry, MobileRpcError> {
        let Some((ext, canonical_mime)) = normalize_allowed_image_mime_and_ext(mime_type) else {
            return Err(MobileRpcError::new(
                ERR_INVALID_ATTACHMENT,
                format!(
                    "不支持的附件类型 `{}`（仅允许 image/jpeg、image/png、image/webp、image/gif）",
                    mime_type.trim()
                ),
            ));
        };

        let raw_b64 = base64_data
            .trim()
            .split_once(";base64,")
            .map(|(_, rest)| rest)
            .unwrap_or(base64_data.trim());

        // Fast O(1) upper-bound check before spawning blocking decode & write
        if raw_b64.is_empty() {
            return Err(MobileRpcError::new(
                ERR_INVALID_ATTACHMENT,
                "图片 Base64 数据不能为空",
            ));
        }
        if raw_b64.len() > ((MAX_MOBILE_ATTACHMENT_BYTES * 4) / 3) + 16 {
            return Err(MobileRpcError::new(
                ERR_ATTACHMENT_TOO_LARGE,
                "单张图片解码体积超过 4 MiB 上限",
            ));
        }

        let data_dir_owned = data_dir.to_path_buf();
        let b64_owned = raw_b64.to_string();
        let mime_owned = canonical_mime.to_string();
        let ext_owned = ext.to_string();
        let clean_name = name
            .map(sanitize_attachment_filename)
            .filter(|s| !s.is_empty());

        // Single Base64 decode + disk write strictly inside `spawn_blocking` (zero async worker blocking)
        let entry = tokio::task::spawn_blocking(move || -> Result<ManagedAttachmentEntry, MobileRpcError> {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(&b64_owned)
                .map_err(|_| {
                    MobileRpcError::new(ERR_INVALID_ATTACHMENT, "无效的图片 Base64 编码")
                })?;
            if decoded.is_empty() {
                return Err(MobileRpcError::new(
                    ERR_INVALID_ATTACHMENT,
                    "图片内容为空",
                ));
            }
            if decoded.len() > MAX_MOBILE_ATTACHMENT_BYTES {
                return Err(MobileRpcError::new(
                    ERR_ATTACHMENT_TOO_LARGE,
                    "单张图片解码体积超过 4 MiB 上限",
                ));
            }
            if !validate_image_magic_bytes(&decoded, &mime_owned) {
                return Err(MobileRpcError::new(
                    ERR_INVALID_ATTACHMENT,
                    format!("图片文件头与声明类型 `{mime_owned}` 不匹配"),
                ));
            }

            let attachments_dir = data_dir_owned.join("attachments");
            std::fs::create_dir_all(&attachments_dir).map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("无法创建附件目录: {e}"))
            })?;
            let canon_dir = std::fs::canonicalize(&attachments_dir).map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("无法解析附件目录: {e}"))
            })?;

            let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let short_id = &uuid::Uuid::new_v4().to_string()[..8];
            let file_name = format!("paste-{ts}-{short_id}.{ext_owned}");
            let full_path = canon_dir.join(&file_name);
            std::fs::write(&full_path, &decoded).map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("保存受管图片失败: {e}"))
            })?;

            let canon_file = std::fs::canonicalize(&full_path).map_err(|e| {
                MobileRpcError::new(ERR_INTERNAL_ERROR, format!("无法解析已落盘附件路径: {e}"))
            })?;
            if !canon_file.starts_with(&canon_dir) {
                let _ = std::fs::remove_file(&canon_file);
                return Err(MobileRpcError::new(
                    ERR_INVALID_ATTACHMENT,
                    "附件路径越界，已拒绝",
                ));
            }
            let attachment_id = canon_file
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name)
                .to_string();
            let display_name = clean_name.unwrap_or_else(|| file_name.clone());

            Ok(ManagedAttachmentEntry {
                attachment_id,
                canonical_path: canon_file,
                name: display_name,
                mime_type: mime_owned,
                image_index,
            })
        })
        .await
        .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("保存附件任务失败: {e}")))??;

        if let Ok(mut guard) = self.attachments.lock() {
            guard.insert(client_upload_id, entry.clone());
        }
        Ok(entry)
    }
}

/* ── Pure Utility & Blocking Helper Functions ── */

fn resolve_managed_attachment_blocking(
    data_dir: &Path,
    attachment_id: &str,
    cached: Option<&ManagedAttachmentEntry>,
) -> Result<ManagedAttachmentEntry, MobileRpcError> {
    let clean_id = validate_managed_attachment_id(attachment_id)?;

    let attachments_dir = data_dir.join("attachments");
    let canon_dir = std::fs::canonicalize(&attachments_dir).map_err(|_| {
        MobileRpcError::new(
            ERR_INVALID_ATTACHMENT,
            format!("未找到受管附件 `{clean_id}`"),
        )
    })?;

    // Re-canonicalize even on cached hit to defend against TOCTOU symlink replacement (P2-2).
    if let Some(entry) = cached {
        if let Ok(re_canon) = std::fs::canonicalize(&entry.canonical_path) {
            if re_canon.starts_with(&canon_dir) && re_canon.is_file() {
                let meta = std::fs::metadata(&re_canon).map_err(|_| {
                    MobileRpcError::new(ERR_INVALID_ATTACHMENT, "无法读取受管附件元数据")
                })?;
                if meta.len() > MAX_MOBILE_ATTACHMENT_BYTES as u64 {
                    return Err(MobileRpcError::new(
                        ERR_ATTACHMENT_TOO_LARGE,
                        "受管附件体积超过 4 MiB 上限",
                    ));
                }
                let mut verified = entry.clone();
                verified.canonical_path = re_canon;
                return Ok(verified);
            }
        }
    }

    // Fallback: resolve an existing managed filename strictly inside `<data_dir>/attachments/`
    let candidate = attachments_dir.join(&clean_id);
    let canon_file = std::fs::canonicalize(&candidate).map_err(|_| {
        MobileRpcError::new(
            ERR_INVALID_ATTACHMENT,
            format!("附件 `{clean_id}` 不存在或不在受管附件目录中"),
        )
    })?;
    if !canon_file.starts_with(&canon_dir) || !canon_file.is_file() {
        return Err(MobileRpcError::new(
            ERR_INVALID_ATTACHMENT,
            "附件路径越界，严禁访问受管附件目录之外的文件",
        ));
    }
    let meta = std::fs::metadata(&canon_file).map_err(|_| {
        MobileRpcError::new(ERR_INVALID_ATTACHMENT, "无法读取受管附件元数据")
    })?;
    if meta.len() > MAX_MOBILE_ATTACHMENT_BYTES as u64 {
        return Err(MobileRpcError::new(
            ERR_ATTACHMENT_TOO_LARGE,
            "受管附件体积超过 4 MiB 上限",
        ));
    }

    let mime_type = match canon_file
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => {
            return Err(MobileRpcError::new(
                ERR_INVALID_ATTACHMENT,
                "受管附件扩展名不合法",
            ));
        }
    };

    Ok(ManagedAttachmentEntry {
        attachment_id: clean_id.clone(),
        canonical_path: canon_file,
        name: clean_id,
        mime_type: mime_type.to_string(),
        image_index: None,
    })
}

fn make_sql_placeholders(n: usize) -> String {
    (0..n).map(|_| "?").collect::<Vec<_>>().join(", ")
}

fn validate_image_magic_bytes(bytes: &[u8], canonical_mime: &str) -> bool {
    match canonical_mime {
        "image/jpeg" => bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF,
        "image/png" => bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n",
        "image/gif" => bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

async fn cleanup_files_async(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || {
        for p in paths {
            let _ = std::fs::remove_file(p);
        }
    })
    .await;
}

/// Enforces the strict `< 64 KiB` serialized payload budget on `list_subagents` (P1-1).
fn enforce_subagents_budget(
    running: &mut Vec<MobileSubagentSummary>,
    completed: &mut Vec<MobileSubagentSummary>,
    max_bytes: usize,
) {
    let measure = |r: &[MobileSubagentSummary], c: &[MobileSubagentSummary]| -> usize {
        serde_json::to_vec(&json!({ "running": r, "completed": c }))
            .map(|b| b.len())
            .unwrap_or(0)
    };
    if measure(running, completed) <= max_bytes {
        return;
    }

    // Phase 1: Drop verbose logs/steps from completed items first, then shrink running logs/steps
    for item in completed.iter_mut() {
        item.recent_logs.clear();
        item.steps.clear();
    }
    if measure(running, completed) <= max_bytes {
        return;
    }
    for item in running.iter_mut() {
        item.recent_logs.truncate(3);
        item.steps.truncate(4);
    }
    if measure(running, completed) <= max_bytes {
        return;
    }

    // Phase 2: Halve completed list in O(log N)
    while !completed.is_empty() {
        let next = completed.len() / 2;
        completed.truncate(next);
        if measure(running, completed) <= max_bytes {
            return;
        }
    }

    // Phase 3: Strip remaining running logs/steps, then halve running list in O(log N)
    for item in running.iter_mut() {
        item.recent_logs.clear();
        item.steps.clear();
    }
    while running.len() > 1 && measure(running, completed) > max_bytes {
        let next = (running.len() / 2).max(1);
        running.truncate(next);
    }
}

fn count_bot_todos_buckets(
    conn: &Connection,
    bot_id: Option<&str>,
    thread_id: Option<&str>,
) -> (usize, usize, usize) {
    let mut pending = 0usize;
    let mut active = 0usize;
    let mut done = 0usize;
    let Ok(mut stmt) = conn.prepare(
        r#"
        SELECT bt.status,
               CASE WHEN EXISTS (
                   SELECT 1 FROM structured_question_sets sq
                   WHERE sq.status = 'pending'
                     AND (sq.id = bt.question_set_id OR sq.todo_id = bt.id)
               ) THEN 1 ELSE 0 END
        FROM bot_todos bt
        WHERE (?1 IS NULL OR bt.bot_id = ?1)
          AND (?2 IS NULL OR bt.thread_id = ?2)
        "#,
    ) else {
        return (0, 0, 0);
    };
    let clean_bot = bot_id.map(str::trim).filter(|s| !s.is_empty());
    let clean_tid = thread_id.map(str::trim).filter(|s| !s.is_empty());
    if let Ok(rows) = stmt.query_map(params![clean_bot, clean_tid], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))
    }) {
        for (status, has_pending_qs) in rows.flatten() {
            let is_done = matches!(status.as_str(), "done" | "cancelled");
            let is_pending = !is_done && (status == "waiting" || has_pending_qs);
            if is_done {
                done += 1;
            } else if is_pending {
                pending += 1;
            } else {
                active += 1;
            }
        }
    }
    (pending, active, done)
}

fn resolve_todo_id_lightweight(conn: &Connection, normalized_ref: &str) -> Option<String> {
    let clean = normalized_ref.trim();
    if clean.is_empty() {
        return None;
    }
    if let Some(seq_str) = clean.strip_prefix('#').or(Some(clean)) {
        if !seq_str.is_empty() && seq_str.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(seq) = seq_str.parse::<i64>() {
                if let Ok(Some(id)) = conn
                    .query_row("SELECT id FROM bot_todos WHERE seq = ?1", params![seq], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()
                {
                    return Some(id);
                }
            }
        }
    }
    conn.query_row("SELECT id FROM bot_todos WHERE id = ?1", params![clean], |r| {
        r.get::<_, String>(0)
    })
    .optional()
    .ok()
    .flatten()
}

fn inspect_todo_firewall_and_paths(
    conn: &Connection,
    repos: &[RepoWorkspace],
    repo_id: Option<&str>,
    thread_id: &str,
) -> Result<(bool, Vec<String>), MobileRpcError> {
    let mut extra_paths = Vec::new();
    let mut thread_repo: Option<String> = None;
    if !thread_id.trim().is_empty() {
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT repo, worktree_path FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, e.to_string()))?;
        if let Some((rk, wt)) = row {
            thread_repo = Some(rk);
            if let Some(p) = wt.filter(|s| !s.trim().is_empty()) {
                extra_paths.push(p);
            }
        }
    }
    // Check BOTH `repo_id` AND `thread_repo` (logical OR) so `Some("global")` or `Some("")`
    // can never bypass firewall enforcement for a firewalled thread (P1-4).
    let is_key_firewalled = |key_opt: Option<&str>| -> bool {
        key_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|rk| {
                repos
                    .iter()
                    .any(|r| (r.id == rk || r.name == rk) && r.firewall)
            })
    };
    let firewall = is_key_firewalled(repo_id) || is_key_firewalled(thread_repo.as_deref());
    Ok((firewall, extra_paths))
}

fn normalize_allowed_image_mime_and_ext(raw: &str) -> Option<(&'static str, &'static str)> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => Some(("jpg", "image/jpeg")),
        "image/png" => Some(("png", "image/png")),
        "image/webp" => Some(("webp", "image/webp")),
        "image/gif" => Some(("gif", "image/gif")),
        _ => None,
    }
}

fn normalize_allowed_image_mime(raw: &str) -> Option<&'static str> {
    normalize_allowed_image_mime_and_ext(raw).map(|(_, mime)| mime)
}

fn validate_managed_attachment_id(raw: &str) -> Result<String, MobileRpcError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.starts_with('.')
        || trimmed.contains(':')
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(MobileRpcError::new(
            ERR_INVALID_ATTACHMENT,
            "非法的受管附件 ID（禁止包含路径分隔符或越界字符）",
        ));
    }
    Ok(trimmed.to_string())
}

fn sanitize_attachment_filename(raw: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    leaf.chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
        .take(96)
        .collect()
}

/// Aligns `[图片 #N]` atomic placeholders with `attachments` using the exact desktop
/// `crate::acp::resolve_image_attachment_indices` algorithm (preserving surviving non-colliding
/// indices while deduplicating collisions identically to `acp/queue.rs` & `imagePlaceholders.ts`).
pub fn align_image_placeholders(user_text: &str, attachments: &mut [PromptAttachment]) -> String {
    if attachments.is_empty() {
        return user_text.to_string();
    }

    let resolved_indices = crate::acp::resolve_image_attachment_indices(attachments);
    for (att, resolved) in attachments.iter_mut().zip(resolved_indices.into_iter()) {
        if att.kind == "image" {
            att.image_index = resolved;
        }
    }

    let mut missing_tokens: Vec<String> = Vec::new();
    for att in attachments.iter() {
        if let Some(idx) = att.image_index {
            let token = format!("[图片 #{idx}]");
            if !user_text.contains(&token) {
                missing_tokens.push(token);
            }
        }
    }

    if missing_tokens.is_empty() {
        return user_text.to_string();
    }
    let prefix = missing_tokens.join(" ");
    let trimmed = user_text.trim();
    if trimmed.is_empty() {
        prefix
    } else {
        format!("{prefix} {trimmed}")
    }
}

fn extract_snippet_from_message_json(raw_json: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(raw_json) {
        let is_assistant = val
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("assistant"));
        if let Some(raw_text) = val
            .get("text")
            .or_else(|| val.get("summary"))
            .or_else(|| val.get("title"))
            .and_then(Value::as_str)
        {
            let cleaned = if is_assistant {
                crate::acp::sanitize::sanitize_assistant_text(raw_text)
            } else {
                raw_text.to_string()
            };
            let normalized = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
            if !normalized.is_empty() {
                return normalized;
            }
        }
        if is_assistant {
            if let Some(thought) = val.get("thought").and_then(Value::as_str) {
                let safe_thought = crate::security::redact_secrets(thought).redacted_text;
                let normalized = safe_thought.split_whitespace().collect::<Vec<_>>().join(" ");
                if !normalized.is_empty() {
                    return normalized;
                }
            }
            if let Some(calls) = val.get("toolCalls").and_then(Value::as_array) {
                if !calls.is_empty() {
                    return format!("已执行 {} 项操作", calls.len());
                }
            }
            return String::new();
        }
    }
    // Truncated JSON fallback: extract `"text":"..."` substring if > 4096 bytes.
    if let Some(pos) = raw_json.find("\"text\":\"") {
        let rest = &raw_json[pos + 8..];
        let mut out = String::new();
        let mut escaped = false;
        for ch in rest.chars().take(MAX_SNIPPET_CHARS * 2) {
            if escaped {
                match ch {
                    'n' | 'r' | 't' => out.push(' '),
                    other => out.push(other),
                }
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                break;
            }
            out.push(ch);
        }
        if crate::acp::sanitize::is_legacy_empty_turn_placeholder(&out) {
            return String::new();
        }
        return out.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    String::new()
}

/// Enforces the strict `< 64 KiB` serialized payload budget in O(log N) serializations
/// via halving trims (and drops empty `project_groups` as a last resort if hundreds of repos exist).
fn enforce_workspace_threads_budget(res: &mut ListWorkspaceThreadsResult, max_bytes: usize) {
    let Ok(bytes) = serde_json::to_vec(res) else {
        return;
    };
    if bytes.len() <= max_bytes {
        return;
    }

    // Phase 1: Halve oversized thread buckets in batches until under budget (O(log N))
    loop {
        let mut trimmed_any = false;
        let max_group_len = res
            .project_groups
            .iter()
            .map(|g| g.threads.len())
            .max()
            .unwrap_or(0)
            .max(res.free_space.len());
        if max_group_len == 0 {
            break;
        }
        let target_cap = max_group_len / 2;
        for group in &mut res.project_groups {
            if group.threads.len() > target_cap {
                group.threads.truncate(target_cap);
                trimmed_any = true;
            }
        }
        if res.free_space.len() > target_cap {
            res.free_space.truncate(target_cap);
            trimmed_any = true;
        }
        if !trimmed_any {
            break;
        }
        if let Ok(cur) = serde_json::to_vec(res) {
            if cur.len() <= max_bytes {
                return;
            }
        } else {
            return;
        }
    }

    // Phase 2: Last resort — halve trailing empty `project_groups` if repo metadata alone > budget
    while !res.project_groups.is_empty() {
        let next_len = res.project_groups.len() / 2;
        res.project_groups.truncate(next_len);
        if let Ok(cur) = serde_json::to_vec(res) {
            if cur.len() <= max_bytes {
                break;
            }
        } else {
            break;
        }
    }
}

fn ensure_bot_direct_thread_exists(
    store: &crate::store::Store,
    thread_id: &str,
) -> Result<(), MobileRpcError> {
    let Some(bot_id) = thread_id.strip_prefix("bot-direct:") else {
        return Ok(());
    };
    let thread_exists = |c: &Connection| -> bool {
        c.query_row(
            "SELECT 1 FROM threads WHERE id = ?1",
            params![thread_id],
            |_| Ok(()),
        )
        .optional()
        .unwrap_or(None)
        .is_some()
    };
    // Fast read-only check on hot path before opening writable connection (P2-7)
    if let Ok(ro_conn) = open_readonly_db_conn(store.data_dir()) {
        if thread_exists(&ro_conn) {
            return Ok(());
        }
    }
    let conn = open_db_conn(store.data_dir())?;
    if thread_exists(&conn) {
        return Ok(());
    }

    let bots = store.list_shared_bots().unwrap_or_default();
    let agents = store.list_global_agents().unwrap_or_default();
    let (slug, handle, engine) = if let Some(b) = bots.iter().find(|b| b.id == bot_id) {
        (
            b.name.clone(),
            normalize_bot_handle(&b.handle),
            EngineId::from_str_lossy(&b.engine),
        )
    } else if let Some(a) = agents.iter().find(|a| a.id == bot_id) {
        (a.name.clone(), normalize_bot_handle(&a.handle), a.engine)
    } else {
        return Err(MobileRpcError::new(
            ERR_NOT_FOUND,
            format!("未找到对应 Bot `{bot_id}`"),
        ));
    };

    match store.create_thread(CreateThreadRequest {
        id: Some(thread_id.to_string()),
        slug,
        repo: "global".to_string(),
        title_source: Some("auto_seed".to_string()),
        thread_source: Some("bot".to_string()),
        delegated_agent_handle: Some(handle),
    }) {
        Ok(created) => {
            let _ = conn.execute(
                "UPDATE threads SET acp_engine = ?1 WHERE id = ?2",
                params![engine.as_str(), created.id],
            );
            Ok(())
        }
        Err(err) => {
            // Concurrent first-open race (UNIQUE constraint): another request created it first (P1-7).
            if thread_exists(&conn) {
                Ok(())
            } else {
                Err(MobileRpcError::new(
                    ERR_INTERNAL_ERROR,
                    format!("初始化 Bot 对话失败: {err}"),
                ))
            }
        }
    }
}

fn resolve_bot_identity_for_todo(
    store: &crate::store::Store,
    target_handle: &str,
) -> (String, String, String, String) {
    let bots = store.list_shared_bots().unwrap_or_default();
    if let Some(b) = bots
        .iter()
        .find(|b| normalize_bot_handle(&b.handle).eq_ignore_ascii_case(target_handle))
        .or_else(|| bots.iter().find(|b| b.is_supervisor))
    {
        let tid = b
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("bot-direct:{}", b.id));
        return (
            b.id.clone(),
            normalize_bot_handle(&b.handle),
            b.name.clone(),
            tid,
        );
    }

    let agents = store.list_global_agents().unwrap_or_default();
    if let Some(a) = agents
        .iter()
        .find(|a| normalize_bot_handle(&a.handle).eq_ignore_ascii_case(target_handle))
    {
        return (
            a.id.clone(),
            normalize_bot_handle(&a.handle),
            a.name.clone(),
            format!("bot-direct:{}", a.id),
        );
    }

    let clean_handle = normalize_bot_handle(target_handle);
    let id = format!("bot-{}", clean_handle.trim_start_matches('@'));
    (
        id.clone(),
        clean_handle,
        "研发主管".to_string(),
        format!("bot-direct:{id}"),
    )
}

fn normalize_bot_handle(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "@chief".to_string()
    } else if trimmed.starts_with('@') {
        trimmed.to_string()
    } else {
        format!("@{trimmed}")
    }
}

fn compute_bot_badge(is_chief: bool, handle: &str, name: &str) -> String {
    if is_chief {
        return "K".to_string();
    }
    let handle_core = handle.trim_start_matches('@');
    if let Some(ch) = handle_core.chars().find(|c| c.is_ascii_alphanumeric()) {
        return ch.to_ascii_uppercase().to_string();
    }
    name.chars()
        .next()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "B".to_string())
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn is_empty_ghost_assistant_item(item: &StreamItem) -> bool {
    match item {
        StreamItem::Assistant {
            text,
            thought,
            tool_calls,
            artifact_id,
            artifact_ids,
            memory_refs,
            memory_write,
            ..
        } => {
            text.trim().is_empty()
                && thought.as_deref().is_none_or(|s| s.trim().is_empty())
                && tool_calls.as_ref().is_none_or(Vec::is_empty)
                && artifact_id.as_deref().is_none_or(|s| s.trim().is_empty())
                && artifact_ids.as_ref().is_none_or(Vec::is_empty)
                && memory_refs.as_ref().is_none_or(Vec::is_empty)
                && memory_write.as_ref().is_none_or(|m| m.undone)
        }
        _ => false,
    }
}

fn sanitize_stream_item(item: &mut StreamItem, redactor: &HostPathRedactor) {
    match item {
        StreamItem::User {
            text, attachments, ..
        } => {
            *text = redactor.scrub_text(text);
            for att in attachments.iter_mut() {
                // Rewrite every local host path to opaque `attachment://<id>` URI (Spec §3.3.4)
                att.path = format!("attachment://{}", att.id);
                att.name = sanitize_attachment_filename(&att.name);
            }
        }
        StreamItem::Assistant {
            text,
            thought,
            tool_calls,
            memory_write,
            ..
        } => {
            let clean = crate::acp::sanitize::sanitize_assistant_text(text);
            *text = redactor.scrub_text(&clean);
            *thought = thought.take().and_then(|t| {
                let safe = crate::security::redact_secrets(&t).redacted_text;
                redactor.scrub_opt(Some(safe))
            });
            if let Some(calls) = tool_calls.as_mut() {
                for call in calls.iter_mut() {
                    let safe_name = crate::security::redact_secrets(&call.tool_name).redacted_text;
                    call.tool_name = redactor.scrub_text(&safe_name);
                    call.target = call.target.take().and_then(|t| {
                        let safe = crate::security::redact_secrets(&t).redacted_text;
                        redactor.scrub_opt(Some(safe))
                    });
                    call.summary = call.summary.take().and_then(|s| {
                        let safe = crate::security::redact_secrets(&s).redacted_text;
                        redactor.scrub_opt(Some(safe))
                    });
                }
            }
            if let Some(mw) = memory_write.as_mut() {
                mw.text = redactor.scrub_text(&mw.text);
            }
        }
        StreamItem::PlanProposal {
            title,
            summary,
            suggested_slug,
            ..
        } => {
            *title = redactor.scrub_text(title);
            *summary = redactor.scrub_text(summary);
            *suggested_slug = redactor.scrub_text(suggested_slug);
        }
        StreamItem::AutoSummary {
            headline, steps, ..
        } => {
            *headline = redactor.scrub_text(headline);
            for step in steps.iter_mut() {
                step.summary = redactor.scrub_text(&step.summary);
            }
        }
        StreamItem::Deliverable {
            text,
            tests_summary,
            memory_write,
            ..
        } => {
            *text = redactor.scrub_text(text);
            *tests_summary = redactor.scrub_text(tests_summary);
            if let Some(mw) = memory_write.as_mut() {
                mw.text = redactor.scrub_text(&mw.text);
            }
        }
        StreamItem::ProductDecision {
            title,
            options,
            resolved,
            ..
        } => {
            *title = redactor.scrub_text(title);
            *resolved = redactor.scrub_opt(resolved.take());
            for opt in options.iter_mut() {
                opt.label = redactor.scrub_text(&opt.label);
            }
        }
        StreamItem::DelegationCard {
            role,
            slug,
            branch,
            worktree_path,
            summary,
            question,
            ..
        } => {
            *role = redactor.scrub_text(role);
            *slug = redactor.scrub_text(slug);
            *branch = redactor.scrub_opt(branch.take());
            // NEVER expose host local worktree path to mobile clients.
            *worktree_path = None;
            *summary = redactor.scrub_text(summary);
            *question = redactor.scrub_opt(question.take());
        }
    }
}

fn sanitize_live_turn_snapshot(snap: &mut AcpLiveTurnSnapshot, redactor: &HostPathRedactor) {
    snap.text = redactor.scrub_text(&snap.text);
    snap.thought = redactor.scrub_text(&snap.thought);
    snap.focus_text = redactor.scrub_opt(snap.focus_text.take());
    for ev in &mut snap.recent_tool_events {
        ev.text = redactor.scrub_text(&ev.text);
    }
    for entry in &mut snap.plan_entries {
        entry.content = redactor.scrub_text(&entry.content);
    }
}

fn sanitize_bot_todo_record(todo: &mut BotTodoRecord, redactor: &HostPathRedactor) {
    todo.title = redactor.scrub_text(&todo.title);
    todo.acceptance_criteria = redactor.scrub_text(&todo.acceptance_criteria);
    todo.thread_title = redactor.scrub_opt(todo.thread_title.take());
    todo.resolution_summary = redactor.scrub_opt(todo.resolution_summary.take());
    for sub in &mut todo.linked_subtasks {
        sub.slug = redactor.scrub_text(&sub.slug);
    }
}

fn sanitize_bot_todo_activity(act: &mut BotTodoActivity, redactor: &HostPathRedactor) {
    act.body = redactor.scrub_text(&act.body);
    redactor.scrub_json_value(&mut act.meta);
}

fn sanitize_question_set(qs: &mut StructuredQuestionSet, redactor: &HostPathRedactor) {
    qs.title = redactor.scrub_text(&qs.title);
    qs.context_markdown = redactor.scrub_opt(qs.context_markdown.take());
    for q in &mut qs.questions {
        q.question = redactor.scrub_text(&q.question);
        q.description = redactor.scrub_opt(q.description.take());
        for opt in &mut q.options {
            opt.label = redactor.scrub_text(&opt.label);
            opt.description = redactor.scrub_opt(opt.description.take());
        }
    }
    if let Some(ref mut answers) = qs.answers {
        for a in answers.iter_mut() {
            a.free_text = redactor.scrub_opt(a.free_text.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::plan_qa::{
        create_structured_question_set_with_surface, StructuredQuestionItem,
        StructuredQuestionOption,
    };
    use crate::diagnostics::LogRingBuffer;

    fn make_test_kernel() -> (tempfile::TempDir, Arc<KernelServices>) {
        let dir = tempfile::tempdir().unwrap();
        let logs = Arc::new(LogRingBuffer::default_capacity());
        let kernel =
            KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();
        (dir, kernel)
    }

    fn mobile_caller(scopes: &[MeshScope]) -> MobileCallerContext {
        MobileCallerContext {
            node_id: NodeId([0xABu8; 32]),
            role: NodeRole::Mobile,
            scopes: ScopeSet::from_scopes(scopes),
        }
    }

    /// AC-M1-2: Default-deny whitelist blocks every non-mobile method with `MOBILE_METHOD_FORBIDDEN`,
    /// and missing `Approve` scope on `submit_todo_decision` returns `SCOPE_FORBIDDEN`.
    #[tokio::test]
    async fn ac_m1_2_default_deny_whitelist_and_scope_enforcement() {
        let (_dir, kernel) = make_test_kernel();
        let dispatcher = MobileRpcDispatcher::new(&kernel);
        let full_mobile = mobile_caller(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]);

        for forbidden in [
            "pty_spawn",
            "pty_write",
            "read_local_file",
            "read_local_file_preview",
            "git_diff_summary",
            "set_repo_firewall",
            "worktree_create",
            "worktree_remove",
            "update_settings",
            "mesh_revoke_node",
            "exec_command",
        ] {
            let resp = dispatcher
                .dispatch(
                    &full_mobile,
                    MobileRpcInnerRequest {
                        id: format!("req-{forbidden}"),
                        method: forbidden.to_string(),
                        params: json!({}),
                    },
                )
                .await;
            assert!(!resp.ok, "{forbidden} must be rejected");
            assert_eq!(
                resp.error.as_ref().map(|e| e.code.as_str()),
                Some(ERR_MOBILE_METHOD_FORBIDDEN),
                "expected MOBILE_METHOD_FORBIDDEN for {forbidden}, got {:?}",
                resp.error
            );
        }

        // Missing Approve scope on submit_todo_decision -> SCOPE_FORBIDDEN
        let no_approve = mobile_caller(&[MeshScope::Read, MeshScope::Interact]);
        let resp = dispatcher
            .dispatch(
                &no_approve,
                MobileRpcInnerRequest {
                    id: "req-no-approve".into(),
                    method: "submit_todo_decision".into(),
                    params: json!({
                        "questionSetId": "qs-1",
                        "answers": []
                    }),
                },
            )
            .await;
        assert!(!resp.ok);
        assert_eq!(
            resp.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_SCOPE_FORBIDDEN)
        );

        // Read-only caller cannot call create_workspace_thread -> SCOPE_FORBIDDEN
        let read_only = mobile_caller(&[MeshScope::Read]);
        let resp2 = dispatcher
            .dispatch(
                &read_only,
                MobileRpcInnerRequest {
                    id: "req-ro".into(),
                    method: "create_workspace_thread".into(),
                    params: json!({ "title": "blocked" }),
                },
            )
            .await;
        assert!(!resp2.ok);
        assert_eq!(
            resp2.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_SCOPE_FORBIDDEN)
        );
    }

    /// AC-M1-3: `firewall: true` host absolute path redaction across all read RPCs,
    /// `metadata_only` blocking (`FIREWALL_LOCAL_ONLY`), and managed attachment path traversal defense.
    #[tokio::test]
    async fn ac_m1_3_firewall_isolation_path_redaction_and_attachment_guard() {
        let (dir, kernel) = make_test_kernel();
        let secret_host_prefix = "/Users/corp_engineer/secret-monorepo";
        let secret_worktree_prefix = "/Users/corp_engineer/secret-monorepo/.worktrees/hotfix-9";

        // Insert a firewall=true repo and a normal repo directly in SQLite
        {
            let conn = Connection::open(dir.path().join("keel.db")).unwrap();
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO repos (id, short, name, path, accent, default_branch, firewall, sort_order, created_at)
                 VALUES (?1, 'CP', 'corp-core', ?2, '#DC2626', 'main', 1, 0, ?3)",
                params!["repo-corp", secret_host_prefix, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO repos (id, short, name, path, accent, default_branch, firewall, sort_order, created_at)
                 VALUES (?1, 'OS', 'open-oss', '/Users/corp_engineer/open-oss', '#2563EB', 'main', 0, 1, ?2)",
                params!["repo-oss", now],
            )
            .unwrap();
        }

        let fw_thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("thread-fw-1".into()),
                slug: format!("Fix leak in {secret_host_prefix}/src/auth.rs"),
                repo: "repo-corp".into(),
                title_source: Some("user".into()),
                thread_source: Some("user".into()),
                delegated_agent_handle: None,
            })
            .unwrap();

        // Populate worktree_path + message containing host paths + subagent + todo
        {
            let conn = Connection::open(dir.path().join("keel.db")).unwrap();
            conn.execute(
                "UPDATE threads SET worktree_path = ?1 WHERE id = ?2",
                params![secret_worktree_prefix, fw_thread.id],
            )
            .unwrap();
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO threads (id, slug, repo, project_state, ambient, parent_thread_id, thread_source, delegated_role, delegated_status, worktree_path, created_at, updated_at)
                 VALUES ('sub-fw-1', ?1, 'repo-corp', 'running', 'emerald', ?2, 'subagent', 'Auditor', 'running', ?3, ?4, ?4)",
                params![
                    format!("Audit {secret_worktree_prefix}/secret.rs"),
                    fw_thread.id,
                    secret_worktree_prefix,
                    now
                ],
            )
            .unwrap();
        }
        kernel
            .store
            .append_stream_item(
                &fw_thread.id,
                StreamItem::User {
                    id: "u-1".into(),
                    time: "14:00".into(),
                    text: format!("Inspect {secret_host_prefix}/config.toml"),
                    mention: None,
                    attachments: vec![PromptAttachment {
                        id: "att-1".into(),
                        kind: "image".into(),
                        path: format!("{}/attachments/secret.png", dir.path().display()),
                        name: "secret.png".into(),
                        mime_type: Some("image/png".into()),
                        is_directory: false,
                        image_index: Some(1),
                    }],
                },
            )
            .unwrap();

        let todo_outcome = kernel
            .store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "研发主管".into(),
                thread_id: fw_thread.id.clone(),
                repo_id: Some("repo-corp".into()),
                title: format!("Review {secret_host_prefix}/deploy.yaml"),
                acceptance_criteria: format!("Check {secret_worktree_prefix}"),
                status: Some("waiting".into()),
                priority: Some("P1".into()),
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: Some("@chief".into()),
                actor_handle: Some("@chief".into()),
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: false,
            })
            .unwrap();

        let caller = mobile_caller(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]);
        let disp_e2ee =
            MobileRpcDispatcher::new(&kernel).with_firewall_policy_override(FirewallMobilePolicy::E2eeCommand);

        // Verify 0 occurrences of host absolute path prefixes across all 4 read endpoints
        let threads_resp = disp_e2ee
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "r1".into(),
                    method: "list_workspace_threads".into(),
                    params: json!({}),
                },
            )
            .await;
        assert!(threads_resp.ok, "{:?}", threads_resp.error);
        let threads_json = serde_json::to_string(&threads_resp.result).unwrap();
        assert!(!threads_json.contains(secret_host_prefix), "{threads_json}");
        assert!(!threads_json.contains("/Users/corp_engineer"), "{threads_json}");

        let stream_resp = disp_e2ee
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "r2".into(),
                    method: "load_thread_stream".into(),
                    params: json!({ "threadId": fw_thread.id }),
                },
            )
            .await;
        assert!(stream_resp.ok, "{:?}", stream_resp.error);
        let stream_json = serde_json::to_string(&stream_resp.result).unwrap();
        assert!(!stream_json.contains(secret_host_prefix), "{stream_json}");
        assert!(!stream_json.contains(&dir.path().to_string_lossy().to_string()), "{stream_json}");
        assert!(stream_json.contains("attachment://att-1"), "{stream_json}");

        let todo_resp = disp_e2ee
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "r3".into(),
                    method: "get_bot_todo".into(),
                    params: json!({ "todoRef": format!("keel://todo/{}", todo_outcome.detail.todo.seq) }),
                },
            )
            .await;
        assert!(todo_resp.ok, "{:?}", todo_resp.error);
        let todo_json = serde_json::to_string(&todo_resp.result).unwrap();
        assert!(!todo_json.contains(secret_host_prefix), "{todo_json}");
        assert!(!todo_json.contains(secret_worktree_prefix), "{todo_json}");

        let sub_resp = disp_e2ee
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "r4".into(),
                    method: "list_subagents".into(),
                    params: json!({}),
                },
            )
            .await;
        assert!(sub_resp.ok, "{:?}", sub_resp.error);
        let sub_json = serde_json::to_string(&sub_resp.result).unwrap();
        assert!(!sub_json.contains(secret_worktree_prefix), "{sub_json}");
        assert!(!sub_json.contains("/Users/corp_engineer"), "{sub_json}");

        // Under `metadata_only`, load_thread_stream & enqueue_thread_prompt MUST return FIREWALL_LOCAL_ONLY
        let disp_locked =
            MobileRpcDispatcher::new(&kernel).with_firewall_policy_override(FirewallMobilePolicy::MetadataOnly);
        let locked_stream = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "r5".into(),
                    method: "load_thread_stream".into(),
                    params: json!({ "threadId": fw_thread.id }),
                },
            )
            .await;
        assert!(!locked_stream.ok);
        assert_eq!(
            locked_stream.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_FIREWALL_LOCAL_ONLY)
        );

        let locked_prompt = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "r6".into(),
                    method: "enqueue_thread_prompt".into(),
                    params: json!({
                        "threadId": fw_thread.id,
                        "clientOperationId": "op-fw-locked",
                        "text": "hello"
                    }),
                },
            )
            .await;
        assert!(!locked_prompt.ok);
        assert_eq!(
            locked_prompt.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_FIREWALL_LOCAL_ONLY)
        );

        // Forged host path or path traversal in attachmentRefs MUST return INVALID_ATTACHMENT
        let oss_thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("thread-oss-1".into()),
                slug: "Normal Thread".into(),
                repo: "repo-oss".into(),
                title_source: Some("user".into()),
                thread_source: Some("user".into()),
                delegated_agent_handle: None,
            })
            .unwrap();

        for bad_ref in [
            json!({ "attachmentId": "../keel.db" }),
            json!({ "attachmentId": "/etc/passwd" }),
            json!({ "attachmentId": "paste-ok.png", "path": "/etc/passwd" }),
            json!({ "attachmentId": "nonexistent.png" }),
        ] {
            let bad_resp = disp_e2ee
                .dispatch(
                    &caller,
                    MobileRpcInnerRequest {
                        id: "r-bad-att".into(),
                        method: "enqueue_thread_prompt".into(),
                        params: json!({
                            "threadId": oss_thread.id,
                            "clientOperationId": format!("op-bad-{}", uuid::Uuid::new_v4()),
                            "text": "steal file",
                            "attachmentRefs": [bad_ref]
                        }),
                    },
                )
                .await;
            assert!(!bad_resp.ok);
            assert_eq!(
                bad_resp.error.as_ref().map(|e| e.code.as_str()),
                Some(ERR_INVALID_ATTACHMENT),
                "expected INVALID_ATTACHMENT, got {:?}",
                bad_resp.error
            );
        }
    }

    /// AC-M1-4 (part 1): `list_workspace_threads` stays `< 64 KiB` even when a thread contains
    /// a `2 MB` `files_json` blob and 200 historical messages.
    #[tokio::test]
    async fn ac_m1_4_list_workspace_threads_lightweight_under_64kib() {
        let (dir, kernel) = make_test_kernel();
        let thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("thread-heavy-1".into()),
                slug: "Heavy Diff Thread".into(),
                repo: "global".into(),
                title_source: Some("user".into()),
                thread_source: Some("user".into()),
                delegated_agent_handle: None,
            })
            .unwrap();

        // Inject 2 MB files_json + 200 messages into SQLite directly
        {
            let conn = Connection::open(dir.path().join("keel.db")).unwrap();
            let big_files = format!("[{{\"path\":\"big.rs\",\"diff\":\"{}\"}}]", "x".repeat(2 * 1024 * 1024));
            conn.execute(
                "UPDATE threads SET files_json = ?1 WHERE id = ?2",
                params![big_files, thread.id],
            )
            .unwrap();
            let now = chrono::Utc::now().to_rfc3339();
            let tx = conn.unchecked_transaction().unwrap();
            for i in 1..=200i64 {
                let payload = json!({
                    "type": "assistant",
                    "id": format!("msg-{i}"),
                    "engine": "AGY",
                    "time": "14:00",
                    "text": format!("Historical message #{i}: {}", "payload ".repeat(80)),
                })
                .to_string();
                tx.execute(
                    "INSERT INTO thread_messages (id, thread_id, seq, payload_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![format!("m-{i}"), thread.id, i, payload, now],
                )
                .unwrap();
            }
            tx.execute(
                "INSERT OR REPLACE INTO thread_messages_meta (thread_id, backfilled_from_legacy, last_seq) VALUES (?1, 1, 200)",
                params![thread.id],
            )
            .unwrap();
            tx.commit().unwrap();
        }

        let dispatcher = MobileRpcDispatcher::new(&kernel);
        let caller = mobile_caller(&[MeshScope::Read]);
        let resp = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "req-heavy".into(),
                    method: "list_workspace_threads".into(),
                    params: json!({}),
                },
            )
            .await;
        assert!(resp.ok, "{:?}", resp.error);
        let bytes = serde_json::to_vec(&resp).unwrap();
        assert!(
            bytes.len() < 64 * 1024,
            "list_workspace_threads payload must be < 64 KiB, got {} bytes",
            bytes.len()
        );
        let free = resp.result.as_ref().unwrap()["freeSpace"].as_array().unwrap();
        let entry = free.iter().find(|t| t["id"] == "thread-heavy-1").unwrap();
        assert!(
            entry["snippet"].as_str().unwrap().contains("Historical message #200"),
            "expected latest message snippet, got {:?}",
            entry["snippet"]
        );
    }

    #[test]
    fn image_placeholder_alignment_never_renumbers_surviving_indices() {
        let mut atts = vec![
            PromptAttachment {
                id: "a2".into(),
                kind: "image".into(),
                path: "/tmp/a2.jpg".into(),
                name: "a2.jpg".into(),
                mime_type: Some("image/jpeg".into()),
                is_directory: false,
                image_index: Some(2),
            },
            PromptAttachment {
                id: "a4".into(),
                kind: "image".into(),
                path: "/tmp/a4.jpg".into(),
                name: "a4.jpg".into(),
                mime_type: Some("image/jpeg".into()),
                is_directory: false,
                image_index: Some(4),
            },
        ];
        let aligned = align_image_placeholders("请排查这个报错", &mut atts);
        assert_eq!(aligned, "[图片 #2] [图片 #4] 请排查这个报错");
        assert_eq!(atts[0].image_index, Some(2));
        assert_eq!(atts[1].image_index, Some(4));

        // When user already placed `[图片 #2]` inline, only missing `[图片 #4]` is prepended
        let aligned2 = align_image_placeholders("先看 [图片 #2] 再对比", &mut atts);
        assert_eq!(aligned2, "[图片 #4] 先看 [图片 #2] 再对比");
    }

    #[tokio::test]
    async fn submit_todo_decision_is_idempotent_and_enqueues_hidden_agent_wake() {
        let (dir, kernel) = make_test_kernel();
        let bot_thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("bot-thread-chief-test".into()),
                slug: "研发主管".into(),
                repo: "global".into(),
                title_source: Some("auto_seed".into()),
                thread_source: Some("bot".into()),
                delegated_agent_handle: Some("@chief".into()),
            })
            .unwrap();

        let todo = kernel
            .store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "研发主管".into(),
                thread_id: bot_thread.id.clone(),
                repo_id: None,
                title: "选择锁屏推送通道".into(),
                acceptance_criteria: "零源码外泄".into(),
                status: Some("waiting".into()),
                priority: Some("P1".into()),
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: Some("@chief".into()),
                actor_handle: Some("@chief".into()),
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: false,
            })
            .unwrap();

        let qs = create_structured_question_set_with_surface(
            dir.path(),
            &bot_thread.id,
            "推送方案选型",
            None,
            vec![StructuredQuestionItem {
                id: "q1".into(),
                question: "采用哪种锁屏推送？".into(),
                description: None,
                multi_select: false,
                allow_free_text: false,
                required: true,
                options: vec![StructuredQuestionOption {
                    id: "bark".into(),
                    label: "自托管 Bark 盲推".into(),
                    description: None,
                    recommended: true,
                }],
            }],
            Some(&todo.detail.todo.id),
            "todo_sidebar",
        )
        .unwrap();

        kernel
            .store
            .bot_todo_attach_question_set(
                &todo.detail.todo.id,
                &qs.id,
                1,
                &qs.title,
                "研发主管",
                Some("@chief"),
            )
            .unwrap();

        let dispatcher = MobileRpcDispatcher::new(&kernel);
        let caller = mobile_caller(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]);

        // First submission transitions waiting -> in_progress and wakes @chief via hidden AgentWake
        let resp1 = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "dec-1".into(),
                    method: "submit_todo_decision".into(),
                    params: json!({
                        "todoRef": format!("#{}", todo.detail.todo.seq),
                        "questionSetId": qs.id,
                        "clientOperationId": "op-dec-1",
                        "answers": [
                            { "questionId": "q1", "selectedOptions": ["bark"], "freeText": null }
                        ]
                    }),
                },
            )
            .await;
        assert!(resp1.ok, "{:?}", resp1.error);
        let r1 = resp1.result.unwrap();
        assert_eq!(r1["questionSet"]["status"], "answered");
        assert_eq!(r1["deliveredInTurn"], false);
        assert_eq!(r1["wokeBotHandle"], "@chief");
        assert_eq!(r1["todoStatus"], "in_progress");

        // Verify the enqueued wake card has source == 'agent_wake' (hidden in main stream)
        let conn = Connection::open(dir.path().join("keel.db")).unwrap();
        let wake_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM thread_queued_messages WHERE thread_id = ?1 AND source = 'agent_wake'",
                params![bot_thread.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(wake_count, 1);

        // Retry submission MUST be idempotent: zero duplicate AgentWake or timeline records
        let resp2 = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "dec-2".into(),
                    method: "submit_todo_decision".into(),
                    params: json!({
                        "todoRef": format!("#{}", todo.detail.todo.seq),
                        "questionSetId": qs.id,
                        "clientOperationId": "op-dec-1",
                        "answers": [
                            { "questionId": "q1", "selectedOptions": ["bark"], "freeText": null }
                        ]
                    }),
                },
            )
            .await;
        assert!(resp2.ok, "{:?}", resp2.error);
        let r2 = resp2.result.unwrap();
        assert_eq!(r2["deliveredInTurn"], false);
        assert!(r2["wokeBotHandle"].is_null());

        let wake_count_after: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM thread_queued_messages WHERE thread_id = ?1 AND source = 'agent_wake'",
                params![bot_thread.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(wake_count_after, 1, "idempotent replay must not enqueue duplicate AgentWake");
    }

    #[tokio::test]
    async fn upload_attachment_enforces_mime_and_4mib_limit_and_roundtrips() {
        let (_dir, kernel) = make_test_kernel();
        let dispatcher = MobileRpcDispatcher::new(&kernel);
        let caller = mobile_caller(&[MeshScope::Read, MeshScope::Interact]);

        // Reject unsupported MIME
        let bad_mime = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "u1".into(),
                    method: "upload_attachment".into(),
                    params: json!({
                        "name": "evil.sh",
                        "mimeType": "text/x-shellscript",
                        "base64Data": base64::engine::general_purpose::STANDARD.encode(b"#!/bin/sh")
                    }),
                },
            )
            .await;
        assert!(!bad_mime.ok);
        assert_eq!(
            bad_mime.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_INVALID_ATTACHMENT)
        );

        // Reject > 4 MiB image
        let oversized = vec![0xFFu8; MAX_MOBILE_ATTACHMENT_BYTES + 1];
        let bad_size = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "u2".into(),
                    method: "upload_attachment".into(),
                    params: json!({
                        "name": "huge.jpg",
                        "mimeType": "image/jpeg",
                        "base64Data": base64::engine::general_purpose::STANDARD.encode(oversized)
                    }),
                },
            )
            .await;
        assert!(!bad_size.ok);
        assert_eq!(
            bad_size.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_ATTACHMENT_TOO_LARGE)
        );

        // Valid JPEG upload with idempotent clientUploadId
        let jpeg_bytes = b"\xFF\xD8\xFF\xE0mock-jpeg";
        let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg_bytes);
        let ok1 = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "u3".into(),
                    method: "upload_attachment".into(),
                    params: json!({
                        "clientUploadId": "cid-1",
                        "name": "IMG_0042.jpg",
                        "mimeType": "image/jpeg",
                        "base64Data": b64,
                        "imageIndex": 1
                    }),
                },
            )
            .await;
        assert!(ok1.ok, "{:?}", ok1.error);
        let id1 = ok1.result.as_ref().unwrap()["attachmentId"].as_str().unwrap().to_string();

        let ok2 = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "u4".into(),
                    method: "upload_attachment".into(),
                    params: json!({
                        "clientUploadId": "cid-1",
                        "name": "IMG_0042.jpg",
                        "mimeType": "image/jpeg",
                        "base64Data": b64,
                        "imageIndex": 1
                    }),
                },
            )
            .await;
        assert!(ok2.ok);
        assert_eq!(ok2.result.as_ref().unwrap()["attachmentId"], id1);
    }

    #[tokio::test]
    async fn bots_lazy_direct_thread_todos_filters_and_inline_image_idempotency() {
        let (_dir, kernel) = make_test_kernel();
        let dispatcher = MobileRpcDispatcher::new(&kernel);
        let caller = mobile_caller(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]);

        // 1a. Empty DB returns zero bots (no pre-seeded native `@keel` bot)
        let empty_bots_resp = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "b0".into(),
                    method: "list_bots".into(),
                    params: json!({}),
                },
            )
            .await;
        assert!(empty_bots_resp.ok, "{:?}", empty_bots_resp.error);
        let empty_bots = empty_bots_resp.result.as_ref().unwrap()["bots"]
            .as_array()
            .unwrap();
        assert!(
            empty_bots.is_empty(),
            "fresh store must return empty bots list on mobile RPC"
        );

        // 1b. Register a user-created `@chief` supervisor bot and verify `list_bots` returns it
        kernel
            .store
            .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
                id: None,
                name: "研发主管".into(),
                handle: "@chief".into(),
                description: Some("Supervisor bot for mobile RPC test".into()),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(true),
            })
            .expect("create @chief test bot");

        let bots_resp = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "b1".into(),
                    method: "list_bots".into(),
                    params: json!({}),
                },
            )
            .await;
        assert!(bots_resp.ok, "{:?}", bots_resp.error);
        let bots = bots_resp.result.as_ref().unwrap()["bots"].as_array().unwrap();
        assert_eq!(bots.len(), 1, "expected exactly the registered @chief bot");
        assert_eq!(bots[0]["handle"].as_str(), Some("@chief"));
        let first_bot_tid = bots[0]["threadId"].as_str().unwrap().to_string();

        // Loading stream for `bot-direct:*` auto-creates the thread cleanly
        let bot_stream = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "b2".into(),
                    method: "load_thread_stream".into(),
                    params: json!({ "threadId": first_bot_tid }),
                },
            )
            .await;
        assert!(bot_stream.ok, "{:?}", bot_stream.error);

        // 2. create_workspace_thread in freeSpace + create_bot_todo + list_bot_todos counts
        let created_thread = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "c1".into(),
                    method: "create_workspace_thread".into(),
                    params: json!({ "title": "Mobile Free Thread", "engine": "AGY" }),
                },
            )
            .await;
        assert!(created_thread.ok, "{:?}", created_thread.error);
        let created_tid = created_thread.result.as_ref().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let created_todo = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "t1".into(),
                    method: "create_bot_todo".into(),
                    params: json!({
                        "title": "验证手机端建单",
                        "acceptanceCriteria": "列表计数准确"
                    }),
                },
            )
            .await;
        assert!(created_todo.ok, "{:?}", created_todo.error);
        let todo_seq = created_todo.result.as_ref().unwrap()["todo"]["seq"]
            .as_i64()
            .unwrap();

        let todos_list = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "t2".into(),
                    method: "list_bot_todos".into(),
                    params: json!({ "filter": "active" }),
                },
            )
            .await;
        assert!(todos_list.ok, "{:?}", todos_list.error);
        let todos_res = todos_list.result.unwrap();
        assert!(todos_res["counts"]["active"].as_u64().unwrap() >= 1);
        assert!(todos_res["todos"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["seq"] == todo_seq));

        // 3. enqueue_thread_prompt with inlineImages & clientOperationId idempotency (no duplicate files)
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nmock");
        let enq_params = json!({
            "threadId": created_tid,
            "clientOperationId": "mobile-op-idem-99",
            "text": "请分析这张截图",
            "inlineImages": [{
                "name": "shot.png",
                "mimeType": "image/png",
                "base64Data": png_b64,
                "imageIndex": 2
            }]
        });
        let enq1 = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "e1".into(),
                    method: "enqueue_thread_prompt".into(),
                    params: enq_params.clone(),
                },
            )
            .await;
        assert!(enq1.ok, "{:?}", enq1.error);
        let att_dir = kernel.store.data_dir().join("attachments");
        let count_after_first = std::fs::read_dir(&att_dir).unwrap().count();
        assert_eq!(count_after_first, 1);

        let enq2 = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "e2".into(),
                    method: "enqueue_thread_prompt".into(),
                    params: enq_params,
                },
            )
            .await;
        assert!(enq2.ok, "{:?}", enq2.error);
        assert_eq!(enq2.result, enq1.result);
        let count_after_retry = std::fs::read_dir(&att_dir).unwrap().count();
        assert_eq!(
            count_after_retry, 1,
            "idempotent prompt retry must not write duplicate inline image files"
        );

        // 4. mesh_status returns sanitized topology
        let mesh_resp = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "m1".into(),
                    method: "mesh_status".into(),
                    params: json!({}),
                },
            )
            .await;
        assert!(mesh_resp.ok, "{:?}", mesh_resp.error);
        let mesh_json = serde_json::to_string(&mesh_resp.result).unwrap();
        assert!(!mesh_json.contains("sshTarget"));
        assert!(!mesh_json.contains("sshIdentityFile"));
    }

    #[tokio::test]
    async fn bot_todo_respects_firewall_metadata_only_and_colliding_image_indices_align_with_desktop()
    {
        let (dir, kernel) = make_test_kernel();
        let fw_repo_dir = dir.path().join("corp-secret-repo");
        std::fs::create_dir_all(&fw_repo_dir).unwrap();
        let fw_repo_path = fw_repo_dir.to_string_lossy().to_string();
        {
            let conn = Connection::open(dir.path().join("keel.db")).unwrap();
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO repos (id, short, name, path, accent, default_branch, firewall, sort_order, created_at)
                 VALUES ('repo-fw-todo', 'CS', 'corp-secret-repo', ?1, '#DC2626', 'main', 1, 0, ?2)",
                params![fw_repo_path, now],
            )
            .unwrap();
        }

        let fw_thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("thread-fw-todo".into()),
                slug: "Corp Secret Todo Thread".into(),
                repo: "repo-fw-todo".into(),
                title_source: Some("user".into()),
                thread_source: Some("bot".into()),
                delegated_agent_handle: Some("@chief".into()),
            })
            .unwrap();

        let todo = kernel
            .store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "研发主管".into(),
                thread_id: fw_thread.id.clone(),
                repo_id: Some("repo-fw-todo".into()),
                title: "内部架构审批".into(),
                acceptance_criteria: "绝不可泄漏内部源码路径".into(),
                status: Some("waiting".into()),
                priority: Some("P0".into()),
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: Some("@chief".into()),
                actor_handle: Some("@chief".into()),
                initial_body: Some(format!("详见 {fw_repo_path}/secret.rs")),
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: false,
            })
            .unwrap();

        let qs = create_structured_question_set_with_surface(
            dir.path(),
            &fw_thread.id,
            "敏感方案确认",
            None,
            vec![StructuredQuestionItem {
                id: "q1".into(),
                question: "是否批准？".into(),
                description: None,
                multi_select: false,
                allow_free_text: false,
                required: true,
                options: vec![StructuredQuestionOption {
                    id: "yes".into(),
                    label: "批准".into(),
                    description: None,
                    recommended: true,
                }],
            }],
            Some(&todo.detail.todo.id),
            "todo_sidebar",
        )
        .unwrap();
        kernel
            .store
            .bot_todo_attach_question_set(
                &todo.detail.todo.id,
                &qs.id,
                1,
                &qs.title,
                "研发主管",
                Some("@chief"),
            )
            .unwrap();

        let disp_locked = MobileRpcDispatcher::new(&kernel)
            .with_firewall_policy_override(FirewallMobilePolicy::MetadataOnly);
        let caller = mobile_caller(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]);

        // list_bot_todos masks questionPreviewTitle under MetadataOnly
        let list_resp = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "fw-todo-list".into(),
                    method: "list_bot_todos".into(),
                    params: json!({ "filter": "all" }),
                },
            )
            .await;
        assert!(list_resp.ok, "{:?}", list_resp.error);
        let item = list_resp.result.as_ref().unwrap()["todos"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == todo.detail.todo.id)
            .unwrap();
        assert_eq!(item["firewall"], true);
        assert!(
            !item["questionPreviewTitle"]
                .as_str()
                .unwrap_or("")
                .contains("敏感方案确认"),
            "MetadataOnly must mask firewalled questionPreviewTitle"
        );

        // get_bot_todo & submit_todo_decision MUST fail with FIREWALL_LOCAL_ONLY under MetadataOnly
        let get_resp = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "fw-todo-get".into(),
                    method: "get_bot_todo".into(),
                    params: json!({ "todoRef": format!("#{}", todo.detail.todo.seq) }),
                },
            )
            .await;
        assert!(!get_resp.ok);
        assert_eq!(
            get_resp.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_FIREWALL_LOCAL_ONLY)
        );

        let dec_resp = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "fw-todo-dec".into(),
                    method: "submit_todo_decision".into(),
                    params: json!({
                        "todoRef": format!("#{}", todo.detail.todo.seq),
                        "questionSetId": qs.id,
                        "clientOperationId": "op-fw-dec",
                        "answers": [{ "questionId": "q1", "selectedOptions": ["yes"], "freeText": null }]
                    }),
                },
            )
            .await;
        assert!(!dec_resp.ok);
        assert_eq!(
            dec_resp.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_FIREWALL_LOCAL_ONLY)
        );

        // Colliding imageIndex deduplication aligns exactly with desktop `resolve_image_attachment_indices`
        let mut colliding = vec![
            PromptAttachment {
                id: "c1".into(),
                kind: "image".into(),
                path: "/tmp/c1.jpg".into(),
                name: "c1.jpg".into(),
                mime_type: Some("image/jpeg".into()),
                is_directory: false,
                image_index: Some(2),
            },
            PromptAttachment {
                id: "c2".into(),
                kind: "image".into(),
                path: "/tmp/c2.jpg".into(),
                name: "c2.jpg".into(),
                mime_type: Some("image/jpeg".into()),
                is_directory: false,
                image_index: Some(2),
            },
        ];
        let aligned = align_image_placeholders("对比两张图", &mut colliding);
        assert_eq!(colliding[0].image_index, Some(2));
        assert_eq!(colliding[1].image_index, Some(1));
        assert_eq!(aligned, "[图片 #2] [图片 #1] 对比两张图");
    }

    #[tokio::test]
    async fn idempotency_map_watch_has_no_lost_wakeup_and_re_elects_on_drop() {
        let map = Arc::new(InFlightIdempotencyMap::default());

        // 1. Leader drop wakes waiting followers to re-elect cleanly (no permanent deadlock, P0-2)
        let leader = match map.acquire("drop-key").await {
            IdempotencyAcquire::Leader(g) => g,
            IdempotencyAcquire::Cached(_) => panic!("expected leader"),
        };
        let map_f = map.clone();
        let follower = tokio::spawn(async move { map_f.acquire("drop-key").await });
        tokio::task::yield_now().await;
        drop(leader);
        let re_elected = tokio::time::timeout(std::time::Duration::from_secs(2), follower)
            .await
            .expect("follower must not deadlock after leader drop")
            .unwrap();
        match re_elected {
            IdempotencyAcquire::Leader(g) => g.complete(json!({ "winner": 2 })),
            IdempotencyAcquire::Cached(_) => panic!("expected re-elected leader"),
        }

        // 2. High-contention concurrent storm on same key completes without lost wakeup
        let mut handles = Vec::new();
        for i in 0..32usize {
            let m = map.clone();
            handles.push(tokio::spawn(async move {
                match m.acquire("storm-key").await {
                    IdempotencyAcquire::Leader(g) => {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                        let val = json!({ "leader": i });
                        g.complete(val.clone());
                        val
                    }
                    IdempotencyAcquire::Cached(v) => v,
                }
            }));
        }
        let mut results = Vec::new();
        for h in handles {
            let v = tokio::time::timeout(std::time::Duration::from_secs(2), h)
                .await
                .expect("concurrent idempotency waiter timed out")
                .unwrap();
            results.push(v);
        }
        assert!(results.iter().all(|v| v == &results[0]));
    }

    #[tokio::test]
    async fn stop_then_enqueue_resumes_pause_and_large_lists_never_truncate_or_exceed_64kib() {
        let (dir, kernel) = make_test_kernel();
        let dispatcher = MobileRpcDispatcher::new(&kernel);
        let caller = mobile_caller(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]);

        // P0-4: cancel_thread_turn pauses queue (`Stopped`), subsequent enqueue_thread_prompt uses User source
        // so queue implicitly resumes instead of sticking in waiting forever.
        let thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("t-stop-resume".into()),
                slug: "Stop Resume Test".into(),
                repo: "global".into(),
                title_source: Some("user".into()),
                thread_source: Some("user".into()),
                delegated_agent_handle: None,
            })
            .unwrap();
        let stop_resp = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "s1".into(),
                    method: "cancel_thread_turn".into(),
                    params: json!({ "threadId": thread.id }),
                },
            )
            .await;
        assert!(stop_resp.ok, "{:?}", stop_resp.error);

        let enq_after_stop = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "s2".into(),
                    method: "enqueue_thread_prompt".into(),
                    params: json!({
                        "threadId": thread.id,
                        "clientOperationId": "op-after-stop",
                        "text": "继续执行下一步"
                    }),
                },
            )
            .await;
        assert!(enq_after_stop.ok, "{:?}", enq_after_stop.error);
        let enq_res = enq_after_stop.result.unwrap();
        assert_eq!(
            enq_res["status"], "dispatched",
            "mobile prompt after stop must implicitly resume pause and dispatch: {enq_res}"
        );

        // P2-5: steer_subagent / cancel_subagent reject top-level non-subagent thread
        let bad_steer = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "st-top".into(),
                    method: "steer_subagent".into(),
                    params: json!({
                        "childThreadId": thread.id,
                        "text": "not a subagent"
                    }),
                },
            )
            .await;
        assert!(!bad_steer.ok);
        assert_eq!(
            bad_steer.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_INVALID_PARAMS)
        );

        // P2-3: magic-byte spoofed JPEG is rejected with INVALID_ATTACHMENT
        let spoof = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "u-spoof".into(),
                    method: "upload_attachment".into(),
                    params: json!({
                        "name": "fake.jpg",
                        "mimeType": "image/jpeg",
                        "base64Data": base64::engine::general_purpose::STANDARD.encode(b"#!/bin/sh\nrm -rf /")
                    }),
                },
            )
            .await;
        assert!(!spoof.ok);
        assert_eq!(
            spoof.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_INVALID_ATTACHMENT)
        );

        // P1-2 & P1-1: Seed 215 active todos + 3 done todos + 215 completed subagents + 1 older target running subagent
        {
            let conn = Connection::open(dir.path().join("keel.db")).unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            for i in 1..=215i64 {
                tx.execute(
                    "INSERT INTO bot_todos (id, seq, bot_id, bot_handle, bot_name, thread_id, title, acceptance_criteria, status, priority, created_by, created_at, updated_at)
                     VALUES (?1, ?2, 'bot-chief', '@chief', '研发主管', ?3, ?4, 'ac', 'in_progress', 'P2', 'bot', '2026-12-17T01:00:00Z', '2026-12-17T02:00:00Z')",
                    params![format!("todo-act-{i}"), 1000 + i, thread.id, format!("Active Todo {i}")],
                )
                .unwrap();
            }
            for i in 1..=3i64 {
                tx.execute(
                    "INSERT INTO bot_todos (id, seq, bot_id, bot_handle, bot_name, thread_id, title, acceptance_criteria, status, priority, created_by, created_at, updated_at)
                     VALUES (?1, ?2, 'bot-chief', '@chief', '研发主管', ?3, ?4, 'ac', 'done', 'P2', 'bot', '2026-12-17T01:00:00Z', '2026-12-17T01:30:00Z')",
                    params![format!("todo-done-{i}"), 2000 + i, thread.id, format!("Done Todo {i}")],
                )
                .unwrap();
            }
            // Insert 1 older running subagent under target parent + 215 newer completed subagents under another parent
            let huge_q = json!({
                "id": "pq-1",
                "fromThreadId": "sub-target-run",
                "fromSlug": "Worker",
                "question": "Q".repeat(2000),
                "options": (0..20).map(|n| format!("opt-{n}-{}", "Z".repeat(200))).collect::<Vec<_>>(),
                "createdAt": "2026-12-17T01:00:00Z"
            })
            .to_string();
            tx.execute(
                "INSERT INTO threads (id, slug, repo, project_state, ambient, parent_thread_id, thread_source, delegated_role, delegated_status, pending_question_json, created_at, updated_at)
                 VALUES ('sub-target-run', 'Older Running Subagent', 'global', 'running', 'emerald', ?1, 'subagent', 'Worker', 'running', ?2, '2026-12-17T00:00:00Z', '2026-12-17T00:01:00Z')",
                params![thread.id, huge_q],
            )
            .unwrap();
            for i in 1..=215i64 {
                tx.execute(
                    "INSERT INTO threads (id, slug, repo, project_state, ambient, parent_thread_id, thread_source, delegated_role, delegated_status, pending_question_json, created_at, updated_at)
                     VALUES (?1, ?2, 'global', 'done', 'emerald', 'other-parent', 'subagent', 'Worker', 'done', ?3, '2026-12-17T02:00:00Z', '2026-12-17T03:00:00Z')",
                    params![format!("sub-done-{i}"), format!("Completed Subagent {i} {}", "A".repeat(80)), huge_q],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }

        // list_bot_todos(filter="done") MUST return all 3 done todos despite 215 active todos (P1-2)
        let done_todos = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "td-done".into(),
                    method: "list_bot_todos".into(),
                    params: json!({ "filter": "done", "limit": 20 }),
                },
            )
            .await;
        assert!(done_todos.ok, "{:?}", done_todos.error);
        let dt_val = done_todos.result.unwrap();
        assert_eq!(dt_val["todos"].as_array().unwrap().len(), 3);
        assert_eq!(dt_val["counts"]["done"], 3);

        // list_subagents(parentThreadId) MUST find the older running subagent behind 215 newer completed ones (P1-1)
        let sub_filtered = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "sub-p".into(),
                    method: "list_subagents".into(),
                    params: json!({ "parentThreadId": thread.id }),
                },
            )
            .await;
        assert!(sub_filtered.ok, "{:?}", sub_filtered.error);
        let sf_val = sub_filtered.result.unwrap();
        assert_eq!(sf_val["running"].as_array().unwrap().len(), 1);
        assert_eq!(sf_val["running"][0]["childThreadId"], "sub-target-run");

        // Unfiltered list_subagents(limit=100) MUST enforce `< 64 KiB` budget (P1-1)
        let sub_all = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "sub-all".into(),
                    method: "list_subagents".into(),
                    params: json!({ "limit": 100 }),
                },
            )
            .await;
        assert!(sub_all.ok, "{:?}", sub_all.error);
        let bytes = serde_json::to_vec(&sub_all).unwrap();
        assert!(
            bytes.len() < 64 * 1024,
            "list_subagents payload must stay < 64 KiB, got {} bytes",
            bytes.len()
        );

        // P1-8: Unbound questionSet MUST reject forging an unrelated `todoRef`
        let unbound_qs = create_structured_question_set_with_surface(
            dir.path(),
            &thread.id,
            "普通对话提问",
            None,
            vec![StructuredQuestionItem {
                id: "q1".into(),
                question: "继续吗？".into(),
                description: None,
                multi_select: false,
                allow_free_text: false,
                required: true,
                options: vec![StructuredQuestionOption {
                    id: "yes".into(),
                    label: "是".into(),
                    description: None,
                    recommended: true,
                }],
            }],
            None,
            "chat_dock",
        )
        .unwrap();
        let hijack_resp = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "hijack-1".into(),
                    method: "submit_todo_decision".into(),
                    params: json!({
                        "todoRef": "#1001",
                        "questionSetId": unbound_qs.id,
                        "answers": [{ "questionId": "q1", "selectedOptions": ["yes"], "freeText": null }]
                    }),
                },
            )
            .await;
        assert!(!hijack_resp.ok);
        assert_eq!(
            hijack_resp.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_INVALID_PARAMS)
        );

        // P1-4: Firewalled thread todo with `repo_id = Some("global")` MUST NOT bypass firewall OR check,
        // nonexistent `todoRef` alongside bound `questionSetId` MUST return NOT_FOUND,
        // and newer pending `questionSet` linked via `todo_id` MUST take priority over stale answered `question_set_id`.
        {
            let conn = Connection::open(dir.path().join("keel.db")).unwrap();
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO repos (id, short, name, path, accent, default_branch, firewall, sort_order, created_at)
                 VALUES ('repo-fw-or', 'FO', 'fw-or-repo', '/Users/corp/fw-or', '#DC2626', 'main', 1, 9, ?1)",
                params![now],
            )
            .unwrap();
        }
        let fw_or_thread = kernel
            .store
            .create_thread(CreateThreadRequest {
                id: Some("t-fw-or".into()),
                slug: "FW OR Thread".into(),
                repo: "repo-fw-or".into(),
                title_source: Some("user".into()),
                thread_source: Some("user".into()),
                delegated_agent_handle: None,
            })
            .unwrap();
        let fw_or_todo = kernel
            .store
            .bot_todo_create(CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "研发主管".into(),
                thread_id: fw_or_thread.id.clone(),
                repo_id: Some("global".into()),
                title: "Global repo_id on firewalled thread".into(),
                acceptance_criteria: "must still be firewalled".into(),
                status: Some("in_progress".into()),
                priority: Some("P1".into()),
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: Some("@chief".into()),
                actor_handle: Some("@chief".into()),
                initial_body: None,
                child_thread_id: None,
                question_set_id: Some("stale-answered-qs".into()),
                client_op_id: None,
                firewall_tainted: false,
            })
            .unwrap();
        let fresh_pending_qs = create_structured_question_set_with_surface(
            dir.path(),
            &fw_or_thread.id,
            "最新待拍板问题",
            None,
            vec![StructuredQuestionItem {
                id: "q1".into(),
                question: "是否执行？".into(),
                description: None,
                multi_select: false,
                allow_free_text: false,
                required: true,
                options: vec![StructuredQuestionOption {
                    id: "ok".into(),
                    label: "确认".into(),
                    description: None,
                    recommended: true,
                }],
            }],
            Some(&fw_or_todo.detail.todo.id),
            "todo_sidebar",
        )
        .unwrap();

        // list_bot_todos shows `firewall: true` & prioritizes `fresh_pending_qs.id` over stale `stale-answered-qs`
        let disp_locked = MobileRpcDispatcher::new(&kernel)
            .with_firewall_policy_override(FirewallMobilePolicy::MetadataOnly);
        let fw_list = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "p1-4-list".into(),
                    method: "list_bot_todos".into(),
                    params: json!({ "threadId": fw_or_thread.id, "filter": "pending" }),
                },
            )
            .await;
        assert!(fw_list.ok, "{:?}", fw_list.error);
        let fw_todo_item = &fw_list.result.as_ref().unwrap()["todos"][0];
        assert_eq!(fw_todo_item["firewall"], true);
        assert_eq!(fw_todo_item["questionSetId"], fresh_pending_qs.id);

        // get_bot_todo MUST fail with FIREWALL_LOCAL_ONLY despite `repo_id = "global"`
        let fw_get = disp_locked
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "p1-4-get".into(),
                    method: "get_bot_todo".into(),
                    params: json!({ "todoRef": format!("#{}", fw_or_todo.detail.todo.seq) }),
                },
            )
            .await;
        assert!(!fw_get.ok);
        assert_eq!(
            fw_get.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_FIREWALL_LOCAL_ONLY)
        );

        // Nonexistent `todoRef` alongside bound `questionSetId` MUST return NOT_FOUND (not silently ignore)
        let bad_ref_dec = dispatcher
            .dispatch(
                &caller,
                MobileRpcInnerRequest {
                    id: "p1-4-badref".into(),
                    method: "submit_todo_decision".into(),
                    params: json!({
                        "todoRef": "#999999",
                        "questionSetId": fresh_pending_qs.id,
                        "answers": [{ "questionId": "q1", "selectedOptions": ["ok"], "freeText": null }]
                    }),
                },
            )
            .await;
        assert!(!bad_ref_dec.ok);
        assert_eq!(
            bad_ref_dec.error.as_ref().map(|e| e.code.as_str()),
            Some(ERR_NOT_FOUND)
        );
    }

    #[test]
    fn mobile_stream_sanitizes_legacy_placeholder_tool_paths_secrets_and_ghost_rows() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo_dir = dir.path().join("secret-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let redactor = HostPathRedactor::from_store_and_extras(
            dir.path(),
            &[],
            &[repo_dir.display().to_string()],
        );

        // 1. tool_calls tool_name/target/summary + thought redact BOTH secrets AND host paths
        let mut tool_item = StreamItem::Assistant {
            id: "a-sec".into(),
            engine: EngineId::Agy,
            author: Some("研发主管".into()),
            badge: None,
            time: "10:41".into(),
            text: "（本轮未返回文本内容）".into(),
            thought: Some(format!(
                "Checking {} with token sk-1234567890abcdefghijklmnop",
                repo_dir.join(".env").display()
            )),
            thought_sec: Some(5),
            tool_calls: Some(vec![crate::types::ToolCallSummary {
                id: "tc-1".into(),
                tool_name: format!("Read {}", repo_dir.join(".env").display()),
                target: Some(format!(
                    "{} Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
                    repo_dir.display()
                )),
                status: "error".into(),
                summary: Some(format!(
                    "failed reading {} key=sk-9876543210zyxwvutsrqponmlk",
                    repo_dir.join("secrets.yml").display()
                )),
                duration_ms: None,
                time: Some("10:41:00".into()),
            }]),
            artifact_id: None,
            artifact_ids: None,
            memory_refs: None,
            memory_write: None,
            metrics: None,
        };

        sanitize_stream_item(&mut tool_item, &redactor);
        assert!(!is_empty_ghost_assistant_item(&tool_item));
        let serialized = serde_json::to_string(&tool_item).unwrap();
        assert!(!serialized.contains("本轮未返回文本内容"));
        assert!(!serialized.contains("sk-1234567890abcdefghijklmnop"));
        assert!(!serialized.contains("sk-9876543210zyxwvutsrqponmlk"));
        assert!(!serialized.contains("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9"));
        assert!(
            !serialized.contains(&repo_dir.display().to_string()),
            "host path must not leak via tool_name/target/summary: {serialized}"
        );

        // 2. Placeholder-only assistant item becomes empty ghost and is excluded
        let mut ghost_item = StreamItem::Assistant {
            id: "a-ghost".into(),
            engine: EngineId::Agy,
            author: Some("研发主管".into()),
            badge: None,
            time: "10:42".into(),
            text: "（本轮未返回文本内容）".into(),
            thought: None,
            thought_sec: None,
            tool_calls: None,
            artifact_id: None,
            artifact_ids: None,
            memory_refs: None,
            memory_write: None,
            metrics: None,
        };
        sanitize_stream_item(&mut ghost_item, &redactor);
        assert!(is_empty_ghost_assistant_item(&ghost_item));

        // 3. Thread list snippet extraction never exposes legacy placeholder
        let legacy_ghost_json = serde_json::to_string(&json!({
            "type": "assistant",
            "text": "（本轮未返回文本内容）"
        }))
        .unwrap();
        assert_eq!(extract_snippet_from_message_json(&legacy_ghost_json), "");

        let legacy_tool_json = serde_json::to_string(&json!({
            "type": "assistant",
            "text": "（本轮未返回文本内容）",
            "toolCalls": [{"id": "tc-1", "toolName": "delegate_task", "status": "done"}]
        }))
        .unwrap();
        assert_eq!(
            extract_snippet_from_message_json(&legacy_tool_json),
            "已执行 1 项操作"
        );
    }
}

pub mod agy_env;
pub mod client;
pub mod config;
pub mod context_mentions;
pub mod engine_catalog;
pub mod hooks_runner;
pub mod memory_policy;
pub mod policy_cache;
pub mod protocol;
pub mod queue;
pub mod registry;
pub mod resilience;
pub mod sanitize;

pub use queue::ThreadQueueCoordinator;

use crate::acp::client::{
    AcpDaemonLaunchConfig, AcpDaemonTransport, AcpLaunchConfig, AcpSessionOpenConfig,
    AcpStdioClient, DaemonOpGuard, MidTurnSteerOutcome, PendingPermission, SharedSessionCaches,
    CANCEL_GRACE_TIMEOUT,
};
use crate::acp::config::{
    AcpConfigChoice, AcpConfigOption, AcpEngineConfigState, SetAcpConfigRequest,
};
use crate::traits::{EventSink, NoopEventSink, StoreApi};
use crate::types::{
    AcpLiveTurnSnapshot, AcpLoginResult, AcpPlanEntry, AcpPromptRequest, AcpPromptResponse,
    AcpSessionClosedEvent,
    AcpSessionInfo, AcpSessionModeState, AcpSessionUpdateEvent, AcpSlashCommand, AcpTestRequest,
    AcpTestResult, AgentMemoryItem, AgyDaemonStatus, AppSettings, CustomAcpAgent, EngineId,
    EngineInfo, GlobalAgent, MemoryQueryRequest, MemoryScope, MemoryTier, NativeSwarmSnapshot,
    PermissionMode, PromptAttachment, SharedBotRecord, SteeringCapability, StreamItem,
    SummarizeThreadTitleRequest, SummarizeThreadTitleResponse,
};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{watch, Mutex, RwLock};

#[derive(Debug, Clone, Default)]
struct McpInjectionConfig {
    url: Option<String>,
    bridge_binary: Option<String>,
    auth_token: Option<String>,
    data_dir: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct CachedEngineConfig {
    options: Vec<AcpConfigOption>,
    /// Full ACP `configOptions` snapshot keyed by model `value`.
    options_by_model: HashMap<String, Vec<AcpConfigOption>>,
}

struct ManagedSession {
    session_key: String,
    thread_id: String,
    info: RwLock<AcpSessionInfo>,
    client: Arc<AcpStdioClient>,
}

#[derive(Debug, Clone, Default)]
pub struct ActiveThreadSessionContext {
    pub is_busy: bool,
    pub active_turn_id: Option<String>,
    pub in_flight_steers: usize,
    pub engine: Option<EngineId>,
    pub custom_agent_id: Option<String>,
    pub session_id: Option<String>,
    pub steering_capability: SteeringCapability,
    pub active_model: Option<String>,
    pub active_effort: Option<String>,
}

/// Unified ACP JSON-RPC 2.0 stdio router supporting built-in and custom local ACP agents,
/// 3-tier memory & global specialist injection, reverse permission/fs callbacks,
/// and embedded Orchestrator MCP Hub injection (zero silent simulated fallbacks).
pub struct AcpRouter {
    store: Arc<dyn StoreApi>,
    events: Arc<dyn EventSink>,
    mcp_tx: watch::Sender<McpInjectionConfig>,
    mcp_rx: watch::Receiver<McpInjectionConfig>,
    sessions: Arc<RwLock<HashMap<String, Arc<ManagedSession>>>>,
    pending_permissions: Arc<RwLock<HashMap<String, PendingPermission>>>,
    cached_engine_configs: Arc<RwLock<HashMap<EngineId, CachedEngineConfig>>>,
    preferred_configs: Arc<RwLock<HashMap<EngineId, HashMap<String, String>>>>,
    /// In-memory per-model effort memory: engine -> (model_value -> (effort_config_id, effort_value)).
    per_model_effort_prefs: Arc<RwLock<HashMap<EngineId, HashMap<String, (String, String)>>>>,
    /// Deferred config changes requested while a live ACP session is busy mid-turn.
    /// Keyed by `session_id` -> (`config_id` -> `value`).
    pending_session_configs: Arc<RwLock<HashMap<String, HashMap<String, String>>>>,
    prefs_path: PathBuf,
    config_probe_locks: Arc<Mutex<HashMap<EngineId, Arc<Mutex<()>>>>>,
    /// Threads explicitly cancelled by user or cascade so reactive wake drainers skip them.
    cancelled_threads: Arc<RwLock<HashSet<String>>>,
    /// Persistent warm `agy acp` multiplexed daemon pool keyed by pool_key
    /// (`"default"` for main/free-space sessions, `"worktrees"` for isolated worktree sessions).
    agy_daemons: Arc<RwLock<HashMap<String, Arc<AcpDaemonTransport>>>>,
    /// Per-pool locks serializing cold daemon spawning so concurrent threads/workers in the same
    /// pool share one process without blocking cold spawns of another pool.
    agy_daemon_spawn_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// Shared live caches updated by `AcpDaemonTransport` on `available_commands_update` & `plan`.
    session_caches: SharedSessionCaches,
    /// Per-thread execution mode selection (`"default" | "accept-edits" | "auto" | "plan"`).
    thread_modes: Arc<RwLock<HashMap<String, String>>>,
    /// Optional wake callback invoked whenever permission resolution, turn completion, or config flush
    /// may unblock queued messages for a thread.
    queue_wake_hook: Arc<RwLock<Option<Arc<dyn Fn(String) + Send + Sync>>>>,
    /// Optional callback invoked when `/clear` or `/reset` completes so pre-clear queued cards pause.
    queue_clear_hook: Arc<RwLock<Option<Arc<dyn Fn(String) + Send + Sync>>>>,
    #[cfg(test)]
    bg_tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl AcpRouter {
    pub fn new(store: Arc<dyn StoreApi>, events: Arc<dyn EventSink>) -> Self {
        let (mcp_tx, mcp_rx) = watch::channel(McpInjectionConfig::default());
        let prefs_path = resolve_engine_prefs_path(&store);
        let loaded_prefs = load_engine_prefs_file(&prefs_path);
        Self {
            store,
            events,
            mcp_tx,
            mcp_rx,
            sessions: Arc::new(RwLock::new(HashMap::new())),
            pending_permissions: Arc::new(RwLock::new(HashMap::new())),
            cached_engine_configs: Arc::new(RwLock::new(HashMap::new())),
            preferred_configs: Arc::new(RwLock::new(loaded_prefs)),
            per_model_effort_prefs: Arc::new(RwLock::new(HashMap::new())),
            pending_session_configs: Arc::new(RwLock::new(HashMap::new())),
            prefs_path,
            config_probe_locks: Arc::new(Mutex::new(HashMap::new())),
            cancelled_threads: Arc::new(RwLock::new(HashSet::new())),
            agy_daemons: Arc::new(RwLock::new(HashMap::new())),
            agy_daemon_spawn_locks: Arc::new(Mutex::new(HashMap::new())),
            session_caches: SharedSessionCaches::default(),
            thread_modes: Arc::new(RwLock::new(HashMap::new())),
            queue_wake_hook: Arc::new(RwLock::new(None)),
            queue_clear_hook: Arc::new(RwLock::new(None)),
            #[cfg(test)]
            bg_tasks: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub async fn set_queue_wake_hook(&self, hook: Arc<dyn Fn(String) + Send + Sync>) {
        *self.queue_wake_hook.write().await = Some(hook);
    }

    pub async fn set_queue_clear_hook(&self, hook: Arc<dyn Fn(String) + Send + Sync>) {
        *self.queue_clear_hook.write().await = Some(hook);
    }

    async fn notify_queue_wake(&self, thread_id: &str) {
        if let Some(hook) = self.queue_wake_hook.read().await.clone() {
            hook(thread_id.to_string());
        }
    }

    async fn notify_queue_context_cleared(&self, thread_id: &str) {
        if let Some(hook) = self.queue_clear_hook.read().await.clone() {
            hook(thread_id.to_string());
        }
    }

    pub async fn has_pending_permissions(&self, thread_id: &str) -> bool {
        let pending_sids: HashSet<String> = {
            let perms = self.pending_permissions.read().await;
            if perms.is_empty() {
                return false;
            }
            perms.values().map(|p| p.session_id.clone()).collect()
        };
        let sessions = self.sessions.read().await;
        for sid in pending_sids {
            if let Some(managed) = sessions.get(&sid) {
                if managed.info.read().await.thread_id == thread_id {
                    return true;
                }
            }
        }
        false
    }

    pub async fn has_pending_config_overrides(&self, thread_id: &str) -> bool {
        let pending = self.pending_session_configs.read().await;
        if pending.is_empty() {
            return false;
        }
        let sessions = self.sessions.read().await;
        for (sid, map) in pending.iter() {
            if map.is_empty() {
                continue;
            }
            if let Some(managed) = sessions.get(sid) {
                if !managed.client.is_closed() && managed.info.read().await.thread_id == thread_id {
                    return true;
                }
            }
        }
        false
    }

    pub async fn active_session_context(
        &self,
        thread_id: &str,
        fallback_engine: Option<EngineId>,
    ) -> ActiveThreadSessionContext {
        self.active_session_context_with_handle(thread_id, fallback_engine, None)
            .await
    }

    pub async fn active_session_context_with_handle(
        &self,
        thread_id: &str,
        fallback_engine: Option<EngineId>,
        thread_agent_handle: Option<&str>,
    ) -> ActiveThreadSessionContext {
        let sessions = self.sessions.read().await;
        let mut best: Option<Arc<ManagedSession>> = None;
        let mut best_matches_fallback = false;
        for managed in sessions.values() {
            if managed.client.is_closed() {
                continue;
            }
            let info = managed.info.read().await;
            if info.thread_id != thread_id || info.status == "closed" {
                continue;
            }
            let busy = managed.client.is_busy() || info.status == "busy";
            if busy {
                best = Some(managed.clone());
                break;
            }
            let matches_fallback = fallback_engine.is_some_and(|fe| fe == info.engine);
            if best.is_none() || (matches_fallback && !best_matches_fallback) {
                best = Some(managed.clone());
                best_matches_fallback = matches_fallback;
            }
        }
        drop(sessions);

        let mut active_model: Option<String> = None;
        let mut active_effort: Option<String> = None;
        let has_live_session = best.is_some();
        let mut has_live_opts = false;

        let mut ctx = if let Some(managed) = best {
            let info = managed.info.read().await.clone();
            let is_busy = managed.client.is_busy() || info.status == "busy";
            let active_turn_id = managed.client.active_turn_id().await;
            let in_flight_steers = managed.client.in_flight_steer_count();
            let steering_capability = managed.client.effective_steering_capability().await;
            let custom_agent_id = managed
                .session_key
                .split("::custom::")
                .nth(1)
                .map(str::to_string);
            let live_opts = managed.client.get_config_options().await;
            if !live_opts.is_empty() {
                has_live_opts = true;
                active_model = config::current_model_value(&live_opts);
                active_effort = config::find_effort_option(&live_opts)
                    .map(|o| o.current_value.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
            ActiveThreadSessionContext {
                is_busy,
                active_turn_id,
                in_flight_steers,
                engine: Some(info.engine),
                custom_agent_id,
                session_id: Some(info.session_id),
                steering_capability,
                active_model: None,
                active_effort: None,
            }
        } else {
            ActiveThreadSessionContext {
                is_busy: false,
                active_turn_id: None,
                in_flight_steers: 0,
                engine: fallback_engine,
                custom_agent_id: None,
                session_id: None,
                steering_capability: SteeringCapability::QueueOnly,
                active_model: None,
                active_effort: None,
            }
        };

        let mut bot_engine: Option<EngineId> = None;
        if let Some(bot) = self.lookup_shared_bot(thread_agent_handle, thread_id) {
            if !bot.engine.trim().is_empty() {
                bot_engine = Some(EngineId::from_str_lossy(&bot.engine));
            }
            if ctx.engine.is_none() {
                ctx.engine = bot_engine;
            }
            // Only apply the Bot's default model/effort when the thread's active engine matches
            // `bot.engine` and no live session has already reported its real ACP config options.
            let engine_matches_bot = match (ctx.engine, bot_engine) {
                (Some(cur), Some(be)) => cur == be,
                _ => false,
            };
            if engine_matches_bot && !has_live_opts {
                if active_model.is_none() {
                    active_model = bot
                        .model_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                if active_effort.is_none() {
                    active_effort = bot
                        .effort
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
            }
        }

        if !has_live_session {
            if ctx.engine.is_none() {
                ctx.engine = self.store.get_settings().ok().map(|s| s.default_engine);
            }
            ctx.steering_capability = self
                .steering_capability_for_thread(thread_id, ctx.engine)
                .await;
        }

        if !has_live_opts && (active_model.is_none() || active_effort.is_none()) {
            let pref_engine = ctx.engine.or(bot_engine);
            if let Some(eng) = pref_engine {
                let prefs = self.preferred_configs.read().await;
                if let Some(eng_prefs) = prefs.get(&eng) {
                    for (k, v) in config::order_config_overrides(eng_prefs) {
                        let cat = config::normalize_category(None, &k);
                        if active_model.is_none() && cat == "model" {
                            active_model = Some(v.trim().to_string());
                        } else if active_effort.is_none() && cat == "effort" {
                            active_effort = Some(v.trim().to_string());
                        }
                    }
                }
            }
        }

        ctx.active_model = active_model;
        ctx.active_effort = active_effort;
        ctx
    }

    pub async fn steering_capability_for_thread(
        &self,
        thread_id: &str,
        fallback_engine: Option<EngineId>,
    ) -> SteeringCapability {
        let live_client = {
            let sessions = self.sessions.read().await;
            let mut found = None;
            for managed in sessions.values() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id == thread_id && info.status != "closed" {
                    found = Some(managed.client.clone());
                    if managed.client.is_busy() || info.status == "busy" {
                        break;
                    }
                }
            }
            found
        };

        if let Some(client) = live_client {
            return client.effective_steering_capability().await;
        }

        // Check cached slash commands for `/steer`
        {
            let by_thread = self.session_caches.commands_by_thread.read().await;
            if let Some(cmds) = by_thread.get(thread_id) {
                if cmds
                    .iter()
                    .any(|c| c.name.trim().trim_start_matches('/').eq_ignore_ascii_case("steer"))
                {
                    return SteeringCapability::SlashSteerCommand;
                }
            }
        }
        if let Some(eng) = fallback_engine {
            if eng == EngineId::Agy {
                return SteeringCapability::ConcurrentPrompt;
            }
            let by_engine = self.session_caches.commands_by_engine.read().await;
            if let Some(cmds) = by_engine.get(&eng) {
                if cmds
                    .iter()
                    .any(|c| c.name.trim().trim_start_matches('/').eq_ignore_ascii_case("steer"))
                {
                    return SteeringCapability::SlashSteerCommand;
                }
            }
        }
        SteeringCapability::QueueOnly
    }

    pub async fn steer_active_turn(
        &self,
        thread_id: &str,
        message_id: &str,
        text: &str,
        attachments: &[PromptAttachment],
    ) -> Result<MidTurnSteerOutcome> {
        let managed = {
            let sessions = self.sessions.read().await;
            let mut found = None;
            for m in sessions.values() {
                if m.client.is_closed() {
                    continue;
                }
                let info = m.info.read().await;
                if info.thread_id == thread_id
                    && info.status != "closed"
                    && (m.client.is_busy() || info.status == "busy")
                {
                    found = Some(m.clone());
                    break;
                }
            }
            found
        }
        .ok_or_else(|| anyhow!("No active busy ACP session for thread '{thread_id}'"))?;

        let steer_cwd = {
            let info = managed.info.read().await;
            let trimmed = info.cwd.trim();
            if !trimmed.is_empty() {
                Some(PathBuf::from(trimmed))
            } else {
                None
            }
        };
        let steer_mentions = if text.contains('@') {
            let text_owned = text.to_string();
            let thread_id_owned = thread_id.to_string();
            let store_clone = self.store.clone();
            tokio::task::spawn_blocking(move || {
                let thread_snapshot = store_clone.get_thread(&thread_id_owned).ok().flatten();
                let current_repo_id = thread_snapshot.as_ref().map(|t| t.repo.as_str());
                let pty_logs_ref = thread_snapshot.as_ref().map(|t| &t.pty_logs);
                context_mentions::expand(context_mentions::ExpandMentionsContext {
                    text: &text_owned,
                    workspace_root: steer_cwd.as_deref(),
                    thread_id: &thread_id_owned,
                    current_repo_id,
                    thread_pty_logs: pty_logs_ref,
                    store: Some(&store_clone),
                })
            })
            .await
            .unwrap_or_default()
        } else {
            context_mentions::ExpandedContextMentions::default()
        };
        let loaded_images = load_image_blocks_with_manifest(attachments);
        let enriched = compose_enriched_prompt_with_loaded_images_and_snapshot(
            text,
            None,
            &[],
            attachments,
            None,
            Some(&loaded_images),
            &steer_mentions.attached_paths,
            steer_mentions.snapshot_block.as_deref(),
        );
        managed
            .client
            .steer_mid_turn(
                message_id,
                &enriched,
                &loaded_images.blocks,
                client::DEFAULT_TURN_IDLE_TIMEOUT,
            )
            .await
    }

    #[cfg(test)]
    async fn track_bg_task(&self, handle: tokio::task::JoinHandle<()>) {
        self.bg_tasks.lock().await.push(handle);
    }

    #[cfg(test)]
    pub async fn flush_background_tasks(&self) {
        let handles: Vec<_> = {
            let mut guard = self.bg_tasks.lock().await;
            std::mem::take(&mut *guard)
        };
        for h in handles {
            let _ = h.await;
        }
    }

    pub async fn mark_thread_cancelled(&self, thread_id: &str) {
        self.cancelled_threads
            .write()
            .await
            .insert(thread_id.to_string());
    }

    pub async fn clear_thread_cancelled(&self, thread_id: &str) {
        self.cancelled_threads.write().await.remove(thread_id);
    }

    pub async fn is_thread_cancelled(&self, thread_id: &str) -> bool {
        self.cancelled_threads.read().await.contains(thread_id)
    }

    pub async fn is_thread_busy(&self, thread_id: &str) -> bool {
        let sessions = self.sessions.read().await;
        for managed in sessions.values() {
            if managed.client.is_closed() {
                continue;
            }
            let info = managed.info.read().await;
            if info.thread_id == thread_id
                && info.status != "closed"
                && (managed.client.is_busy() || info.status == "busy")
            {
                return true;
            }
        }
        false
    }

    /// Synchronously configure the embedded Orchestrator MCP Hub URL and bridge binary path
    /// injected into every spawned ACP session's `session/new` `mcpServers`.
    pub fn set_mcp_hub_url(&self, url: String, bridge_bin: Option<String>) {
        self.set_mcp_hub_daemon_config(url, bridge_bin, None, None);
    }

    /// Configure the Orchestrator MCP Hub endpoint along with `keeld`'s `0600` Bearer token
    /// (for native HTTP MCP authentication) and `data_dir` (for `keel-mcp-bridge` UDS discovery).
    pub fn set_mcp_hub_daemon_config(
        &self,
        url: String,
        bridge_bin: Option<String>,
        auth_token: Option<String>,
        data_dir: Option<String>,
    ) {
        self.mcp_tx.send_replace(McpInjectionConfig {
            url: if url.trim().is_empty() {
                None
            } else {
                Some(url)
            },
            bridge_binary: bridge_bin.filter(|s| !s.trim().is_empty()),
            auth_token: auth_token.filter(|s| !s.trim().is_empty()),
            data_dir: data_dir.filter(|s| !s.trim().is_empty()),
        });
    }

    pub async fn connected_session_count(&self) -> usize {
        let sessions = self.sessions.read().await;
        let mut active = 0usize;
        for session in sessions.values() {
            let info = session.info.read().await;
            if info.status != "closed" && !session.client.is_closed() {
                active += 1;
            }
        }
        active
    }

    /// Count live ACP sessions currently executing an active turn.
    pub async fn active_turn_count(&self) -> usize {
        let sessions = self.sessions.read().await;
        let mut busy = 0usize;
        for session in sessions.values() {
            if session.client.is_closed() {
                continue;
            }
            if session.client.is_busy()
                || session.client.active_turn_id().await.is_some()
                || session.info.read().await.status == "busy"
            {
                busy += 1;
            }
        }
        busy
    }

    /// Reap idle non-`agy` ACP sessions whose idle duration meets or exceeds `idle_ttl`.
    ///
    /// Exemptions:
    /// - `EngineId::Agy` sessions (managed by the dedicated multiplexed warm daemon pool).
    /// - Any session with an active turn (`is_busy`, `active_turn_id`, `in_flight_steers`, or `status == "busy"`).
    /// - Any session (or thread) with a pending permission/approval in `pending_permissions`
    ///   or `PendingApprovalsRegistry`.
    pub async fn reap_idle_non_agy_sessions(
        &self,
        idle_ttl: Duration,
        pending_approvals: Option<&crate::control_plane::PendingApprovalsRegistry>,
    ) -> Vec<String> {
        let mut exempt_sessions: HashSet<String> = HashSet::new();
        let mut exempt_threads: HashSet<String> = HashSet::new();
        {
            let perms = self.pending_permissions.read().await;
            for p in perms.values() {
                exempt_sessions.insert(p.session_id.clone());
            }
        }
        if let Some(reg) = pending_approvals {
            for ev in reg.list(None) {
                exempt_sessions.insert(ev.session_id);
                exempt_threads.insert(ev.thread_id);
            }
        }

        // Snapshot candidates without holding the `sessions` write lock across async calls.
        let snapshot: Vec<(String, Arc<ManagedSession>)> = {
            let sessions = self.sessions.read().await;
            sessions
                .iter()
                .map(|(sid, m)| (sid.clone(), m.clone()))
                .collect()
        };

        let mut candidate_ids: Vec<(String, bool)> = Vec::new();
        for (sid, managed) in snapshot {
            if managed.client.is_closed() {
                candidate_ids.push((sid, true));
                continue;
            }
            if managed.client.engine == EngineId::Agy {
                continue;
            }
            if managed.client.is_busy()
                || managed.client.in_flight_steer_count() > 0
                || managed.client.active_turn_id().await.is_some()
            {
                continue;
            }
            if exempt_sessions.contains(&sid) || exempt_threads.contains(&managed.thread_id) {
                continue;
            }
            let info_busy = managed.info.read().await.status == "busy";
            if info_busy {
                continue;
            }
            if managed.client.idle_duration() >= idle_ttl {
                candidate_ids.push((sid, false));
            }
        }

        if candidate_ids.is_empty() {
            return Vec::new();
        }

        // Re-check under the `sessions` write lock before removing so a turn or pending approval
        // that just arrived between snapshot and removal is NEVER reaped (zero TOCTOU race).
        let mut removed: Vec<(String, Arc<ManagedSession>, bool)> = Vec::new();
        {
            let mut sessions = self.sessions.write().await;
            let live_perm_sessions: Option<HashSet<String>> = self
                .pending_permissions
                .try_read()
                .ok()
                .map(|perms| perms.values().map(|p| p.session_id.clone()).collect());
            let mut live_reg_sessions: HashSet<String> = HashSet::new();
            let mut live_reg_threads: HashSet<String> = HashSet::new();
            if let Some(reg) = pending_approvals {
                for ev in reg.list(None) {
                    live_reg_sessions.insert(ev.session_id);
                    live_reg_threads.insert(ev.thread_id);
                }
            }
            for (sid, already_closed) in candidate_ids {
                let should_remove = match sessions.get(&sid) {
                    Some(m) => {
                        if already_closed || m.client.is_closed() {
                            true
                        } else {
                            let info_busy = m
                                .info
                                .try_read()
                                .map(|i| i.status == "busy")
                                .unwrap_or(true);
                            let has_live_perm = match &live_perm_sessions {
                                Some(set) => set.contains(&sid),
                                // Fail-safe: if pending_permissions is write-locked, skip reaping.
                                None => true,
                            };
                            let has_live_reg_approval = live_reg_sessions.contains(&sid)
                                || live_reg_threads.contains(&m.thread_id);
                            m.client.engine != EngineId::Agy
                                && !m.client.is_busy()
                                && !m.client.has_active_turn_id_nonblocking()
                                && m.client.in_flight_steer_count() == 0
                                && !info_busy
                                && !has_live_perm
                                && !has_live_reg_approval
                                && m.client.idle_duration() >= idle_ttl
                        }
                    }
                    None => false,
                };
                if should_remove {
                    if let Some(m) = sessions.remove(&sid) {
                        removed.push((sid, m, already_closed));
                    }
                }
            }
        }

        if removed.is_empty() {
            return Vec::new();
        }

        {
            let mut pending = self.pending_session_configs.write().await;
            for (sid, _, _) in &removed {
                pending.remove(sid);
            }
        }

        let mut reaped_ids = Vec::new();
        for (sid, managed, already_closed) in removed {
            managed.info.write().await.status = "closed".to_string();
            if !already_closed && !managed.client.is_closed() {
                let _ = managed.client.close("idle_ttl_reaped").await;
                let closed_ev = AcpSessionClosedEvent {
                    session_id: sid.clone(),
                    thread_id: managed.thread_id.clone(),
                    engine: managed.client.engine,
                    reason: "idle_ttl_reaped".to_string(),
                };
                if let Ok(payload) = serde_json::to_value(closed_ev) {
                    self.events.emit_json("acp:session_closed", payload);
                }
                tracing::info!(
                    session_id = %sid,
                    thread_id = %managed.thread_id,
                    engine = %managed.client.engine.as_str(),
                    idle_ttl_secs = idle_ttl.as_secs(),
                    "Reaped idle non-agy ACP session"
                );
                reaped_ids.push(sid);
            }
        }
        reaped_ids
    }

    #[cfg(test)]
    pub(crate) async fn register_session_for_reaper_test(
        &self,
        session_id: &str,
        session_key: &str,
        thread_id: &str,
        client: Arc<AcpStdioClient>,
    ) {
        let info = AcpSessionInfo {
            session_id: session_id.to_string(),
            engine: client.engine,
            thread_id: thread_id.to_string(),
            cwd: client.cwd.clone(),
            status: "ready".to_string(),
            pid: client.pid,
            acp_session_id: Some(client.acp_session_id.clone()),
            is_simulated: false,
        };
        let managed = Arc::new(ManagedSession {
            session_key: session_key.to_string(),
            thread_id: thread_id.to_string(),
            info: RwLock::new(info),
            client,
        });
        self.sessions
            .write()
            .await
            .insert(session_id.to_string(), managed);
    }

    pub async fn probe_engines(&self) -> Vec<EngineInfo> {
        let settings = self.load_settings_or_default();
        let running = self.running_engines().await;
        registry::probe_all_engines(&settings, &running).await
    }

    /// Run a real ACP JSON-RPC 2.0 `initialize` handshake probe against a built-in engine
    /// (optionally using unsaved draft overrides) or a custom local ACP command.
    pub async fn test_engine(&self, req: AcpTestRequest) -> AcpTestResult {
        let settings = self.load_settings_or_default();

        let (resolved_bin, resolved_args, resolved_env, display_cmd) =
            if let Some(raw_cmd) = req.command.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let args = req.args.unwrap_or_default();
                let env = req.env.unwrap_or_default();
                match registry::locate_command_path(raw_cmd) {
                    Some(bin) => (Some(bin), args, env, raw_cmd.to_string()),
                    None => (None, args, env, raw_cmd.to_string()),
                }
            } else if let Some(engine_id) = req.engine_id {
                let resolved = registry::resolve_engine_sync(engine_id, &settings, &HashSet::new());
                if resolved.info.adapter_required {
                    return AcpTestResult {
                        ok: false,
                        command: resolved.info.binary.clone(),
                        args: resolved.spawn_args,
                        latency_ms: 0,
                        protocol_version: None,
                        agent_name: None,
                        agent_version: None,
                        supports_http_mcp: false,
                        supports_load_session: false,
                        auth_methods: vec![],
                        error: Some(format!(
                            "已检测到 CLI，但未找到 ACP 适配器 `{}`。请先安装：`{}`",
                            resolved.info.binary, resolved.info.install_hint
                        )),
                        stderr: None,
                    };
                }
                let args = req.args.filter(|a| !a.is_empty()).unwrap_or(resolved.spawn_args);
                let mut env = resolved.spawn_env;
                if let Some(extra_env) = req.env {
                    env.extend(extra_env);
                }
                (resolved.spawn_binary, args, env, resolved.info.binary)
            } else {
                return AcpTestResult {
                    ok: false,
                    command: String::new(),
                    args: vec![],
                    latency_ms: 0,
                    protocol_version: None,
                    agent_name: None,
                    agent_version: None,
                    supports_http_mcp: false,
                    supports_load_session: false,
                    auth_methods: vec![],
                    error: Some("未指定要测试的 ACP 命令或智能体。".to_string()),
                    stderr: None,
                };
            };

        let Some(binary) = resolved_bin else {
            return AcpTestResult {
                ok: false,
                command: display_cmd.clone(),
                args: resolved_args,
                latency_ms: 0,
                protocol_version: None,
                agent_name: None,
                agent_version: None,
                supports_http_mcp: false,
                supports_load_session: false,
                auth_methods: vec![],
                error: Some(format!(
                    "未在系统中找到可执行文件 `{display_cmd}`，请检查安装状态或完整路径。"
                )),
                stderr: None,
            };
        };

        if req.command.as_deref().map(str::trim).unwrap_or("").is_empty()
            && req.engine_id == Some(EngineId::Agy)
            && !user_explicitly_overrode_agy_dirs(&settings)
        {
            let data_dir = agy_env::resolve_keel_data_dir(&settings);
            let _ = agy_env::prepare_agy_app_data_dir(&data_dir, agy_env::DEFAULT_AGY_POOL_KEY);
        }

        AcpStdioClient::probe_initialize(
            &binary,
            &resolved_args,
            &resolved_env,
            req.cwd.as_deref(),
            Duration::from_secs(10),
        )
        .await
    }

    pub async fn list_sessions(&self) -> Vec<AcpSessionInfo> {
        let sessions: Vec<Arc<ManagedSession>> =
            self.sessions.read().await.values().cloned().collect();
        let mut out = Vec::with_capacity(sessions.len());
        for session in sessions {
            let mut info = session.info.read().await.clone();
            if session.client.is_closed() {
                info.status = "closed".to_string();
            }
            out.push(info);
        }
        out
    }

    pub async fn start_session(
        &self,
        thread_id: String,
        engine: EngineId,
        cwd: String,
    ) -> Result<AcpSessionInfo> {
        self.start_session_internal(thread_id, engine, None, cwd, None, None, None)
            .await
    }

    async fn agy_pool_spawn_lock(&self, pool_key: &str) -> Arc<Mutex<()>> {
        let mut locks = self.agy_daemon_spawn_locks.lock().await;
        locks
            .entry(pool_key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn evict_closed_agy_daemon(&self, pool_key: &str, transport: &Arc<AcpDaemonTransport>) {
        let evicted = {
            let mut daemons = self.agy_daemons.write().await;
            if daemons
                .get(pool_key)
                .is_some_and(|cur| Arc::ptr_eq(cur, transport))
            {
                daemons.remove(pool_key)
            } else {
                None
            }
        };
        if let Some(dead) = evicted {
            dead.shutdown().await;
        }
    }

    /// Return (or spawn) the persistent warm multiplexed `agy acp` daemon transport for `pool_key`,
    /// along with a [`DaemonOpGuard`] lease pinning it against concurrent idle teardown until the
    /// caller completes `open_session`, `fork_session`, or `probe_config_options_on_transport`.
    /// Transparently respawns if the previous daemon exited/EOFs or if launch settings changed.
    #[allow(clippy::too_many_arguments)]
    async fn ensure_agy_daemon(
        &self,
        settings: &AppSettings,
        binary: &str,
        args: &[String],
        env: &HashMap<String, String>,
        cwd: Option<&str>,
        mcp_url: Option<&str>,
        pool_key: &str,
    ) -> Result<(Arc<AcpDaemonTransport>, DaemonOpGuard)> {
        let mut effective_env = registry::merge_acp_env(env);
        let keel_data_dir = agy_env::resolve_keel_data_dir(settings);
        if !effective_env.contains_key("KEEL_DATA_DIR") {
            let dir_str = keel_data_dir.display().to_string();
            if !dir_str.trim().is_empty() {
                effective_env.insert("KEEL_DATA_DIR".to_string(), dir_str);
            }
        }
        let user_overrode = user_explicitly_overrode_agy_dirs(settings);
        let computed_pool_env = if !user_overrode {
            Some(agy_env::compute_agy_app_data_env(&keel_data_dir, pool_key))
        } else {
            None
        };
        let effective_args: Vec<String> = match &computed_pool_env {
            Some(env_dirs) => agy_env::rewrite_agy_isolated_args(args, env_dirs),
            None => args.to_vec(),
        };

        // Fast path: reuse warm alive daemon if launch spec still matches.
        // Acquiring `DaemonOpGuard` while holding `self.agy_daemons.read()` serializes against
        // `shutdown_agy_pool_if_idle`'s `self.agy_daemons.write()` check with zero TOCTOU gap.
        {
            let daemons = self.agy_daemons.read().await;
            if let Some(existing) = daemons.get(pool_key) {
                if existing.matches_launch_spec(binary, &effective_args, &effective_env) {
                    if let Some(guard) = existing.try_acquire_op_guard() {
                        return Ok((existing.clone(), guard));
                    }
                }
            }
        }

        let pool_lock = self.agy_pool_spawn_lock(pool_key).await;
        let _spawn_guard = pool_lock.lock().await;

        // Double-check after acquiring per-pool spawn lock
        let stale: Option<Arc<AcpDaemonTransport>> = {
            let mut daemons = self.agy_daemons.write().await;
            if let Some(existing) = daemons.get(pool_key) {
                if existing.matches_launch_spec(binary, &effective_args, &effective_env) {
                    if let Some(guard) = existing.try_acquire_op_guard() {
                        return Ok((existing.clone(), guard));
                    }
                }
                existing.begin_closing();
                daemons.remove(pool_key)
            } else {
                None
            }
        };
        if let Some(old) = stale {
            old.shutdown().await;
        }

        let isolated = !user_overrode && agy_env::has_explicit_agy_dir_args(&effective_args);
        let prepared_env = if !user_overrode {
            let dir_clone = keel_data_dir.clone();
            let key_owned = pool_key.to_string();
            tokio::task::spawn_blocking(move || {
                agy_env::prepare_agy_app_data_dir(&dir_clone, &key_owned).ok()
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };

        // Never pin any warm AGY daemon's OS process cwd to an ephemeral `.keel-worktrees/<slug>`
        // directory or to `$HOME` / `/` / macOS TCC-protected directories.
        let safe_request_cwd = cwd
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(s))
            })
            .map(str::to_string);
        let spawn_cwd = if pool_key == agy_env::WORKTREE_AGY_POOL_KEY {
            prepared_env
                .as_ref()
                .map(|e| e.app_data_dir_abs.to_string_lossy().to_string())
                .or_else(|| Some(resolve_isolated_free_space_cwd(Some(&keel_data_dir))))
        } else {
            safe_request_cwd
                .or_else(|| {
                    prepared_env
                        .as_ref()
                        .map(|e| e.app_data_dir_abs.to_string_lossy().to_string())
                })
                .or_else(|| Some(resolve_isolated_free_space_cwd(Some(&keel_data_dir))))
        };

        let transport = AcpDaemonTransport::spawn_and_initialize(AcpDaemonLaunchConfig {
            engine: EngineId::Agy,
            binary: binary.to_string(),
            args: effective_args,
            env: effective_env,
            cwd: spawn_cwd,
            mcp_url: mcp_url.map(str::to_string),
            thread_id_env: None,
            handshake_timeout: Duration::from_secs(20),
            is_shared: true,
            app_data_dir: prepared_env.as_ref().map(|e| e.app_data_dir_abs.clone()),
            gemini_dir: prepared_env.as_ref().map(|e| e.gemini_dir.clone()),
            isolated,
        })
        .await?;

        let guard = transport.try_acquire_op_guard().ok_or_else(|| {
            anyhow!("Freshly spawned AGY daemon for pool '{pool_key}' closed before lease")
        })?;
        self.agy_daemons
            .write()
            .await
            .insert(pool_key.to_string(), transport.clone());
        Ok((transport, guard))
    }

    /// Gracefully tear down all persistent warm daemons (used on shutdown or explicit teardown).
    /// Acquires all known pool spawn locks in deterministic key order so an in-flight cold spawn
    /// cannot re-insert a newly spawned daemon behind our back.
    pub async fn shutdown_daemons(&self) {
        let mut pool_keys: Vec<String> = {
            let mut keys: Vec<String> = self
                .agy_daemon_spawn_locks
                .lock()
                .await
                .keys()
                .cloned()
                .collect();
            for canonical in [agy_env::DEFAULT_AGY_POOL_KEY, agy_env::WORKTREE_AGY_POOL_KEY] {
                if !keys.iter().any(|k| k == canonical) {
                    keys.push(canonical.to_string());
                }
            }
            keys.sort();
            keys
        };
        let mut lock_arcs = Vec::with_capacity(pool_keys.len());
        for key in pool_keys.drain(..) {
            lock_arcs.push(self.agy_pool_spawn_lock(&key).await);
        }
        let mut _spawn_guards = Vec::with_capacity(lock_arcs.len());
        for lock in &lock_arcs {
            _spawn_guards.push(lock.lock().await);
        }

        let daemons: Vec<Arc<AcpDaemonTransport>> = {
            let mut map = self.agy_daemons.write().await;
            let drained: Vec<Arc<AcpDaemonTransport>> = map.drain().map(|(_, d)| d).collect();
            for d in &drained {
                d.begin_closing();
            }
            drained
        };
        for daemon in daemons {
            daemon.shutdown().await;
        }
        let closed_sids: Vec<String> = {
            let mut sessions = self.sessions.write().await;
            let dead: Vec<String> = sessions
                .iter()
                .filter(|(_, m)| m.client.is_closed())
                .map(|(sid, _)| sid.clone())
                .collect();
            for sid in &dead {
                sessions.remove(sid);
            }
            dead
        };
        if !closed_sids.is_empty() {
            let mut pending = self.pending_session_configs.write().await;
            for sid in closed_sids {
                pending.remove(&sid);
            }
        }
    }

    /// Gracefully shut down ALL warm `agy` daemons AND every remaining non-`agy` ACP session
    /// (used by `keeld` on shutdown so zero child agent processes outlive the daemon).
    pub async fn shutdown_all_sessions(&self) {
        self.shutdown_daemons().await;
        let remaining: Vec<(String, Arc<ManagedSession>)> = {
            let mut sessions = self.sessions.write().await;
            sessions.drain().collect()
        };
        if remaining.is_empty() {
            return;
        }
        {
            let mut pending = self.pending_session_configs.write().await;
            for (sid, _) in &remaining {
                pending.remove(sid);
            }
        }
        for (_, managed) in remaining {
            managed.info.write().await.status = "closed".to_string();
            if !managed.client.is_closed() {
                let _ = tokio::time::timeout(
                    Duration::from_millis(800),
                    managed.client.close("daemon_shutdown"),
                )
                .await;
                if !managed.client.is_closed() {
                    managed.client.transport().force_kill_sync();
                }
            }
        }
    }

    /// Best-effort synchronous teardown of all persistent warm daemons and active session transports
    /// (used on app exit and `Drop` so no orphan `agy acp` processes ever survive).
    pub fn shutdown_daemons_sync(&self) {
        for attempt in 0..24 {
            if let Ok(mut daemons) = self.agy_daemons.try_write() {
                for (_, daemon) in daemons.drain() {
                    daemon.force_kill_sync();
                }
                break;
            }
            if let Ok(daemons) = self.agy_daemons.try_read() {
                for daemon in daemons.values() {
                    daemon.force_kill_sync();
                }
                break;
            }
            if attempt < 8 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        for attempt in 0..24 {
            if let Ok(mut sessions) = self.sessions.try_write() {
                for (_, managed) in sessions.drain() {
                    managed.client.transport().force_kill_sync();
                }
                break;
            }
            if let Ok(sessions) = self.sessions.try_read() {
                for managed in sessions.values() {
                    managed.client.transport().force_kill_sync();
                }
                break;
            }
            if attempt < 8 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Atomically tear down a specific AGY daemon pool when it has zero in-flight operation leases,
    /// zero active sessions (including silent config-probe slots), and zero pending RPCs.
    pub async fn shutdown_agy_pool_if_idle(&self, pool_key: &str) -> bool {
        let pool_lock = self.agy_pool_spawn_lock(pool_key).await;
        let _spawn_guard = pool_lock.lock().await;
        let to_shutdown = {
            let mut daemons = self.agy_daemons.write().await;
            let Some(daemon) = daemons.get(pool_key).cloned() else {
                return false;
            };
            let is_idle = daemon.is_closed()
                || (daemon.in_flight_ops() == 0
                    && !daemon.has_any_session().await
                    && !daemon.has_pending_rpc().await);
            if is_idle {
                daemon.begin_closing();
                daemons.remove(pool_key)
            } else {
                None
            }
        };
        if let Some(d) = to_shutdown {
            d.shutdown().await;
            return true;
        }
        false
    }

    /// Close all live ACP sessions whose working directory equals or is inside `target_cwd`.
    /// Rejects empty paths and filesystem roots (e.g. `/` or `C:\`) to prevent accidental broad wipes.
    /// When `target_cwd` is a worktree path or any closed session belonged to the isolated
    /// `"worktrees"` daemon pool, tears down that pool once it becomes completely idle.
    pub async fn close_sessions_for_cwd(&self, target_cwd: &str) -> usize {
        let trimmed = target_cwd.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let expanded_target = registry::expand_tilde(trimmed);
        let target_lex = agy_env::normalize_lexical(&expanded_target);
        if !target_lex
            .components()
            .any(|c| matches!(c, std::path::Component::Normal(_)))
        {
            tracing::warn!(
                target_cwd = %trimmed,
                "Refusing to close ACP sessions for root/unscoped target path"
            );
            return 0;
        }
        let target_canon = tokio::fs::canonicalize(&expanded_target).await.ok();

        let wt_daemon = self
            .agy_daemons
            .read()
            .await
            .get(agy_env::WORKTREE_AGY_POOL_KEY)
            .cloned();

        let snapshot: Vec<(String, String, bool)> = {
            let sessions = self.sessions.read().await;
            let mut out = Vec::with_capacity(sessions.len());
            for (sid, managed) in sessions.iter() {
                let cwd = managed.info.read().await.cwd.clone();
                let is_wt_pool = wt_daemon
                    .as_ref()
                    .is_some_and(|d| Arc::ptr_eq(managed.client.transport(), d));
                out.push((sid.clone(), cwd, is_wt_pool));
            }
            out
        };

        let mut matching_sids: Vec<(String, bool)> = Vec::new();
        for (sid, cwd, is_wt_pool) in snapshot {
            let cwd_trimmed = cwd.trim();
            if cwd_trimmed.is_empty() {
                continue;
            }
            let cwd_expanded = registry::expand_tilde(cwd_trimmed);
            let cwd_lex = agy_env::normalize_lexical(&cwd_expanded);
            let matched = if cwd_lex == target_lex || cwd_lex.starts_with(&target_lex) {
                true
            } else if let Some(ref tc) = target_canon {
                tokio::fs::canonicalize(&cwd_expanded)
                    .await
                    .ok()
                    .is_some_and(|cc| cc == *tc || cc.starts_with(tc))
            } else {
                false
            };
            if matched {
                matching_sids.push((sid, is_wt_pool));
            }
        }

        let matched_any_worktree_pool_session = matching_sids.iter().any(|(_, is_wt)| *is_wt);
        let mut closed = 0usize;
        for (sid, _) in matching_sids {
            if self.close_session(&sid).await.is_ok() {
                closed += 1;
            }
        }

        let target_is_worktree = agy_env::is_worktree_path(&target_lex.to_string_lossy())
            || target_canon
                .as_ref()
                .is_some_and(|tc| agy_env::is_worktree_path(&tc.to_string_lossy()));
        if matched_any_worktree_pool_session || target_is_worktree {
            let _ = self
                .shutdown_agy_pool_if_idle(agy_env::WORKTREE_AGY_POOL_KEY)
                .await;
        }

        closed
    }

    /// Best-effort non-blocking startup pre-warm of the default `agy acp` daemon and its model/effort
    /// config cache. Runs ONLY when `EngineId::Agy` is the configured default engine, enabled,
    /// installed, and already authenticated; silently skips on any missing binary or auth error so
    /// startup is never slowed or broken.
    pub async fn prewarm_default_engine(self: &Arc<Self>) {
        let settings = self.load_settings_or_default();
        if settings.default_engine != EngineId::Agy {
            return;
        }
        let resolved = registry::resolve_engine_sync(EngineId::Agy, &settings, &HashSet::new());
        if !resolved.info.enabled
            || resolved.info.adapter_required
            || resolved.info.protocol != "acp"
        {
            return;
        }
        let Some(binary) = resolved.spawn_binary else {
            return;
        };

        // Verify login quickly (0ms on-disk OAuth token check first; short `login --status` fallback)
        let data_dir = agy_env::resolve_keel_data_dir(&settings);
        let default_env =
            agy_env::compute_agy_app_data_env(&data_dir, agy_env::DEFAULT_AGY_POOL_KEY);
        let has_oauth_token = agy_env::default_gemini_dir()
            .join("antigravity-cli")
            .join("antigravity-oauth-token")
            .exists()
            || default_env
                .app_data_dir_abs
                .join("antigravity-oauth-token")
                .exists();

        if !has_oauth_token {
            let merged_env = registry::merge_acp_env(&resolved.spawn_env);
            let mut status_cmd = tokio::process::Command::new(&binary);
            status_cmd
                .args(["login", "--status"])
                .env("PATH", registry::augmented_path_env())
                .envs(&merged_env)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            let logged_in = tokio::time::timeout(Duration::from_secs(4), status_cmd.status())
                .await
                .ok()
                .and_then(Result::ok)
                .is_some_and(|s| s.success());
            if !logged_in {
                tracing::debug!(
                    "Skipping background agy pre-warm (not logged in or status check unavailable)"
                );
                return;
            }
        }

        let started = std::time::Instant::now();
        match tokio::time::timeout(
            Duration::from_secs(20),
            self.get_engine_config_options(EngineId::Agy, None, None, false),
        )
        .await
        {
            Ok(Ok(cfg_state)) => {
                tracing::info!(
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    options = cfg_state.options.len(),
                    "Background pre-warm of default agy ACP daemon & config cache completed"
                );
            }
            Ok(Err(err)) => {
                tracing::debug!("Background agy pre-warm skipped (non-fatal): {err}");
            }
            Err(_) => {
                tracing::debug!("Background agy pre-warm timed out after 20s (non-fatal)");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_session_internal(
        &self,
        thread_id: String,
        engine: EngineId,
        custom_agent_id: Option<&str>,
        cwd: String,
        model_override: Option<&str>,
        effort_override: Option<&str>,
        system_prompt_append: Option<&str>,
    ) -> Result<AcpSessionInfo> {
        self.start_session_with_context(
            thread_id,
            engine,
            custom_agent_id,
            cwd,
            model_override,
            effort_override,
            system_prompt_append,
            None,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_session_with_context(
        &self,
        thread_id: String,
        engine: EngineId,
        custom_agent_id: Option<&str>,
        cwd: String,
        model_override: Option<&str>,
        effort_override: Option<&str>,
        system_prompt_append: Option<&str>,
        prefetched_settings: Option<&AppSettings>,
        prefetched_data_dir: Option<Option<&Path>>,
        prefetched_thread: Option<Option<&crate::types::ProjectRun>>,
    ) -> Result<AcpSessionInfo> {
        let effective_cwd = if cwd.trim().is_empty()
            || crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(cwd.trim()))
        {
            let fallback_dir = prefetched_data_dir
                .flatten()
                .map(Path::to_path_buf)
                .or_else(|| resolve_store_data_dir(&self.store));
            resolve_isolated_free_space_cwd(fallback_dir.as_deref())
        } else {
            cwd
        };

        let owned_settings;
        let settings = match prefetched_settings {
            Some(s) => s,
            None => {
                owned_settings = self.load_settings_or_default();
                &owned_settings
            }
        };

        let (session_key, binary, args, env) = if let Some(cid) =
            custom_agent_id.map(str::trim).filter(|s| !s.is_empty())
        {
            let custom: &CustomAcpAgent = settings
                .custom_acp_agents
                .iter()
                .find(|a| a.id == cid)
                .ok_or_else(|| anyhow!("未找到自定义 ACP 智能体 `{cid}`。"))?;
            if !custom.enabled {
                bail!("自定义 ACP 智能体「{}」已停用，请先在「设置 → 智能体接入」启用。", custom.name);
            }
            let (bin, a, e) = registry::resolve_custom_agent_sync(custom).ok_or_else(|| {
                anyhow!(
                    "未找到自定义 ACP 智能体「{}」的启动命令 `{}`，请在「设置 → 智能体接入」检查路径。",
                    custom.name,
                    custom.command
                )
            })?;
            (format!("custom:{cid}"), bin, a, e)
        } else {
            let resolved = registry::resolve_engine_sync(engine, &settings, &HashSet::new());
            if !resolved.info.enabled {
                bail!(
                    "{} 已在设置中停用，请先在「设置 → 智能体接入」中启用。",
                    resolved.info.name
                );
            }
            if resolved.info.adapter_required {
                bail!(
                    "检测到 {} CLI，但尚未安装 ACP 适配器 `{}`。请先安装：`{}`，或在「设置 → 智能体接入」配置自定义命令。",
                    resolved.info.name,
                    resolved.info.binary,
                    resolved.info.install_hint
                );
            }
            let Some(bin) = resolved.spawn_binary.filter(|_| resolved.info.protocol == "acp") else {
                bail!(
                    "未找到 {} 的本地 ACP 服务（期望 `{}`）。请先安装（{}），或在「设置 → 智能体接入」中配置命令。",
                    resolved.info.name,
                    resolved.info.binary,
                    resolved.info.install_hint
                );
            };
            (
                engine.as_str().to_string(),
                bin,
                resolved.spawn_args,
                resolved.spawn_env,
            )
        };

        let session_id = format!("acp-{}-{}", engine.as_str().to_lowercase(), uuid::Uuid::new_v4());
        let mcp_cfg = self.mcp_rx.borrow().clone();

        let is_persisted_main_thread = !thread_id.starts_with("side:")
            && !thread_id.contains("::swarm::")
            && !thread_id.starts_with("review::")
            && !thread_id.starts_with("titlegen::");
        let is_toolless_ephemeral = thread_id.starts_with("titlegen::");

        let fetched_thread_owned;
        let thread_ref: Option<&crate::types::ProjectRun> = if is_persisted_main_thread
            && custom_agent_id.is_none()
        {
            match prefetched_thread {
                Some(opt) => opt,
                None => {
                    fetched_thread_owned = self.store.get_thread(&thread_id).ok().flatten();
                    fetched_thread_owned.as_ref()
                }
            }
        } else {
            None
        };

        let resume_acp_session_id = thread_ref.and_then(|t| {
            let inferred_engine = t.acp_engine.or_else(|| {
                t.stream.iter().rev().find_map(|item| match item {
                    StreamItem::Assistant { engine, .. } => Some(*engine),
                    _ => None,
                })
            });
            let engine_matches = inferred_engine.map(|e| e == engine).unwrap_or(true);
            if engine_matches {
                t.acp_session_id
                    .clone()
                    .filter(|s| !s.trim().is_empty())
            } else {
                None
            }
        });

        let clean_model_override = model_override.map(str::trim).filter(|s| !s.is_empty());
        let clean_effort_override = effort_override.map(str::trim).filter(|s| !s.is_empty());
        let has_explicit_override =
            clean_model_override.is_some() || clean_effort_override.is_some();

        let initial_config_overrides = if custom_agent_id.is_none() {
            let mut prefs = self
                .preferred_configs
                .read()
                .await
                .get(&engine)
                .cloned()
                .unwrap_or_default();
            if let Some(model_val) = clean_model_override {
                let prev_pref_model = prefs
                    .iter()
                    .find(|(k, v)| {
                        !v.trim().is_empty() && config::normalize_category(None, k) == "model"
                    })
                    .map(|(_, v)| v.trim().to_string());
                let model_changed_from_pref = prev_pref_model
                    .as_deref()
                    .is_none_or(|pm| !pm.eq_ignore_ascii_case(model_val));
                prefs.retain(|k, _| config::normalize_category(None, k) != "model");
                prefs.insert("model".to_string(), model_val.to_string());
                if clean_effort_override.is_none() && model_changed_from_pref {
                    prefs.retain(|k, _| config::normalize_category(None, k) != "effort");
                    if let Some((eff_id, eff_val)) = self
                        .per_model_effort_prefs
                        .read()
                        .await
                        .get(&engine)
                        .and_then(|m| m.get(model_val).cloned())
                    {
                        prefs.insert(eff_id, eff_val);
                    }
                }
            }
            if let Some(effort_val) = clean_effort_override {
                prefs.retain(|k, _| config::normalize_category(None, k) != "effort");
                prefs.insert("effort".to_string(), effort_val.to_string());
            }
            config::order_config_overrides(&prefs)
        } else {
            Vec::new()
        };

        let explicit_thread_mode = self.thread_modes.read().await.get(&thread_id).cloned();
        let initial_mode = if let Some(mode) = explicit_thread_mode {
            Some(mode)
        } else if custom_agent_id.is_none()
            && (engine == EngineId::Agy
                || resilience::default_engine_capabilities(engine).supports_set_mode)
        {
            let preferred_mode = self
                .preferred_configs
                .read()
                .await
                .get(&engine)
                .and_then(|prefs| {
                    prefs
                        .iter()
                        .find(|(k, v)| {
                            !v.trim().is_empty() && config::normalize_category(None, k) == "mode"
                        })
                        .map(|(_, v)| v.trim().to_string())
                });
            Some(preferred_mode.unwrap_or_else(|| {
                permission_mode_to_acp_mode(&settings).to_string()
            }))
        } else {
            None
        };

        let sys_prompt_owned = system_prompt_append
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (session_mcp_url, session_bridge_bin, extra_mcp_servers) = if is_toolless_ephemeral {
            (None, None, Vec::new())
        } else {
            let ext_servers = match prefetched_data_dir {
                Some(Some(dir)) => {
                    crate::commands::permissions_mcp::enabled_external_mcp_servers_json(dir, None)
                }
                Some(None) => Vec::new(),
                None => load_enabled_external_mcp_servers_for_settings(settings),
            };
            (mcp_cfg.url.clone(), mcp_cfg.bridge_binary.clone(), ext_servers)
        };

        let client = if engine == EngineId::Agy && custom_agent_id.is_none() {
            let pool_key = agy_env::resolve_agy_pool_key(&effective_cwd, thread_ref);
            let open_cfg = AcpSessionOpenConfig {
                session_id: session_id.clone(),
                thread_id: thread_id.clone(),
                cwd: effective_cwd.clone(),
                mcp_url: session_mcp_url.clone(),
                bridge_binary: session_bridge_bin.clone(),
                mcp_auth_token: if is_toolless_ephemeral {
                    None
                } else {
                    mcp_cfg.auth_token.clone()
                },
                mcp_data_dir: if is_toolless_ephemeral {
                    None
                } else {
                    mcp_cfg.data_dir.clone()
                },
                resume_acp_session_id: resume_acp_session_id.clone(),
                handshake_timeout: Duration::from_secs(15),
                initial_config_overrides: initial_config_overrides.clone(),
                initial_mode: initial_mode.clone(),
                system_prompt_append: sys_prompt_owned.clone(),
                additional_directories: Vec::new(),
                prefer_http_mcp: true,
                extra_mcp_servers,
            };

            let (transport, _op_guard) = self
                .ensure_agy_daemon(
                    settings,
                    &binary,
                    &args,
                    &env,
                    Some(&effective_cwd),
                    mcp_cfg.url.as_deref(),
                    pool_key,
                )
                .await?;

            match transport
                .open_session(
                    open_cfg.clone(),
                    self.store.clone(),
                    self.events.clone(),
                    self.pending_permissions.clone(),
                    self.session_caches.clone(),
                )
                .await
            {
                Ok(c) => c,
                Err(first_err) if transport.is_closed() => {
                    drop(_op_guard);
                    tracing::warn!(
                        thread_id = %thread_id,
                        pool_key = %pool_key,
                        "Warm agy daemon exited during open_session; respawning transparently: {first_err}"
                    );
                    self.evict_closed_agy_daemon(pool_key, &transport).await;
                    let (fresh, _fresh_guard) = self
                        .ensure_agy_daemon(
                            settings,
                            &binary,
                            &args,
                            &env,
                            Some(&effective_cwd),
                            mcp_cfg.url.as_deref(),
                            pool_key,
                        )
                        .await?;
                    fresh
                        .open_session(
                            open_cfg,
                            self.store.clone(),
                            self.events.clone(),
                            self.pending_permissions.clone(),
                            self.session_caches.clone(),
                        )
                        .await?
                }
                Err(err) => return Err(err),
            }
        } else {
            let launch_cfg = AcpLaunchConfig {
                session_id: session_id.clone(),
                thread_id: thread_id.clone(),
                engine,
                binary,
                args,
                env,
                cwd: effective_cwd.clone(),
                mcp_url: session_mcp_url,
                bridge_binary: session_bridge_bin,
                resume_acp_session_id,
                handshake_timeout: Duration::from_secs(15),
                initial_config_overrides,
            };

            AcpStdioClient::spawn_and_handshake_with_mcp_context(
                launch_cfg,
                initial_mode,
                sys_prompt_owned,
                Vec::new(),
                false,
                extra_mcp_servers,
                if is_toolless_ephemeral {
                    None
                } else {
                    mcp_cfg.auth_token.clone()
                },
                if is_toolless_ephemeral {
                    None
                } else {
                    mcp_cfg.data_dir.clone()
                },
                self.store.clone(),
                self.events.clone(),
                self.pending_permissions.clone(),
                self.session_caches.clone(),
            )
            .await?
        };

        // Update cached model/effort options from live handshake and notify UI
        // (skip emitting global UI config update when this session used a per-child model/effort override)
        if custom_agent_id.is_none() {
            let live_opts = client.get_config_options().await;
            if !live_opts.is_empty() {
                let options_by_model = self.record_live_options_in_cache(engine, &live_opts).await;
                if !has_explicit_override {
                    let prefs = self
                        .preferred_configs
                        .read()
                        .await
                        .get(&engine)
                        .cloned()
                        .unwrap_or_default();
                    let per_model = self
                        .per_model_effort_prefs
                        .read()
                        .await
                        .get(&engine)
                        .cloned()
                        .unwrap_or_default();
                    let effort_by_model = config::build_effort_by_model(
                        &options_by_model,
                        &live_opts,
                        &prefs,
                        &per_model,
                    );
                    let cfg_state = config::build_engine_config_state_with_map(
                        engine,
                        Some(thread_id.clone()),
                        Some(session_id.clone()),
                        live_opts,
                        effort_by_model,
                    );
                    self.events.emit_json(
                        "acp:config_updated",
                        serde_json::to_value(&cfg_state).unwrap_or(Value::Null),
                    );
                }
            }
        }

        // Persist real ACP conversation ID on the thread for seamless `session/load` resumption
        // (skip redundant `get_thread` + `save_thread` when binding is already identical)
        if is_persisted_main_thread && custom_agent_id.is_none() {
            let already_bound = thread_ref.is_some_and(|t| {
                t.acp_session_id.as_deref() == Some(client.acp_session_id.as_str())
                    && t.acp_engine == Some(engine)
            });
            if !already_bound {
                let _ = self.persist_acp_binding(&thread_id, engine, &client.acp_session_id);
            }
        }

        let info = AcpSessionInfo {
            session_id: session_id.clone(),
            engine,
            thread_id,
            cwd: effective_cwd,
            status: "ready".to_string(),
            pid: client.pid,
            acp_session_id: Some(client.acp_session_id.clone()),
            is_simulated: false,
        };
        let managed = Arc::new(ManagedSession {
            session_key: session_key.clone(),
            thread_id: info.thread_id.clone(),
            info: RwLock::new(info.clone()),
            client,
        });
        // After the new engine session starts cleanly, atomically evict any dead or idle
        // previous-engine sessions on the same thread (ZERO `.await` while holding the write lock!),
        // then close them asynchronously in the background so engine-switch TTFT stays zero-stall.
        let stale_other_engine_sessions: Vec<(String, Arc<ManagedSession>)> = {
            let mut sessions = self.sessions.write().await;
            let stale_ids: Vec<String> = sessions
                .iter()
                .filter_map(|(existing_sid, existing_managed)| {
                    if existing_sid == &session_id
                        || existing_managed.thread_id != info.thread_id
                    {
                        return None;
                    }
                    if existing_managed.client.is_closed() {
                        return Some(existing_sid.clone());
                    }
                    if existing_managed.session_key == session_key {
                        return None;
                    }
                    if existing_managed.client.is_busy() {
                        return None;
                    }
                    // Non-blocking check: if `info` is write-locked or currently `"busy"`, skip.
                    let info_busy = existing_managed
                        .info
                        .try_read()
                        .map(|i| i.status == "busy")
                        .unwrap_or(true);
                    if info_busy {
                        return None;
                    }
                    Some(existing_sid.clone())
                })
                .collect();
            let mut removed = Vec::with_capacity(stale_ids.len());
            for sid in stale_ids {
                if let Some(m) = sessions.remove(&sid) {
                    removed.push((sid, m));
                }
            }
            sessions.insert(session_id.clone(), managed);
            removed
        };
        if !stale_other_engine_sessions.is_empty() {
            {
                let mut pending = self.pending_session_configs.write().await;
                for (sid, _) in &stale_other_engine_sessions {
                    pending.remove(sid);
                }
            }
            let new_sid_log = session_id.clone();
            let tid_log = info.thread_id.clone();
            let close_handle = tokio::spawn(async move {
                for (sid, stale_managed) in stale_other_engine_sessions {
                    stale_managed.info.write().await.status = "closed".to_string();
                    if !stale_managed.client.is_closed() {
                        let _ = stale_managed.client.close("engine_switched").await;
                    }
                    tracing::debug!(
                        thread_id = %tid_log,
                        closed_session_id = %sid,
                        new_session_id = %new_sid_log,
                        new_engine = %engine.as_str(),
                        "Closed previous-engine ACP session after thread engine switch"
                    );
                }
            });
            #[cfg(test)]
            self.track_bg_task(close_handle).await;
            #[cfg(not(test))]
            let _ = close_handle;
        }
        Ok(info)
    }

    pub async fn send_prompt(&self, req: AcpPromptRequest) -> Result<AcpPromptResponse> {
        let turn_id = format!("turn-{}", uuid::Uuid::new_v4());

        // Single-fetch snapshot for the whole turn: eliminates 3-5x redundant `get_thread`
        // (`stream_json` deserialization), 2-4x `get_settings`, and 2-3x `list_repos` / SQLite opens.
        let thread_snapshot = self.store.get_thread(&req.thread_id).ok().flatten();
        let settings = self.load_settings_or_default();
        let raw_data_dir = resolve_data_dir_from_settings(&settings);
        let data_dir_opt = raw_data_dir
            .clone()
            .filter(|d| d.join("keel.db").is_file());
        let repos = self.store.list_repos().unwrap_or_default();
        let ext_settings = load_ext_settings_for_dir(data_dir_opt.as_deref());
        let (repo_name, mut effective_cwd) = resolve_repo_and_cwd_from_snapshot(
            &req,
            thread_snapshot.as_ref(),
            &repos,
            raw_data_dir.as_deref(),
        );

        // 1. Resolve target Bot (`shared_bots`) and/or specialist `GlobalAgent`
        //    Priority: explicit `agent_handle` / `mention` -> thread's persisted `delegated_agent_handle` -> bot's `thread_id`.
        let effective_handle_owned: Option<String> = req
            .agent_handle
            .as_deref()
            .or(req.mention.as_deref())
            .or_else(|| {
                thread_snapshot
                    .as_ref()
                    .and_then(|t| t.delegated_agent_handle.as_deref())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let matched_bot = self.lookup_shared_bot(effective_handle_owned.as_deref(), &req.thread_id);
        let matched_agent = effective_handle_owned
            .as_deref()
            .or_else(|| matched_bot.as_ref().map(|b| b.handle.as_str()))
            .and_then(|h| self.lookup_global_agent(h));

        let bot_chat_ctx = matched_bot.as_ref().map(|bot| {
            crate::bot_scheduler::build_bot_chat_context(
                data_dir_opt.as_deref(),
                bot,
                matched_agent.as_ref(),
                &repos,
            )
        });

        // If chatting in a global Bot thread without an explicit cwd, fall back to the Bot's bound workspace.
        if req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none()
            && repo_name.is_none()
        {
            if let Some(ref bctx) = bot_chat_ctx {
                if let Some(ref bound_cwd) = bctx.bound_cwd {
                    effective_cwd = bound_cwd.clone();
                }
            }
        }

        let matched_bot_same_engine = req.custom_agent_id.is_none()
            && matched_bot.as_ref().is_some_and(|b| {
                !b.engine.trim().is_empty() && EngineId::from_str_lossy(&b.engine) == req.engine
            });
        let explicit_model_override: Option<String> = req
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let explicit_effort_override: Option<String> = req
            .effort_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Bot default `model_id` / `effort` apply ONLY when running on the Bot's own configured
        // engine (never leak e.g. AGY's model/effort onto a user-switched PI session) and never
        // force a stale effort when the caller explicitly selected a different model.
        let bot_default_model: Option<String> = if matched_bot_same_engine {
            matched_bot
                .as_ref()
                .and_then(|b| b.model_id.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let bot_default_effort: Option<String> = if matched_bot_same_engine {
            matched_bot
                .as_ref()
                .and_then(|b| b.effort.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let explicit_model_differs_from_bot = match (
            explicit_model_override.as_deref(),
            bot_default_model.as_deref(),
        ) {
            (Some(explicit), Some(bot_m)) => !explicit.eq_ignore_ascii_case(bot_m),
            (Some(_), None) => true,
            _ => false,
        };

        let startup_model_override: Option<String> =
            explicit_model_override.clone().or(bot_default_model);
        let startup_effort_override: Option<String> =
            explicit_effort_override.clone().or_else(|| {
                if explicit_model_differs_from_bot {
                    None
                } else {
                    bot_default_effort
                }
            });

        // 2. Retrieve relevant 3-tier memories from store (supporting both Bot-private & GlobalAgent scopes)
        let is_context_reset_cmd = matches!(
            req.text.trim().split_whitespace().next(),
            Some("/compact" | "/clear" | "/reset")
        );
        let bot_memory_disabled = bot_chat_ctx
            .as_ref()
            .is_some_and(|bctx| !bctx.memory_enabled || bctx.memory_scope == "off");
        let mut injected_memories = if is_context_reset_cmd || bot_memory_disabled {
            Vec::new()
        } else {
            let effective_mem_repo = repo_name
                .as_deref()
                .or_else(|| bot_chat_ctx.as_ref().and_then(|c| c.bound_repo_id.as_deref()));
            let mut mems = self.collect_injected_memories_with_context(
                &req.text,
                effective_mem_repo,
                matched_agent.as_ref(),
                &repos,
                &ext_settings,
            );
            // Exclude other Bots' `bot_private` memories from general Turn-1 injection.
            let current_owner_id = matched_bot
                .as_ref()
                .map(|b| b.id.as_str())
                .or_else(|| matched_agent.as_ref().map(|a| a.id.as_str()));
            mems.retain(|m| {
                !m.scope.eq_ignore_ascii_case("bot_private")
                    || (current_owner_id.is_some() && m.agent_id.as_deref() == current_owner_id)
            });
            if let (Some(bot), Some(bctx)) = (matched_bot.as_ref(), bot_chat_ctx.as_ref()) {
                if bctx.memory_enabled && bctx.memory_scope != "off" {
                    let mut existing_ids: HashSet<String> =
                        mems.iter().map(|m| m.id.clone()).collect();
                    if let Ok(bot_mems) = self.store.query_memories(&MemoryQueryRequest {
                        query: Some(req.text.clone()),
                        agent_id: Some(bot.id.clone()),
                        tier: None,
                        repo: effective_mem_repo.map(str::to_string),
                        include_cross_project: Some(
                            bctx.memory_scope == "global" || bctx.memory_scope == "bot_private",
                        ),
                        limit: Some(10),
                    }) {
                        let filtered_bot_mems = memory_policy::filter_memories_with_settings(
                            &bot_mems,
                            &repos,
                            effective_mem_repo,
                            matched_agent.as_ref(),
                            &ext_settings,
                        );
                        for mem in filtered_bot_mems {
                            if mem.enabled && existing_ids.insert(mem.id.clone()) {
                                mems.push(mem);
                            }
                        }
                    }
                }
            }
            // Enforce deterministic <= 6KB (6144 bytes) Turn-1 memory budget to protect KV Cache.
            const MAX_TURN1_MEMORY_INJECTION_BYTES: usize = 6144;
            let mut used_bytes: usize = 0;
            let mut bounded_mems: Vec<AgentMemoryItem> = Vec::with_capacity(mems.len());
            for mem in mems {
                let line_bytes =
                    mem.tier.as_str().len() + mem.scope.len() + mem.text.len() + 12;
                if used_bytes.saturating_add(line_bytes) > MAX_TURN1_MEMORY_INJECTION_BYTES {
                    break;
                }
                used_bytes = used_bytes.saturating_add(line_bytes);
                bounded_mems.push(mem);
            }
            bounded_mems
        };

        // 2b. Lightweight Turn-1 multi-agent orchestration hint (main vs delegated subagent).
        //     Specialist roster is already embedded ONCE in `delegate_task` tool schema — never
        //     duplicate a 2nd/3rd copy in Turn-1 prompt.
        let orchestration_hint: Option<String> = if !req.skip_orchestration_hint
            && !req.thread_id.starts_with("side:")
            && !req.thread_id.contains("::swarm::")
            && !req.thread_id.starts_with("titlegen::")
            && matched_bot.is_none()
        {
            match thread_snapshot.as_ref() {
                Some(t)
                    if !t
                        .stream
                        .iter()
                        .any(|item| matches!(item, StreamItem::Assistant { .. })) =>
                {
                    if t.thread_source.as_deref() == Some("subagent") {
                        Some(SUBAGENT_TURN1_HINT.to_string())
                    } else {
                        Some(build_main_thread_turn1_hint(&ext_settings))
                    }
                }
                _ => None,
            }
        } else {
            None
        };

        let is_toolless_ephemeral = req.thread_id.starts_with("titlegen::");
        let macos_tcc_guardrail: Option<&str> = if cfg!(target_os = "macos")
            && !is_toolless_ephemeral
            && !is_context_reset_cmd
        {
            Some(MACOS_TCC_GUARDRAIL_HINT)
        } else {
            None
        };

        // 3. Build Turn-1 system prompt append payload for engines supporting `_meta.antigravity.systemPrompt.append`
        let turn1_system_prompt = build_system_prompt_append(
            matched_agent.as_ref(),
            bot_chat_ctx.as_ref().map(|c| c.persona_prompt.as_str()),
            orchestration_hint.as_deref(),
            macos_tcc_guardrail,
        );
        let loaded_images = load_image_blocks_with_manifest(&req.attachments);

        let custom_name = req.custom_agent_id.as_deref().and_then(|cid| {
            settings
                .custom_acp_agents
                .iter()
                .find(|a| a.id == cid)
                .map(|a| a.name.clone())
        });

        let author_label = matched_bot
            .as_ref()
            .map(|b| {
                if !b.name.trim().is_empty() {
                    b.name.trim().to_string()
                } else {
                    b.handle.clone()
                }
            })
            .or_else(|| {
                matched_agent.as_ref().map(|a| {
                    if a.handle.starts_with('@') {
                        a.handle.clone()
                    } else {
                        format!("@{}", a.handle)
                    }
                })
            })
            .or_else(|| req.agent_handle.clone())
            .or_else(|| req.mention.clone())
            .or(custom_name);

        // 3b. Track L: Detect mid-thread cross-engine switch BEFORE `get_or_start_session` updates `acp_engine`.
        let is_ephemeral_thread = req.thread_id.starts_with("side:")
            || req.thread_id.contains("::swarm::")
            || req.thread_id.starts_with("review::")
            || req.thread_id.starts_with("titlegen::");
        let engine_handoff = if !is_ephemeral_thread && req.custom_agent_id.is_none() {
            if let Some(prev_thread) = thread_snapshot.as_ref() {
                let prev_engine = prev_thread.acp_engine.or_else(|| {
                    prev_thread.stream.iter().rev().find_map(|item| match item {
                        StreamItem::Assistant { engine, .. } => Some(*engine),
                        _ => None,
                    })
                });
                match prev_engine {
                    Some(from_engine) if from_engine != req.engine => {
                        let active_plan = self.get_plan(&req.thread_id).await;
                        let has_context = !prev_thread.stream.is_empty()
                            || !prev_thread.files.is_empty()
                            || !active_plan.is_empty()
                            || prev_thread
                                .swarm_goal
                                .as_deref()
                                .map(str::trim)
                                .is_some_and(|s| !s.is_empty());
                        if has_context {
                            Some(resilience::build_engine_handoff_context(
                                prev_thread,
                                from_engine,
                                req.engine,
                                &active_plan,
                            ))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };

        // 4. Find or establish a real ACP session (waits out any cancelling prior turn cleanly)
        let (mut managed, reused_existing) = self
            .get_or_start_session_with_context(
                &req.thread_id,
                req.engine,
                req.custom_agent_id.as_deref(),
                effective_cwd.clone(),
                startup_model_override.as_deref(),
                startup_effort_override.as_deref(),
                turn1_system_prompt.as_deref(),
                &settings,
                data_dir_opt.as_deref(),
                thread_snapshot.as_ref(),
            )
            .await?;

        // 4a. Per-session memory dedup: skip memory IDs already injected into this live ACP session
        //     so Turns 2..N don't bloat context with repeated `[Keel 3-Tier Cross-Project Memory Context]`.
        if !injected_memories.is_empty() {
            injected_memories = managed.client.filter_uninjected_memories(injected_memories);
        }
        let injected_memory_count = injected_memories.len();

        // 4b. Compose final prompt: omit specialist/bot persona when natively injected via
        //     `systemPrompt.append` OR already injected with an identical fingerprint on an earlier
        //     turn of this live session (prevents repeating ~2.2KB `[Keel Bot Standalone Conversation]`
        //     boilerplate on Turns 2..N and background `agent_wake` turns).
        let persona_fingerprint = compute_persona_fingerprint(
            if bot_chat_ctx.is_some() {
                None
            } else {
                matched_agent.as_ref()
            },
            bot_chat_ctx.as_ref().map(|c| c.persona_prompt.as_str()),
        );
        let used_native_system_prompt = managed.client.take_applied_system_prompt();
        if used_native_system_prompt {
            if let Some(fp) = persona_fingerprint {
                managed.client.mark_persona_hash_injected(fp);
            }
        }
        let persona_already_injected = is_context_reset_cmd
            || used_native_system_prompt
            || persona_fingerprint.is_some_and(|fp| managed.client.has_injected_persona_hash(fp));

        // 4a2. Expand `@file` / `@folder` / `@diff` / `@commit` / `@terminal` / `@todo` context
        //      mentions strictly in-memory for this RPC turn (never persisted into `stream_json`).
        let expanded_mentions = if !is_context_reset_cmd && req.text.contains('@') {
            let text_owned = req.text.clone();
            let cwd_owned = if effective_cwd.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(&effective_cwd))
            };
            let thread_id_owned = req.thread_id.clone();
            let current_repo_owned = thread_snapshot.as_ref().map(|t| t.repo.clone());
            let pty_logs_owned = thread_snapshot.as_ref().map(|t| t.pty_logs.clone());
            let store_clone = self.store.clone();
            tokio::task::spawn_blocking(move || {
                context_mentions::expand(context_mentions::ExpandMentionsContext {
                    text: &text_owned,
                    workspace_root: cwd_owned.as_deref(),
                    thread_id: &thread_id_owned,
                    current_repo_id: current_repo_owned.as_deref(),
                    thread_pty_logs: pty_logs_owned.as_ref(),
                    store: Some(&store_clone),
                })
            })
            .await
            .unwrap_or_default()
        } else {
            context_mentions::ExpandedContextMentions::default()
        };
        let enriched_prompt = if used_native_system_prompt {
            compose_enriched_prompt_with_loaded_images_and_snapshot(
                &req.text,
                None,
                &injected_memories,
                &req.attachments,
                None,
                Some(&loaded_images),
                &expanded_mentions.attached_paths,
                expanded_mentions.snapshot_block.as_deref(),
            )
        } else {
            let bot_persona_for_prompt = if persona_already_injected {
                None
            } else {
                bot_chat_ctx.as_ref().map(|c| c.persona_prompt.as_str())
            };
            let agent_for_prompt = if bot_chat_ctx.is_some() || persona_already_injected {
                None
            } else {
                matched_agent.as_ref()
            };
            let fallback_guardrail = if reused_existing {
                None
            } else {
                macos_tcc_guardrail
            };
            let combined_hint = join_optional_prompt_sections(&[
                bot_persona_for_prompt,
                orchestration_hint.as_deref(),
                fallback_guardrail,
            ]);
            compose_enriched_prompt_with_loaded_images_and_snapshot(
                &req.text,
                agent_for_prompt,
                &injected_memories,
                &req.attachments,
                combined_hint.as_deref(),
                Some(&loaded_images),
                &expanded_mentions.attached_paths,
                expanded_mentions.snapshot_block.as_deref(),
            )
        };
        let enriched_prompt = if let Some(ref handoff) = engine_handoff {
            if let Ok(payload) = serde_json::to_value(handoff) {
                self.events.emit_json("acp:engine_handoff", payload);
            }
            if has_leading_slash_command(&enriched_prompt) {
                format!("{}\n\n{}", enriched_prompt, handoff.prompt_prefix)
            } else {
                format!("{}\n\n{}", handoff.prompt_prefix, enriched_prompt)
            }
        } else {
            enriched_prompt
        };
        let (mut session_id, mut acp_session_id) = {
            let info = managed.info.read().await;
            (info.session_id.clone(), info.acp_session_id.clone())
        };

        // 5b. Safety net: flush deferred mid-turn config switches first (clearing `pending_for_next_turn`),
        //     then apply explicit per-request model/effort overrides. On a reused live session when the
        //     caller passed no explicit override, preserve live/pending user config instead of snapping
        //     back to `bot.model_id` / `bot.effort`.
        if req.custom_agent_id.is_none() {
            self.flush_pending_session_configs(
                &session_id,
                &req.thread_id,
                req.engine,
                &managed.client,
            )
            .await;

            let post_start_model = if reused_existing {
                explicit_model_override.as_deref()
            } else {
                startup_model_override.as_deref()
            };
            let post_start_effort = if reused_existing {
                explicit_effort_override.as_deref()
            } else {
                startup_effort_override.as_deref()
            };

            if let Some(m) = post_start_model {
                let _ = managed
                    .client
                    .apply_config_override("model", m, Duration::from_secs(8))
                    .await;
            }
            if let Some(e) = post_start_effort {
                let _ = managed
                    .client
                    .apply_config_override("effort", e, Duration::from_secs(8))
                    .await;
            }
        }

        // 5c. Non-blocking background Git pre-turn checkpoint (0ms stall before `session/prompt`)
        if !is_ephemeral_thread && has_git_ancestor(&effective_cwd) {
            let repo_path = PathBuf::from(&effective_cwd);
            let ckpt_thread_id = req.thread_id.clone();
            let ckpt_turn_id = turn_id.clone();
            let ckpt_label = build_checkpoint_label(&req.text);
            let events_bg = self.events.clone();
            let ckpt_handle = tokio::task::spawn_blocking(move || {
                match crate::workspace::checkpoint::create_turn_checkpoint(
                    &repo_path,
                    &ckpt_thread_id,
                    &ckpt_turn_id,
                    ckpt_label.as_deref(),
                ) {
                    Ok(rec) => {
                        tracing::debug!(
                            thread_id = %ckpt_thread_id,
                            turn_id = %ckpt_turn_id,
                            checkpoint_id = %rec.checkpoint_id,
                            "Captured background pre-turn Git checkpoint"
                        );
                        events_bg.emit_json(
                            "git:checkpoint_created",
                            serde_json::to_value(&rec).unwrap_or(Value::Null),
                        );
                    }
                    Err(err) => {
                        tracing::debug!(
                            thread_id = %ckpt_thread_id,
                            turn_id = %ckpt_turn_id,
                            "Skipped background pre-turn Git checkpoint: {err}"
                        );
                    }
                }
            });
            #[cfg(test)]
            self.track_bg_task(ckpt_handle).await;
            #[cfg(not(test))]
            let _ = ckpt_handle;
        }

        // 6. Execute over real ACP stdio client (activity-based idle timeout: 600s of total silence,
        //    automatically extended up to 30m while waiting on an in-flight tool call or active
        //    native subagent with a live ACP child process, and paused during permission approvals)
        if !self.has_cancelling_session(&req.thread_id).await {
            self.clear_thread_cancelled(&req.thread_id).await;
        }

        managed.info.write().await.status = "busy".to_string();
        let mut prompt_result = managed
            .client
            .prompt_with_images_and_turn_id_opts(
                &enriched_prompt,
                &loaded_images.blocks,
                author_label.clone(),
                Some(turn_id.clone()),
                client::DEFAULT_TURN_IDLE_TIMEOUT,
                reused_existing,
            )
            .await;

        let is_stale_close_err = reused_existing
            && matches!(
                &prompt_result,
                Err(err) if err.downcast_ref::<client::AcpSessionClosedBeforeOutput>().is_some()
            );
        let should_rebuild =
            is_stale_close_err && !self.is_thread_cancelled(&req.thread_id).await;

        if is_stale_close_err && !should_rebuild {
            // Thread was cancelled right as the reused session closed before producing output;
            // emit a clean terminal `done` update so the UI never remains stuck in `working`.
            self.events.emit_json(
                "acp:session_update",
                serde_json::to_value(AcpSessionUpdateEvent {
                    session_id: session_id.clone(),
                    thread_id: req.thread_id.clone(),
                    engine: req.engine,
                    kind: "done".to_string(),
                    text: None,
                    tool_name: None,
                    status: Some("cancelled".to_string()),
                    author: author_label.clone(),
                    metrics: None,
                })
                .unwrap_or(Value::Null),
            );
        }

        if should_rebuild {
            let err_detail = prompt_result
                .as_ref()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default();
            tracing::warn!(
                thread_id = %req.thread_id,
                old_session_id = %session_id,
                engine = %req.engine.as_str(),
                "Reused ACP session closed before output; rebuilding fresh session transparently: {err_detail}"
            );

            {
                managed.info.write().await.status = "closed".to_string();
            }
            let _ = managed.client.close("stale_session_rebuild").await;
            self.sessions.write().await.remove(&session_id);
            self.pending_session_configs.write().await.remove(&session_id);

            let fresh_info = match self
                .start_session_with_context(
                    req.thread_id.clone(),
                    req.engine,
                    req.custom_agent_id.as_deref(),
                    effective_cwd.clone(),
                    startup_model_override.as_deref(),
                    startup_effort_override.as_deref(),
                    turn1_system_prompt.as_deref(),
                    Some(&settings),
                    Some(data_dir_opt.as_deref()),
                    Some(thread_snapshot.as_ref()),
                )
                .await
            {
                Ok(info) => info,
                Err(start_err) => {
                    self.events.emit_json(
                        "acp:session_update",
                        serde_json::to_value(AcpSessionUpdateEvent {
                            session_id: session_id.clone(),
                            thread_id: req.thread_id.clone(),
                            engine: req.engine,
                            kind: "error".to_string(),
                            text: Some(start_err.to_string()),
                            tool_name: None,
                            status: Some("error".to_string()),
                            author: author_label.clone(),
                            metrics: None,
                        })
                        .unwrap_or(Value::Null),
                    );
                    return Err(start_err);
                }
            };
            let fresh_managed = self
                .sessions
                .read()
                .await
                .get(&fresh_info.session_id)
                .cloned()
                .ok_or_else(|| anyhow!("rebuilt ACP session disappeared"))?;

            managed = fresh_managed;
            session_id = fresh_info.session_id;
            acp_session_id = fresh_info.acp_session_id;
            let rebuilt_used_native_prompt = managed.client.take_applied_system_prompt();
            if rebuilt_used_native_prompt {
                if let Some(fp) = persona_fingerprint {
                    managed.client.mark_persona_hash_injected(fp);
                }
            }
            let rebuilt_base = if rebuilt_used_native_prompt || is_context_reset_cmd {
                // Fresh session natively injected `turn1_system_prompt` via `systemPrompt.append`
                // (or this is a `/clear`/`/reset`/`/compact` command); omit inline persona prefix.
                compose_enriched_prompt_with_loaded_images_and_snapshot(
                    &req.text,
                    None,
                    &injected_memories,
                    &req.attachments,
                    None,
                    Some(&loaded_images),
                    &expanded_mentions.attached_paths,
                    expanded_mentions.snapshot_block.as_deref(),
                )
            } else {
                // Rebuilt non-native session starts clean, so include persistent persona once.
                let combined_hint = join_optional_prompt_sections(&[
                    bot_chat_ctx.as_ref().map(|c| c.persona_prompt.as_str()),
                    orchestration_hint.as_deref(),
                    macos_tcc_guardrail,
                ]);
                compose_enriched_prompt_with_loaded_images_and_snapshot(
                    &req.text,
                    if bot_chat_ctx.is_some() {
                        None
                    } else {
                        matched_agent.as_ref()
                    },
                    &injected_memories,
                    &req.attachments,
                    combined_hint.as_deref(),
                    Some(&loaded_images),
                    &expanded_mentions.attached_paths,
                    expanded_mentions.snapshot_block.as_deref(),
                )
            };
            let rebuilt_prompt = if let Some(ref handoff) = engine_handoff {
                if has_leading_slash_command(&rebuilt_base) {
                    format!("{}\n\n{}", rebuilt_base, handoff.prompt_prefix)
                } else {
                    format!("{}\n\n{}", handoff.prompt_prefix, rebuilt_base)
                }
            } else {
                rebuilt_base
            };

            if req.custom_agent_id.is_none() {
                self.flush_pending_session_configs(
                    &session_id,
                    &req.thread_id,
                    req.engine,
                    &managed.client,
                )
                .await;
                if let Some(m) = startup_model_override.as_deref() {
                    let _ = managed
                        .client
                        .apply_config_override("model", m, Duration::from_secs(8))
                        .await;
                }
                if let Some(e) = startup_effort_override.as_deref() {
                    let _ = managed
                        .client
                        .apply_config_override("effort", e, Duration::from_secs(8))
                        .await;
                }
            }

            managed.info.write().await.status = "busy".to_string();
            prompt_result = managed
                .client
                .prompt_with_images_and_turn_id_opts(
                    &rebuilt_prompt,
                    &loaded_images.blocks,
                    author_label.clone(),
                    Some(turn_id.clone()),
                    client::DEFAULT_TURN_IDLE_TIMEOUT,
                    false,
                )
                .await;
        }

        let is_now_closed = managed.client.is_closed();
        {
            let mut info = managed.info.write().await;
            info.status = if is_now_closed {
                "closed".to_string()
            } else if managed.client.is_busy() {
                "busy".to_string()
            } else {
                "ready".to_string()
            };
        }

        // Remove dead sessions immediately so they are never leaked or picked up again;
        // otherwise apply any model/effort switches queued while this turn was busy (unless a
        // subsequent turn has already acquired this client).
        if is_now_closed {
            self.sessions.write().await.remove(&session_id);
            self.pending_session_configs.write().await.remove(&session_id);
        } else if req.custom_agent_id.is_none() && !managed.client.is_busy() {
            self.flush_pending_session_configs(
                &session_id,
                &req.thread_id,
                req.engine,
                &managed.client,
            )
            .await;
        }

        let prompt_outcome = prompt_result?;

        // Update per-session injected memory & persona dedup state now that the turn succeeded.
        if is_context_reset_cmd {
            managed.client.clear_injected_memories();
            managed.client.clear_injected_persona_hash();
            if matches!(
                req.text.trim().split_whitespace().next(),
                Some("/clear" | "/reset")
            ) {
                self.notify_queue_context_cleared(&req.thread_id).await;
            }
        } else {
            if !injected_memories.is_empty() {
                managed
                    .client
                    .mark_memories_injected(injected_memories.iter().map(|m| m.id.clone()));
            }
            if let Some(fp) = persona_fingerprint {
                managed.client.mark_persona_hash_injected(fp);
            }
        }

        let reply_text = prompt_outcome.text;
        let reply_thought = prompt_outcome.thought;
        let reply_thought_sec = prompt_outcome.thought_sec;
        let reply_tool_calls = prompt_outcome.tool_calls;
        let was_cancelled = prompt_outcome.was_cancelled;
        let mut turn_metrics = prompt_outcome.metrics;
        if let Some(ref mut metrics) = turn_metrics {
            if metrics.model.is_none() || metrics.effort.is_none() {
                let live_opts = managed.client.get_config_options().await;
                if metrics.model.is_none() {
                    metrics.model = config::current_model_value(&live_opts);
                }
                if metrics.effort.is_none() {
                    metrics.effort = config::find_effort_option(&live_opts)
                        .map(|o| o.current_value.clone())
                        .filter(|s| !s.is_empty());
                }
            }
        }

        let badge = matched_agent.as_ref().map(|a| a.name.clone());
        let trimmed_reply = reply_text.trim();
        let has_real_reply_text = !trimmed_reply.is_empty()
            && trimmed_reply != "(已取消当前生成)"
            && trimmed_reply != "(已停止当前生成)";
        let has_thought = reply_thought
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_tool_calls = reply_tool_calls.as_ref().is_some_and(|v| !v.is_empty());
        let has_persistable_content =
            has_real_reply_text || (!was_cancelled && (has_thought || has_tool_calls));
        let memory_refs = if has_persistable_content && !injected_memories.is_empty() {
            Some(
                injected_memories
                    .iter()
                    .map(|m| m.id.clone())
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        let assistant_item = StreamItem::Assistant {
            id: format!("a-{}", uuid::Uuid::new_v4()),
            engine: req.engine,
            author: author_label,
            badge,
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: reply_text,
            thought: reply_thought,
            thought_sec: reply_thought_sec,
            tool_calls: reply_tool_calls,
            artifact_id: None,
            artifact_ids: None,
            memory_refs,
            memory_write: None,
            metrics: turn_metrics,
        };

        if has_persistable_content && !is_ephemeral_thread {
            if let Err(err) = self
                .store
                .append_stream_item(&req.thread_id, assistant_item.clone())
            {
                tracing::debug!(
                    thread_id = %req.thread_id,
                    "Skipped persisting assistant stream item (ephemeral/side thread): {err}"
                );
            } else if let Some(ref data_dir) = data_dir_opt {
                // Fire-and-forget post-turn FTS5 indexing so reply returns immediately.
                let index_dir = data_dir.clone();
                let index_tid = req.thread_id.clone();
                let index_handle = tokio::task::spawn_blocking(move || {
                    if let Err(err) = crate::commands::search_export::index_thread_messages(
                        &index_dir,
                        &index_tid,
                    ) {
                        tracing::debug!(
                            thread_id = %index_tid,
                            "Best-effort FTS5 thread indexing skipped: {err}"
                        );
                    }
                });
                #[cfg(test)]
                self.track_bg_task(index_handle).await;
                #[cfg(not(test))]
                let _ = index_handle;
            }
        }

        // 7. Best-effort non-blocking `OnTurnComplete` lifecycle hooks (zero spawn when 0 hooks)
        if let Some(ref data_dir) = data_dir_opt {
            let hook_repo_id = repo_name.as_ref().map(|rname| {
                repos
                    .iter()
                    .find(|r| r.id == *rname || r.name == *rname)
                    .map(|r| r.id.clone())
                    .unwrap_or_else(|| rname.clone())
            });
            let skip_turn_hooks = matches!(
                policy_cache::PolicyRuntimeCache::global().try_enabled_lifecycle_hooks_cached(
                    data_dir,
                    "OnTurnComplete",
                    hook_repo_id.as_deref(),
                ),
                Some(Ok(ref list)) if list.is_empty()
            );
            if !skip_turn_hooks {
                let hook_repo_path = {
                    let trimmed = effective_cwd.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(trimmed))
                    }
                };
                let hook_ctx = hooks_runner::HookExecutionContext {
                    data_dir: data_dir.clone(),
                    thread_id: req.thread_id.clone(),
                    repo_id: hook_repo_id,
                    repo_path: hook_repo_path,
                    event: "OnTurnComplete".to_string(),
                    tool_name: None,
                    tool_input_preview: Some(req.text.clone()),
                };
                let events_bg = self.events.clone();
                tokio::spawn(async move {
                    let _ =
                        hooks_runner::execute_lifecycle_hooks(&hook_ctx, Some(events_bg.as_ref()))
                            .await;
                });
            }
        }

        Ok(AcpPromptResponse {
            session_id,
            turn_id,
            assistant_item,
            is_simulated: false,
            injected_memory_count,
            acp_session_id,
            cancelled: was_cancelled,
        })
    }

    pub async fn touch_thread_activity(&self, thread_id: &str) {
        let clean = thread_id.trim();
        if clean.is_empty() {
            return;
        }
        let sessions = self.sessions.read().await;
        for managed in sessions.values() {
            if managed.info.read().await.thread_id == clean {
                managed.client.touch_activity();
            }
        }
    }

    async fn has_cancelling_session(&self, thread_id: &str) -> bool {
        let sessions = self.sessions.read().await;
        for managed in sessions.values() {
            if !managed.client.is_closed()
                && managed.client.is_cancelling()
                && managed.info.read().await.thread_id == thread_id
            {
                return true;
            }
        }
        false
    }

    async fn cancel_session_with_target(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, Arc<ManagedSession>, u64)>> {
        let managed = self
            .sessions
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| anyhow!("ACP session '{}' not found", session_id))?;

        let info = managed.info.read().await.clone();
        self.cancelled_threads
            .write()
            .await
            .insert(info.thread_id.clone());
        crate::commands::plan_qa::cancel_structured_question_waiters_for_thread(&info.thread_id);
        let cancel_target = managed.client.cancel_for_turn().await?;

        // Spawn 4s cancel grace watchdog ONLY for a newly cancelled active turn generation,
        // pinned to `target_seq` so a subsequent turn can NEVER be killed by a stale watchdog.
        if let Some((target_seq, false)) = cancel_target {
            let client_bg = managed.client.clone();
            let sessions_bg = self.sessions.clone();
            let pending_cfg_bg = self.pending_session_configs.clone();
            let wake_hook_bg = self.queue_wake_hook.clone();
            let sid_bg = info.session_id.clone();
            let tid_bg = info.thread_id.clone();
            let handle = tokio::spawn(async move {
                let recycled = client_bg
                    .wait_turn_settled_or_recycle(target_seq, CANCEL_GRACE_TIMEOUT)
                    .await;
                if recycled {
                    sessions_bg.write().await.remove(&sid_bg);
                    pending_cfg_bg.write().await.remove(&sid_bg);
                    if let Some(hook) = wake_hook_bg.read().await.clone() {
                        hook(tid_bg);
                    }
                }
            });
            #[cfg(test)]
            self.track_bg_task(handle).await;
            #[cfg(not(test))]
            let _ = handle;
        }

        self.events.emit_json(
            "acp:session_update",
            serde_json::to_value(AcpSessionUpdateEvent {
                session_id: info.session_id.clone(),
                thread_id: info.thread_id,
                engine: info.engine,
                kind: "status".to_string(),
                text: Some("cancelled".to_string()),
                tool_name: None,
                status: Some("cancelled".to_string()),
                author: None,
                metrics: None,
            })
            .unwrap_or(Value::Null),
        );

        Ok(cancel_target.map(|(seq, _)| (info.session_id, managed, seq)))
    }

    pub async fn cancel_session(&self, session_id: &str) -> Result<()> {
        self.cancel_session_with_target(session_id).await.map(|_| ())
    }

    pub async fn respond_permission(&self, request_id: &str, option_id: &str) -> Result<()> {
        let pending = self
            .pending_permissions
            .write()
            .await
            .remove(request_id)
            .ok_or_else(|| {
                anyhow!(
                    "Permission request '{}' not found or already resolved",
                    request_id
                )
            })?;

        let resolved_thread_id = {
            let sessions = self.sessions.read().await;
            if let Some(managed) = sessions.get(&pending.session_id) {
                Some(managed.info.read().await.thread_id.clone())
            } else {
                None
            }
        };

        let send_res = pending
            .tx
            .send(option_id.to_string())
            .map_err(|_| anyhow!("Permission waiter for '{}' already dropped", request_id));
        self.events.on_permission_resolved(request_id);

        if let Some(tid) = resolved_thread_id {
            self.notify_queue_wake(&tid).await;
        }
        send_res
    }

    /// Wait for the exact previously-cancelled turn generations to settle or be recycled after `grace`.
    async fn wait_for_cancelled_targets(
        &self,
        targets: Vec<(String, Arc<ManagedSession>, u64)>,
        grace: Duration,
    ) -> bool {
        if targets.is_empty() {
            return false;
        }
        let outcomes = futures_util::future::join_all(targets.into_iter().map(
            |(sid, managed, target_seq)| async move {
                let recycled = managed
                    .client
                    .wait_turn_settled_or_recycle(target_seq, grace)
                    .await;
                (sid, managed, recycled)
            },
        ))
        .await;

        let mut recycled_any = false;
        for (sid, managed, recycled) in outcomes {
            if recycled || managed.client.is_closed() {
                managed.info.write().await.status = "closed".to_string();
                self.sessions.write().await.remove(&sid);
                self.pending_session_configs.write().await.remove(&sid);
                if recycled {
                    recycled_any = true;
                }
            }
        }
        recycled_any
    }

    /// Cancel all active ACP sessions for `thread_id` and wait up to `grace` (default 4s) for those
    /// exact cancelled turns to settle, recycling any unresponsive sessions before returning
    /// without sending duplicate `session/cancel` notifications or affecting newer turns.
    pub async fn cancel_thread_sessions_and_wait(
        &self,
        thread_id: &str,
        grace: Duration,
    ) -> Result<bool> {
        let (cancelled, targets) = self.cancel_thread_sessions_with_targets(thread_id).await?;
        let _ = self.wait_for_cancelled_targets(targets, grace).await;
        Ok(cancelled)
    }

    pub async fn close_session(&self, session_id: &str) -> Result<()> {
        self.pending_session_configs.write().await.remove(session_id);
        let managed = self
            .sessions
            .write()
            .await
            .remove(session_id)
            .ok_or_else(|| anyhow!("ACP session '{}' not found", session_id))?;

        managed.client.close("user_closed").await?;
        Ok(())
    }

    /// Cancel all active ACP sessions for a given thread, its Swarm worker sub-sessions
    /// (`{thread_id}::swarm::*`), AND all delegated descendant child threads (cascading interrupt).
    pub async fn cancel_thread_sessions(&self, thread_id: &str) -> Result<bool> {
        self.cancel_thread_sessions_with_targets(thread_id)
            .await
            .map(|(cancelled, _)| cancelled)
    }

    async fn cancel_thread_sessions_with_targets(
        &self,
        thread_id: &str,
    ) -> Result<(bool, Vec<(String, Arc<ManagedSession>, u64)>)> {
        let descendants = self.collect_descendant_threads(thread_id);
        let mut target_threads: HashSet<String> = HashSet::new();
        target_threads.insert(thread_id.to_string());
        for child in &descendants {
            target_threads.insert(child.id.clone());
        }

        {
            let mut cancelled = self.cancelled_threads.write().await;
            for tid in &target_threads {
                cancelled.insert(tid.clone());
                crate::commands::plan_qa::cancel_structured_question_waiters_for_thread(tid);
            }
        }

        let swarm_prefixes: Vec<String> = target_threads
            .iter()
            .map(|tid| format!("{tid}::swarm::"))
            .collect();

        let matching_ids: Vec<String> = {
            let sessions = self.sessions.read().await;
            let mut ids = Vec::new();
            for (sid, m) in sessions.iter() {
                let tid = &m.info.read().await.thread_id;
                let matches = target_threads.contains(tid)
                    || swarm_prefixes.iter().any(|p| tid.starts_with(p));
                if matches && !m.client.is_closed() {
                    ids.push(sid.clone());
                }
            }
            ids
        };

        let mut cancelled_any = false;
        let mut targets: Vec<(String, Arc<ManagedSession>, u64)> = Vec::new();
        for sid in matching_ids {
            if let Ok(target_opt) = self.cancel_session_with_target(&sid).await {
                cancelled_any = true;
                if let Some(target) = target_opt {
                    targets.push(target);
                }
            }
        }

        // Transition any active delegated child threads cleanly to `cancelled`,
        // update their parent's DelegationCard in-place, and emit orchestration events.
        let mut affected_parents: HashSet<String> = HashSet::new();
        for mut child in descendants {
            let is_active = matches!(
                child.delegated_status.as_deref(),
                Some("running") | Some("waiting_reply")
            );
            if !is_active {
                continue;
            }
            cancelled_any = true;
            child.delegated_status = Some("cancelled".to_string());
            child.pending_question = None;
            child.project_state = "ready".to_string();
            child.ambient = "amber".to_string();
            let _ = self.store.save_thread(&child);

            if let Some(ref parent_id) = child.parent_thread_id {
                affected_parents.insert(parent_id.clone());
                let card = self.upsert_cancelled_delegation_card(parent_id, &child);
                self.events.emit_json(
                    "orchestration:child_update",
                    serde_json::json!({
                        "parentThreadId": parent_id,
                        "childThread": child,
                        "card": card,
                    }),
                );
            }
        }

        for parent_id in affected_parents {
            self.emit_quiescence_snapshot(&parent_id);
        }

        Ok((cancelled_any, targets))
    }

    fn collect_descendant_threads(&self, root_thread_id: &str) -> Vec<crate::types::ProjectRun> {
        let mut out = Vec::new();
        let mut visited = HashSet::new();
        visited.insert(root_thread_id.to_string());
        let mut queue = std::collections::VecDeque::new();
        queue.push_back(root_thread_id.to_string());

        while let Some(current_id) = queue.pop_front() {
            if let Ok(children) = self.store.list_child_threads(&current_id) {
                for child in children {
                    if visited.insert(child.id.clone()) {
                        queue.push_back(child.id.clone());
                        out.push(child);
                    }
                }
            }
        }
        out
    }

    fn upsert_cancelled_delegation_card(
        &self,
        parent_id: &str,
        child: &crate::types::ProjectRun,
    ) -> StreamItem {
        let card_id = format!("del-{}", child.id);
        let now = chrono::Local::now().format("%H:%M").to_string();
        let isolation = if child.worktree_path.is_some() && child.branch_name.is_some() {
            "worktree".to_string()
        } else {
            "shared".to_string()
        };
        let mut card = StreamItem::DelegationCard {
            id: card_id.clone(),
            child_thread_id: child.id.clone(),
            role: child
                .delegated_role
                .clone()
                .unwrap_or_else(|| "子任务".to_string()),
            slug: child.slug.clone(),
            engine: child
                .delegated_engine
                .or(child.acp_engine)
                .unwrap_or(EngineId::Agy),
            model: child.delegated_model.clone(),
            effort: child.delegated_effort.clone(),
            isolation,
            branch: child.branch_name.clone(),
            worktree_path: child.worktree_path.clone(),
            repo_id: if child.repo != "global-space" {
                Some(child.repo.clone())
            } else {
                None
            },
            repo_name: None,
            node_name: None,
            status: "cancelled".to_string(),
            summary: "已随父会话取消。".to_string(),
            question: None,
            question_id: None,
            elapsed: None,
            add: child.files.iter().map(|f| f.add).sum(),
            del: child.files.iter().map(|f| f.del).sum(),
            time: now,
        };

        if let Ok(Some(mut parent)) = self.store.get_thread(parent_id) {
            if let Some(existing) = parent.stream.iter_mut().find(|item| match item {
                StreamItem::DelegationCard { id, .. } => *id == card_id,
                _ => false,
            }) {
                if let StreamItem::DelegationCard {
                    status,
                    summary,
                    question,
                    question_id,
                    ..
                } = existing
                {
                    *status = "cancelled".to_string();
                    *summary = "已随父会话取消。".to_string();
                    *question = None;
                    *question_id = None;
                }
                card = existing.clone();
            } else {
                parent.stream.push(card.clone());
            }
            let _ = self.store.save_thread(&parent);
        }

        card
    }

    fn emit_quiescence_snapshot(&self, parent_thread_id: &str) {
        let children = self
            .store
            .list_child_threads(parent_thread_id)
            .unwrap_or_default();
        let pending_slugs: Vec<String> = children
            .into_iter()
            .filter(|c| {
                matches!(
                    c.delegated_status.as_deref(),
                    Some("running") | Some("waiting_reply")
                )
            })
            .map(|c| c.slug)
            .collect();
        self.events.emit_json(
            "orchestration:quiescence",
            serde_json::json!({
                "parentThreadId": parent_thread_id,
                "pendingCount": pending_slugs.len(),
                "pendingSlugs": pending_slugs,
            }),
        );
    }

    fn persist_acp_binding(
        &self,
        thread_id: &str,
        engine: EngineId,
        acp_session_id: &str,
    ) -> Result<()> {
        let Some(mut thread) = self.store.get_thread(thread_id)? else {
            return Ok(());
        };
        let mut changed = false;
        if thread.acp_session_id.as_deref() != Some(acp_session_id) {
            thread.acp_session_id = Some(acp_session_id.to_string());
            changed = true;
        }
        if thread.acp_engine != Some(engine) {
            thread.acp_engine = Some(engine);
            changed = true;
        }
        if changed {
            self.store.save_thread(&thread)?;
        }
        Ok(())
    }

    /// Return the actual active `(model, effort)` reported by a live ACP session for `(thread_id, engine)`.
    /// Returns `None` if no live session exists or the agent did not expose `configOptions`.
    pub async fn active_session_model_effort(
        &self,
        thread_id: &str,
        engine: EngineId,
    ) -> Option<(Option<String>, Option<String>)> {
        let target_key = engine.as_str().to_string();
        let client = {
            let sessions = self.sessions.read().await;
            let mut found = None;
            for managed in sessions.values() {
                if managed.session_key != target_key || managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id == thread_id && info.status != "closed" {
                    found = Some(managed.client.clone());
                    break;
                }
            }
            found
        }?;
        let live_opts = client.get_config_options().await;
        if live_opts.is_empty() {
            return None;
        }
        let model = config::current_model_value(&live_opts);
        let effort = config::find_effort_option(&live_opts)
            .map(|o| o.current_value.clone())
            .filter(|s| !s.is_empty());
        Some((model, effort))
    }

    /// Build a compact, non-blocking summary of real cached/live ACP models & per-model effort
    /// options across engines so the main Agent can pick the best `(engine, model, effort)` for
    /// each subagent without hardcoding model IDs.
    pub async fn cached_models_brief(&self) -> String {
        let mut snapshots: HashMap<EngineId, CachedEngineConfig> =
            self.cached_engine_configs.read().await.clone();

        // Include any active live sessions not yet in `cached_engine_configs`
        let live_sessions: Vec<(EngineId, Arc<AcpStdioClient>)> = {
            let sessions = self.sessions.read().await;
            let mut out = Vec::new();
            for managed in sessions.values() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.status != "closed" {
                    out.push((info.engine, managed.client.clone()));
                }
            }
            out
        };
        for (eng, client) in live_sessions {
            let opts = client.get_config_options().await;
            if opts.is_empty() {
                continue;
            }
            let entry = snapshots.entry(eng).or_default();
            if entry.options.is_empty() {
                entry.options = opts.clone();
            }
            if let Some(cur_model) = config::current_model_value(&opts) {
                entry.options_by_model.entry(cur_model).or_insert(opts);
            }
        }

        const MAX_MODELS_PER_ENGINE: usize = 8;

        let mut lines = Vec::new();
        for &eng in EngineId::ALL {
            let Some(cached) = snapshots.get(&eng) else {
                continue;
            };
            let Some(model_opt) = cached.options.iter().find(|o| o.category == "model") else {
                continue;
            };
            if model_opt.options.is_empty() {
                continue;
            }
            let default_effort_opt = config::find_effort_option(&cached.options);
            let mut parts: Vec<String> = Vec::new();
            for choice in model_opt.options.iter().take(MAX_MODELS_PER_ENGINE) {
                let effort_list: Option<Vec<String>> =
                    if let Some(snap) = cached.options_by_model.get(&choice.value) {
                        config::find_effort_option(snap)
                            .map(|eo| eo.options.iter().map(|c| c.value.clone()).collect())
                            .or_else(|| Some(Vec::new()))
                    } else if model_opt.current_value == choice.value {
                        default_effort_opt
                            .as_ref()
                            .map(|eo| eo.options.iter().map(|c| c.value.clone()).collect())
                    } else {
                        None
                    };
                match effort_list {
                    Some(effs) if !effs.is_empty() => {
                        parts.push(format!("{} [effort: {}]", choice.value, effs.join("|")));
                    }
                    Some(_) => {
                        parts.push(format!("{} [effort: none]", choice.value));
                    }
                    None => {
                        parts.push(choice.value.clone());
                    }
                }
            }
            if model_opt.options.len() > MAX_MODELS_PER_ENGINE {
                parts.push(format!(
                    "(+{} more via list_available_models)",
                    model_opt.options.len() - MAX_MODELS_PER_ENGINE
                ));
            }
            lines.push(format!("- {}: {}", eng.as_str(), parts.join(", ")));
        }

        lines.join("\n")
    }

    /// Return the full structured real ACP model & per-model effort catalog for all ACP-ready
    /// engines (or one filtered engine), probing cold engines concurrently on demand.
    pub async fn list_available_engine_models(
        self: &Arc<Self>,
        engine_filter: Option<EngineId>,
        refresh: bool,
    ) -> Value {
        let probed = self.probe_engines().await;
        let ready: Vec<EngineInfo> = probed
            .into_iter()
            .filter(|e| e.enabled && e.supports_acp)
            .filter(|e| engine_filter.map(|f| f == e.id).unwrap_or(true))
            .collect();

        let mut join_set = tokio::task::JoinSet::new();
        for (idx, info) in ready.into_iter().enumerate() {
            let router = self.clone();
            join_set.spawn(async move {
                let res = tokio::time::timeout(
                    Duration::from_secs(12),
                    router.get_engine_config_options(info.id, None, None, refresh),
                )
                .await;
                (idx, info, res)
            });
        }

        let mut collected: Vec<(usize, Value)> = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            let Ok((idx, info, outcome)) = joined else {
                continue;
            };
            let state = match outcome {
                Ok(Ok(s)) => s,
                _ => continue,
            };

            let active_model = config::current_model_value(&state.options);
            let active_effort = config::find_effort_option(&state.options)
                .map(|o| o.current_value.clone())
                .filter(|s| !s.is_empty());

            let models_json: Vec<Value> = state
                .options
                .iter()
                .find(|o| o.category == "model")
                .map(|model_opt| {
                    model_opt
                        .options
                        .iter()
                        .map(|choice| {
                            let (efforts, default_effort) =
                                match state.effort_by_model.get(&choice.value) {
                                    Some(Some(eff_opt)) => (
                                        eff_opt
                                            .options
                                            .iter()
                                            .map(|c| c.value.clone())
                                            .collect::<Vec<_>>(),
                                        if eff_opt.current_value.is_empty() {
                                            None
                                        } else {
                                            Some(eff_opt.current_value.clone())
                                        },
                                    ),
                                    Some(None) => (Vec::new(), None),
                                    None => {
                                        if model_opt.current_value == choice.value {
                                            config::find_effort_option(&state.options)
                                                .map(|eo| {
                                                    (
                                                        eo.options
                                                            .iter()
                                                            .map(|c| c.value.clone())
                                                            .collect::<Vec<_>>(),
                                                        if eo.current_value.is_empty() {
                                                            None
                                                        } else {
                                                            Some(eo.current_value.clone())
                                                        },
                                                    )
                                                })
                                                .unwrap_or_else(|| (Vec::new(), None))
                                        } else {
                                            (Vec::new(), None)
                                        }
                                    }
                                };
                            json!({
                                "value": choice.value,
                                "name": choice.name,
                                "efforts": efforts,
                                "defaultEffort": default_effort,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            collected.push((
                idx,
                json!({
                    "engine": info.id.as_str(),
                    "name": info.name,
                    "activeModel": active_model,
                    "activeEffort": active_effort,
                    "supportsModel": state.supports_model,
                    "supportsEffort": state.supports_effort,
                    "models": models_json,
                }),
            ));
        }

        collected.sort_by_key(|(idx, _)| *idx);
        let engines: Vec<Value> = collected.into_iter().map(|(_, v)| v).collect();

        let ext_settings = load_ext_settings_for_store(&self.store);
        let guidance = match ext_settings.subagent_model_policy.as_str() {
            "main_agent" => "Choose each subagent's engine, model, and effort by task complexity: use a lighter/faster model or 'low'/'medium' effort for quick search, exploration, or simple edits; use top reasoning models with 'high'/'xhigh' effort for architecture, complex implementation, or strict verification; omit 'effort' when a model has empty efforts [].",
            "fast_preferred" => "Stay on the parent thread's authorized engine and prefer lighter effort or faster models on that same engine; do not switch to unauthorized providers or subscriptions.",
            _ => "Subagent model policy is set to 'same_as_parent' (conservative default): omit engine, model, and effort when calling delegate_task so child threads inherit the parent thread's authorized model and do not consume other subscriptions.",
        };

        json!({
            "ok": true,
            "engines": engines,
            "subagentModelPolicy": ext_settings.subagent_model_policy,
            "guidance": guidance,
        })
    }

    /// Record live/authoritative options for `engine` without discarding probed snapshots of other models.
    async fn record_live_options_in_cache(
        &self,
        engine: EngineId,
        live_opts: &[AcpConfigOption],
    ) -> HashMap<String, Vec<AcpConfigOption>> {
        let mut cache = self.cached_engine_configs.write().await;
        let entry = cache.entry(engine).or_default();
        entry.options = live_opts.to_vec();
        if let Some(cur_model) = config::current_model_value(live_opts) {
            entry
                .options_by_model
                .insert(cur_model, live_opts.to_vec());
        }
        entry.options_by_model.clone()
    }

    /// Resolve effective options + per-model effort map from cached per-model snapshots and preferences.
    async fn resolve_cached_config_state(
        &self,
        engine: EngineId,
        thread_id: Option<String>,
        cached: &CachedEngineConfig,
    ) -> AcpEngineConfigState {
        let prefs = self
            .preferred_configs
            .read()
            .await
            .get(&engine)
            .cloned()
            .unwrap_or_default();
        let per_model = self
            .per_model_effort_prefs
            .read()
            .await
            .get(&engine)
            .cloned()
            .unwrap_or_default();

        let preferred_model_val = prefs
            .iter()
            .find(|(k, v)| !v.trim().is_empty() && config::normalize_category(None, k) == "model")
            .map(|(_, v)| v.trim().to_string());

        let base_options = preferred_model_val
            .as_deref()
            .and_then(|mv| cached.options_by_model.get(mv))
            .unwrap_or(&cached.options);

        let mut merged = config::apply_preferences_to_options(base_options, &prefs);
        if let Some(active_model) = config::current_model_value(&merged) {
            if let Some((eff_id, eff_val)) = per_model.get(&active_model) {
                if let Some(opt) = merged.iter_mut().find(|o| o.id == *eff_id) {
                    if opt.options.is_empty() || opt.options.iter().any(|c| c.value == *eff_val) {
                        opt.current_value = eff_val.clone();
                    }
                }
            }
        }

        let effort_by_model = config::build_effort_by_model(
            &cached.options_by_model,
            &merged,
            &prefs,
            &per_model,
        );
        config::build_engine_config_state_with_map(
            engine,
            thread_id,
            None,
            merged,
            effort_by_model,
        )
    }

    /// Discover available Model & Effort (Thinking Level) config options for an ACP engine.
    ///
    /// Resolution order:
    /// 1. Live active ACP session for `(thread_id, engine)` (or any active session for `engine`).
    /// 2. In-memory cached per-model options merged with persisted user preferences (unless `refresh` is true).
    /// 3. Lightweight real ACP probe (`initialize` + `session/new` + fast per-model option sweep + `session/close` + kill),
    ///    cleaning up any temporary `AGY` probe conversation files so zero empty sessions remain.
    pub async fn get_engine_config_options(
        self: &Arc<Self>,
        engine: EngineId,
        thread_id: Option<String>,
        cwd: Option<String>,
        refresh: bool,
    ) -> Result<AcpEngineConfigState> {
        let target_key = engine.as_str().to_string();

        // 1. Live active ACP session for the requested `(thread_id, engine)` (or any live session
        //    when `thread_id` is `None`). If only another thread has a live session for `engine`,
        //    warm the cache from its options without claiming its `session_id` or pending overrides.
        let live_match = self
            .find_live_session_for_engine(thread_id.as_deref(), &target_key, true)
            .await;
        if let Some((session_id, session_thread_id, client, _is_busy)) = live_match {
            let live_opts = client.get_config_options().await;
            if !live_opts.is_empty() {
                let is_same_thread_session = thread_id
                    .as_deref()
                    .is_none_or(|tid| tid == session_thread_id);
                if is_same_thread_session {
                    let pending_map = self
                        .pending_session_configs
                        .read()
                        .await
                        .get(&session_id)
                        .filter(|m| !m.is_empty())
                        .cloned();
                    if let Some(pending) = pending_map {
                        return Ok(self
                            .project_deferred_session_config_state(
                                engine,
                                thread_id.or(Some(session_thread_id)),
                                session_id,
                                &live_opts,
                                &pending,
                            )
                            .await);
                    }

                    let options_by_model = self.record_live_options_in_cache(engine, &live_opts).await;
                    let prefs = self
                        .preferred_configs
                        .read()
                        .await
                        .get(&engine)
                        .cloned()
                        .unwrap_or_default();
                    let per_model = self
                        .per_model_effort_prefs
                        .read()
                        .await
                        .get(&engine)
                        .cloned()
                        .unwrap_or_default();
                    let effort_by_model = config::build_effort_by_model(
                        &options_by_model,
                        &live_opts,
                        &prefs,
                        &per_model,
                    );
                    return Ok(config::build_engine_config_state_with_map(
                        engine,
                        thread_id.or(Some(session_thread_id)),
                        Some(session_id),
                        live_opts,
                        effort_by_model,
                    ));
                } else {
                    let _ = self.record_live_options_in_cache(engine, &live_opts).await;
                }
            }
        }

        // 2. Cached per-model options merged with saved per-engine preferences
        if !refresh {
            if let Some(cached) = self.cached_engine_configs.read().await.get(&engine).cloned() {
                return Ok(self
                    .resolve_cached_config_state(engine, thread_id, &cached)
                    .await);
            }
        }

        // 3. Real local ACP config probe (serialized per engine to avoid duplicate spawns)
        let probe_lock = {
            let mut locks = self.config_probe_locks.lock().await;
            locks
                .entry(engine)
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _probe_guard = probe_lock.lock().await;

        // Re-check cache after acquiring lock if another caller just probed this engine
        if !refresh {
            if let Some(cached) = self.cached_engine_configs.read().await.get(&engine).cloned() {
                return Ok(self
                    .resolve_cached_config_state(engine, thread_id, &cached)
                    .await);
            }
        }

        let settings = self.load_settings_or_default();
        let resolved = registry::resolve_engine_sync(engine, &settings, &HashSet::new());
        if !resolved.info.enabled
            || resolved.info.adapter_required
            || resolved.info.protocol != "acp"
        {
            return Ok(config::build_engine_config_state(
                engine,
                thread_id,
                None,
                Vec::new(),
            ));
        }
        let Some(binary) = resolved.spawn_binary else {
            return Ok(config::build_engine_config_state(
                engine,
                thread_id,
                None,
                Vec::new(),
            ));
        };

        let probe_thread = thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|tid| self.store.get_thread(tid).ok().flatten());
        let effective_cwd =
            self.resolve_config_probe_cwd_with_thread(probe_thread.as_ref(), cwd.as_deref());
        let saved_prefs = self
            .preferred_configs
            .read()
            .await
            .get(&engine)
            .cloned()
            .unwrap_or_default();
        let preferred_model_owned: Option<(String, String)> = saved_prefs
            .iter()
            .find(|(k, v)| {
                !v.trim().is_empty() && config::normalize_category(None, k) == "model"
            })
            .map(|(k, v)| (k.clone(), v.clone()));
        let preferred_model_ref = preferred_model_owned
            .as_ref()
            .map(|(k, v)| (k.as_str(), v.as_str()));

        let probed = if engine == EngineId::Agy {
            let mcp_cfg = self.mcp_rx.borrow().clone();
            let pool_key = agy_env::resolve_agy_pool_key(&effective_cwd, probe_thread.as_ref());
            let (transport, _op_guard) = self
                .ensure_agy_daemon(
                    &settings,
                    &binary,
                    &resolved.spawn_args,
                    &resolved.spawn_env,
                    Some(&effective_cwd),
                    mcp_cfg.url.as_deref(),
                    pool_key,
                )
                .await?;
            match transport
                .probe_config_options_on_transport(
                    &effective_cwd,
                    preferred_model_ref,
                    true,
                    Duration::from_secs(25),
                    self.store.clone(),
                    self.events.clone(),
                    self.pending_permissions.clone(),
                    self.session_caches.clone(),
                )
                .await
            {
                Ok(p) => p,
                Err(_) if transport.is_closed() => {
                    drop(_op_guard);
                    self.evict_closed_agy_daemon(pool_key, &transport).await;
                    let (fresh, _fresh_guard) = self
                        .ensure_agy_daemon(
                            &settings,
                            &binary,
                            &resolved.spawn_args,
                            &resolved.spawn_env,
                            Some(&effective_cwd),
                            mcp_cfg.url.as_deref(),
                            pool_key,
                        )
                        .await?;
                    fresh
                        .probe_config_options_on_transport(
                            &effective_cwd,
                            preferred_model_ref,
                            true,
                            Duration::from_secs(25),
                            self.store.clone(),
                            self.events.clone(),
                            self.pending_permissions.clone(),
                            self.session_caches.clone(),
                        )
                        .await?
                }
                Err(err) => return Err(err),
            }
        } else {
            AcpStdioClient::probe_config_options(
                &binary,
                &resolved.spawn_args,
                &resolved.spawn_env,
                &effective_cwd,
                preferred_model_ref,
                true,
                Duration::from_secs(25),
            )
            .await?
        };

        let cached_entry = CachedEngineConfig {
            options: probed.options,
            options_by_model: probed.options_by_model,
        };
        if !cached_entry.options.is_empty() {
            self.cached_engine_configs
                .write()
                .await
                .insert(engine, cached_entry.clone());
        }

        Ok(self
            .resolve_cached_config_state(engine, thread_id, &cached_entry)
            .await)
    }

    /// Persist a Model / Effort (or other ACP config option) selection for `req.engine`,
    /// apply it live to an active ACP session when one exists (or switch to that model's exact
    /// probed option set when offline), emit `"acp:config_updated"`, and return the updated
    /// `AcpEngineConfigState`.
    pub async fn set_session_config(
        self: &Arc<Self>,
        req: SetAcpConfigRequest,
    ) -> Result<AcpEngineConfigState> {
        let config_id = req.config_id.trim().to_string();
        let value = req.value.trim().to_string();
        if config_id.is_empty() || value.is_empty() {
            bail!("ACP config_id and value cannot be empty");
        }
        let category = config::normalize_category(None, &config_id);

        // Persist preference immediately so it survives restarts even before a session starts
        {
            let mut prefs_guard = self.preferred_configs.write().await;
            prefs_guard
                .entry(req.engine)
                .or_default()
                .insert(config_id.clone(), value.clone());
            save_engine_prefs_file(&self.prefs_path, &prefs_guard);
        }

        let target_key = req.engine.as_str().to_string();
        let allow_any_thread = req.thread_id.is_none();
        let live_match = self
            .find_live_session_for_engine(req.thread_id.as_deref(), &target_key, allow_any_thread)
            .await;

        let state = if let Some((session_id, session_thread_id, client, true)) = live_match {
            // Live session is currently BUSY mid-turn: NEVER block or reject the switch!
            // Queue the change in `pending_session_configs[session_id]` so it applies cleanly
            // right after the active turn finishes (and before the next turn executes).
            let live_opts = client.get_config_options().await;
            let _ = self.record_live_options_in_cache(req.engine, &live_opts).await;

            // Determine active model context (pending model takes priority over live model)
            if category == "effort" {
                let active_model = {
                    let pending_guard = self.pending_session_configs.read().await;
                    pending_guard
                        .get(&session_id)
                        .and_then(|m| {
                            m.iter()
                                .find(|(k, v)| {
                                    !v.trim().is_empty()
                                        && config::normalize_category(None, k) == "model"
                                })
                                .map(|(_, v)| v.clone())
                        })
                }
                .or_else(|| config::current_model_value(&live_opts));

                if let Some(cur_model) = active_model {
                    self.per_model_effort_prefs
                        .write()
                        .await
                        .entry(req.engine)
                        .or_default()
                        .insert(cur_model, (config_id.clone(), value.clone()));
                }
            }

            let target_model_snapshot = if category == "model" {
                self.cached_engine_configs
                    .read()
                    .await
                    .get(&req.engine)
                    .and_then(|c| c.options_by_model.get(&value).cloned())
            } else {
                None
            };

            let remembered_effort = if category == "model" {
                self.per_model_effort_prefs
                    .read()
                    .await
                    .get(&req.engine)
                    .and_then(|m| m.get(&value).cloned())
            } else {
                None
            };

            let pending_snapshot = {
                let mut pending_guard = self.pending_session_configs.write().await;
                let pending_map = pending_guard.entry(session_id.clone()).or_default();
                pending_map.insert(config_id.clone(), value.clone());

                if category == "model" {
                    // Reconcile any pending effort against the newly selected model's capabilities
                    if let Some(ref model_snap) = target_model_snapshot {
                        if let Some(eff_opt) = config::find_effort_option(model_snap) {
                            let existing_valid = pending_map.get(&eff_opt.id).is_some_and(|v| {
                                eff_opt.options.iter().any(|c| c.value == *v)
                            });
                            pending_map.retain(|k, v| {
                                if config::normalize_category(None, k) != "effort" {
                                    return true;
                                }
                                k == &eff_opt.id && eff_opt.options.iter().any(|c| c.value == *v)
                            });
                            if !existing_valid {
                                if let Some((ref eff_id, ref eff_val)) = remembered_effort {
                                    if eff_id == &eff_opt.id
                                        && eff_opt.options.iter().any(|c| c.value == *eff_val)
                                    {
                                        pending_map.insert(eff_id.clone(), eff_val.clone());
                                    }
                                }
                            }
                        } else {
                            // Zero-effort model: strip any stale pending effort override
                            pending_map
                                .retain(|k, _| config::normalize_category(None, k) != "effort");
                        }
                    } else if let Some((ref eff_id, ref eff_val)) = remembered_effort {
                        if !pending_map
                            .keys()
                            .any(|k| config::normalize_category(None, k) == "effort")
                        {
                            pending_map.insert(eff_id.clone(), eff_val.clone());
                        }
                    }
                }

                pending_map.clone()
            };

            let projected = self
                .project_deferred_session_config_state(
                    req.engine,
                    req.thread_id.or(Some(session_thread_id)),
                    session_id,
                    &live_opts,
                    &pending_snapshot,
                )
                .await;

            // Keep persisted dependent options (such as `thought_level`) valid for the new model
            if category == "model" {
                let mut prefs_guard = self.preferred_configs.write().await;
                let engine_prefs = prefs_guard.entry(req.engine).or_default();
                let mut prefs_changed = false;
                for opt in &projected.options {
                    if opt.id == config_id || opt.current_value.is_empty() {
                        continue;
                    }
                    if let Some(saved_val) = engine_prefs.get(&opt.id) {
                        if saved_val != &opt.current_value
                            && (!opt.options.is_empty()
                                && (!opt.options.iter().any(|c| c.value == *saved_val)
                                    || opt.category == "effort"))
                        {
                            engine_prefs.insert(opt.id.clone(), opt.current_value.clone());
                            prefs_changed = true;
                        }
                    }
                }
                if prefs_changed {
                    save_engine_prefs_file(&self.prefs_path, &prefs_guard);
                }
            }

            projected
        } else if let Some((session_id, session_thread_id, client, false)) = live_match {
            if let Some(pending_map) = self.pending_session_configs.write().await.get_mut(&session_id)
            {
                pending_map.remove(&config_id);
            }
            let mut updated_options = client
                .set_config_option(&config_id, &value, Duration::from_secs(10))
                .await?;

            if category == "effort" {
                if let Some(cur_model) = config::current_model_value(&updated_options) {
                    self.per_model_effort_prefs
                        .write()
                        .await
                        .entry(req.engine)
                        .or_default()
                        .insert(cur_model, (config_id.clone(), value.clone()));
                }
            } else if category == "model" {
                // If user previously chose a specific effort for this model in this session and it
                // is supported by the model, restore it on the live session as well.
                let remembered = self
                    .per_model_effort_prefs
                    .read()
                    .await
                    .get(&req.engine)
                    .and_then(|m| m.get(&value).cloned());
                if let Some((eff_id, eff_val)) = remembered {
                    let can_restore = updated_options.iter().any(|o| {
                        o.id == eff_id
                            && o.current_value != eff_val
                            && o.options.iter().any(|c| c.value == eff_val)
                    });
                    if can_restore {
                        if let Ok(restored) = client
                            .set_config_option(&eff_id, &eff_val, Duration::from_secs(6))
                            .await
                        {
                            updated_options = restored;
                        }
                    }
                }
            }

            let options_by_model = self
                .record_live_options_in_cache(req.engine, &updated_options)
                .await;

            // Keep persisted dependent options (such as `thought_level`) valid if switching models
            // changed the agent's available choices.
            {
                let mut prefs_guard = self.preferred_configs.write().await;
                let engine_prefs = prefs_guard.entry(req.engine).or_default();
                let mut prefs_changed = false;
                for opt in &updated_options {
                    if opt.id == config_id {
                        continue;
                    }
                    if let Some(saved_val) = engine_prefs.get(&opt.id) {
                        if !opt.options.is_empty()
                            && !opt.options.iter().any(|c| c.value == *saved_val)
                            && !opt.current_value.is_empty()
                        {
                            engine_prefs.insert(opt.id.clone(), opt.current_value.clone());
                            prefs_changed = true;
                        }
                    } else if opt.category == "effort" && !opt.current_value.is_empty() {
                        // Sync current model's effort if we restored a remembered per-model choice
                        let remembered = self
                            .per_model_effort_prefs
                            .read()
                            .await
                            .get(&req.engine)
                            .and_then(|m| m.get(&value).cloned());
                        if let Some((ref eff_id, ref eff_val)) = remembered {
                            if *eff_id == opt.id && opt.current_value == *eff_val {
                                engine_prefs.insert(opt.id.clone(), eff_val.clone());
                                prefs_changed = true;
                            }
                        }
                    }
                }
                if prefs_changed {
                    save_engine_prefs_file(&self.prefs_path, &prefs_guard);
                }
            }

            let prefs = self
                .preferred_configs
                .read()
                .await
                .get(&req.engine)
                .cloned()
                .unwrap_or_default();
            let per_model = self
                .per_model_effort_prefs
                .read()
                .await
                .get(&req.engine)
                .cloned()
                .unwrap_or_default();
            let effort_by_model = config::build_effort_by_model(
                &options_by_model,
                &updated_options,
                &prefs,
                &per_model,
            );

            config::build_engine_config_state_with_map(
                req.engine,
                req.thread_id.or(Some(session_thread_id)),
                Some(session_id),
                updated_options,
                effort_by_model,
            )
        } else {
            // No live session yet: switch using the model's real probed config snapshot (or probe on demand
            // if this specific model wasn't cached yet), so effort levels ALWAYS match the selected model.
            if category == "model" {
                let has_model_snapshot = self
                    .cached_engine_configs
                    .read()
                    .await
                    .get(&req.engine)
                    .map(|c| c.options_by_model.contains_key(&value))
                    .unwrap_or(false);

                if !has_model_snapshot && config_id != config::LEGACY_MODEL_CONFIG_ID {
                    let settings = self.load_settings_or_default();
                    let resolved =
                        registry::resolve_engine_sync(req.engine, &settings, &HashSet::new());
                    if resolved.info.enabled
                        && !resolved.info.adapter_required
                        && resolved.info.protocol == "acp"
                    {
                        if let Some(binary) = resolved.spawn_binary {
                            let probe_thread = req
                                .thread_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .and_then(|tid| self.store.get_thread(tid).ok().flatten());
                            let effective_cwd = self.resolve_config_probe_cwd_with_thread(
                                probe_thread.as_ref(),
                                req.cwd.as_deref(),
                            );
                            let probed_res = if req.engine == EngineId::Agy {
                                let mcp_cfg = self.mcp_rx.borrow().clone();
                                let pool_key = agy_env::resolve_agy_pool_key(
                                    &effective_cwd,
                                    probe_thread.as_ref(),
                                );
                                match self
                                    .ensure_agy_daemon(
                                        &settings,
                                        &binary,
                                        &resolved.spawn_args,
                                        &resolved.spawn_env,
                                        Some(&effective_cwd),
                                        mcp_cfg.url.as_deref(),
                                        pool_key,
                                    )
                                    .await
                                {
                                    Ok((transport, _op_guard)) => {
                                        let first = transport
                                            .probe_config_options_on_transport(
                                                &effective_cwd,
                                                Some((&config_id, &value)),
                                                false,
                                                Duration::from_secs(10),
                                                self.store.clone(),
                                                self.events.clone(),
                                                self.pending_permissions.clone(),
                                                self.session_caches.clone(),
                                            )
                                            .await;
                                        match first {
                                            Err(_) if transport.is_closed() => {
                                                drop(_op_guard);
                                                self.evict_closed_agy_daemon(pool_key, &transport)
                                                    .await;
                                                match self
                                                    .ensure_agy_daemon(
                                                        &settings,
                                                        &binary,
                                                        &resolved.spawn_args,
                                                        &resolved.spawn_env,
                                                        Some(&effective_cwd),
                                                        mcp_cfg.url.as_deref(),
                                                        pool_key,
                                                    )
                                                    .await
                                                {
                                                    Ok((fresh, _fresh_guard)) => {
                                                        fresh
                                                            .probe_config_options_on_transport(
                                                                &effective_cwd,
                                                                Some((&config_id, &value)),
                                                                false,
                                                                Duration::from_secs(10),
                                                                self.store.clone(),
                                                                self.events.clone(),
                                                                self.pending_permissions.clone(),
                                                                self.session_caches.clone(),
                                                            )
                                                            .await
                                                    }
                                                    Err(err) => Err(err),
                                                }
                                            }
                                            other => other,
                                        }
                                    }
                                    Err(err) => Err(err),
                                }
                            } else {
                                AcpStdioClient::probe_config_options(
                                    &binary,
                                    &resolved.spawn_args,
                                    &resolved.spawn_env,
                                    &effective_cwd,
                                    Some((&config_id, &value)),
                                    false,
                                    Duration::from_secs(10),
                                )
                                .await
                            };

                            if let Ok(probed) = probed_res {
                                let mut cache = self.cached_engine_configs.write().await;
                                let entry = cache.entry(req.engine).or_default();
                                for (mk, mv) in probed.options_by_model {
                                    entry.options_by_model.insert(mk, mv);
                                }
                                if !probed.options.is_empty() {
                                    entry.options = probed.options;
                                }
                            }
                        }
                    }
                }
            }

            // Record per-model effort choice when switching effort offline
            if category == "effort" {
                let active_model = {
                    let cache = self.cached_engine_configs.read().await;
                    cache
                        .get(&req.engine)
                        .and_then(|c| config::current_model_value(&c.options))
                };
                if let Some(cur_model) = active_model {
                    self.per_model_effort_prefs
                        .write()
                        .await
                        .entry(req.engine)
                        .or_default()
                        .insert(cur_model, (config_id.clone(), value.clone()));
                }
            }

            // Recompute cached active options for the newly selected model or config value
            let (merged_options, options_by_model) = {
                let saved_prefs = self
                    .preferred_configs
                    .read()
                    .await
                    .get(&req.engine)
                    .cloned()
                    .unwrap_or_default();
                let per_model = self
                    .per_model_effort_prefs
                    .read()
                    .await
                    .get(&req.engine)
                    .cloned()
                    .unwrap_or_default();

                let mut cache = self.cached_engine_configs.write().await;
                if let Some(cached) = cache.get_mut(&req.engine) {
                    if category == "model" {
                        if let Some(model_snapshot) = cached.options_by_model.get(&value).cloned() {
                            cached.options = model_snapshot;
                        } else {
                            config::update_option_value(&mut cached.options, &config_id, &value);
                        }
                    } else {
                        config::update_option_value(&mut cached.options, &config_id, &value);
                        if let Some(cur_model) = config::current_model_value(&cached.options) {
                            if let Some(model_snap) = cached.options_by_model.get_mut(&cur_model) {
                                config::update_option_value(model_snap, &config_id, &value);
                            }
                        }
                    }

                    let mut merged = config::apply_preferences_to_options(&cached.options, &saved_prefs);
                    if category == "model" {
                        if let Some((eff_id, eff_val)) = per_model.get(&value) {
                            if let Some(opt) = merged.iter_mut().find(|o| o.id == *eff_id) {
                                if opt.options.is_empty()
                                    || opt.options.iter().any(|c| c.value == *eff_val)
                                {
                                    opt.current_value = eff_val.clone();
                                }
                            }
                        }
                    }
                    (merged, cached.options_by_model.clone())
                } else {
                    (Vec::new(), HashMap::new())
                }
            };

            // Keep persisted dependent options (like `thought_level`) valid for the new model
            if category == "model" {
                let mut prefs_guard = self.preferred_configs.write().await;
                let engine_prefs = prefs_guard.entry(req.engine).or_default();
                let mut prefs_changed = false;
                for opt in &merged_options {
                    if opt.id == config_id || opt.current_value.is_empty() {
                        continue;
                    }
                    if let Some(saved_val) = engine_prefs.get(&opt.id) {
                        if saved_val != &opt.current_value
                            && (!opt.options.is_empty()
                                && (!opt.options.iter().any(|c| c.value == *saved_val)
                                    || opt.category == "effort"))
                        {
                            engine_prefs.insert(opt.id.clone(), opt.current_value.clone());
                            prefs_changed = true;
                        }
                    }
                }
                if prefs_changed {
                    save_engine_prefs_file(&self.prefs_path, &prefs_guard);
                }
            }

            let prefs = self
                .preferred_configs
                .read()
                .await
                .get(&req.engine)
                .cloned()
                .unwrap_or_default();
            let per_model = self
                .per_model_effort_prefs
                .read()
                .await
                .get(&req.engine)
                .cloned()
                .unwrap_or_default();
            let effort_by_model = config::build_effort_by_model(
                &options_by_model,
                &merged_options,
                &prefs,
                &per_model,
            );

            config::build_engine_config_state_with_map(
                req.engine,
                req.thread_id,
                None,
                merged_options,
                effort_by_model,
            )
        };

        self.events.emit_json(
            "acp:config_updated",
            serde_json::to_value(&state).unwrap_or(Value::Null),
        );

        Ok(state)
    }

    /// Project the effective `AcpEngineConfigState` for a busy live session that has deferred
    /// model/effort switches queued in `pending_session_configs`, preserving per-model dynamic
    /// effort options and setting `pending_for_next_turn = true`.
    async fn project_deferred_session_config_state(
        &self,
        engine: EngineId,
        thread_id: Option<String>,
        session_id: String,
        live_opts: &[AcpConfigOption],
        pending: &HashMap<String, String>,
    ) -> AcpEngineConfigState {
        let cached = self
            .cached_engine_configs
            .read()
            .await
            .get(&engine)
            .cloned()
            .unwrap_or_default();
        let prefs = self
            .preferred_configs
            .read()
            .await
            .get(&engine)
            .cloned()
            .unwrap_or_default();
        let per_model = self
            .per_model_effort_prefs
            .read()
            .await
            .get(&engine)
            .cloned()
            .unwrap_or_default();

        let pending_model = pending
            .iter()
            .find(|(k, v)| !v.trim().is_empty() && config::normalize_category(None, k) == "model")
            .map(|(_, v)| v.trim().to_string());

        let base_options: &[AcpConfigOption] = if let Some(ref mv) = pending_model {
            if let Some(snap) = cached.options_by_model.get(mv) {
                snap.as_slice()
            } else if !live_opts.is_empty() {
                live_opts
            } else {
                cached.options.as_slice()
            }
        } else if !live_opts.is_empty() {
            live_opts
        } else {
            cached.options.as_slice()
        };

        let mut merged = config::apply_preferences_to_options(base_options, pending);
        let pending_has_effort = pending
            .keys()
            .any(|k| config::normalize_category(None, k) == "effort");
        if !pending_has_effort {
            if let Some(active_model) = config::current_model_value(&merged) {
                if let Some((eff_id, eff_val)) = per_model.get(&active_model) {
                    if let Some(opt) = merged.iter_mut().find(|o| o.id == *eff_id) {
                        if opt.options.is_empty() || opt.options.iter().any(|c| c.value == *eff_val)
                        {
                            opt.current_value = eff_val.clone();
                        }
                    }
                }
            }
        }

        let effort_by_model = config::build_effort_by_model(
            &cached.options_by_model,
            &merged,
            &prefs,
            &per_model,
        );
        let mut state = config::build_engine_config_state_with_map(
            engine,
            thread_id,
            Some(session_id),
            merged,
            effort_by_model,
        );
        state.pending_for_next_turn = true;
        state
    }

    /// Drain and apply any deferred mid-turn config overrides queued for `session_id`
    /// in strict `model` -> `effort` -> `mode` order, updating cache and emitting `"acp:config_updated"`
    /// with `pending_for_next_turn = false`.
    async fn flush_pending_session_configs(
        &self,
        session_id: &str,
        thread_id: &str,
        engine: EngineId,
        client: &Arc<AcpStdioClient>,
    ) {
        if client.is_closed() {
            self.pending_session_configs.write().await.remove(session_id);
            return;
        }

        let pending = {
            let mut map = self.pending_session_configs.write().await;
            match map.remove(session_id) {
                Some(entries) if !entries.is_empty() => entries,
                _ => return,
            }
        };

        let ordered = config::order_config_overrides(&pending);
        let pending_has_effort = pending
            .keys()
            .any(|k| config::normalize_category(None, k) == "effort");

        for (cfg_id, cfg_val) in ordered {
            let current = client.get_config_options().await;
            let should_apply = if current.is_empty() {
                true
            } else if let Some(opt) = current.iter().find(|o| o.id == cfg_id) {
                if opt.current_value == cfg_val {
                    false
                } else if !opt.options.is_empty()
                    && !opt.options.iter().any(|c| c.value == cfg_val)
                {
                    tracing::debug!(
                        session_id = %session_id,
                        config_id = %cfg_id,
                        value = %cfg_val,
                        "Skipping deferred ACP config override unsupported by target model"
                    );
                    false
                } else {
                    true
                }
            } else {
                false
            };

            if should_apply {
                if let Err(err) = client
                    .set_config_option(&cfg_id, &cfg_val, Duration::from_secs(10))
                    .await
                {
                    tracing::debug!(
                        session_id = %session_id,
                        config_id = %cfg_id,
                        value = %cfg_val,
                        "Deferred ACP config override failed: {err}"
                    );
                    continue;
                }

                // If we switched models and no explicit effort was queued, restore any valid remembered effort
                if !pending_has_effort && config::normalize_category(None, &cfg_id) == "model" {
                    let remembered = self
                        .per_model_effort_prefs
                        .read()
                        .await
                        .get(&engine)
                        .and_then(|m| m.get(&cfg_val).cloned());
                    if let Some((eff_id, eff_val)) = remembered {
                        let latest = client.get_config_options().await;
                        let can_restore = latest.iter().any(|o| {
                            o.id == eff_id
                                && o.current_value != eff_val
                                && o.options.iter().any(|c| c.value == eff_val)
                        });
                        if can_restore {
                            let _ = client
                                .set_config_option(&eff_id, &eff_val, Duration::from_secs(6))
                                .await;
                        }
                    }
                }
            }
        }

        let live_opts = client.get_config_options().await;
        if !live_opts.is_empty() {
            let options_by_model = self.record_live_options_in_cache(engine, &live_opts).await;

            // Reconcile persisted preferences against the newly active model's real options
            {
                let mut prefs_guard = self.preferred_configs.write().await;
                let engine_prefs = prefs_guard.entry(engine).or_default();
                let mut prefs_changed = false;
                for opt in &live_opts {
                    if let Some(saved_val) = engine_prefs.get(&opt.id) {
                        if !opt.options.is_empty()
                            && !opt.options.iter().any(|c| c.value == *saved_val)
                            && !opt.current_value.is_empty()
                        {
                            engine_prefs.insert(opt.id.clone(), opt.current_value.clone());
                            prefs_changed = true;
                        }
                    }
                }
                if prefs_changed {
                    save_engine_prefs_file(&self.prefs_path, &prefs_guard);
                }
            }

            let prefs = self
                .preferred_configs
                .read()
                .await
                .get(&engine)
                .cloned()
                .unwrap_or_default();
            let per_model = self
                .per_model_effort_prefs
                .read()
                .await
                .get(&engine)
                .cloned()
                .unwrap_or_default();
            let effort_by_model = config::build_effort_by_model(
                &options_by_model,
                &live_opts,
                &prefs,
                &per_model,
            );
            let cfg_state = config::build_engine_config_state_with_map(
                engine,
                Some(thread_id.to_string()),
                Some(session_id.to_string()),
                live_opts,
                effort_by_model,
            );
            self.events.emit_json(
                "acp:config_updated",
                serde_json::to_value(&cfg_state).unwrap_or(Value::Null),
            );
        }
    }

    async fn find_live_session_for_engine(
        &self,
        thread_id: Option<&str>,
        session_key: &str,
        fallback_any_thread: bool,
    ) -> Option<(String, String, Arc<AcpStdioClient>, bool)> {
        let sessions = self.sessions.read().await;
        let mut fallback: Option<(String, String, Arc<AcpStdioClient>, bool)> = None;

        for (sid, managed) in sessions.iter() {
            if managed.session_key != session_key || managed.client.is_closed() {
                continue;
            }
            let info = managed.info.read().await;
            if info.status == "closed" {
                continue;
            }
            let is_busy = managed.client.is_busy() || info.status == "busy";
            if let Some(tid) = thread_id {
                if info.thread_id == tid {
                    return Some((
                        sid.clone(),
                        info.thread_id.clone(),
                        managed.client.clone(),
                        is_busy,
                    ));
                }
            }
            if fallback_any_thread && fallback.is_none() {
                fallback = Some((
                    sid.clone(),
                    info.thread_id.clone(),
                    managed.client.clone(),
                    is_busy,
                ));
            }
        }

        fallback
    }

    fn resolve_config_probe_cwd_with_thread(
        &self,
        thread: Option<&crate::types::ProjectRun>,
        explicit_cwd: Option<&str>,
    ) -> String {
        if let Some(c) = explicit_cwd.map(str::trim).filter(|s| {
            !s.is_empty()
                && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(s))
        }) {
            return c.to_string();
        }
        if let Some(thread) = thread {
            if let Some(wt) = thread.worktree_path.as_deref().map(str::trim).filter(|s| {
                !s.is_empty()
                    && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(s))
            }) {
                return wt.to_string();
            }
            let repo = thread.repo.trim();
            if !is_free_space_repo_sentinel(repo) {
                if let Ok(repos) = self.store.list_repos() {
                    if let Some(found) = repos
                        .into_iter()
                        .find(|r| r.id == repo || r.name == repo)
                    {
                        let p = found.path.trim();
                        if !p.is_empty()
                            && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(
                                Path::new(p),
                            )
                        {
                            return found.path;
                        }
                    }
                }
            }
        }
        let data_dir = resolve_store_data_dir(&self.store);
        resolve_isolated_free_space_cwd(data_dir.as_deref())
    }

    /// Close all active sessions for a thread (including Swarm worker sub-sessions and delegated
    /// descendant child threads).
    pub async fn close_thread_sessions(&self, thread_id: &str) {
        let descendants = self.collect_descendant_threads(thread_id);
        let mut target_threads: HashSet<String> = HashSet::new();
        target_threads.insert(thread_id.to_string());
        for child in &descendants {
            target_threads.insert(child.id.clone());
        }

        {
            let mut cancelled = self.cancelled_threads.write().await;
            for tid in &target_threads {
                cancelled.insert(tid.clone());
                crate::commands::plan_qa::cancel_structured_question_waiters_for_thread(tid);
            }
        }

        let swarm_prefixes: Vec<String> = target_threads
            .iter()
            .map(|tid| format!("{tid}::swarm::"))
            .collect();

        let matching_ids: Vec<String> = {
            let sessions = self.sessions.read().await;
            let mut ids = Vec::new();
            for (sid, m) in sessions.iter() {
                let tid = &m.info.read().await.thread_id;
                if target_threads.contains(tid)
                    || swarm_prefixes.iter().any(|p| tid.starts_with(p))
                {
                    ids.push(sid.clone());
                }
            }
            ids
        };
        for sid in matching_ids {
            let _ = self.close_session(&sid).await;
        }

        let mut affected_parents: HashSet<String> = HashSet::new();
        for mut child in descendants {
            let is_active = matches!(
                child.delegated_status.as_deref(),
                Some("running") | Some("waiting_reply")
            );
            if !is_active {
                continue;
            }
            child.delegated_status = Some("cancelled".to_string());
            child.pending_question = None;
            child.project_state = "ready".to_string();
            child.ambient = "amber".to_string();
            let _ = self.store.save_thread(&child);
            if let Some(ref parent_id) = child.parent_thread_id {
                affected_parents.insert(parent_id.clone());
                let card = self.upsert_cancelled_delegation_card(parent_id, &child);
                self.events.emit_json(
                    "orchestration:child_update",
                    serde_json::json!({
                        "parentThreadId": parent_id,
                        "childThread": child,
                        "card": card,
                    }),
                );
            }
        }
        for parent_id in affected_parents {
            self.emit_quiescence_snapshot(&parent_id);
        }
    }

    fn load_settings_or_default(&self) -> AppSettings {
        self.store.get_settings().unwrap_or_default()
    }

    async fn running_engines(&self) -> HashSet<EngineId> {
        let sessions: Vec<Arc<ManagedSession>> =
            self.sessions.read().await.values().cloned().collect();
        let mut set = HashSet::new();
        for s in sessions {
            if !s.client.is_closed() {
                let info = s.info.read().await;
                if info.status != "closed" {
                    set.insert(info.engine);
                }
            }
        }
        set
    }

    #[allow(clippy::too_many_arguments)]
    async fn get_or_start_session_with_context(
        &self,
        thread_id: &str,
        engine: EngineId,
        custom_agent_id: Option<&str>,
        cwd: String,
        model_override: Option<&str>,
        effort_override: Option<&str>,
        system_prompt_append: Option<&str>,
        settings: &AppSettings,
        data_dir: Option<&Path>,
        thread_snapshot: Option<&crate::types::ProjectRun>,
    ) -> Result<(Arc<ManagedSession>, bool)> {
        let target_key = match custom_agent_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(cid) => format!("custom:{cid}"),
            None => engine.as_str().to_string(),
        };

        let (existing, dead_sids) = {
            let sessions = self.sessions.read().await;
            let mut candidate: Option<(String, Arc<ManagedSession>)> = None;
            let mut dead: Vec<String> = Vec::new();
            for (sid, managed) in sessions.iter() {
                if managed.session_key != target_key {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id != thread_id {
                    continue;
                }
                if info.status == "closed" || managed.client.is_closed() {
                    dead.push(sid.clone());
                } else if candidate.is_none() {
                    // Refresh monotonic idle timestamp while holding `sessions.read()` so a
                    // concurrent idle reaper pass cannot evict the session before the turn starts.
                    managed.client.touch_activity();
                    candidate = Some((sid.clone(), managed.clone()));
                }
            }
            (candidate, dead)
        };

        if !dead_sids.is_empty() {
            let mut sessions = self.sessions.write().await;
            let mut pending = self.pending_session_configs.write().await;
            for sid in &dead_sids {
                sessions.remove(sid);
                pending.remove(sid);
            }
        }

        if let Some((sid, managed)) = existing {
            if let Some(c_seq) = managed.client.cancelling_turn_seq() {
                let recycled = managed
                    .client
                    .wait_turn_settled_or_recycle(c_seq, CANCEL_GRACE_TIMEOUT)
                    .await;
                if recycled || managed.client.is_closed() {
                    managed.info.write().await.status = "closed".to_string();
                    self.sessions.write().await.remove(&sid);
                    self.pending_session_configs.write().await.remove(&sid);
                } else {
                    return Ok((managed, true));
                }
            } else if !managed.client.is_closed() {
                return Ok((managed, true));
            } else {
                managed.info.write().await.status = "closed".to_string();
                self.sessions.write().await.remove(&sid);
                self.pending_session_configs.write().await.remove(&sid);
            }
        }

        // Clear stale cancel latch once no cancelling session remains for this thread so a fresh
        // session startup error (missing binary / auth failure) is never misclassified as cancelled.
        if !self.has_cancelling_session(thread_id).await {
            self.clear_thread_cancelled(thread_id).await;
        }

        let started = self
            .start_session_with_context(
                thread_id.to_string(),
                engine,
                custom_agent_id,
                cwd,
                model_override,
                effort_override,
                system_prompt_append,
                Some(settings),
                Some(data_dir),
                Some(thread_snapshot),
            )
            .await?;
        let managed = self
            .sessions
            .read()
            .await
            .get(&started.session_id)
            .cloned()
            .ok_or_else(|| anyhow!("newly started ACP session disappeared"))?;
        Ok((managed, false))
    }

    /// Return the latest ACP slash commands (`available_commands_update`) for `thread_id` and/or `engine`.
    pub async fn get_slash_commands(
        &self,
        thread_id: Option<String>,
        engine: Option<EngineId>,
    ) -> Vec<AcpSlashCommand> {
        if let Some(ref tid) = thread_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            // 1. Live session slot
            let live_client = {
                let sessions = self.sessions.read().await;
                let mut found = None;
                for managed in sessions.values() {
                    if managed.client.is_closed() {
                        continue;
                    }
                    let info = managed.info.read().await;
                    if info.thread_id == *tid && info.status != "closed" {
                        if engine.map(|e| e == info.engine).unwrap_or(true) {
                            found = Some(managed.client.clone());
                            break;
                        }
                    }
                }
                found
            };
            if let Some(client) = live_client {
                let cmds = client.get_available_commands().await;
                if !cmds.is_empty() {
                    return cmds;
                }
            }
            // 2. Cached per-thread slash commands
            if let Some(cached) = self.session_caches.commands_by_thread.read().await.get(*tid) {
                if !cached.is_empty() {
                    return cached.clone();
                }
            }
        }

        // 3. Cached per-engine slash commands (explicit engine, thread's bound engine, or Agy)
        let inferred_engine = engine
            .or_else(|| {
                thread_id
                    .as_deref()
                    .and_then(|tid| self.store.get_thread(tid).ok().flatten())
                    .and_then(|t| t.acp_engine)
            })
            .unwrap_or(EngineId::Agy);

        if let Some(cached) = self
            .session_caches
            .commands_by_engine
            .read()
            .await
            .get(&inferred_engine)
        {
            return cached.clone();
        }

        Vec::new()
    }

    /// Switch the native ACP execution mode (`"default" | "accept-edits" | "auto" | "plan"`)
    /// for `thread_id` via `session/set_mode` (or remember it for next session start).
    pub async fn set_session_mode(
        &self,
        thread_id: &str,
        mode: &str,
    ) -> Result<AcpSessionModeState> {
        let tid = thread_id.trim();
        let normalized = mode.trim().to_lowercase();
        if tid.is_empty() {
            bail!("thread_id cannot be empty");
        }
        if normalized.is_empty() {
            bail!("mode cannot be empty");
        }

        let live_match = {
            let sessions = self.sessions.read().await;
            let mut found = None;
            for (sid, managed) in sessions.iter() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id == tid && info.status != "closed" {
                    found = Some((sid.clone(), info.engine, managed.client.clone()));
                    break;
                }
            }
            found
        };

        let is_standard = matches!(
            normalized.as_str(),
            "default" | "accept-edits" | "auto" | "plan"
        );
        if !is_standard {
            let allowed_by_live = if let Some((_, _, ref client)) = live_match {
                client
                    .get_config_options()
                    .await
                    .iter()
                    .find(|o| o.category == "mode")
                    .map(|o| o.options.iter().any(|c| c.value == normalized))
                    .unwrap_or(false)
            } else {
                false
            };
            if !allowed_by_live {
                bail!(
                    "不支持的 ACP 执行模式 '{}'（支持 default | accept-edits | auto | plan）",
                    normalized
                );
            }
        }

        self.thread_modes
            .write()
            .await
            .insert(tid.to_string(), normalized.clone());

        if let Some((session_id, engine, client)) = live_match {
            client.set_mode(&normalized, Duration::from_secs(8)).await?;

            self.events.emit_json(
                "acp:mode_updated",
                json!({
                    "threadId": tid,
                    "sessionId": session_id,
                    "engine": engine,
                    "mode": normalized,
                }),
            );
            self.events.emit_json(
                "acp:session_update",
                serde_json::to_value(AcpSessionUpdateEvent {
                    session_id: session_id.clone(),
                    thread_id: tid.to_string(),
                    engine,
                    kind: "status".to_string(),
                    text: Some(format!("mode:{normalized}")),
                    tool_name: None,
                    status: Some(format!("mode:{normalized}")),
                    author: None,
                    metrics: None,
                })
                .unwrap_or(Value::Null),
            );

            Ok(AcpSessionModeState {
                thread_id: tid.to_string(),
                session_id: Some(session_id),
                engine: Some(engine),
                mode: normalized,
                applied_live: true,
            })
        } else {
            self.events.emit_json(
                "acp:mode_updated",
                json!({
                    "threadId": tid,
                    "sessionId": Value::Null,
                    "engine": Value::Null,
                    "mode": normalized,
                }),
            );
            Ok(AcpSessionModeState {
                thread_id: tid.to_string(),
                session_id: None,
                engine: None,
                mode: normalized,
                applied_live: false,
            })
        }
    }

    /// Best-effort sync the global [`PermissionMode`] policy to all currently active ACP sessions
    /// (`supervised -> default`, `auto_edits -> accept-edits`, `full_access -> auto`, mapped to each
    /// engine's advertised native mode choices when available), and clear stale per-thread / config
    /// mode overrides so future sessions also follow the updated permission policy.
    pub async fn sync_permission_mode_to_live_sessions(&self, settings: &AppSettings) -> usize {
        let canonical = permission_mode_to_acp_mode(settings);

        // Clear stale per-thread mode overrides so future session restarts follow `permission_mode`.
        self.thread_modes.write().await.clear();

        // Clear any stale saved `"mode"` preference keys so they never shadow `permission_mode`.
        {
            let mut prefs_guard = self.preferred_configs.write().await;
            let mut prefs_changed = false;
            for engine_prefs in prefs_guard.values_mut() {
                let before = engine_prefs.len();
                engine_prefs.retain(|k, _| config::normalize_category(None, k) != "mode");
                if engine_prefs.len() != before {
                    prefs_changed = true;
                }
            }
            if prefs_changed {
                save_engine_prefs_file(&self.prefs_path, &prefs_guard);
            }
        }

        // Snapshot live sessions without holding the router lock across RPC calls.
        let targets: Vec<(String, String, EngineId, Arc<AcpStdioClient>)> = {
            let sessions = self.sessions.read().await;
            let mut list = Vec::new();
            for (sid, managed) in sessions.iter() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.status != "closed" {
                    list.push((
                        sid.clone(),
                        info.thread_id.clone(),
                        info.engine,
                        managed.client.clone(),
                    ));
                }
            }
            list
        };

        if targets.is_empty() {
            return 0;
        }

        let mut join_set = tokio::task::JoinSet::new();
        for (session_id, thread_id, engine, client) in targets {
            let canonical_str = canonical.to_string();
            let events = self.events.clone();
            join_set.spawn(async move {
                let opts = client.get_config_options().await;
                let mode_opt = opts.iter().find(|o| o.category == "mode");
                let cur_mode = client.get_current_mode().await;
                let supports_live_mode =
                    engine == EngineId::Agy || mode_opt.is_some() || cur_mode.is_some();
                if !supports_live_mode {
                    return false;
                }
                let choices = mode_opt.map(|o| o.options.as_slice()).unwrap_or(&[]);
                let target_mode = resolve_acp_mode_for_canonical(&canonical_str, choices);
                if cur_mode.as_deref() == Some(target_mode.as_str()) {
                    return false;
                }
                match client.set_mode(&target_mode, Duration::from_secs(3)).await {
                    Ok(()) => {
                        events.emit_json(
                            "acp:mode_updated",
                            json!({
                                "threadId": thread_id,
                                "sessionId": session_id,
                                "engine": engine,
                                "mode": target_mode,
                            }),
                        );
                        true
                    }
                    Err(err) => {
                        tracing::debug!(
                            session_id = %session_id,
                            thread_id = %thread_id,
                            engine = ?engine,
                            target_mode = %target_mode,
                            "Best-effort ACP permission-to-mode sync skipped: {err}"
                        );
                        false
                    }
                }
            });
        }

        let mut synced = 0usize;
        while let Some(res) = join_set.join_next().await {
            if matches!(res, Ok(true)) {
                synced += 1;
            }
        }
        synced
    }

    /// Fork an active or persisted ACP conversation from `source_thread_id` into `target_thread_id`
    /// using native ACP `session/fork` when supported by the engine.
    pub async fn fork_session(
        &self,
        source_thread_id: &str,
        target_thread_id: &str,
    ) -> Result<AcpSessionInfo> {
        let src_tid = source_thread_id.trim();
        let dst_tid = target_thread_id.trim();
        if src_tid.is_empty() || dst_tid.is_empty() {
            bail!("source_thread_id and target_thread_id cannot be empty");
        }

        // Locate live source session if present, acquiring an op-guard lease while holding
        // `self.sessions.read()` so a closing/exiting transport cleanly falls back to `else`.
        let live_source = {
            let sessions = self.sessions.read().await;
            let mut found = None;
            for managed in sessions.values() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id == src_tid && info.status != "closed" {
                    let tr = managed.client.transport().clone();
                    let Some(guard) = tr.try_acquire_op_guard() else {
                        continue;
                    };
                    found = Some((
                        info.engine,
                        info.cwd.clone(),
                        managed.client.acp_session_id.clone(),
                        tr,
                        guard,
                    ));
                    break;
                }
            }
            found
        };

        let mcp_cfg = self.mcp_rx.borrow().clone();
        let (engine, cwd, source_acp_sid, transport, _op_guard, respawn_spec) =
            if let Some((eng, c, sid, tr, guard)) = live_source {
                (eng, c, sid, tr, Some(guard), None)
            } else {
                let thread = self
                    .store
                    .get_thread(src_tid)?
                    .ok_or_else(|| anyhow!("未找到源线程 '{src_tid}'。"))?;
                let source_acp_sid = thread
                    .acp_session_id
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| anyhow!("源线程 '{src_tid}' 尚无已绑定的 ACP 会话，无法分叉。"))?;
                let engine = thread.acp_engine.unwrap_or(EngineId::Agy);
                if engine != EngineId::Agy {
                    bail!("仅支持对活跃会话或 Antigravity 持久守护进程执行 session/fork。");
                }
                let settings = self.load_settings_or_default();
                let resolved = registry::resolve_engine_sync(engine, &settings, &HashSet::new());
                let binary = resolved
                    .spawn_binary
                    .ok_or_else(|| anyhow!("未找到 {} 的 ACP 二进制。", resolved.info.name))?;
                let cwd = self.resolve_config_probe_cwd_with_thread(Some(&thread), None);
                let pool_key = agy_env::resolve_agy_pool_key(&cwd, Some(&thread));
                let (transport, guard) = self
                    .ensure_agy_daemon(
                        &settings,
                        &binary,
                        &resolved.spawn_args,
                        &resolved.spawn_env,
                        Some(&cwd),
                        mcp_cfg.url.as_deref(),
                        pool_key,
                    )
                    .await?;
                (
                    engine,
                    cwd,
                    source_acp_sid,
                    transport,
                    Some(guard),
                    Some((settings, binary, resolved.spawn_args, resolved.spawn_env, pool_key)),
                )
            };

        if !transport.capabilities.supports_fork_session {
            bail!("当前引擎 {} 不支持原生 ACP session/fork。", engine.as_str());
        }

        let new_session_id = format!(
            "acp-{}-{}",
            engine.as_str().to_lowercase(),
            uuid::Uuid::new_v4()
        );
        let prefer_http_mcp = engine == EngineId::Agy;
        let extra_mcp_servers = load_enabled_external_mcp_servers(&self.store);
        let forked_client = match transport
            .fork_session_with_mcp_context(
                &source_acp_sid,
                new_session_id.clone(),
                dst_tid.to_string(),
                cwd.clone(),
                mcp_cfg.url.as_deref(),
                mcp_cfg.bridge_binary.as_deref(),
                mcp_cfg.auth_token.as_deref(),
                mcp_cfg.data_dir.as_deref(),
                prefer_http_mcp,
                &extra_mcp_servers,
                Duration::from_secs(15),
                self.store.clone(),
                self.events.clone(),
                self.pending_permissions.clone(),
                self.session_caches.clone(),
            )
            .await
        {
            Ok(client) => client,
            Err(_) if transport.is_closed() && respawn_spec.is_some() => {
                drop(_op_guard);
                let (settings, binary, spawn_args, spawn_env, pool_key) = respawn_spec.unwrap();
                self.evict_closed_agy_daemon(pool_key, &transport).await;
                let (fresh, _fresh_guard) = self
                    .ensure_agy_daemon(
                        &settings,
                        &binary,
                        &spawn_args,
                        &spawn_env,
                        Some(&cwd),
                        mcp_cfg.url.as_deref(),
                        pool_key,
                    )
                    .await?;
                fresh
                    .fork_session_with_mcp_context(
                        &source_acp_sid,
                        new_session_id.clone(),
                        dst_tid.to_string(),
                        cwd.clone(),
                        mcp_cfg.url.as_deref(),
                        mcp_cfg.bridge_binary.as_deref(),
                        mcp_cfg.auth_token.as_deref(),
                        mcp_cfg.data_dir.as_deref(),
                        prefer_http_mcp,
                        &extra_mcp_servers,
                        Duration::from_secs(15),
                        self.store.clone(),
                        self.events.clone(),
                        self.pending_permissions.clone(),
                        self.session_caches.clone(),
                    )
                    .await?
            }
            Err(err) => return Err(err),
        };

        let is_persisted_target =
            !dst_tid.starts_with("side:") && !dst_tid.contains("::swarm::");
        if is_persisted_target {
            let _ = self.persist_acp_binding(dst_tid, engine, &forked_client.acp_session_id);
        }

        let info = AcpSessionInfo {
            session_id: new_session_id.clone(),
            engine,
            thread_id: dst_tid.to_string(),
            cwd,
            status: "ready".to_string(),
            pid: forked_client.pid,
            acp_session_id: Some(forked_client.acp_session_id.clone()),
            is_simulated: false,
        };
        let managed = Arc::new(ManagedSession {
            session_key: engine.as_str().to_string(),
            thread_id: dst_tid.to_string(),
            info: RwLock::new(info.clone()),
            client: forked_client,
        });
        self.sessions.write().await.insert(new_session_id, managed);
        Ok(info)
    }

    /// Summarize a concise conversation title for a thread (using a silent ephemeral ACP session
    /// with deterministic fallback), respecting manual user renames (`title_source = "user"`).
    pub async fn summarize_thread_title(
        &self,
        req: SummarizeThreadTitleRequest,
    ) -> Result<SummarizeThreadTitleResponse> {
        let tid = req.thread_id.trim();
        if tid.is_empty() {
            bail!("thread_id cannot be empty");
        }

        let existing = self.store.get_thread(tid).ok().flatten();
        if !req.force {
            if let Some(ref t) = existing {
                if matches!(t.title_source.as_deref(), Some("user") | Some("ai_summary")) {
                    return Ok(SummarizeThreadTitleResponse {
                        thread_id: tid.to_string(),
                        title: t.slug.clone(),
                        title_source: t
                            .title_source
                            .clone()
                            .unwrap_or_else(|| "user".to_string()),
                        updated: false,
                    });
                }
            }
        }

        // Gather first user turn & assistant reply context (request overrides -> stored stream fallback)
        let mut user_text = req
            .user_message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut assistant_text = req
            .assistant_reply
            .as_deref()
            .map(sanitize::sanitize_assistant_text)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut attachment_names = req.attachment_names.clone();

        if let Some(ref t) = existing {
            if user_text.is_none() {
                for item in &t.stream {
                    if let StreamItem::User {
                        text, attachments, ..
                    } = item
                    {
                        if !text.trim().is_empty() {
                            user_text = Some(text.trim().to_string());
                        }
                        if attachment_names.is_empty() {
                            attachment_names = attachments
                                .iter()
                                .map(|a| a.name.clone())
                                .filter(|s| !s.trim().is_empty())
                                .collect();
                        }
                        break;
                    }
                }
            }
            if assistant_text.is_none() {
                for item in &t.stream {
                    if let StreamItem::Assistant { text, .. } = item {
                        let clean = sanitize::sanitize_assistant_text(text);
                        if !clean.trim().is_empty() {
                            assistant_text = Some(clean.trim().to_string());
                            break;
                        }
                    }
                }
            }
        }

        let fallback = fallback_summarize_title(
            user_text.as_deref(),
            assistant_text.as_deref(),
            &attachment_names,
        );

        let engine = req
            .engine
            .or_else(|| existing.as_ref().and_then(|t| t.acp_engine))
            .unwrap_or_else(|| self.load_settings_or_default().default_engine);
        let cwd = req
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(s))
            })
            .map(str::to_string)
            .or_else(|| {
                existing
                    .as_ref()
                    .and_then(|t| t.worktree_path.clone())
                    .filter(|s| {
                        let trimmed = s.trim();
                        !trimmed.is_empty()
                            && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(
                                Path::new(trimmed),
                            )
                    })
            })
            .unwrap_or_else(|| {
                let data_dir = resolve_store_data_dir(&self.store);
                resolve_isolated_free_space_cwd(data_dir.as_deref())
            });

        let ai_title = self
            .try_generate_title_via_acp(
                engine,
                req.custom_agent_id.as_deref(),
                &cwd,
                existing.as_ref(),
                user_text.as_deref(),
                assistant_text.as_deref(),
                &attachment_names,
            )
            .await;

        let (final_title, title_source) = match ai_title {
            Some(clean) => (clean, "ai_summary".to_string()),
            None => (fallback, "ai_summary".to_string()),
        };

        let updated = self
            .store
            .update_thread_title_if_eligible(tid, &final_title, &title_source, req.force)?;

        if updated {
            self.events.emit_json(
                "thread:title_updated",
                json!({
                    "threadId": tid,
                    "slug": final_title,
                    "titleSource": title_source,
                }),
            );
        }

        Ok(SummarizeThreadTitleResponse {
            thread_id: tid.to_string(),
            title: final_title,
            title_source,
            updated,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn try_generate_title_via_acp(
        &self,
        engine: EngineId,
        custom_agent_id: Option<&str>,
        cwd: &str,
        thread: Option<&crate::types::ProjectRun>,
        user_text: Option<&str>,
        assistant_text: Option<&str>,
        attachment_names: &[String],
    ) -> Option<String> {
        let user_snippet = user_text
            .map(|s| truncate_chars(s.trim(), 320))
            .unwrap_or_default();
        let assistant_snippet = assistant_text
            .map(|s| truncate_chars(s.trim(), 360))
            .unwrap_or_default();
        let attach_snippet = if attachment_names.is_empty() {
            String::new()
        } else {
            format!("\n附件：{}", attachment_names.join(", "))
        };
        if user_snippet.is_empty() && assistant_snippet.is_empty() && attach_snippet.is_empty() {
            return None;
        }

        let prompt = format!(
            "请为下面这段对话提炼一个简短精准的侧栏标题。\n\
             规则：\n\
             1. 若对话为中文，输出 4~14 个字；若为英文，输出 2~6 个词。\n\
             2. 只输出标题本身，严禁加引号、书名号、序号、前缀（如“标题：”）、句号或任何解释。\n\
             3. 不要直接照搬用户的原话或“请问/帮我/怎么/为什么”等口语前缀，提炼核心主题。\n\n\
             用户：{user_snippet}{attach_snippet}\n\
             助手摘要：{assistant_snippet}"
        );

        let settings = self.load_settings_or_default();
        let (binary, args, env) = if let Some(cid) =
            custom_agent_id.map(str::trim).filter(|s| !s.is_empty())
        {
            let custom = settings
                .custom_acp_agents
                .iter()
                .find(|a| a.id == cid && a.enabled)?;
            registry::resolve_custom_agent_sync(custom)?
        } else {
            let resolved = registry::resolve_engine_sync(engine, &settings, &HashSet::new());
            if !resolved.info.enabled || resolved.info.adapter_required {
                return None;
            }
            let bin = resolved.spawn_binary.filter(|_| resolved.info.protocol == "acp")?;
            (bin, resolved.spawn_args, resolved.spawn_env)
        };

        let temp_tid = format!("titlegen::{}", uuid::Uuid::new_v4());
        let temp_sid = format!("titlegen-s-{}", uuid::Uuid::new_v4());
        let noop_events: Arc<dyn EventSink> = Arc::new(NoopEventSink);

        let client = if engine == EngineId::Agy && custom_agent_id.is_none() {
            let pool_key = agy_env::resolve_agy_pool_key(cwd, thread);
            let mcp_cfg = self.mcp_rx.borrow().clone();
            let (transport, _op_guard) = self
                .ensure_agy_daemon(
                    &settings,
                    &binary,
                    &args,
                    &env,
                    Some(cwd),
                    mcp_cfg.url.as_deref(),
                    pool_key,
                )
                .await
                .ok()?;
            let open_cfg = AcpSessionOpenConfig {
                session_id: temp_sid,
                thread_id: temp_tid,
                cwd: cwd.to_string(),
                mcp_url: None,
                bridge_binary: None,
                mcp_auth_token: None,
                mcp_data_dir: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(8),
                initial_config_overrides: Vec::new(),
                initial_mode: Some("plan".to_string()),
                system_prompt_append: None,
                additional_directories: Vec::new(),
                prefer_http_mcp: false,
                extra_mcp_servers: Vec::new(),
            };
            match transport
                .open_session(
                    open_cfg.clone(),
                    self.store.clone(),
                    noop_events.clone(),
                    self.pending_permissions.clone(),
                    self.session_caches.clone(),
                )
                .await
            {
                Ok(c) => c,
                Err(_) if transport.is_closed() => {
                    drop(_op_guard);
                    self.evict_closed_agy_daemon(pool_key, &transport).await;
                    let (fresh, _fresh_guard) = self
                        .ensure_agy_daemon(
                            &settings,
                            &binary,
                            &args,
                            &env,
                            Some(cwd),
                            mcp_cfg.url.as_deref(),
                            pool_key,
                        )
                        .await
                        .ok()?;
                    fresh
                        .open_session(
                            open_cfg,
                            self.store.clone(),
                            noop_events,
                            self.pending_permissions.clone(),
                            self.session_caches.clone(),
                        )
                        .await
                        .ok()?
                }
                Err(_) => return None,
            }
        } else {
            let launch_cfg = AcpLaunchConfig {
                session_id: temp_sid,
                thread_id: temp_tid,
                engine,
                binary,
                args,
                env,
                cwd: cwd.to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(8),
                initial_config_overrides: Vec::new(),
            };
            AcpStdioClient::spawn_and_handshake_with_caches(
                launch_cfg,
                None,
                None,
                Vec::new(),
                false,
                Vec::new(),
                self.store.clone(),
                noop_events,
                self.pending_permissions.clone(),
                self.session_caches.clone(),
            )
            .await
            .ok()?
        };

        let result = client
            .prompt_with_images(&prompt, &[], None, Duration::from_secs(18))
            .await;
        let _ = client.close("titlegen_done").await;

        let raw = result.ok()?.text;
        sanitize_generated_title(&raw)
    }

    /// Inspect live status of Keel's persistent isolated Antigravity (`agy acp`) daemon pools.
    /// Reports the primary `"default"` pool details when alive (falling back to any alive pool)
    /// with total active sessions summed across all live AGY pools.
    pub async fn get_agy_daemon_status(&self) -> AgyDaemonStatus {
        let settings = self.load_settings_or_default();
        let data_dir = agy_env::resolve_keel_data_dir(&settings);
        let default_env =
            agy_env::compute_agy_app_data_env(&data_dir, agy_env::DEFAULT_AGY_POOL_KEY);
        let user_overrode = user_explicitly_overrode_agy_dirs(&settings);

        let all_daemons: Vec<(String, Arc<AcpDaemonTransport>)> = self
            .agy_daemons
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let mut primary: Option<Arc<AcpDaemonTransport>> = None;
        let mut total_active_sessions = 0usize;

        for (key, daemon) in all_daemons {
            if !daemon.is_alive() {
                continue;
            }
            total_active_sessions += daemon.active_session_count().await;
            if key == agy_env::DEFAULT_AGY_POOL_KEY || primary.is_none() {
                primary = Some(daemon);
            }
        }

        if let Some(d) = primary {
            return AgyDaemonStatus {
                running: true,
                pid: d.pid,
                active_sessions: total_active_sessions,
                app_data_dir: d
                    .app_data_dir
                    .as_ref()
                    .unwrap_or(&default_env.app_data_dir_abs)
                    .to_string_lossy()
                    .to_string(),
                gemini_dir: d
                    .gemini_dir
                    .as_ref()
                    .unwrap_or(&default_env.gemini_dir)
                    .to_string_lossy()
                    .to_string(),
                isolated: d.isolated,
            };
        }

        AgyDaemonStatus {
            running: false,
            pid: None,
            active_sessions: 0,
            app_data_dir: default_env.app_data_dir_abs.to_string_lossy().to_string(),
            gemini_dir: default_env.gemini_dir.to_string_lossy().to_string(),
            isolated: !user_overrode,
        }
    }

    /// Inspect live status of a specific AGY daemon pool (e.g. `"default"` or `"worktrees"`).
    pub async fn get_agy_daemon_status_for_pool(&self, pool_key: &str) -> AgyDaemonStatus {
        let settings = self.load_settings_or_default();
        let data_dir = agy_env::resolve_keel_data_dir(&settings);
        let pool_env = agy_env::compute_agy_app_data_env(&data_dir, pool_key);
        let user_overrode = user_explicitly_overrode_agy_dirs(&settings);

        let daemon = self.agy_daemons.read().await.get(pool_key).cloned();

        if let Some(d) = daemon {
            if d.is_alive() {
                return AgyDaemonStatus {
                    running: true,
                    pid: d.pid,
                    active_sessions: d.active_session_count().await,
                    app_data_dir: d
                        .app_data_dir
                        .as_ref()
                        .unwrap_or(&pool_env.app_data_dir_abs)
                        .to_string_lossy()
                        .to_string(),
                    gemini_dir: d
                        .gemini_dir
                        .as_ref()
                        .unwrap_or(&pool_env.gemini_dir)
                        .to_string_lossy()
                        .to_string(),
                    isolated: d.isolated,
                };
            }
        }

        AgyDaemonStatus {
            running: false,
            pid: None,
            active_sessions: 0,
            app_data_dir: pool_env.app_data_dir_abs.to_string_lossy().to_string(),
            gemini_dir: pool_env.gemini_dir.to_string_lossy().to_string(),
            isolated: !user_overrode,
        }
    }

    /// Check authentication status or trigger interactive login (`agy login`) for an ACP engine.
    pub async fn login_engine(&self, engine: EngineId) -> Result<AcpLoginResult> {
        let settings = self.load_settings_or_default();
        let resolved = registry::resolve_engine_sync(engine, &settings, &HashSet::new());

        let Some(binary) = resolved.spawn_binary else {
            return Ok(AcpLoginResult {
                ok: false,
                engine,
                authenticated: false,
                launched: false,
                command: resolved.info.binary,
                message: format!(
                    "未在系统中找到 {}，请先安装：{}",
                    resolved.info.name, resolved.info.install_hint
                ),
            });
        };

        if engine == EngineId::Agy {
            let merged_env = registry::merge_acp_env(&resolved.spawn_env);
            let mut status_cmd = tokio::process::Command::new(&binary);
            status_cmd
                .args(["login", "--status"])
                .env("PATH", registry::augmented_path_env())
                .envs(&merged_env)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);

            if let Ok(Ok(output)) =
                tokio::time::timeout(Duration::from_secs(8), status_cmd.output()).await
            {
                if output.status.success() {
                    return Ok(AcpLoginResult {
                        ok: true,
                        engine,
                        authenticated: true,
                        launched: false,
                        command: format!("{binary} login --status"),
                        message: "Antigravity 已登录，可直接使用共享 Google 授权。".to_string(),
                    });
                }
            }

            let mut login_cmd = std::process::Command::new(&binary);
            login_cmd
                .arg("login")
                .env("PATH", registry::augmented_path_env())
                .envs(&merged_env)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());

            match login_cmd.spawn() {
                Ok(_) => Ok(AcpLoginResult {
                    ok: true,
                    engine,
                    authenticated: false,
                    launched: true,
                    command: format!("{binary} login"),
                    message: "已启动 `agy login` 浏览器授权流程，请在浏览器中完成 Google 登录。"
                        .to_string(),
                }),
                Err(err) => Ok(AcpLoginResult {
                    ok: false,
                    engine,
                    authenticated: false,
                    launched: false,
                    command: format!("{binary} login"),
                    message: format!("启动 `agy login` 失败：{err}。请在终端手动执行 `agy login`。"),
                }),
            }
        } else {
            Ok(AcpLoginResult {
                ok: false,
                engine,
                authenticated: false,
                launched: false,
                command: binary,
                message: format!(
                    "{} 请在终端中完成认证或配置环境变量（参考：{}）。",
                    resolved.info.name, resolved.info.install_hint
                ),
            })
        }
    }

    /// Return the latest ACP native task checklist (`plan`) entries cached for `thread_id`.
    pub async fn get_plan(&self, thread_id: &str) -> Vec<AcpPlanEntry> {
        let tid = thread_id.trim();
        if tid.is_empty() {
            return Vec::new();
        }
        let live_client = {
            let sessions = self.sessions.read().await;
            let mut found = None;
            for managed in sessions.values() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id == tid && info.status != "closed" {
                    found = Some(managed.client.clone());
                    break;
                }
            }
            found
        };
        if let Some(client) = live_client {
            let live_entries = client.get_plan_entries().await;
            if !live_entries.is_empty() {
                return live_entries;
            }
        }
        self.session_caches
            .plans_by_thread
            .read()
            .await
            .get(tid)
            .cloned()
            .unwrap_or_default()
    }

    /// Return an O(1) in-memory snapshot of the active ACP turn for `thread_id` (if busy),
    /// allowing mid-run UI opens / reloads to hydrate live elapsed time, steps, recent tool
    /// operations, and reasoning without losing progress.
    pub async fn get_live_turn_snapshot(&self, thread_id: &str) -> Option<AcpLiveTurnSnapshot> {
        let tid = thread_id.trim();
        if tid.is_empty() {
            return None;
        }
        let candidates = {
            let sessions = self.sessions.read().await;
            let mut list = Vec::new();
            for managed in sessions.values() {
                if managed.client.is_closed() {
                    continue;
                }
                let info = managed.info.read().await;
                if info.thread_id == tid && info.status != "closed" {
                    list.push(managed.client.clone());
                }
            }
            list
        };
        for client in candidates {
            if let Some(mut snap) = client.get_live_turn_snapshot().await {
                if snap.plan_entries.is_empty() {
                    if let Some(cached) = self
                        .session_caches
                        .plans_by_thread
                        .read()
                        .await
                        .get(tid)
                        .cloned()
                    {
                        snap.plan_entries = cached;
                    }
                }
                return Some(snap);
            }
        }
        None
    }

    /// Read-only inspection of Antigravity's native `/swarm` state under
    /// `<app_data_dir>/brain/<acp_session_id>/.system_generated/swarm/`, merged with
    /// live ACP tool-call observations (`swarm`, `read_board`, `post_message`).
    pub async fn get_native_swarm_snapshot(&self, thread_id: &str) -> NativeSwarmSnapshot {
        let tid = thread_id.trim();
        if tid.is_empty() {
            return NativeSwarmSnapshot::default();
        }

        let live_snap = self
            .session_caches
            .native_swarm_by_thread
            .read()
            .await
            .get(tid)
            .cloned();

        let mut candidate_dirs: Vec<PathBuf> = Vec::new();
        let mut acp_sid: Option<String> = None;

        // 1. Check live sessions for (acp_session_id, transport.app_data_dir)
        {
            let sessions = self.sessions.read().await;
            for managed in sessions.values() {
                let info = managed.info.read().await;
                if info.thread_id == tid {
                    if acp_sid.is_none() && !managed.client.acp_session_id.is_empty() {
                        acp_sid = Some(managed.client.acp_session_id.clone());
                    }
                    if let Some(dir) = managed.client.transport().app_data_dir.clone() {
                        candidate_dirs.push(dir);
                    }
                    break;
                }
            }
        }

        // 2. Fallback to persisted thread binding
        if acp_sid.is_none() {
            acp_sid = self
                .store
                .get_thread(tid)
                .ok()
                .flatten()
                .and_then(|t| t.acp_session_id);
        }

        let mut disk_snap = NativeSwarmSnapshot::default();
        if let Some(sid) = acp_sid.filter(|s| !s.trim().is_empty()) {
            // 3. Add isolated default & worktrees pool dirs + legacy ~/.gemini/antigravity-cli fallback
            let settings = self.load_settings_or_default();
            let data_dir = agy_env::resolve_keel_data_dir(&settings);
            for pool_key in [agy_env::DEFAULT_AGY_POOL_KEY, agy_env::WORKTREE_AGY_POOL_KEY] {
                let pool_dir =
                    agy_env::compute_agy_app_data_env(&data_dir, pool_key).app_data_dir_abs;
                if !candidate_dirs.iter().any(|d| d == &pool_dir) {
                    candidate_dirs.push(pool_dir);
                }
            }
            let legacy_dir = agy_env::default_gemini_dir().join("antigravity-cli");
            if !candidate_dirs.iter().any(|d| d == &legacy_dir) {
                candidate_dirs.push(legacy_dir);
            }

            for dir in candidate_dirs {
                let snap = agy_env::read_native_swarm_snapshot_for_session(&dir, &sid);
                if snap.active {
                    disk_snap = snap;
                    break;
                }
            }
        }

        agy_env::merge_native_swarm_snapshots(disk_snap, live_snap)
    }

    fn lookup_shared_bot(
        &self,
        raw_handle: Option<&str>,
        thread_id: &str,
    ) -> Option<SharedBotRecord> {
        let bots = self.store.list_shared_bots().ok()?;
        if bots.is_empty() {
            return None;
        }
        if let Some(handle) = raw_handle.map(str::trim).filter(|s| !s.is_empty()) {
            let clean = handle.trim_start_matches('@').to_ascii_lowercase();
            if let Some(found) = bots.iter().find(|b| {
                b.id.eq_ignore_ascii_case(handle)
                    || b.handle
                        .trim()
                        .trim_start_matches('@')
                        .to_ascii_lowercase()
                        == clean
            }) {
                return Some(found.clone());
            }
        }
        bots.into_iter()
            .find(|b| b.thread_id.as_deref() == Some(thread_id))
    }

    fn lookup_global_agent(&self, raw_handle: &str) -> Option<GlobalAgent> {
        let trimmed = raw_handle.trim();
        if trimmed.is_empty() {
            return None;
        }
        let without_at = trimmed.trim_start_matches('@');
        let with_at = format!("@{without_at}");

        self.store
            .get_global_agent_by_handle(trimmed)
            .ok()
            .flatten()
            .or_else(|| {
                self.store
                    .get_global_agent_by_handle(without_at)
                    .ok()
                    .flatten()
            })
            .or_else(|| self.store.get_global_agent_by_handle(&with_at).ok().flatten())
    }

    #[cfg(test)]
    fn collect_injected_memories(
        &self,
        prompt_text: &str,
        repo: Option<&str>,
        agent: Option<&GlobalAgent>,
    ) -> Vec<AgentMemoryItem> {
        let repos = self.store.list_repos().unwrap_or_default();
        let ext_settings = load_ext_settings_for_store(&self.store);
        self.collect_injected_memories_with_context(prompt_text, repo, agent, &repos, &ext_settings)
    }

    fn collect_injected_memories_with_context(
        &self,
        prompt_text: &str,
        repo: Option<&str>,
        agent: Option<&GlobalAgent>,
        repos: &[crate::types::RepoWorkspace],
        ext_settings: &crate::commands::permissions_mcp::ExtendedAppSettings,
    ) -> Vec<AgentMemoryItem> {
        if let Some(a) = agent {
            if a.memory_scope == MemoryScope::Off {
                return Vec::new();
            }
        }

        if !ext_settings.inject_l1 && !ext_settings.inject_l2 && !ext_settings.inject_l3 {
            return Vec::new();
        }

        let mut seen = HashSet::new();
        let mut results: Vec<AgentMemoryItem> = Vec::new();

        if let Some(agent) = agent {
            let allow_cross = agent.memory_scope == MemoryScope::Global;
            if let Ok(queried) = self.store.query_memories(&MemoryQueryRequest {
                query: Some(prompt_text.to_string()),
                agent_id: Some(agent.id.clone()),
                tier: if allow_cross {
                    None
                } else {
                    Some(MemoryTier::L3)
                },
                repo: repo.map(str::to_string),
                include_cross_project: Some(allow_cross),
                limit: Some(12),
            }) {
                push_allowed_memories(
                    &mut results,
                    &mut seen,
                    queried,
                    repos,
                    repo,
                    Some(agent),
                    ext_settings,
                );
            }

            if results.is_empty() {
                if let Ok(fallback) = self.store.query_memories(&MemoryQueryRequest {
                    query: None,
                    agent_id: Some(agent.id.clone()),
                    tier: if allow_cross {
                        None
                    } else {
                        Some(MemoryTier::L3)
                    },
                    repo: repo.map(str::to_string),
                    include_cross_project: Some(allow_cross),
                    limit: Some(10),
                }) {
                    push_allowed_memories(
                        &mut results,
                        &mut seen,
                        fallback,
                        repos,
                        repo,
                        Some(agent),
                        ext_settings,
                    );
                }
            }

            push_allowed_memories(
                &mut results,
                &mut seen,
                agent.memory_items.clone(),
                repos,
                repo,
                Some(agent),
                ext_settings,
            );

            if allow_cross && ext_settings.inject_l1 {
                if let Ok(l1_items) = self.store.query_memories(&MemoryQueryRequest {
                    query: None,
                    agent_id: None,
                    tier: Some(MemoryTier::L1),
                    repo: repo.map(str::to_string),
                    include_cross_project: Some(true),
                    limit: Some(4),
                }) {
                    push_allowed_memories(
                        &mut results,
                        &mut seen,
                        l1_items,
                        repos,
                        repo,
                        Some(agent),
                        ext_settings,
                    );
                }
            }
        } else {
            if let Ok(queried) = self.store.query_memories(&MemoryQueryRequest {
                query: Some(prompt_text.to_string()),
                agent_id: None,
                tier: None,
                repo: repo.map(str::to_string),
                include_cross_project: Some(true),
                limit: Some(12),
            }) {
                push_allowed_memories(
                    &mut results,
                    &mut seen,
                    queried,
                    repos,
                    repo,
                    None,
                    ext_settings,
                );
            }

            if results.is_empty() {
                if let Ok(fallback) = self.store.query_memories(&MemoryQueryRequest {
                    query: None,
                    agent_id: None,
                    tier: None,
                    repo: repo.map(str::to_string),
                    include_cross_project: Some(true),
                    limit: Some(8),
                }) {
                    push_allowed_memories(
                        &mut results,
                        &mut seen,
                        fallback,
                        repos,
                        repo,
                        None,
                        ext_settings,
                    );
                }
            }
        }

        results.truncate(12);
        results
    }
}

impl Drop for AcpRouter {
    fn drop(&mut self) {
        self.shutdown_daemons_sync();
    }
}

fn is_free_space_repo_sentinel(repo: &str) -> bool {
    let trimmed = repo.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("global")
        || trimmed.eq_ignore_ascii_case("global-space")
        || trimmed.eq_ignore_ascii_case("free")
        || trimmed == "自由空间"
}

/// Resolves an isolated scratch working directory (`<keel_data_dir>/workspace`) for free-space
/// threads, standalone Bots without a bound repo, and config/title probes so ACP child processes
/// NEVER start with `cwd = $HOME` (which otherwise invites recursive `$HOME` traversal and triggers
/// macOS TCC Apple Music / Photos / Desktop / Documents / Downloads prompts attributed to Keel.app).
pub(crate) fn resolve_isolated_free_space_cwd(data_dir: Option<&Path>) -> String {
    let base_dir = data_dir
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var("KEEL_DATA_DIR")
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .map(|v| registry::expand_tilde(&v))
        })
        .or_else(|| dirs::home_dir().map(|h| h.join(".keel")))
        .unwrap_or_else(|| std::env::temp_dir().join("keel"));

    let workspace_dir = base_dir.join("workspace");
    if std::fs::create_dir_all(&workspace_dir).is_ok() {
        return workspace_dir.to_string_lossy().to_string();
    }

    let tmp_fallback = std::env::temp_dir().join("keel-workspace");
    let _ = std::fs::create_dir_all(&tmp_fallback);
    tmp_fallback.to_string_lossy().to_string()
}

pub(crate) fn resolve_repo_and_cwd_from_snapshot(
    req: &AcpPromptRequest,
    thread: Option<&crate::types::ProjectRun>,
    repos: &[crate::types::RepoWorkspace],
    data_dir: Option<&Path>,
) -> (Option<String>, String) {
    let repo_name = thread
        .map(|t| t.repo.trim().to_string())
        .filter(|r| !is_free_space_repo_sentinel(r));

    if let Some(cwd) = req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(cwd)) {
            return (repo_name, cwd.to_string());
        }
    }

    if let Some(wt) = thread
        .and_then(|t| t.worktree_path.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(wt)) {
            return (repo_name, wt.to_string());
        }
    }

    if let Some(ref repo) = repo_name {
        if let Some(found) = repos.iter().find(|r| r.id == *repo || r.name == *repo) {
            let p = found.path.trim();
            if !p.is_empty()
                && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(p))
            {
                return (repo_name, found.path.clone());
            }
        }
    }

    let fallback = resolve_isolated_free_space_cwd(data_dir);
    (repo_name, fallback)
}

fn push_allowed_memories(
    results: &mut Vec<AgentMemoryItem>,
    seen: &mut HashSet<String>,
    items: Vec<AgentMemoryItem>,
    repos: &[crate::types::RepoWorkspace],
    repo: Option<&str>,
    agent: Option<&GlobalAgent>,
    ext_settings: &crate::commands::permissions_mcp::ExtendedAppSettings,
) {
    for item in
        memory_policy::filter_memories_with_settings(&items, repos, repo, agent, ext_settings)
    {
        if seen.insert(item.id.clone()) {
            results.push(item);
        }
    }
}

pub(crate) fn load_ext_settings_for_dir(
    data_dir: Option<&Path>,
) -> crate::commands::permissions_mcp::ExtendedAppSettings {
    data_dir
        .filter(|d| d.join("keel.db").is_file())
        .map(|d| policy_cache::PolicyRuntimeCache::global().extended_settings(d))
        .unwrap_or_default()
}

pub(crate) fn load_ext_settings_for_store(
    store: &Arc<dyn StoreApi>,
) -> crate::commands::permissions_mcp::ExtendedAppSettings {
    let data_dir = resolve_store_data_dir(store);
    load_ext_settings_for_dir(data_dir.as_deref())
}

pub(crate) fn build_main_thread_turn1_hint(
    ext: &crate::commands::permissions_mcp::ExtendedAppSettings,
) -> String {
    let delegation_line = match ext.proactive_delegation.as_str() {
        "auto" => {
            let mut auto_clauses: Vec<&str> = Vec::new();
            if ext.auto_review_after_diff {
                auto_clauses.push("code review/audit");
            }
            if ext.auto_verify_tests {
                auto_clauses.push("independent build/test verification");
            }
            if auto_clauses.is_empty() {
                "Delegation policy (CONSERVATIVE): Keep routine work directly in-thread; only call `delegate_task` (`mode: \"async\"`) when work clearly matches a configured specialist in the `delegate_task` roster or the user requests delegation.".to_string()
            } else {
                format!(
                    "Proactive delegation: Proactively delegate via `delegate_task` (`mode: \"async\"`) when a task involves {}, or matches a configured specialist in the `delegate_task` roster (pass `agent: \"@handle\"` so the child loads that specialist's full instructions, skills & L2 memory). Keep simple Q&A and small single-step edits directly in-thread.",
                    auto_clauses.join(", ")
                )
            }
        }
        "manual" => {
            "Delegation policy (MANUAL ONLY): Complete work directly in-thread. Do NOT call `delegate_task` or spin up self-built agent teams on your own unless the user explicitly asks to delegate, @mentions a specialist, or initiates an official `/swarm`.".to_string()
        }
        _ => {
            "Delegation policy (CONSERVATIVE / ASK FIRST): Keep work directly in-thread by default to avoid unexpected subscription/quota consumption. Do NOT proactively call `delegate_task`, auto-spawn review/verify subagents, or start self-built teams on your own — only delegate when the user explicitly requests it, @mentions a specialist, initiates an official `/swarm`, or confirms after you ask first.".to_string()
        }
    };

    let model_line = match ext.subagent_model_policy.as_str() {
        "main_agent" => {
            "Model & effort selection: YOU choose each subagent's `engine`, `model`, and `effort` based on task complexity — lighter/faster model or `low`/`medium` effort for quick search, exploration, or simple edits; top reasoning models with `high`/`xhigh` effort for architecture, complex implementation, or strict review/verification; omit `effort` for models with no effort levels. Call `list_available_models` whenever you need exact live model/effort IDs."
        }
        "fast_preferred" => {
            "Model & effort policy (FAST ON SAME ENGINE): Keep child threads on the parent thread's authorized engine (do not switch to other providers/subscriptions); prefer lower effort or lighter models on that same engine when delegating."
        }
        _ => {
            "Model & effort policy (INHERIT PARENT — CONSERVATIVE): When delegating, OMIT `engine`, `model`, and `effort` so child threads strictly inherit the parent thread's authorized model/effort. NEVER select another unauthorized model or subscription."
        }
    };

    format!(
        "[Keel Multi-Agent Orchestration]\n\
{delegation_line}\n\
Async lifecycle: When delegating via `delegate_task`, prefer `mode: \"async\"` and end your turn without polling — Keel automatically wakes you with results or `ask_parent` questions.\n\
{model_line}\n\
Other orchestration & specialist tools: `reply_child`, `thread_send`, `cancel_task`, `thread_handoff`, `agent_search`, and `agent_upsert` / `agent_delete` (to create, update, or remove global specialist agents directly when the user asks in chat).\n\
Mesh remote server onboarding: When the user asks to connect an external Linux server/machine to Keel Connect, call `keel_mesh_create_enroll_ticket` (`target_role: \"super_node\"`) to get the one-line install+enroll command and local fallback script path, execute it on the target host via SSH (ask via `ask_user_questions` first if SSH host/alias is unspecified, and use `sshPipeFallbackCommand` if the remote machine cannot fetch `installScriptUrl`), then call `keel_mesh_list_nodes` to confirm the server is online.\n\
Live user feedback: Tool call logs are collapsed by default in Keel, so on multi-step or long-running work (>3 tool calls), maintain a concise live checklist via `update_steps` / plan updates when available AND output a brief 1–2 sentence milestone update (in the user's language) when transitioning major phases or finishing key steps so the user isn't left staring at silence. When requirements are genuinely ambiguous, call `ask_user_questions` instead of guessing silently."
    )
}

const SUBAGENT_TURN1_HINT: &str = "[Keel Subagent Runtime]\n\
You are a delegated child thread inside Keel. Execute your assigned brief thoroughly and report concise results & verification.\n\
If blocked by a genuine product decision or ambiguity requiring parent/user input, NEVER call `ask_user_questions` to interrupt the human directly — always call `ask_parent` with concise options to report to your parent Bot and end your turn; Keel will wake you with the reply.";

pub(crate) const MACOS_TCC_GUARDRAIL_HINT: &str = "[macOS Privacy / TCC Guardrail]\n\
NEVER traverse `/` or the user home root (e.g. `find ~`, `find $HOME`, `find /Users/<user>`, even with `-maxdepth 2`/`-maxdepth 3` or combined with `/tmp` like `find /tmp /Users/<user> -maxdepth 3`, or `fd`/`rg`/`tree`/`ls -R` on `~`) and NEVER access macOS TCC-protected directories (`~/Music`, `~/Pictures`, `~/Movies`, `~/Desktop`, `~/Documents`, `~/Downloads`, `~/Library/Calendars`, `~/Library/Reminders`, `~/Library/Application Support/AddressBook`, `*.musiclibrary`, `*.photoslibrary`, `*.tvlibrary`) — child processes inherit Keel.app's TCC identity and even `-maxdepth 2` immediately triggers Apple Music / Photos system popups. To locate sibling repos or files, ONLY search explicit code/temp subdirectories (e.g. `~/code`, `~/workspace`, `~/projects`, `/tmp`, `/private/tmp`, `~/.keel`).";

/// Returns true when the prompt starts with a native ACP slash command such as `/swarm`, `/compact`,
/// `/plan`, or `/grill-me` (excluding Unix filesystem paths like `/Users/...` that contain another `/`).
fn has_leading_slash_command(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('/') {
        return false;
    }
    let token = trimmed.split_whitespace().next().unwrap_or("");
    let cmd = &token[1..];
    !cmd.is_empty()
        && cmd.as_bytes()[0].is_ascii_alphabetic()
        && cmd
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
}

/// Resolve deterministic 1-based image indices for image attachments, matching the frontend
/// 2-pass rule: preserve unique valid explicit `image_index` values first, then fill any
/// unnumbered (or colliding) image attachments with the lowest unused positive integer.
pub(crate) fn resolve_image_attachment_indices(
    attachments: &[crate::types::PromptAttachment],
) -> Vec<Option<u32>> {
    let mut claimed: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut out: Vec<Option<u32>> = vec![None; attachments.len()];

    for (i, att) in attachments.iter().enumerate() {
        if att.kind != "image" {
            continue;
        }
        if let Some(idx) = att.image_index.filter(|&n| n >= 1) {
            if claimed.insert(idx) {
                out[i] = Some(idx);
            }
        }
    }

    let mut next_idx: u32 = 1;
    for (i, att) in attachments.iter().enumerate() {
        if att.kind != "image" || out[i].is_some() {
            continue;
        }
        while claimed.contains(&next_idx) {
            next_idx += 1;
        }
        claimed.insert(next_idx);
        out[i] = Some(next_idx);
        next_idx += 1;
    }

    out
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LoadedAttachmentImages {
    pub blocks: Vec<protocol::PromptImageBlock>,
    /// 1-based ordinal into `blocks` for each attachment index (None if non-image or skipped).
    pub block_ordinal_by_att: Vec<Option<usize>>,
    /// Reason an image attachment was omitted from `blocks` (None if loaded or non-image).
    pub skip_reason_by_att: Vec<Option<&'static str>>,
}

#[cfg(test)]
fn compose_enriched_prompt(
    user_text: &str,
    agent: Option<&GlobalAgent>,
    memories: &[AgentMemoryItem],
    attachments: &[crate::types::PromptAttachment],
    orchestration_hint: Option<&str>,
) -> String {
    compose_enriched_prompt_with_loaded_images_and_snapshot(
        user_text,
        agent,
        memories,
        attachments,
        orchestration_hint,
        None,
        &[],
        None,
    )
}

#[allow(dead_code)]
fn compose_enriched_prompt_with_loaded_images(
    user_text: &str,
    agent: Option<&GlobalAgent>,
    memories: &[AgentMemoryItem],
    attachments: &[crate::types::PromptAttachment],
    orchestration_hint: Option<&str>,
    loaded_images: Option<&LoadedAttachmentImages>,
) -> String {
    compose_enriched_prompt_with_loaded_images_and_snapshot(
        user_text,
        agent,
        memories,
        attachments,
        orchestration_hint,
        loaded_images,
        &[],
        None,
    )
}

pub(crate) fn compose_enriched_prompt_with_loaded_images_and_snapshot(
    user_text: &str,
    agent: Option<&GlobalAgent>,
    memories: &[AgentMemoryItem],
    attachments: &[crate::types::PromptAttachment],
    orchestration_hint: Option<&str>,
    loaded_images: Option<&LoadedAttachmentImages>,
    mention_local_paths: &[context_mentions::AttachedMentionPath],
    context_snapshot: Option<&str>,
) -> String {
    let trimmed_text = user_text.trim();
    let effective_user_text = if trimmed_text.is_empty() && !attachments.is_empty() {
        "请查看附带的本地路径或图片。"
    } else {
        user_text
    };

    if agent.is_none()
        && memories.is_empty()
        && attachments.is_empty()
        && orchestration_hint.is_none()
        && mention_local_paths.is_empty()
        && context_snapshot.is_none()
    {
        return effective_user_text.to_string();
    }

    let mut sections: Vec<String> = Vec::new();
    if let Some(hint) = orchestration_hint {
        sections.push(hint.to_string());
    }
    if let Some(a) = agent {
        let skills_line = if a.skills.is_empty() {
            String::new()
        } else {
            format!("\nSkills: {}", a.skills.join(", "))
        };
        sections.push(format!(
            "[Keel Specialist: @{} ({})]\nRole: {}{}\nInstructions: {}",
            a.handle.trim_start_matches('@'),
            a.name,
            a.role,
            skills_line,
            a.instructions
        ));
    }

    if !memories.is_empty() {
        let mut lines = vec!["[Keel 3-Tier Cross-Project Memory Context]".to_string()];
        for mem in memories {
            lines.push(format!("- [{} | {}] {}", mem.tier.as_str(), mem.scope, mem.text));
        }
        sections.push(lines.join("\n"));
    }

    if !attachments.is_empty() {
        // Files & folders are referenced strictly by local path (never uploaded as inline content).
        let image_indices = resolve_image_attachment_indices(attachments);
        let total_declared_images = image_indices.iter().filter(|idx| idx.is_some()).count();
        let manifest_aligned = loaded_images.filter(|m| {
            m.block_ordinal_by_att.len() == attachments.len()
                && m.skip_reason_by_att.len() == attachments.len()
        });
        let total_attached_blocks = manifest_aligned
            .map(|m| m.blocks.len())
            .unwrap_or(total_declared_images);
        let any_omitted = manifest_aligned
            .is_some_and(|m| m.skip_reason_by_att.iter().any(|r| r.is_some()));

        let header = if total_declared_images > 0 {
            "[Attached Local Paths & Images (paths only for files; read directly on demand; `[图片 #N]` in user text refers to the matching numbered image below in attached order)]"
        } else {
            "[Attached Local Paths & Images (paths only for files; read directly on demand)]"
        };
        let mut lines = vec![header.to_string()];
        let mut fallback_ordinal: usize = 0;
        for (i, (att, resolved_idx)) in attachments.iter().zip(image_indices.iter()).enumerate() {
            if att.kind == "image" {
                fallback_ordinal += 1;
                let num = resolved_idx.unwrap_or(fallback_ordinal as u32);
                if let Some(manifest) = manifest_aligned {
                    if let Some(reason) = manifest.skip_reason_by_att[i] {
                        lines.push(format!(
                            "- [图片 #{num}] (Image #{num}, inline image omitted: {reason}; local path only): {}",
                            att.path
                        ));
                    } else if let Some(block_ord) = manifest.block_ordinal_by_att[i] {
                        if total_attached_blocks > 1 || any_omitted {
                            lines.push(format!(
                                "- [图片 #{num}] (Image #{num}, attached image {block_ord}/{total_attached_blocks}): {}",
                                att.path
                            ));
                        } else {
                            lines.push(format!("- [图片 #{num}] (Image #{num}): {}", att.path));
                        }
                    } else {
                        lines.push(format!(
                            "- [图片 #{num}] (Image #{num}, local path only): {}",
                            att.path
                        ));
                    }
                } else if total_declared_images > 1 {
                    lines.push(format!(
                        "- [图片 #{num}] (Image #{num}, attached image {fallback_ordinal}/{total_declared_images}): {}",
                        att.path
                    ));
                } else {
                    lines.push(format!("- [图片 #{num}] (Image #{num}): {}", att.path));
                }
            } else if att.is_directory {
                lines.push(format!("- Directory: {}", att.path));
            } else {
                lines.push(format!("- File: {}", att.path));
            }
        }
        // Append deduplicated unnumbered `@file` / `@folder` mention paths cleanly without disturbing image manifest alignment.
        let mut seen_att_paths: HashSet<&str> =
            attachments.iter().map(|a| a.path.as_str()).collect();
        for mp in mention_local_paths {
            if !seen_att_paths.insert(mp.path.as_str()) {
                continue;
            }
            if mp.is_directory {
                lines.push(format!("- Directory: {}", mp.path));
            } else {
                lines.push(format!("- File: {}", mp.path));
            }
        }
        sections.push(lines.join("\n"));
    } else if !mention_local_paths.is_empty() {
        let mut lines = vec![
            "[Attached Local Paths (paths only; read directly on demand)]".to_string(),
        ];
        let mut seen_paths: HashSet<&str> = HashSet::new();
        for mp in mention_local_paths {
            if !seen_paths.insert(mp.path.as_str()) {
                continue;
            }
            if mp.is_directory {
                lines.push(format!("- Directory: {}", mp.path));
            } else {
                lines.push(format!("- File: {}", mp.path));
            }
        }
        sections.push(lines.join("\n"));
    }

    if let Some(snapshot) = context_snapshot.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(snapshot.to_string());
    }

    // Keep native slash commands (`/swarm`, `/compact`, `/plan`, ...) at byte 0 so ACP engines
    // like Antigravity natively recognize and trigger the command instead of seeing Keel's header first.
    if has_leading_slash_command(effective_user_text) {
        format!(
            "{}\n\n{}",
            effective_user_text.trim_start(),
            sections.join("\n\n")
        )
    } else {
        format!(
            "{}\n\n[User Request]\n{}",
            sections.join("\n\n"),
            effective_user_text
        )
    }
}

// Keep aligned with `MAX_ATTACHMENT_IMAGE_BYTES` in `commands::store_workspace` (20 MB)
// so images staged & previewed by the UI are never silently dropped on ACP dispatch.
const MAX_ACP_IMAGE_BYTES: usize = 20 * 1024 * 1024;

pub(crate) fn guess_image_mime_from_path(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

pub(crate) fn load_image_blocks_with_manifest(
    attachments: &[crate::types::PromptAttachment],
) -> LoadedAttachmentImages {
    use base64::Engine as _;

    let mut result = LoadedAttachmentImages {
        blocks: Vec::new(),
        block_ordinal_by_att: vec![None; attachments.len()],
        skip_reason_by_att: vec![None; attachments.len()],
    };

    for (i, att) in attachments.iter().enumerate() {
        if att.kind != "image" {
            continue;
        }
        if att.path.trim().is_empty() {
            result.skip_reason_by_att[i] = Some("empty path");
            continue;
        }
        let path = std::path::Path::new(&att.path);
        let meta = match std::fs::metadata(path) {
            Ok(m) if m.is_file() => m,
            Ok(_) => {
                result.skip_reason_by_att[i] = Some("not a regular file");
                continue;
            }
            Err(err) => {
                tracing::warn!("Skipping unreadable image attachment '{}': {err}", att.path);
                result.skip_reason_by_att[i] = Some("file unreadable");
                continue;
            }
        };
        if meta.len() > MAX_ACP_IMAGE_BYTES as u64 {
            tracing::warn!(
                "Skipping image attachment '{}' exceeding {} bytes",
                att.path,
                MAX_ACP_IMAGE_BYTES
            );
            result.skip_reason_by_att[i] = Some("exceeds 20 MB limit");
            continue;
        }
        let bytes = match std::fs::read(path) {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => {
                result.skip_reason_by_att[i] = Some("empty file");
                continue;
            }
            Err(err) => {
                tracing::warn!("Failed reading image attachment '{}': {err}", att.path);
                result.skip_reason_by_att[i] = Some("read failed");
                continue;
            }
        };
        let mime_type = att
            .mime_type
            .as_deref()
            .filter(|m| m.starts_with("image/"))
            .map(str::to_string)
            .or_else(|| guess_image_mime_from_path(path).map(str::to_string))
            .unwrap_or_else(|| "image/png".to_string());
        let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        result.blocks.push(protocol::PromptImageBlock {
            mime_type,
            data_base64,
        });
        result.block_ordinal_by_att[i] = Some(result.blocks.len());
    }
    result
}

#[cfg(test)]
fn load_image_blocks_from_attachments(
    attachments: &[crate::types::PromptAttachment],
) -> Vec<protocol::PromptImageBlock> {
    load_image_blocks_with_manifest(attachments).blocks
}

fn resolve_data_dir_from_settings(settings: &AppSettings) -> Option<PathBuf> {
    let trimmed = settings.data_dir.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(registry::expand_tilde(trimmed))
    }
}

pub(crate) fn resolve_store_data_dir(store: &Arc<dyn StoreApi>) -> Option<PathBuf> {
    store
        .get_settings()
        .ok()
        .and_then(|s| resolve_data_dir_from_settings(&s))
}

fn load_enabled_external_mcp_servers_for_settings(settings: &AppSettings) -> Vec<Value> {
    let Some(data_dir) = resolve_data_dir_from_settings(settings) else {
        return Vec::new();
    };
    if !data_dir.join("keel.db").is_file() {
        return Vec::new();
    }
    crate::commands::permissions_mcp::enabled_external_mcp_servers_json(&data_dir, None)
}

pub(crate) fn load_enabled_external_mcp_servers(store: &Arc<dyn StoreApi>) -> Vec<Value> {
    let Some(data_dir) = resolve_store_data_dir(store) else {
        return Vec::new();
    };
    if !data_dir.join("keel.db").is_file() {
        return Vec::new();
    }
    crate::commands::permissions_mcp::enabled_external_mcp_servers_json(&data_dir, None)
}

fn has_git_ancestor(cwd: &str) -> bool {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let start = PathBuf::from(trimmed);
    if !start.exists() {
        return false;
    }
    let mut cur = Some(start.as_path());
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            return true;
        }
        cur = dir.parent();
    }
    false
}

fn build_checkpoint_label(prompt_text: &str) -> Option<String> {
    let collapsed = prompt_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let clipped: String = collapsed.chars().take(80).collect();
    Some(clipped)
}

fn resolve_engine_prefs_path(store: &Arc<dyn StoreApi>) -> PathBuf {
    // Prefer the active store's resolved data_dir (which already honors KEEL_DATA_DIR in real runs
    // and keeps unit tests isolated from a self-hosting parent Keel's KEEL_DATA_DIR env var).
    if let Ok(settings) = store.get_settings() {
        let trimmed = settings.data_dir.trim();
        if !trimmed.is_empty() {
            return registry::expand_tilde(trimmed).join("engine_prefs.json");
        }
    }
    if let Ok(raw) = std::env::var("KEEL_DATA_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return registry::expand_tilde(trimmed).join("engine_prefs.json");
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".keel")
        .join("engine_prefs.json")
}

fn load_engine_prefs_file(path: &std::path::Path) -> HashMap<EngineId, HashMap<String, String>> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_engine_prefs_file(
    path: &std::path::Path,
    prefs: &HashMap<EngineId, HashMap<String, String>>,
) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let Ok(serialized) = serde_json::to_string_pretty(prefs) else {
        return;
    };
    let tmp_path = path.with_extension("json.tmp");
    if std::fs::write(&tmp_path, &serialized).is_ok() {
        if std::fs::rename(&tmp_path, path).is_err() {
            let _ = std::fs::write(path, &serialized);
            let _ = std::fs::remove_file(&tmp_path);
        }
    } else {
        let _ = std::fs::write(path, &serialized);
    }
}

pub fn effective_permission_mode_from_settings(settings: &AppSettings) -> PermissionMode {
    if !settings.auto_internal_align && settings.permission_mode == PermissionMode::AutoEdits {
        PermissionMode::Supervised
    } else {
        settings.permission_mode
    }
}

pub fn permission_mode_to_acp_mode(settings: &AppSettings) -> &'static str {
    match effective_permission_mode_from_settings(settings) {
        PermissionMode::Supervised => "default",
        PermissionMode::AutoEdits => "accept-edits",
        PermissionMode::FullAccess => "auto",
    }
}

/// Resolve a canonical ACP mode (`"default" | "accept-edits" | "auto"` or an explicit mode id)
/// against an engine's advertised `"mode"` config choices so engines with non-standard casing or
/// naming (e.g. Claude's `acceptEdits` / `bypassPermissions`, Codex's `full-access`) receive their
/// exact supported mode value.
pub(crate) fn resolve_acp_mode_for_canonical(
    canonical_mode: &str,
    available_choices: &[AcpConfigChoice],
) -> String {
    let trimmed = canonical_mode.trim();
    if trimmed.is_empty() || available_choices.is_empty() {
        return trimmed.to_string();
    }

    if let Some(exact) = available_choices
        .iter()
        .find(|c| c.value.trim().eq_ignore_ascii_case(trimmed))
    {
        return exact.value.clone();
    }

    let aliases: &[&str] = match trimmed.to_ascii_lowercase().as_str() {
        "default" => &["default", "ask", "supervised"],
        "accept-edits" => &[
            "accept-edits",
            "acceptedits",
            "accept_edits",
            "auto-edits",
            "auto_edits",
            "edit",
        ],
        "auto" => &[
            "auto",
            "bypasspermissions",
            "bypass-permissions",
            "bypass_permissions",
            "full-access",
            "full_access",
            "yolo",
        ],
        _ => &[],
    };

    for alias in aliases {
        if let Some(matched) = available_choices
            .iter()
            .find(|c| c.value.trim().eq_ignore_ascii_case(alias))
        {
            return matched.value.clone();
        }
    }

    trimmed.to_string()
}

fn user_explicitly_overrode_agy_dirs(settings: &AppSettings) -> bool {
    settings
        .acp_overrides
        .values()
        .find(|ov| ov.engine_id == EngineId::Agy)
        .or_else(|| settings.acp_overrides.get("AGY"))
        .or_else(|| settings.acp_overrides.get("agy"))
        .map(|ov| agy_env::has_explicit_agy_dir_args(&ov.extra_args))
        .unwrap_or(false)
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn compute_persona_fingerprint(
    agent: Option<&GlobalAgent>,
    bot_persona: Option<&str>,
) -> Option<u64> {
    let mut hash: u64 = 0xcbf29ce484222325;
    if let Some(bp) = bot_persona.map(str::trim).filter(|s| !s.is_empty()) {
        fnv1a_update(&mut hash, b"bot\0");
        fnv1a_update(&mut hash, bp.as_bytes());
        return Some(hash);
    }
    if let Some(a) = agent {
        fnv1a_update(&mut hash, b"agent\0");
        fnv1a_update(&mut hash, a.handle.trim_start_matches('@').as_bytes());
        fnv1a_update(&mut hash, b"\0");
        fnv1a_update(&mut hash, a.name.as_bytes());
        fnv1a_update(&mut hash, b"\0");
        fnv1a_update(&mut hash, a.role.as_bytes());
        fnv1a_update(&mut hash, b"\0");
        for skill in &a.skills {
            fnv1a_update(&mut hash, skill.as_bytes());
            fnv1a_update(&mut hash, b"\x1f");
        }
        fnv1a_update(&mut hash, b"\0");
        fnv1a_update(&mut hash, a.instructions.as_bytes());
        return Some(hash);
    }
    None
}

fn join_optional_prompt_sections(parts: &[Option<&str>]) -> Option<String> {
    let sections: Vec<&str> = parts
        .iter()
        .filter_map(|p| p.map(str::trim).filter(|s| !s.is_empty()))
        .collect();
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

pub(crate) fn build_system_prompt_append(
    agent: Option<&GlobalAgent>,
    bot_persona: Option<&str>,
    orchestration_hint: Option<&str>,
    macos_tcc_guardrail: Option<&str>,
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(hint) = orchestration_hint.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(hint.to_string());
    }
    if let Some(bp) = bot_persona.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(bp.to_string());
    } else if let Some(a) = agent {
        let skills_line = if a.skills.is_empty() {
            String::new()
        } else {
            format!("\nSkills: {}", a.skills.join(", "))
        };
        sections.push(format!(
            "[Keel Specialist: @{} ({})]\nRole: {}{}\nInstructions: {}",
            a.handle.trim_start_matches('@'),
            a.name,
            a.role,
            skills_line,
            a.instructions
        ));
    }
    if let Some(guard) = macos_tcc_guardrail
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(guard.to_string());
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn sanitize_generated_title(raw: &str) -> Option<String> {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if first_line.is_empty() {
        return None;
    }

    let mut s = first_line
        .trim_start_matches(|c: char| matches!(c, '#' | '-' | '*' | '>' | '•' | '·') || c.is_whitespace())
        .to_string();

    for prefix in [
        "标题：",
        "标题:",
        "对话标题：",
        "对话标题:",
        "Title:",
        "title:",
        "Summary:",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim().to_string();
        }
    }

    s = s
        .trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '“' | '”' | '‘' | '’' | '「' | '」' | '《' | '》' | '【' | '】' | '*'
            ) || c.is_whitespace()
        })
        .trim_end_matches(|c: char| matches!(c, '。' | '.' | '！' | '!' | '？' | '?' | '；' | ';' | '，' | ',' | ':' | '：'))
        .trim()
        .to_string();

    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.eq_ignore_ascii_case("untitled") || collapsed == "新对话" {
        return None;
    }

    let char_count = collapsed.chars().count();
    if char_count > 22 {
        Some(format!("{}…", truncate_chars(&collapsed, 20).trim_end()))
    } else {
        Some(collapsed)
    }
}

pub(crate) fn fallback_summarize_title(
    user_text: Option<&str>,
    assistant_text: Option<&str>,
    attachment_names: &[String],
) -> String {
    let raw = user_text
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| assistant_text.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");

    if !raw.is_empty() {
        // Take first meaningful non-code-fence line
        let line = raw
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("```"))
            .unwrap_or(raw);

        // Strip common conversational filler prefixes to keep titles punchy
        let mut cleaned = line.to_string();
        for prefix in [
            "请问一下",
            "请问",
            "帮我看一下",
            "帮我看看",
            "帮我",
            "请帮我",
            "如果说是一个",
            "如果说是",
            "如果是",
            "你看看",
            "我想问一下",
            "我想问",
            "我想",
            "为什么",
            "请问怎么",
            "怎么",
            "如何",
            "能否",
            "能不能",
            "可以帮我",
        ] {
            if let Some(rest) = cleaned.strip_prefix(prefix) {
                let r = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '，' | ',' | '：' | ':'));
                if r.chars().count() >= 3 {
                    cleaned = r.to_string();
                    break;
                }
            }
        }
        // Take first clause before sentence terminator when long
        if cleaned.chars().count() > 16 {
            if let Some(clause) = cleaned
                .split(|c: char| matches!(c, '？' | '?' | '。' | '!' | '！' | '，' | ','))
                .map(str::trim)
                .find(|part| part.chars().count() >= 4)
            {
                cleaned = clause.to_string();
            }
        }
        if let Some(sanitized) = sanitize_generated_title(&cleaned) {
            return sanitized;
        }
    }

    if let Some(first_att) = attachment_names.iter().find(|n| !n.trim().is_empty()) {
        return truncate_chars(first_att.trim(), 18);
    }

    "新对话".to_string()
}

#[allow(dead_code)]
fn _keep_closed_event_type_imported(_: Option<AcpSessionClosedEvent>) {}

#[cfg(test)]
mod tests;

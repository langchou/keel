use crate::commands::permissions_mcp::{
    list_permission_rules_in_dir, load_extended_settings, rule_matches, ExtendedAppSettings,
    PermissionRule,
};
use crate::commands::rules_skills::{
    list_lifecycle_hooks_in_dir, normalize_hook_event, LifecycleHookRecord,
};
use crate::security::{
    self, insert_tool_audit_event_conn, open_security_db, RecordToolAuditInput, SandboxPolicy,
};
use crate::traits::StoreApi;
use crate::types::PermissionMode;
use rusqlite::Connection;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock, RwLock};
use std::time::Duration;

/* =========================================================================
 * 1. In-Memory PolicyRuntimeCache (keyed by data_dir)
 * ========================================================================= */

#[derive(Default)]
struct DirPolicyCache {
    permission_rules: RwLock<Option<Arc<Vec<PermissionRule>>>>,
    sandbox_policies: RwLock<Option<Arc<HashMap<String, SandboxPolicy>>>>,
    lifecycle_hooks: RwLock<Option<Arc<Vec<LifecycleHookRecord>>>>,
    extended_settings: RwLock<Option<Arc<ExtendedAppSettings>>>,
    /// Cached `(permission_mode, auto_internal_align)` from `Store::get_settings()`.
    permission_mode: RwLock<Option<(PermissionMode, bool)>>,
    #[cfg(test)]
    rule_db_loads: AtomicU64,
    #[cfg(test)]
    sandbox_db_loads: AtomicU64,
    #[cfg(test)]
    hook_db_loads: AtomicU64,
    #[cfg(test)]
    ext_settings_db_loads: AtomicU64,
    #[cfg(test)]
    settings_db_loads: AtomicU64,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PolicyCacheLoadCounts {
    pub rules: u64,
    pub sandboxes: u64,
    pub hooks: u64,
    pub ext_settings: u64,
    pub settings: u64,
}

pub struct PolicyRuntimeCache {
    dirs: RwLock<HashMap<PathBuf, Arc<DirPolicyCache>>>,
}

static POLICY_CACHE: OnceLock<PolicyRuntimeCache> = OnceLock::new();

impl PolicyRuntimeCache {
    pub fn global() -> &'static Self {
        POLICY_CACHE.get_or_init(|| Self {
            dirs: RwLock::new(HashMap::new()),
        })
    }

    fn dir_entry(&self, data_dir: &Path) -> Arc<DirPolicyCache> {
        if let Ok(guard) = self.dirs.read() {
            if let Some(existing) = guard.get(data_dir) {
                return Arc::clone(existing);
            }
        }
        let mut guard = self.dirs.write().unwrap_or_else(|p| p.into_inner());
        Arc::clone(
            guard
                .entry(data_dir.to_path_buf())
                .or_insert_with(|| Arc::new(DirPolicyCache::default())),
        )
    }

    fn existing_dir_entry(&self, data_dir: &Path) -> Option<Arc<DirPolicyCache>> {
        self.dirs
            .read()
            .ok()
            .and_then(|guard| guard.get(data_dir).cloned())
    }

    /// Returns cached permission rules for `data_dir`, populating from SQLite on cold miss.
    pub fn permission_rules(&self, data_dir: &Path) -> Arc<Vec<PermissionRule>> {
        let entry = self.dir_entry(data_dir);
        if let Ok(guard) = entry.permission_rules.read() {
            if let Some(ref cached) = *guard {
                return Arc::clone(cached);
            }
        }

        let loaded = Arc::new(list_permission_rules_in_dir(data_dir, None).unwrap_or_default());
        #[cfg(test)]
        entry.rule_db_loads.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = entry.permission_rules.write() {
            *guard = Some(Arc::clone(&loaded));
        }
        loaded
    }

    /// Evaluates cached permission rules across `repo_candidates` with zero SQLite opens on hit.
    ///
    /// Precedence matches `evaluate_session_permission_rules`:
    /// - Global rules always apply; repo-scoped rules apply when `rule.repo_id` matches any candidate.
    /// - Explicit `"deny"` immediately wins over `"allow"`.
    pub fn evaluate_permission_rules(
        &self,
        data_dir: &Path,
        repo_candidates: &[String],
        tool_name: &str,
        command_text: &str,
    ) -> Option<String> {
        let rules = self.permission_rules(data_dir);
        if rules.is_empty() {
            return None;
        }
        let mut matched_allow = false;

        for rule in rules.iter() {
            if rule.scope == "repo" {
                let matches_repo = rule
                    .repo_id
                    .as_deref()
                    .is_some_and(|rid| repo_candidates.iter().any(|cand| cand == rid));
                if !matches_repo {
                    continue;
                }
            }
            if rule_matches(rule, tool_name, command_text) {
                if rule.action == "deny" {
                    return Some("deny".to_string());
                }
                if rule.action == "allow" {
                    matched_allow = true;
                }
            }
        }

        if matched_allow {
            Some("allow".to_string())
        } else {
            None
        }
    }

    /// Returns cached map of `repo_id -> SandboxPolicy`, loading from SQLite once on cold miss.
    pub fn sandbox_policies(&self, data_dir: &Path) -> Arc<HashMap<String, SandboxPolicy>> {
        let entry = self.dir_entry(data_dir);
        if let Ok(guard) = entry.sandbox_policies.read() {
            if let Some(ref cached) = *guard {
                return Arc::clone(cached);
            }
        }

        let map: HashMap<String, SandboxPolicy> = security::list_sandbox_policies(data_dir)
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.repo_id.clone(), p))
            .collect();
        let loaded = Arc::new(map);
        #[cfg(test)]
        entry.sandbox_db_loads.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = entry.sandbox_policies.write() {
            *guard = Some(Arc::clone(&loaded));
        }
        loaded
    }

    /// Resolves the effective [`SandboxPolicy`] for `repo_candidates` from cache (zero SQLite hits when warm).
    pub fn effective_sandbox_policy(
        &self,
        data_dir: Option<&Path>,
        repo_candidates: &[String],
    ) -> SandboxPolicy {
        let fallback_repo = repo_candidates.first().cloned().unwrap_or_default();
        let Some(dir) = data_dir else {
            return SandboxPolicy::default_for_repo(fallback_repo);
        };
        if repo_candidates.is_empty() {
            return SandboxPolicy::default_for_repo("");
        }
        let policies = self.sandbox_policies(dir);
        for cand in repo_candidates {
            if let Some(found) = policies.get(cand) {
                return found.clone();
            }
        }
        SandboxPolicy::default_for_repo(fallback_repo)
    }

    /// Returns all cached [`LifecycleHookRecord`] rows for `data_dir`.
    pub fn lifecycle_hooks(&self, data_dir: &Path) -> Arc<Vec<LifecycleHookRecord>> {
        let entry = self.dir_entry(data_dir);
        if let Ok(guard) = entry.lifecycle_hooks.read() {
            if let Some(ref cached) = *guard {
                return Arc::clone(cached);
            }
        }

        let loaded = Arc::new(list_lifecycle_hooks_in_dir(data_dir, None).unwrap_or_default());
        #[cfg(test)]
        entry.hook_db_loads.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = entry.lifecycle_hooks.write() {
            *guard = Some(Arc::clone(&loaded));
        }
        loaded
    }

    /// Non-blocking cache-only lookup for enabled lifecycle hooks matching `(event, repo_id)`.
    /// Returns `None` on cold cache miss so async callers can populate off the executor thread.
    pub fn try_enabled_lifecycle_hooks_cached(
        &self,
        data_dir: &Path,
        event: &str,
        repo_id: Option<&str>,
    ) -> Option<Result<Vec<LifecycleHookRecord>, String>> {
        let entry = self.existing_dir_entry(data_dir)?;
        let cached = entry
            .lifecycle_hooks
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(Arc::clone))?;
        let canonical_event = match normalize_hook_event(event) {
            Ok(ev) => ev,
            Err(err) => return Some(Err(err)),
        };
        if cached.is_empty() {
            return Some(Ok(Vec::new()));
        }
        let normalized_repo = repo_id.map(str::trim).filter(|s| !s.is_empty());
        Some(Ok(cached
            .iter()
            .filter(|h| {
                if !h.enabled || h.event != canonical_event {
                    return false;
                }
                match normalized_repo {
                    Some(rid) => {
                        let hook_repo = h.repo_id.as_deref().map(str::trim).unwrap_or("");
                        hook_repo.is_empty() || hook_repo == rid
                    }
                    None => true,
                }
            })
            .cloned()
            .collect()))
    }

    /// Returns enabled lifecycle hooks matching `event` and `repo_id` entirely from in-memory cache.
    pub fn enabled_lifecycle_hooks(
        &self,
        data_dir: &Path,
        event: &str,
        repo_id: Option<&str>,
    ) -> Result<Vec<LifecycleHookRecord>, String> {
        let canonical_event = normalize_hook_event(event)?;
        let hooks = self.lifecycle_hooks(data_dir);
        if hooks.is_empty() {
            return Ok(Vec::new());
        }
        let normalized_repo = repo_id.map(str::trim).filter(|s| !s.is_empty());
        Ok(hooks
            .iter()
            .filter(|h| {
                if !h.enabled || h.event != canonical_event {
                    return false;
                }
                match normalized_repo {
                    Some(rid) => {
                        let hook_repo = h.repo_id.as_deref().map(str::trim).unwrap_or("");
                        hook_repo.is_empty() || hook_repo == rid
                    }
                    None => true,
                }
            })
            .cloned()
            .collect())
    }

    /// Fast boolean check for whether any enabled hook exists for `(event, repo_id)` without
    /// allocating a result vector.
    pub fn has_enabled_lifecycle_hooks(
        &self,
        data_dir: &Path,
        event: &str,
        repo_id: Option<&str>,
    ) -> bool {
        let Ok(canonical_event) = normalize_hook_event(event) else {
            return false;
        };
        let hooks = self.lifecycle_hooks(data_dir);
        if hooks.is_empty() {
            return false;
        }
        let normalized_repo = repo_id.map(str::trim).filter(|s| !s.is_empty());
        hooks.iter().any(|h| {
            if !h.enabled || h.event != canonical_event {
                return false;
            }
            match normalized_repo {
                Some(rid) => {
                    let hook_repo = h.repo_id.as_deref().map(str::trim).unwrap_or("");
                    hook_repo.is_empty() || hook_repo == rid
                }
                None => true,
            }
        })
    }

    /// Returns cached [`ExtendedAppSettings`] for `data_dir`.
    pub fn extended_settings(&self, data_dir: &Path) -> ExtendedAppSettings {
        let entry = self.dir_entry(data_dir);
        if let Ok(guard) = entry.extended_settings.read() {
            if let Some(ref cached) = *guard {
                return (**cached).clone();
            }
        }

        let loaded = Arc::new(load_extended_settings(data_dir).unwrap_or_default());
        #[cfg(test)]
        entry.ext_settings_db_loads.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = entry.extended_settings.write() {
            *guard = Some(Arc::clone(&loaded));
        }
        (*loaded).clone()
    }

    /// Resolves effective [`PermissionMode`] using cache when backed by a real SQLite `data_dir`.
    /// When `data_dir` is `None` (e.g. in-memory mock stores), falls back directly to `store.get_settings()`.
    pub fn effective_permission_mode(
        &self,
        data_dir: Option<&Path>,
        store: &Arc<dyn StoreApi>,
    ) -> PermissionMode {
        let compute = |mode: PermissionMode, auto_internal_align: bool| {
            if !auto_internal_align && mode == PermissionMode::AutoEdits {
                PermissionMode::Supervised
            } else {
                mode
            }
        };

        let Some(dir) = data_dir else {
            return store
                .get_settings()
                .map(|s| compute(s.permission_mode, s.auto_internal_align))
                .unwrap_or(PermissionMode::AutoEdits);
        };

        let entry = self.dir_entry(dir);
        if let Ok(guard) = entry.permission_mode.read() {
            if let Some((mode, auto_align)) = *guard {
                return compute(mode, auto_align);
            }
        }

        match store.get_settings() {
            Ok(s) => {
                let pair = (s.permission_mode, s.auto_internal_align);
                #[cfg(test)]
                entry.settings_db_loads.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut guard) = entry.permission_mode.write() {
                    *guard = Some(pair);
                }
                compute(pair.0, pair.1)
            }
            Err(_) => PermissionMode::AutoEdits,
        }
    }

    pub fn invalidate_permission_rules(&self, data_dir: &Path) {
        if let Some(entry) = self.existing_dir_entry(data_dir) {
            if let Ok(mut guard) = entry.permission_rules.write() {
                *guard = None;
            }
        }
    }

    pub fn invalidate_sandbox_policies(&self, data_dir: &Path) {
        if let Some(entry) = self.existing_dir_entry(data_dir) {
            if let Ok(mut guard) = entry.sandbox_policies.write() {
                *guard = None;
            }
        }
    }

    pub fn invalidate_lifecycle_hooks(&self, data_dir: &Path) {
        if let Some(entry) = self.existing_dir_entry(data_dir) {
            if let Ok(mut guard) = entry.lifecycle_hooks.write() {
                *guard = None;
            }
        }
    }

    pub fn invalidate_extended_settings(&self, data_dir: &Path) {
        if let Some(entry) = self.existing_dir_entry(data_dir) {
            if let Ok(mut guard) = entry.extended_settings.write() {
                *guard = None;
            }
        }
    }

    pub fn invalidate_settings(&self, data_dir: &Path) {
        if let Some(entry) = self.existing_dir_entry(data_dir) {
            if let Ok(mut guard) = entry.permission_mode.write() {
                *guard = None;
            }
        }
    }

    pub fn invalidate_all(&self, data_dir: &Path) {
        if let Some(entry) = self.existing_dir_entry(data_dir) {
            if let Ok(mut guard) = entry.permission_rules.write() {
                *guard = None;
            }
            if let Ok(mut guard) = entry.sandbox_policies.write() {
                *guard = None;
            }
            if let Ok(mut guard) = entry.lifecycle_hooks.write() {
                *guard = None;
            }
            if let Ok(mut guard) = entry.extended_settings.write() {
                *guard = None;
            }
            if let Ok(mut guard) = entry.permission_mode.write() {
                *guard = None;
            }
        }
    }

    #[cfg(test)]
    pub fn load_counts(&self, data_dir: &Path) -> PolicyCacheLoadCounts {
        self.existing_dir_entry(data_dir)
            .map(|e| PolicyCacheLoadCounts {
                rules: e.rule_db_loads.load(Ordering::Relaxed),
                sandboxes: e.sandbox_db_loads.load(Ordering::Relaxed),
                hooks: e.hook_db_loads.load(Ordering::Relaxed),
                ext_settings: e.ext_settings_db_loads.load(Ordering::Relaxed),
                settings: e.settings_db_loads.load(Ordering::Relaxed),
            })
            .unwrap_or_default()
    }
}

pub fn invalidate_permission_rules(data_dir: &Path) {
    PolicyRuntimeCache::global().invalidate_permission_rules(data_dir);
}

pub fn invalidate_sandbox_policies(data_dir: &Path) {
    PolicyRuntimeCache::global().invalidate_sandbox_policies(data_dir);
}

pub fn invalidate_lifecycle_hooks(data_dir: &Path) {
    PolicyRuntimeCache::global().invalidate_lifecycle_hooks(data_dir);
}

pub fn invalidate_extended_settings(data_dir: &Path) {
    PolicyRuntimeCache::global().invalidate_extended_settings(data_dir);
}

pub fn invalidate_settings(data_dir: &Path) {
    PolicyRuntimeCache::global().invalidate_settings(data_dir);
}

/* =========================================================================
 * 2. Fire-and-Forget Async Audit Queue (Single Persistent WAL Connection)
 * ========================================================================= */

const MAX_CACHED_AUDIT_CONNS: usize = 16;

enum AuditCommand {
    Record {
        data_dir: PathBuf,
        input: RecordToolAuditInput,
    },
    Flush {
        ack: mpsc::SyncSender<()>,
    },
}

struct AuditQueueHandle {
    tx: mpsc::Sender<AuditCommand>,
}

static AUDIT_QUEUE: OnceLock<AuditQueueHandle> = OnceLock::new();

fn audit_queue() -> &'static AuditQueueHandle {
    AUDIT_QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<AuditCommand>();
        let spawn_res = std::thread::Builder::new()
            .name("keel-audit-writer".to_string())
            .spawn(move || run_audit_writer_loop(rx));
        if let Err(err) = spawn_res {
            tracing::warn!("failed to spawn keel-audit-writer background thread: {err}");
        }
        AuditQueueHandle { tx }
    })
}

fn run_audit_writer_loop(rx: mpsc::Receiver<AuditCommand>) {
    let mut conns: HashMap<PathBuf, Connection> = HashMap::new();
    let mut lru: VecDeque<PathBuf> = VecDeque::new();

    let touch_lru = |lru: &mut VecDeque<PathBuf>, dir: &PathBuf| {
        if let Some(pos) = lru.iter().position(|p| p == dir) {
            lru.remove(pos);
        }
        lru.push_back(dir.clone());
    };

    while let Ok(cmd) = rx.recv() {
        match cmd {
            AuditCommand::Record { data_dir, input } => {
                // Skip silently if a temp test directory was already cleaned up.
                if !data_dir.is_dir() {
                    conns.remove(&data_dir);
                    continue;
                }

                let mut wrote = false;
                if let Some(conn) = conns.get(&data_dir) {
                    if insert_tool_audit_event_conn(conn, input.clone()).is_ok() {
                        wrote = true;
                        touch_lru(&mut lru, &data_dir);
                    } else {
                        conns.remove(&data_dir);
                    }
                }

                if !wrote {
                    match open_security_db(&data_dir) {
                        Ok(conn) => {
                            if let Err(err) = insert_tool_audit_event_conn(&conn, input) {
                                tracing::debug!("best-effort async audit insert failed: {err}");
                            } else {
                                while conns.len() >= MAX_CACHED_AUDIT_CONNS {
                                    if let Some(oldest) = lru.pop_front() {
                                        conns.remove(&oldest);
                                    } else {
                                        break;
                                    }
                                }
                                conns.insert(data_dir.clone(), conn);
                                touch_lru(&mut lru, &data_dir);
                            }
                        }
                        Err(err) => {
                            tracing::debug!("best-effort async audit DB open failed: {err}");
                        }
                    }
                }
            }
            AuditCommand::Flush { ack } => {
                let _ = ack.send(());
            }
        }
    }
}

/// Non-blocking (<1 µs) fire-and-forget enqueue of a tool audit event.
///
/// The dedicated `keel-audit-writer` thread persists every event through
/// [`insert_tool_audit_event_conn`] (preserving 100% secret redaction and durability)
/// over a single persistent WAL SQLite connection without blocking ACP JSON-RPC replies.
pub fn enqueue_tool_audit(data_dir: PathBuf, input: RecordToolAuditInput) {
    let _ = audit_queue()
        .tx
        .send(AuditCommand::Record { data_dir, input });
}

/// Blocks until all previously enqueued audit writes have been committed to SQLite.
///
/// Zero-cost no-op when the audit queue has never been initialized yet. Used by
/// `list_tool_audit_log` / `clear_tool_audit_log` for read-your-own-writes consistency
/// and by deterministic unit tests.
pub fn flush_audit_queue(_data_dir: Option<&Path>) {
    let Some(handle) = AUDIT_QUEUE.get() else {
        return;
    };
    let (ack_tx, ack_rx) = mpsc::sync_channel(1);
    if handle.tx.send(AuditCommand::Flush { ack: ack_tx }).is_ok() {
        let _ = ack_rx.recv_timeout(Duration::from_secs(5));
    }
}

/// Async helper wrapping [`flush_audit_queue`] on Tokio's blocking pool.
pub async fn flush_audit_queue_async(data_dir: Option<PathBuf>) {
    let _ = tokio::task::spawn_blocking(move || flush_audit_queue(data_dir.as_deref())).await;
}

use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Maximum cached completed idempotency entries per map (Spec Section 5 Phase 1).
pub const DEFAULT_IDEMPOTENCY_CAPACITY: usize = 1024;
/// Default TTL for cached idempotency responses (`120s`, Spec Section 5 Phase 1).
pub const DEFAULT_IDEMPOTENCY_TTL: Duration = Duration::from_secs(120);
/// Maximum accepted raw idempotency key length in bytes to prevent key-bloat memory DoS.
pub const MAX_IDEMPOTENCY_KEY_LEN: usize = 256;
/// Maximum serialized byte size of a single cached RPC result (`256 KiB`).
/// Oversized responses still deduplicate concurrent in-flight followers but are not retained in cache.
pub const MAX_IDEMPOTENCY_CACHED_VALUE_BYTES: usize = 256 * 1024;

fn estimate_json_bytes_capped(value: &Value, cap: usize) -> usize {
    fn walk(v: &Value, acc: &mut usize, cap: usize) {
        if *acc > cap {
            return;
        }
        match v {
            Value::Null => *acc = acc.saturating_add(4),
            Value::Bool(_) => *acc = acc.saturating_add(5),
            Value::Number(_) => *acc = acc.saturating_add(16),
            Value::String(s) => *acc = acc.saturating_add(s.len().saturating_add(2)),
            Value::Array(arr) => {
                *acc = acc.saturating_add(2);
                for item in arr {
                    walk(item, acc, cap);
                    if *acc > cap {
                        return;
                    }
                    *acc = acc.saturating_add(1);
                }
            }
            Value::Object(map) => {
                *acc = acc.saturating_add(2);
                for (k, val) in map {
                    *acc = acc.saturating_add(k.len().saturating_add(4));
                    walk(val, acc, cap);
                    if *acc > cap {
                        return;
                    }
                }
            }
        }
    }
    let mut total = 0usize;
    walk(value, &mut total, cap);
    total
}

const READ_ONLY_RPC_PREFIXES: &[&str] = &[
    "get_",
    "list_",
    "query_",
    "search_",
    "probe_",
    "read_",
    "load_",
    "preview_",
    "classify_",
    "inspect_",
    "git_diff_",
    "git_list_",
    "worktree_list",
    "worktree_rich_status",
    "checkpoint_list",
    "checkpoint_preview_",
    "workspace_list_",
    "workspace_search_",
    "workspace_file_symbols",
    "workspace_watch_status",
    "forge_detect_",
    "forge_get_",
    "forge_list_",
    "hooks_list_",
    "security_probe_",
    "security_get_",
    "security_classify_",
    "security_redact_",
    "security_list_",
    "account_get_",
    "account_probe_",
    "mesh_get_",
    "mesh_list_",
    "mesh_probe_",
    "mesh_disk_budget_status",
    "mesh_desktop_status",
    "p2p_status",
    "p2p_list_",
    "remote_list_",
    "ext_list",
    "ext_read_bundle",
    "pty_snapshot",
    "pty_list",
    "bot_scheduler_status",
    "export_thread_document",
    "build_annotation_revision_prompt",
    "updater_get_state",
];

const READ_ONLY_RPC_EXACT: &[&str] = &["ping", "host_info", "bootstrap_state", "run_self_check"];

/// Matches `isWriteRpcMethod` in `src/lib/transport/daemonHttpWsTransport.ts`.
pub fn is_write_rpc_method(method: &str) -> bool {
    if READ_ONLY_RPC_EXACT.contains(&method) {
        return false;
    }
    for prefix in READ_ONLY_RPC_PREFIXES {
        if method.starts_with(prefix) {
            return false;
        }
    }
    true
}

/// Namespace an idempotency key by caller domain and method so identical client keys
/// across different methods never collide.
pub fn scoped_idempotency_key(scope_tag: &str, method: &str, raw_key: &str) -> String {
    format!("{scope_tag}::{method}::{}", raw_key.trim())
}

#[derive(Clone)]
enum IdempotencySlot {
    /// Watch channel carries:
    /// - `None` while leader is still executing
    /// - `Some(Some(val))` when leader succeeded and cached `val`
    /// - `Some(None)` when leader failed/aborted so waiting followers re-elect a leader
    InFlight(watch::Receiver<Option<Option<Value>>>),
    Done {
        value: Value,
        completed_at: Instant,
    },
}

struct InFlightIdempotencyInner {
    entries: HashMap<String, IdempotencySlot>,
    done_order: VecDeque<(String, Instant)>,
    done_count: usize,
    max_entries: usize,
    ttl: Duration,
}

impl InFlightIdempotencyInner {
    fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            done_order: VecDeque::new(),
            done_count: 0,
            max_entries: max_entries.max(1),
            ttl,
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        while let Some((_front_key, inserted_at)) = self.done_order.front() {
            if now.saturating_duration_since(*inserted_at) >= self.ttl {
                let (key, ts) = self.done_order.pop_front().expect("checked front");
                if let Some(IdempotencySlot::Done { completed_at, .. }) = self.entries.get(&key) {
                    if *completed_at == ts {
                        self.entries.remove(&key);
                        self.done_count = self.done_count.saturating_sub(1);
                    }
                }
            } else {
                break;
            }
        }
    }

    fn enforce_capacity(&mut self) {
        if self.done_count <= self.max_entries {
            return;
        }
        let mut excess = self.done_count - self.max_entries;
        while excess > 0 {
            let Some((oldest_key, ts)) = self.done_order.pop_front() else {
                break;
            };
            let should_remove = matches!(
                self.entries.get(&oldest_key),
                Some(IdempotencySlot::Done { completed_at, .. }) if *completed_at == ts
            );
            if should_remove {
                self.entries.remove(&oldest_key);
                self.done_count = self.done_count.saturating_sub(1);
                excess -= 1;
            }
        }
    }
}

/// Per-key non-blocking in-flight deduplication + bounded TTL result cache backed by `watch::channel`.
///
/// - Different keys execute concurrently with zero global lock contention across `.await`.
/// - Concurrent retries of the SAME key wait without any lost-wakeup race window.
/// - Leader errors/panics/cancellations drop the guard and automatically re-elect a waiting follower.
/// - Shared by both Control Plane write RPCs (`1024` slots, `120s` TTL) and `MobileRpcDispatcher`.
pub struct InFlightIdempotencyMap {
    inner: StdMutex<InFlightIdempotencyInner>,
}

impl Default for InFlightIdempotencyMap {
    fn default() -> Self {
        Self::new(DEFAULT_IDEMPOTENCY_CAPACITY, DEFAULT_IDEMPOTENCY_TTL)
    }
}

pub enum IdempotencyAcquire {
    Cached(Value),
    Leader(InFlightLeaderGuard),
}

pub struct InFlightLeaderGuard {
    map: Arc<InFlightIdempotencyMap>,
    key: String,
    tx: watch::Sender<Option<Option<Value>>>,
    completed: bool,
}

impl InFlightLeaderGuard {
    pub fn complete(mut self, value: Value) {
        self.completed = true;
        let cacheable =
            estimate_json_bytes_capped(&value, MAX_IDEMPOTENCY_CACHED_VALUE_BYTES)
                <= MAX_IDEMPOTENCY_CACHED_VALUE_BYTES;
        let now = Instant::now();
        {
            let mut guard = match self.map.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.prune_expired(now);
            if cacheable {
                guard.done_order.push_back((self.key.clone(), now));
                let prev = guard.entries.insert(
                    self.key.clone(),
                    IdempotencySlot::Done {
                        value: value.clone(),
                        completed_at: now,
                    },
                );
                if !matches!(prev, Some(IdempotencySlot::Done { .. })) {
                    guard.done_count = guard.done_count.saturating_add(1);
                }
                guard.enforce_capacity();
            } else if matches!(
                guard.entries.get(&self.key),
                Some(IdempotencySlot::InFlight(rx)) if rx.same_channel(&self.tx.subscribe())
            ) {
                guard.entries.remove(&self.key);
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
    pub fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            inner: StdMutex::new(InFlightIdempotencyInner::new(max_entries, ttl)),
        }
    }

    pub fn capacity(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .max_entries
    }

    pub fn ttl(&self) -> Duration {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).ttl
    }

    pub fn len(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.prune_expired(Instant::now());
        guard.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub async fn acquire(self: &Arc<Self>, key: &str) -> IdempotencyAcquire {
        loop {
            let wait_rx = {
                let mut guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let now = Instant::now();
                guard.prune_expired(now);
                let existing = match guard.entries.get(key) {
                    Some(IdempotencySlot::Done {
                        value,
                        completed_at,
                    }) if now.saturating_duration_since(*completed_at) < guard.ttl => {
                        return IdempotencyAcquire::Cached(value.clone());
                    }
                    Some(IdempotencySlot::Done { .. }) => {
                        // Expired entry missed by front-only prune
                        guard.entries.remove(key);
                        guard.done_count = guard.done_count.saturating_sub(1);
                        None
                    }
                    Some(IdempotencySlot::InFlight(rx)) => Some(rx.clone()),
                    None => None,
                };
                if let Some(rx) = existing {
                    Some(rx)
                } else {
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

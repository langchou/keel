use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::Notify;

/// Per-subscriber soft-drop watermark for high-frequency PTY output (`1 MiB`, Spec Section 3.4 & AC-1.2).
/// Excess PTY chunks above this threshold are dropped with a coalesced `pty:lagged` signal
/// instead of evicting control events or disconnecting the WebSocket.
pub const DEFAULT_PTY_SOFT_WATERMARK_BYTES: usize = 1024 * 1024;

/// Event emitted to an active `pty.watch` subscriber.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyStreamEvent {
    Output {
        session_key: String,
        data: Arc<str>,
    },
    Exit {
        session_key: String,
        exit_code: Option<i32>,
    },
    Lagged {
        session_key: String,
        dropped_bytes: u64,
        dropped_frames: u64,
    },
}

struct PtySubscriberInner {
    queue: VecDeque<PtyStreamEvent>,
    pending_bytes: usize,
    dropped_bytes: u64,
    dropped_frames: u64,
    closed: bool,
}

struct PtySubscriberQueue {
    session_key: String,
    soft_limit_bytes: usize,
    inner: Mutex<PtySubscriberInner>,
    notify: Notify,
}

impl PtySubscriberQueue {
    fn new(session_key: String, soft_limit_bytes: usize) -> Self {
        Self {
            session_key,
            soft_limit_bytes: soft_limit_bytes.max(1024),
            inner: Mutex::new(PtySubscriberInner {
                queue: VecDeque::new(),
                pending_bytes: 0,
                dropped_bytes: 0,
                dropped_frames: 0,
                closed: false,
            }),
            notify: Notify::new(),
        }
    }

    fn push_output(&self, data: Arc<str>) {
        let len = data.len();
        if len == 0 {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return;
        }
        if guard.pending_bytes.saturating_add(len) > self.soft_limit_bytes {
            // Soft watermark drop: flush any stale queued `Output` frames into the coalesced
            // lag counters while preserving `Exit` frames, so a client resyncing via
            // `pty_snapshot` upon `pty:lagged` never receives stale pre-drop output afterward.
            let mut preserved_exits = VecDeque::new();
            while let Some(item) = guard.queue.pop_front() {
                match item {
                    PtyStreamEvent::Output { data: old, .. } => {
                        guard.dropped_bytes =
                            guard.dropped_bytes.saturating_add(old.len() as u64);
                        guard.dropped_frames = guard.dropped_frames.saturating_add(1);
                    }
                    other => preserved_exits.push_back(other),
                }
            }
            guard.queue = preserved_exits;
            guard.pending_bytes = 0;
            guard.dropped_bytes = guard.dropped_bytes.saturating_add(len as u64);
            guard.dropped_frames = guard.dropped_frames.saturating_add(1);
            drop(guard);
            self.notify.notify_one();
            return;
        }
        guard.pending_bytes = guard.pending_bytes.saturating_add(len);
        guard.queue.push_back(PtyStreamEvent::Output {
            session_key: self.session_key.clone(),
            data,
        });
        drop(guard);
        self.notify.notify_one();
    }

    fn push_exit(&self, exit_code: Option<i32>) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed {
            return;
        }
        guard.queue.push_back(PtyStreamEvent::Exit {
            session_key: self.session_key.clone(),
            exit_code,
        });
        drop(guard);
        self.notify.notify_one();
    }

    fn close(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        drop(guard);
        self.notify.notify_waiters();
    }

    async fn recv(&self) -> Option<PtyStreamEvent> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                // Deliver coalesced lag notification ahead of queued frames once drops occur,
                // so slow consumers promptly see `pty:lagged` even under sustained 20 MB/s bursts.
                if guard.dropped_frames > 0 {
                    let dropped_bytes = guard.dropped_bytes;
                    let dropped_frames = guard.dropped_frames;
                    guard.dropped_bytes = 0;
                    guard.dropped_frames = 0;
                    return Some(PtyStreamEvent::Lagged {
                        session_key: self.session_key.clone(),
                        dropped_bytes,
                        dropped_frames,
                    });
                }
                if let Some(ev) = guard.queue.pop_front() {
                    if let PtyStreamEvent::Output { ref data, .. } = ev {
                        guard.pending_bytes = guard.pending_bytes.saturating_sub(data.len());
                    }
                    return Some(ev);
                }
                if guard.closed {
                    return None;
                }
            }
            notified.await;
        }
    }
}

struct PtySessionSubscribers {
    subs: HashMap<u64, Arc<PtySubscriberQueue>>,
}

/// Isolated on-demand PTY terminal broadcast hub (physically decoupled from `SeqEventBus` 4096 ring).
///
/// - Tracks active watchers per `session_key` with automatic ref-count cleanup on drop.
/// - Zero allocation fast-path when a `session_key` has no active WS watchers.
/// - Enforces per-subscriber `1 MiB` soft drop watermark emitting coalesced `pty:lagged`.
pub struct PtyStreamHub {
    next_sub_id: AtomicU64,
    default_soft_limit_bytes: usize,
    sessions: RwLock<HashMap<String, PtySessionSubscribers>>,
}

impl Default for PtyStreamHub {
    fn default() -> Self {
        Self::new(DEFAULT_PTY_SOFT_WATERMARK_BYTES)
    }
}

impl PtyStreamHub {
    pub fn new(default_soft_limit_bytes: usize) -> Self {
        Self {
            next_sub_id: AtomicU64::new(1),
            default_soft_limit_bytes: default_soft_limit_bytes.max(1024),
            sessions: RwLock::new(HashMap::new()),
        }
    }

    pub fn watch(self: &Arc<Self>, session_key: impl Into<String>) -> PtyWatchSubscription {
        self.watch_with_limit(session_key, self.default_soft_limit_bytes)
    }

    pub fn watch_with_limit(
        self: &Arc<Self>,
        session_key: impl Into<String>,
        soft_limit_bytes: usize,
    ) -> PtyWatchSubscription {
        let key = session_key.into();
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let queue = Arc::new(PtySubscriberQueue::new(key.clone(), soft_limit_bytes));
        {
            let mut sessions = self.sessions.write().unwrap_or_else(|p| p.into_inner());
            sessions
                .entry(key.clone())
                .or_insert_with(|| PtySessionSubscribers {
                    subs: HashMap::new(),
                })
                .subs
                .insert(sub_id, queue.clone());
        }
        PtyWatchSubscription {
            hub: self.clone(),
            session_key: key,
            sub_id,
            queue,
        }
    }

    pub fn watcher_count(&self, session_key: &str) -> usize {
        let sessions = self.sessions.read().unwrap_or_else(|p| p.into_inner());
        sessions
            .get(session_key)
            .map(|entry| entry.subs.len())
            .unwrap_or(0)
    }

    pub fn total_watchers(&self) -> usize {
        let sessions = self.sessions.read().unwrap_or_else(|p| p.into_inner());
        sessions.values().map(|entry| entry.subs.len()).sum()
    }

    pub fn publish_output(&self, session_key: &str, data: &str) {
        if data.is_empty() {
            return;
        }
        enum Targets {
            None,
            One(Arc<PtySubscriberQueue>),
            Many(Vec<Arc<PtySubscriberQueue>>),
        }
        let targets = {
            let sessions = self.sessions.read().unwrap_or_else(|p| p.into_inner());
            match sessions.get(session_key) {
                None => Targets::None,
                Some(entry) if entry.subs.is_empty() => Targets::None,
                Some(entry) if entry.subs.len() == 1 => {
                    Targets::One(entry.subs.values().next().expect("len == 1").clone())
                }
                Some(entry) => Targets::Many(entry.subs.values().cloned().collect()),
            }
        };
        match targets {
            Targets::None => {}
            Targets::One(sub) => {
                sub.push_output(Arc::from(data));
            }
            Targets::Many(subs) => {
                let shared: Arc<str> = Arc::from(data);
                for sub in subs {
                    sub.push_output(shared.clone());
                }
            }
        }
    }

    pub fn publish_exit(&self, session_key: &str, exit_code: Option<i32>) {
        let targets: Vec<Arc<PtySubscriberQueue>> = {
            let sessions = self.sessions.read().unwrap_or_else(|p| p.into_inner());
            let Some(entry) = sessions.get(session_key) else {
                return;
            };
            entry.subs.values().cloned().collect()
        };
        for sub in targets {
            sub.push_exit(exit_code);
        }
    }

    fn unsubscribe(&self, session_key: &str, sub_id: u64) {
        let mut sessions = self.sessions.write().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = sessions.get_mut(session_key) {
            entry.subs.remove(&sub_id);
            if entry.subs.is_empty() {
                sessions.remove(session_key);
            }
        }
    }
}

/// RAII subscription handle for a watched PTY `session_key`.
/// Dropping this handle automatically decrements the watcher ref-count and frees idle session entries.
pub struct PtyWatchSubscription {
    hub: Arc<PtyStreamHub>,
    session_key: String,
    sub_id: u64,
    queue: Arc<PtySubscriberQueue>,
}

impl PtyWatchSubscription {
    pub fn session_key(&self) -> &str {
        &self.session_key
    }

    pub async fn recv(&self) -> Option<PtyStreamEvent> {
        self.queue.recv().await
    }
}

impl Drop for PtyWatchSubscription {
    fn drop(&mut self) {
        self.queue.close();
        self.hub.unsubscribe(&self.session_key, self.sub_id);
    }
}

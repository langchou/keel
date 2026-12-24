use crate::store::Store;
use crate::types::AcpPermissionRequestEvent;
use chrono::{SecondsFormat, Utc};
use rusqlite::params;
use std::collections::HashMap;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone)]
struct PendingEntry {
    order: u64,
    event: AcpPermissionRequestEvent,
}

enum PersistOp {
    Upsert {
        event: AcpPermissionRequestEvent,
        created_at: String,
    },
    DeleteRequest(String),
    DeleteSession(String),
    DeleteThread(String),
    PurgeAll,
    Flush(std_mpsc::SyncSender<()>),
}

/// Kernel-resident registry of unresolved `AcpPermissionRequestEvent` items.
///
/// Backed by an in-memory map for fast `hello` / `get_pending_approvals` hydration plus
/// a lightweight SQLite table (`pending_acp_permissions`) written asynchronously through a
/// single ordered persistence worker thread (zero blocking SQLite I/O on Tokio worker threads
/// and strictly preserving in-memory mutation order in SQLite). Leftover rows from previous
/// runs are automatically purged on process startup.
pub struct PendingApprovalsRegistry {
    store: Arc<Store>,
    inner: RwLock<(u64, HashMap<String, PendingEntry>)>,
    persist_tx: std_mpsc::Sender<PersistOp>,
}

impl PendingApprovalsRegistry {
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        let (persist_tx, persist_rx) = std_mpsc::channel::<PersistOp>();
        let store_for_worker = store.clone();
        let _ = std::thread::Builder::new()
            .name("keel-pending-approvals-db".to_string())
            .spawn(move || {
                while let Ok(op) = persist_rx.recv() {
                    Self::apply_persist_op(&store_for_worker, op);
                }
            });

        let registry = Arc::new(Self {
            store,
            inner: RwLock::new((0, HashMap::new())),
            persist_tx,
        });
        registry.purge_stale_on_startup();
        registry
    }

    fn apply_persist_op(store: &Store, op: PersistOp) {
        match op {
            PersistOp::Upsert { event, created_at } => {
                let options_json =
                    serde_json::to_string(&event.options).unwrap_or_else(|_| "[]".into());
                if let Ok(conn) = store.lock_conn() {
                    let _ = conn.execute(
                        r#"
                        INSERT OR REPLACE INTO pending_acp_permissions (
                            request_id, session_id, thread_id, engine, title, description, options_json, created_at
                        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                        "#,
                        params![
                            event.request_id,
                            event.session_id,
                            event.thread_id,
                            event.engine.as_str(),
                            event.title,
                            event.description,
                            options_json,
                            created_at,
                        ],
                    );
                }
            }
            PersistOp::DeleteRequest(request_id) => {
                if let Ok(conn) = store.lock_conn() {
                    let _ = conn.execute(
                        "DELETE FROM pending_acp_permissions WHERE request_id = ?1",
                        params![request_id],
                    );
                }
            }
            PersistOp::DeleteSession(session_id) => {
                if let Ok(conn) = store.lock_conn() {
                    let _ = conn.execute(
                        "DELETE FROM pending_acp_permissions WHERE session_id = ?1",
                        params![session_id],
                    );
                }
            }
            PersistOp::DeleteThread(thread_id) => {
                if let Ok(conn) = store.lock_conn() {
                    let _ = conn.execute(
                        "DELETE FROM pending_acp_permissions WHERE thread_id = ?1",
                        params![thread_id],
                    );
                }
            }
            PersistOp::PurgeAll => {
                if let Ok(conn) = store.lock_conn() {
                    let _ = conn.execute("DELETE FROM pending_acp_permissions", []);
                }
            }
            PersistOp::Flush(ack) => {
                let _ = ack.send(());
            }
        }
    }

    /// Wait until all queued SQLite persistence writes have been flushed to disk.
    pub fn flush_persistence(&self) {
        let (ack_tx, ack_rx) = std_mpsc::sync_channel(1);
        if self.persist_tx.send(PersistOp::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv();
        }
    }

    /// Remove any leftover persisted permission rows from a previous process invocation.
    pub fn purge_stale_on_startup(&self) {
        if let Ok(conn) = self.store.lock_conn() {
            let _ = conn.execute("DELETE FROM pending_acp_permissions", []);
        }
        let _ = self.persist_tx.send(PersistOp::PurgeAll);
    }

    pub fn register(&self, event: AcpPermissionRequestEvent) {
        let req_id = event.request_id.clone();
        if req_id.trim().is_empty() {
            return;
        }
        let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        guard.0 = guard.0.saturating_add(1);
        let order = guard.0;
        guard.1.insert(
            req_id,
            PendingEntry {
                order,
                event: event.clone(),
            },
        );
        // Enqueue DB write while holding the write lock so SQLite mutation order strictly
        // matches in-memory mutation order (eliminating concurrent register/resolve races).
        let _ = self
            .persist_tx
            .send(PersistOp::Upsert { event, created_at });
    }

    pub fn resolve(&self, request_id: &str) -> bool {
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let removed = guard.1.remove(request_id).is_some();
        let _ = self
            .persist_tx
            .send(PersistOp::DeleteRequest(request_id.to_string()));
        removed
    }

    pub fn clear_session(&self, session_id: &str) -> usize {
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let before = guard.1.len();
        guard
            .1
            .retain(|_, entry| entry.event.session_id != session_id);
        let removed_count = before.saturating_sub(guard.1.len());
        if removed_count > 0 {
            let _ = self
                .persist_tx
                .send(PersistOp::DeleteSession(session_id.to_string()));
        }
        removed_count
    }

    pub fn clear_thread(&self, thread_id: &str) -> usize {
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let before = guard.1.len();
        guard
            .1
            .retain(|_, entry| entry.event.thread_id != thread_id);
        let removed_count = before.saturating_sub(guard.1.len());
        if removed_count > 0 {
            let _ = self
                .persist_tx
                .send(PersistOp::DeleteThread(thread_id.to_string()));
        }
        removed_count
    }

    pub fn lookup(&self, request_id: &str) -> Option<AcpPermissionRequestEvent> {
        let guard = self.inner.read().unwrap_or_else(|p| p.into_inner());
        guard.1.get(request_id).map(|e| e.event.clone())
    }

    pub fn list(&self, thread_id: Option<&str>) -> Vec<AcpPermissionRequestEvent> {
        let filter = thread_id.map(str::trim).filter(|s| !s.is_empty());
        let mut items: Vec<PendingEntry> = {
            let guard = self.inner.read().unwrap_or_else(|p| p.into_inner());
            guard
                .1
                .values()
                .filter(|entry| match filter {
                    Some(tid) => entry.event.thread_id == tid,
                    None => true,
                })
                .cloned()
                .collect()
        };
        items.sort_by_key(|e| e.order);
        items.into_iter().map(|e| e.event).collect()
    }

    pub fn count(&self) -> usize {
        self.inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .1
            .len()
    }
}

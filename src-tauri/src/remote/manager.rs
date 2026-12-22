use crate::remote::p2p::{load_or_create_secret_key, KeelP2pClient, P2pRelayConfig, RemoteHostConn};
use crate::remote::protocol::ServerFrame;
use crate::store::Store;
use crate::traits::EventSink;
use crate::types::{DeviceScope, RemoteHostRecord, RemoteHostStatus};
use anyhow::{anyhow, Result};
use iroh::EndpointAddr;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

struct ActiveRemoteEntry {
    conn: Arc<RemoteHostConn>,
    state: String,
    last_seq: u64,
    error: Option<String>,
    stream_task: Option<JoinHandle<()>>,
}

/// Manages outbound `iroh` P2P connections from a Keel client (Desktop or future UniFFI Mobile)
/// to one or more paired permanent Keel hosts (`keel-server` or shared desktops).
pub struct RemoteHostManager {
    store: Arc<Store>,
    events: Arc<dyn EventSink>,
    relay: P2pRelayConfig,
    client: AsyncMutex<Option<Arc<KeelP2pClient>>>,
    active: Arc<Mutex<HashMap<String, ActiveRemoteEntry>>>,
}

impl RemoteHostManager {
    pub fn new(store: Arc<Store>, events: Arc<dyn EventSink>) -> Arc<Self> {
        Self::with_relay(store, events, P2pRelayConfig::DefaultN0)
    }

    pub fn with_relay(
        store: Arc<Store>,
        events: Arc<dyn EventSink>,
        relay: P2pRelayConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            events,
            relay,
            client: AsyncMutex::new(None),
            active: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    async fn ensure_client(&self) -> Result<Arc<KeelP2pClient>> {
        let mut guard = self.client.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let secret_key = load_or_create_secret_key(self.store.data_dir())?;
        let client = Arc::new(KeelP2pClient::start(secret_key, self.relay.clone()).await?);
        *guard = Some(client.clone());
        Ok(client)
    }

    fn emit_host_status(
        &self,
        host_id: &str,
        state: &str,
        last_seq: u64,
        error: Option<String>,
    ) {
        self.events.emit_json(
            "remote:host_status",
            json!({
                "hostId": host_id,
                "state": state,
                "lastSeq": last_seq,
                "error": error,
            }),
        );
    }

    fn spawn_event_forwarder(
        self: &Arc<Self>,
        host_id: String,
        conn: Arc<RemoteHostConn>,
        since_seq: u64,
    ) -> JoinHandle<()> {
        let mgr = self.clone();
        tokio::spawn(async move {
            let mut stream = match conn.subscribe_events(since_seq).await {
                Ok(s) => s,
                Err(err) => {
                    let msg = err.to_string();
                    if let Ok(mut map) = mgr.active.lock() {
                        if let Some(entry) = map.get_mut(&host_id) {
                            entry.state = "offline".to_string();
                            entry.error = Some(msg.clone());
                        }
                    }
                    mgr.emit_host_status(&host_id, "offline", since_seq, Some(msg));
                    return;
                }
            };

            let mut cur_seq = since_seq;
            loop {
                match stream.next().await {
                    Ok(Some(ServerFrame::Event(ev))) => {
                        cur_seq = ev.seq;
                        if let Ok(mut map) = mgr.active.lock() {
                            if let Some(entry) = map.get_mut(&host_id) {
                                entry.last_seq = cur_seq;
                                entry.state = "connected".to_string();
                                entry.error = None;
                            }
                        }
                        let _ = mgr.store.update_remote_host_seq(&host_id, cur_seq);
                        mgr.events.emit_json(
                            "remote:host_event",
                            json!({
                                "hostId": host_id,
                                "seq": ev.seq,
                                "timestamp": ev.timestamp,
                                "event": ev.event,
                                "payload": ev.payload,
                            }),
                        );
                    }
                    Ok(Some(ServerFrame::ReplayGap {
                        oldest_available_seq,
                        latest_seq,
                    })) => {
                        cur_seq = latest_seq;
                        let _ = mgr.store.update_remote_host_seq(&host_id, cur_seq);
                        mgr.events.emit_json(
                            "remote:host_replay_gap",
                            json!({
                                "hostId": host_id,
                                "oldestAvailableSeq": oldest_available_seq,
                                "latestSeq": latest_seq,
                            }),
                        );
                    }
                    Ok(Some(ServerFrame::Error { code, message })) => {
                        let full = format!("{code}: {message}");
                        if let Ok(mut map) = mgr.active.lock() {
                            if let Some(entry) = map.get_mut(&host_id) {
                                entry.state = "offline".to_string();
                                entry.error = Some(full.clone());
                            }
                        }
                        mgr.emit_host_status(&host_id, "offline", cur_seq, Some(full));
                        break;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        let should_emit = if let Ok(mut map) = mgr.active.lock() {
                            if let Some(entry) = map.get_mut(&host_id) {
                                entry.state = "offline".to_string();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if should_emit {
                            mgr.emit_host_status(&host_id, "offline", cur_seq, None);
                        }
                        break;
                    }
                }
            }
        })
    }

    pub fn list_host_statuses(&self) -> Result<Vec<RemoteHostStatus>> {
        let records = self.store.list_remote_hosts()?;
        let active_guard = self.active.lock().unwrap();
        let mut out = Vec::with_capacity(records.len());
        for rec in records {
            let (state, last_seq, error) = match active_guard.get(&rec.endpoint_id) {
                Some(a) => (a.state.clone(), a.last_seq.max(rec.last_seq), a.error.clone()),
                None => ("offline".to_string(), rec.last_seq, None),
            };
            out.push(RemoteHostStatus {
                endpoint_id: rec.endpoint_id,
                host_name: rec.host_name,
                scopes: rec.scopes,
                always_on: rec.always_on,
                state,
                last_seq,
                paired_at: rec.paired_at,
                last_connected_at: rec.last_connected_at,
                error,
            });
        }
        Ok(out)
    }

    /// Pair with a remote Keel host using its one-time `keel://pair?v=1&t=...` ticket URI.
    pub async fn pair_host(
        self: &Arc<Self>,
        uri: &str,
        device_name: Option<String>,
    ) -> Result<RemoteHostStatus> {
        let client = self.ensure_client().await?;
        let clean_device = device_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                std::process::Command::new("hostname")
                    .output()
                    .ok()
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "keel-desktop".to_string())
            });

        let paired = client
            .pair_with_ticket(
                uri,
                &clean_device,
                std::env::consts::OS,
                DeviceScope::full_owner_scopes(),
            )
            .await?;

        let now = chrono::Utc::now().to_rfc3339();
        let endpoint_addr_json = serde_json::to_string(&paired.endpoint_addr)?;
        let record = RemoteHostRecord {
            endpoint_id: paired.host_id.clone(),
            host_name: paired.host_name.clone(),
            endpoint_addr_json,
            scopes: paired.granted_scopes.clone(),
            always_on: true,
            last_seq: paired.latest_seq,
            paired_at: now.clone(),
            last_connected_at: Some(now.clone()),
        };
        self.store.upsert_remote_host(&record)?;

        let conn = Arc::new(paired.conn);
        let task = self.spawn_event_forwarder(paired.host_id.clone(), conn.clone(), paired.latest_seq);

        if let Ok(mut map) = self.active.lock() {
            if let Some(prev) = map.remove(&paired.host_id) {
                if let Some(h) = prev.stream_task {
                    h.abort();
                }
                prev.conn.close();
            }
            map.insert(
                paired.host_id.clone(),
                ActiveRemoteEntry {
                    conn,
                    state: "connected".to_string(),
                    last_seq: paired.latest_seq,
                    error: None,
                    stream_task: Some(task),
                },
            );
        }

        self.emit_host_status(&paired.host_id, "connected", paired.latest_seq, None);

        Ok(RemoteHostStatus {
            endpoint_id: record.endpoint_id,
            host_name: record.host_name,
            scopes: record.scopes,
            always_on: record.always_on,
            state: "connected".to_string(),
            last_seq: record.last_seq,
            paired_at: record.paired_at,
            last_connected_at: record.last_connected_at,
            error: None,
        })
    }

    pub async fn connect_host(self: &Arc<Self>, endpoint_id: &str) -> Result<RemoteHostStatus> {
        let records = self.store.list_remote_hosts()?;
        let rec = records
            .into_iter()
            .find(|r| r.endpoint_id == endpoint_id)
            .ok_or_else(|| anyhow!("未找到已配对的远端主机 '{endpoint_id}'"))?;

        // Fast path: already connected and responsive
        let existing_conn = self
            .active
            .lock()
            .ok()
            .and_then(|m| m.get(endpoint_id).filter(|e| e.state == "connected").map(|e| e.conn.clone()));
        if let Some(conn) = existing_conn {
            if let Ok(latest_seq) = conn.ping().await {
                let _ = self.store.update_remote_host_seq(endpoint_id, latest_seq);
                return Ok(RemoteHostStatus {
                    endpoint_id: rec.endpoint_id,
                    host_name: rec.host_name,
                    scopes: rec.scopes,
                    always_on: rec.always_on,
                    state: "connected".to_string(),
                    last_seq: latest_seq,
                    paired_at: rec.paired_at,
                    last_connected_at: Some(chrono::Utc::now().to_rfc3339()),
                    error: None,
                });
            }
        }

        self.emit_host_status(endpoint_id, "connecting", rec.last_seq, None);
        let addr: EndpointAddr = serde_json::from_str(&rec.endpoint_addr_json)
            .map_err(|e| anyhow!("远端主机地址解析失败：{e}"))?;
        let client = self.ensure_client().await?;
        let conn = match client.connect_host(addr).await {
            Ok(c) => Arc::new(c),
            Err(err) => {
                let msg = err.to_string();
                self.emit_host_status(endpoint_id, "offline", rec.last_seq, Some(msg.clone()));
                return Err(err);
            }
        };

        let latest_seq = match conn.ping().await {
            Ok(seq) => seq,
            Err(err) => {
                let msg = err.to_string();
                conn.close();
                self.emit_host_status(endpoint_id, "offline", rec.last_seq, Some(msg.clone()));
                return Err(err);
            }
        };

        let _ = self.store.update_remote_host_seq(endpoint_id, latest_seq);
        let task = self.spawn_event_forwarder(endpoint_id.to_string(), conn.clone(), rec.last_seq);

        if let Ok(mut map) = self.active.lock() {
            if let Some(prev) = map.remove(endpoint_id) {
                if let Some(h) = prev.stream_task {
                    h.abort();
                }
                prev.conn.close();
            }
            map.insert(
                endpoint_id.to_string(),
                ActiveRemoteEntry {
                    conn,
                    state: "connected".to_string(),
                    last_seq: latest_seq,
                    error: None,
                    stream_task: Some(task),
                },
            );
        }

        self.emit_host_status(endpoint_id, "connected", latest_seq, None);

        Ok(RemoteHostStatus {
            endpoint_id: rec.endpoint_id,
            host_name: rec.host_name,
            scopes: rec.scopes,
            always_on: rec.always_on,
            state: "connected".to_string(),
            last_seq: latest_seq,
            paired_at: rec.paired_at,
            last_connected_at: Some(chrono::Utc::now().to_rfc3339()),
            error: None,
        })
    }

    pub fn disconnect_host(&self, endpoint_id: &str) {
        let prev = self
            .active
            .lock()
            .ok()
            .and_then(|mut map| map.remove(endpoint_id));
        if let Some(entry) = prev {
            if let Some(h) = entry.stream_task {
                h.abort();
            }
            entry.conn.close();
            self.emit_host_status(endpoint_id, "offline", entry.last_seq, None);
        }
    }

    pub fn remove_host(&self, endpoint_id: &str) -> Result<bool> {
        self.disconnect_host(endpoint_id);
        let removed = self.store.delete_remote_host(endpoint_id)?;
        self.events.emit_json(
            "remote:host_removed",
            json!({ "hostId": endpoint_id }),
        );
        Ok(removed)
    }

    pub async fn call_rpc(
        self: &Arc<Self>,
        endpoint_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let existing_conn = self.active.lock().ok().and_then(|m| {
            m.get(endpoint_id)
                .filter(|e| e.state == "connected")
                .map(|e| e.conn.clone())
        });

        let conn = match existing_conn {
            Some(c) => c,
            None => {
                self.connect_host(endpoint_id).await?;
                self.active
                    .lock()
                    .ok()
                    .and_then(|m| m.get(endpoint_id).map(|e| e.conn.clone()))
                    .ok_or_else(|| anyhow!("远端主机 '{endpoint_id}' 未连接"))?
            }
        };

        match conn.call_rpc(method, params).await {
            Ok(v) => Ok(v),
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("UNAUTHORIZED") || msg.contains("connection lost") || msg.contains("closed") {
                    if let Ok(mut map) = self.active.lock() {
                        if let Some(entry) = map.get_mut(endpoint_id) {
                            entry.state = "offline".to_string();
                            entry.error = Some(msg.clone());
                        }
                    }
                    self.emit_host_status(endpoint_id, "offline", 0, Some(msg));
                }
                Err(err)
            }
        }
    }

    pub async fn shutdown(&self) {
        let entries: Vec<ActiveRemoteEntry> = self
            .active
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for entry in entries {
            if let Some(h) = entry.stream_task {
                h.abort();
            }
            entry.conn.close();
        }
        let client = {
            let mut guard = self.client.lock().await;
            guard.take()
        };
        if let Some(c) = client {
            c.close().await;
        }
    }
}

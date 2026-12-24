use crate::remote::event_bus::{ReplayOutcome, SeqEvent};
use crate::remote::protocol::{
    constant_time_eq, narrow_scopes, read_frame, write_frame, ClientFrame, PairingTicket,
    ServerFrame, KEEL_SYNC_ALPN,
};
use crate::remote::rpc::{KernelRpc, KernelServices};
use crate::types::{DeviceScope, P2pStatusInfo, PairingTicketInfo};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use iroh::endpoint::{presets, Connection, RecvStream, RelayMode, SendStream};
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayUrl, SecretKey};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

#[derive(Debug, Clone)]
pub enum P2pRelayConfig {
    /// Use iroh's default N0 relays + discovery (best for real internet / NAT traversal).
    DefaultN0,
    /// Use a self-hosted `iroh-relay` URL.
    Custom(String),
    /// Pure local direct UDP sockets (no external network / ideal for deterministic tests).
    Disabled,
}

#[derive(Debug, Clone)]
pub struct P2pServerConfig {
    pub host_name: String,
    pub relay: P2pRelayConfig,
}

impl Default for P2pServerConfig {
    fn default() -> Self {
        let host_name = std::env::var("KEEL_HOST_NAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::process::Command::new("hostname")
                    .output()
                    .ok()
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "keel-host".to_string());
        Self {
            host_name,
            relay: P2pRelayConfig::DefaultN0,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingPairingTicket {
    expires_at: chrono::DateTime<chrono::Utc>,
    allowed_scopes: Vec<DeviceScope>,
}

/// Load or deterministically create the host's Ed25519 node secret key (`<data_dir>/node.key`).
pub fn load_or_create_secret_key(data_dir: &Path) -> Result<SecretKey> {
    std::fs::create_dir_all(data_dir)?;
    let key_path = data_dir.join("node.key");
    if key_path.exists() {
        let raw = std::fs::read_to_string(&key_path)?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(raw.trim())
            .map_err(|e| anyhow!("invalid node.key base64: {e}"))?;
        if decoded.len() != 32 {
            bail!("invalid node.key length: expected 32 bytes, got {}", decoded.len());
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&decoded);
        return Ok(SecretKey::from_bytes(&arr));
    }

    let mut raw_bytes = [0u8; 32];
    raw_bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw_bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let key = SecretKey::from_bytes(&raw_bytes);
    let encoded = base64::engine::general_purpose::STANDARD.encode(key.to_bytes());
    std::fs::write(&key_path, encoded)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(key)
}

fn generate_one_time_token() -> String {
    let mut raw = [0u8; 32];
    raw[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

async fn bind_iroh_endpoint(
    secret_key: SecretKey,
    relay: &P2pRelayConfig,
    accept_sync_alpn: bool,
) -> Result<Endpoint> {
    let mut builder = match relay {
        P2pRelayConfig::DefaultN0 => Endpoint::builder(presets::N0),
        P2pRelayConfig::Custom(url_str) => {
            let url: RelayUrl = url_str
                .parse()
                .map_err(|e| anyhow!("invalid custom relay URL '{url_str}': {e}"))?;
            Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Custom(RelayMap::from(url)))
        }
        P2pRelayConfig::Disabled => {
            Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
        }
    };

    builder = builder.secret_key(secret_key);
    if accept_sync_alpn {
        builder = builder.alpns(vec![KEEL_SYNC_ALPN.to_vec()]);
    }
    let endpoint = builder.bind().await?;
    Ok(endpoint)
}

/// Pure Rust `iroh` P2P server attached to a `KernelServices` instance.
/// Handles zero-account Ed25519 QR pairing, Scope-checked JSON-RPC, `seq`-indexed event replay,
/// and instant connection teardown on device revocation.
pub struct KeelP2pServer {
    kernel: Arc<KernelServices>,
    endpoint: Endpoint,
    host_name: String,
    tickets: Arc<Mutex<HashMap<String, PendingPairingTicket>>>,
    connections: Arc<Mutex<HashMap<String, Vec<Connection>>>>,
    accept_task: Mutex<Option<JoinHandle<()>>>,
}

impl KeelP2pServer {
    pub async fn start(
        kernel: Arc<KernelServices>,
        config: P2pServerConfig,
    ) -> Result<Arc<Self>> {
        let secret_key = load_or_create_secret_key(kernel.store.data_dir())?;
        let endpoint = bind_iroh_endpoint(secret_key, &config.relay, true).await?;

        let server = Arc::new(Self {
            kernel,
            endpoint,
            host_name: config.host_name,
            tickets: Arc::new(Mutex::new(HashMap::new())),
            connections: Arc::new(Mutex::new(HashMap::new())),
            accept_task: Mutex::new(None),
        });

        let server_bg = server.clone();
        let handle = tokio::spawn(async move {
            server_bg.accept_loop().await;
        });
        if let Ok(mut slot) = server.accept_task.lock() {
            *slot = Some(handle);
        }

        tracing::info!(
            endpoint_id = %server.endpoint.id(),
            host_name = %server.host_name,
            "Keel iroh P2P server listening (ALPN keel/sync/1)"
        );

        Ok(server)
    }

    pub fn endpoint_id(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    pub fn status(&self) -> P2pStatusInfo {
        let addr = self.endpoint.addr();
        let relay_url = addr.relay_urls().next().map(|u| u.to_string());
        let direct_addrs: Vec<String> = addr.ip_addrs().map(|a| a.to_string()).collect();
        let active_connections = self
            .connections
            .lock()
            .map(|m| m.values().map(Vec::len).sum())
            .unwrap_or(0);
        let paired_device_count = self
            .kernel
            .store
            .list_paired_devices()
            .map(|list| list.into_iter().filter(|d| d.revoked_at.is_none()).count())
            .unwrap_or(0);

        P2pStatusInfo {
            running: true,
            endpoint_id: Some(self.endpoint.id().to_string()),
            host_name: self.host_name.clone(),
            relay_url,
            direct_addrs,
            active_connections,
            paired_device_count,
            latest_seq: self.kernel.event_bus.latest_seq(),
        }
    }

    /// Generate a short-lived one-time pairing ticket (`keel://pair?v=1&t=...`).
    pub fn create_pairing_ticket(
        &self,
        ttl_secs: u64,
        allowed_scopes: Option<Vec<DeviceScope>>,
    ) -> Result<PairingTicketInfo> {
        let ttl = ttl_secs.clamp(30, 3600);
        let expires_dt = chrono::Utc::now() + chrono::Duration::seconds(ttl as i64);
        let expires_at = expires_dt.to_rfc3339();
        let scopes = allowed_scopes.unwrap_or_else(DeviceScope::default_client_scopes);
        let token = generate_one_time_token();

        {
            let mut guard = self.tickets.lock().unwrap();
            let now = chrono::Utc::now();
            guard.retain(|_, t| t.expires_at > now);
            guard.insert(
                token.clone(),
                PendingPairingTicket {
                    expires_at: expires_dt,
                    allowed_scopes: scopes.clone(),
                },
            );
        }

        let ticket = PairingTicket {
            v: 1,
            host_name: self.host_name.clone(),
            endpoint_addr: self.endpoint.addr(),
            token,
            expires_at: expires_at.clone(),
            default_scopes: scopes.clone(),
        };
        let uri = ticket.to_uri()?;

        Ok(PairingTicketInfo {
            uri,
            host_name: self.host_name.clone(),
            endpoint_id: self.endpoint.id().to_string(),
            expires_at,
            default_scopes: scopes,
        })
    }

    /// Revoke a paired device in SQLite AND immediately tear down all its active QUIC connections.
    pub fn revoke_device(&self, endpoint_id: &str) -> Result<bool> {
        let revoked = self.kernel.store.revoke_paired_device(endpoint_id)?;
        let active: Vec<Connection> = self
            .connections
            .lock()
            .ok()
            .and_then(|mut map| map.remove(endpoint_id))
            .unwrap_or_default();
        for conn in active {
            conn.close(1u32.into(), b"device_revoked");
        }
        self.kernel.event_bus.publish(
            "p2p:devices_updated",
            json!({ "revokedEndpointId": endpoint_id }),
        );
        Ok(revoked)
    }

    pub async fn stop(&self) {
        if let Ok(mut slot) = self.accept_task.lock() {
            if let Some(handle) = slot.take() {
                handle.abort();
            }
        }
        let all_conns: Vec<Connection> = self
            .connections
            .lock()
            .ok()
            .map(|mut map| map.drain().flat_map(|(_, v)| v).collect())
            .unwrap_or_default();
        for conn in all_conns {
            conn.close(0u32.into(), b"server_shutdown");
        }
        self.endpoint.close().await;
    }

    async fn accept_loop(self: Arc<Self>) {
        while let Some(incoming) = self.endpoint.accept().await {
            let server = self.clone();
            tokio::spawn(async move {
                match incoming.await {
                    Ok(conn) => {
                        server.handle_connection(conn).await;
                    }
                    Err(err) => {
                        tracing::debug!("iroh incoming connection handshake failed: {err}");
                    }
                }
            });
        }
    }

    fn track_connection(&self, peer_id: &str, conn: Connection) {
        if let Ok(mut map) = self.connections.lock() {
            map.entry(peer_id.to_string()).or_default().push(conn);
        }
    }

    fn untrack_connection(&self, peer_id: &str, stable_id: usize) {
        if let Ok(mut map) = self.connections.lock() {
            if let Some(list) = map.get_mut(peer_id) {
                list.retain(|c| c.stable_id() != stable_id);
                if list.is_empty() {
                    map.remove(peer_id);
                }
            }
        }
    }

    fn lookup_trusted_scopes(&self, peer_id: &str) -> Option<Vec<DeviceScope>> {
        let dev = self.kernel.store.get_paired_device(peer_id).ok().flatten()?;
        if dev.revoked_at.is_some() {
            return None;
        }
        Some(dev.scopes)
    }

    async fn handle_connection(self: Arc<Self>, conn: Connection) {
        let peer_id = conn.remote_id().to_string();
        let stable_id = conn.stable_id();
        self.track_connection(&peer_id, conn.clone());

        loop {
            let (send, recv) = match conn.accept_bi().await {
                Ok(pair) => pair,
                Err(_) => break,
            };
            let server = self.clone();
            let peer = peer_id.clone();
            tokio::spawn(async move {
                if let Err(err) = server.handle_bi_stream(&peer, send, recv).await {
                    tracing::debug!(peer = %peer, "bi-stream ended: {err}");
                }
            });
        }

        self.untrack_connection(&peer_id, stable_id);
    }

    async fn handle_bi_stream(
        self: Arc<Self>,
        peer_id: &str,
        mut send: SendStream,
        mut recv: RecvStream,
    ) -> Result<()> {
        let Some(frame) = read_frame::<_, ClientFrame>(&mut recv).await? else {
            return Ok(());
        };

        match frame {
            ClientFrame::Pair {
                token,
                device_name,
                platform,
                requested_scopes,
            } => {
                let consumed = {
                    let mut guard = self.tickets.lock().unwrap();
                    let now = chrono::Utc::now();
                    guard.retain(|_, t| t.expires_at > now);
                    let matched_key = guard
                        .keys()
                        .find(|k| constant_time_eq(k, token.trim()))
                        .cloned();
                    matched_key.and_then(|k| guard.remove(&k))
                };

                let Some(ticket) = consumed else {
                    write_frame(
                        &mut send,
                        &ServerFrame::PairResult {
                            ok: false,
                            host_id: None,
                            host_name: None,
                            granted_scopes: Vec::new(),
                            latest_seq: 0,
                            error: Some("配对口令无效或已过期，请在宿主机重新生成。".to_string()),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    return Ok(());
                };

                let granted = narrow_scopes(&requested_scopes, &ticket.allowed_scopes);
                let clean_name = if device_name.trim().is_empty() {
                    format!("device-{}", &peer_id[..8.min(peer_id.len())])
                } else {
                    device_name.trim().to_string()
                };
                let clean_platform = if platform.trim().is_empty() {
                    "unknown".to_string()
                } else {
                    platform.trim().to_lowercase()
                };

                let saved = self.kernel.store.upsert_paired_device(
                    peer_id,
                    &clean_name,
                    &clean_platform,
                    &granted,
                )?;
                self.kernel
                    .event_bus
                    .publish("p2p:devices_updated", json!({ "pairedDevice": saved }));

                write_frame(
                    &mut send,
                    &ServerFrame::PairResult {
                        ok: true,
                        host_id: Some(self.endpoint.id().to_string()),
                        host_name: Some(self.host_name.clone()),
                        granted_scopes: granted,
                        latest_seq: self.kernel.event_bus.latest_seq(),
                        error: None,
                    },
                )
                .await?;
                let _ = send.finish();
                Ok(())
            }

            ClientFrame::Ping { nonce } => {
                if self.lookup_trusted_scopes(peer_id).is_none() {
                    write_frame(
                        &mut send,
                        &ServerFrame::Error {
                            code: "UNAUTHORIZED".to_string(),
                            message: "设备未配对或已被宿主机吊销。".to_string(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    return Ok(());
                }
                let _ = self.kernel.store.touch_paired_device(peer_id);
                write_frame(
                    &mut send,
                    &ServerFrame::Pong {
                        nonce,
                        latest_seq: self.kernel.event_bus.latest_seq(),
                    },
                )
                .await?;
                let _ = send.finish();
                Ok(())
            }

            ClientFrame::Rpc { id, method, params } => {
                let Some(scopes) = self.lookup_trusted_scopes(peer_id) else {
                    write_frame(
                        &mut send,
                        &ServerFrame::RpcResult {
                            id,
                            ok: false,
                            result: None,
                            error: Some("UNAUTHORIZED: 设备未配对或已被吊销".to_string()),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    return Ok(());
                };
                let _ = self.kernel.store.touch_paired_device(peer_id);

                let outcome = KernelRpc::dispatch(&self.kernel, &method, params, &scopes).await;

                match outcome {
                    Ok(val) => {
                        write_frame(
                            &mut send,
                            &ServerFrame::RpcResult {
                                id,
                                ok: true,
                                result: Some(val),
                                error: None,
                            },
                        )
                        .await?;
                    }
                    Err(err) => {
                        write_frame(
                            &mut send,
                            &ServerFrame::RpcResult {
                                id,
                                ok: false,
                                result: None,
                                error: Some(err.to_string()),
                            },
                        )
                        .await?;
                    }
                }
                let _ = send.finish();
                Ok(())
            }

            ClientFrame::SubscribeEvents { since_seq } => {
                let Some(scopes) = self.lookup_trusted_scopes(peer_id) else {
                    write_frame(
                        &mut send,
                        &ServerFrame::Error {
                            code: "UNAUTHORIZED".to_string(),
                            message: "设备未配对或已被吊销".to_string(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    return Ok(());
                };
                if !scopes.contains(&DeviceScope::Read) {
                    write_frame(
                        &mut send,
                        &ServerFrame::Error {
                            code: "FORBIDDEN".to_string(),
                            message: "缺少 read 权限，无法订阅事件流".to_string(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    return Ok(());
                }
                let _ = self.kernel.store.touch_paired_device(peer_id);

                let (replay, mut rx) = self.kernel.event_bus.subscribe_from(since_seq);
                let mut last_sent_seq = since_seq;

                // Load firewall snapshot ONCE for the entire replay batch (zero per-event SQLite queries)
                // and pin the store's atomic `firewall_epoch` for instant 0ms live invalidation.
                let mut fw_epoch = self.kernel.store.firewall_epoch();
                let mut fw_snapshot =
                    crate::control_plane::dispatcher::FirewallSnapshot::load_async(&self.kernel)
                        .await;
                let mut fw_loaded_at = std::time::Instant::now();

                match replay {
                    ReplayOutcome::Events(missed) => {
                        for ev in missed {
                            last_sent_seq = ev.seq;
                            let current_epoch = self.kernel.store.firewall_epoch();
                            if current_epoch != fw_epoch
                                || fw_snapshot.has_unknown_thread_in_event(&ev.payload)
                            {
                                fw_epoch = current_epoch;
                                fw_snapshot =
                                    crate::control_plane::dispatcher::FirewallSnapshot::load_async(
                                        &self.kernel,
                                    )
                                    .await;
                                fw_loaded_at = std::time::Instant::now();
                            }
                            if crate::control_plane::dispatcher::should_suppress_remote_event_with_snapshot(
                                &fw_snapshot,
                                &ev.event,
                                &ev.payload,
                            ) {
                                continue;
                            }
                            write_frame(&mut send, &ServerFrame::Event(ev)).await?;
                        }
                    }
                    ReplayOutcome::Gap {
                        oldest_available_seq,
                        latest_seq,
                    } => {
                        last_sent_seq = latest_seq;
                        write_frame(
                            &mut send,
                            &ServerFrame::ReplayGap {
                                oldest_available_seq,
                                latest_seq,
                            },
                        )
                        .await?;
                    }
                }

                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            if ev.seq <= last_sent_seq {
                                continue;
                            }
                            last_sent_seq = ev.seq;
                            // O(1) atomic epoch check guarantees instant 0ms invalidation on any
                            // firewall/repo/thread/todo/bot mutation (zero 2s fail-open window),
                            // while unseen thread IDs and a 2s fallback TTL cover out-of-process DB writes.
                            let current_epoch = self.kernel.store.firewall_epoch();
                            if current_epoch != fw_epoch
                                || fw_snapshot.has_unknown_thread_in_event(&ev.payload)
                                || fw_loaded_at.elapsed() >= std::time::Duration::from_secs(2)
                            {
                                fw_epoch = current_epoch;
                                fw_snapshot =
                                    crate::control_plane::dispatcher::FirewallSnapshot::load_async(
                                        &self.kernel,
                                    )
                                    .await;
                                fw_loaded_at = std::time::Instant::now();
                            }
                            if crate::control_plane::dispatcher::should_suppress_remote_event_with_snapshot(
                                &fw_snapshot,
                                &ev.event,
                                &ev.payload,
                            ) {
                                continue;
                            }
                            if write_frame(&mut send, &ServerFrame::Event(ev)).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let latest_seq = self.kernel.event_bus.latest_seq();
                            last_sent_seq = latest_seq;
                            if write_frame(
                                &mut send,
                                &ServerFrame::ReplayGap {
                                    oldest_available_seq: latest_seq,
                                    latest_seq,
                                },
                            )
                            .await
                            .is_err()
                            {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                let _ = send.finish();
                Ok(())
            }
        }
    }
}

/* ── UniFFI-Ready Pure Rust P2P Client (Shared by Desktop & Native Swift/Kotlin Mobile) ── */

pub struct KeelP2pClient {
    endpoint: Endpoint,
}

pub struct RemoteHostConn {
    conn: Connection,
}

pub struct PairedSession {
    pub host_id: String,
    pub host_name: String,
    pub endpoint_addr: EndpointAddr,
    pub granted_scopes: Vec<DeviceScope>,
    pub latest_seq: u64,
    pub conn: RemoteHostConn,
}

pub struct RemoteEventStream {
    recv: RecvStream,
    _send: SendStream,
}

impl RemoteEventStream {
    pub async fn next(&mut self) -> Result<Option<ServerFrame>> {
        read_frame(&mut self.recv).await
    }

    pub async fn next_event(&mut self) -> Result<Option<SeqEvent>> {
        loop {
            match self.next().await? {
                Some(ServerFrame::Event(ev)) => return Ok(Some(ev)),
                Some(ServerFrame::ReplayGap { .. }) => continue,
                Some(ServerFrame::Error { code, message }) => bail!("{code}: {message}"),
                Some(_) => continue,
                None => return Ok(None),
            }
        }
    }
}

impl KeelP2pClient {
    pub async fn start(secret_key: SecretKey, relay: P2pRelayConfig) -> Result<Self> {
        let endpoint = bind_iroh_endpoint(secret_key, &relay, false).await?;
        Ok(Self { endpoint })
    }

    pub fn endpoint_id(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub async fn pair_with_ticket(
        &self,
        uri: &str,
        device_name: &str,
        platform: &str,
        requested_scopes: Vec<DeviceScope>,
    ) -> Result<PairedSession> {
        let ticket = PairingTicket::from_uri(uri)?;
        let conn = self
            .endpoint
            .connect(ticket.endpoint_addr.clone(), KEEL_SYNC_ALPN)
            .await?;

        let (mut send, mut recv) = conn.open_bi().await?;
        write_frame(
            &mut send,
            &ClientFrame::Pair {
                token: ticket.token,
                device_name: device_name.to_string(),
                platform: platform.to_string(),
                requested_scopes,
            },
        )
        .await?;
        send.finish()?;

        let resp: ServerFrame = read_frame(&mut recv)
            .await?
            .ok_or_else(|| anyhow!("配对握手提前关闭"))?;

        match resp {
            ServerFrame::PairResult {
                ok: true,
                host_id,
                host_name,
                granted_scopes,
                latest_seq,
                ..
            } => Ok(PairedSession {
                host_id: host_id.unwrap_or_else(|| ticket.endpoint_addr.id.to_string()),
                host_name: host_name.unwrap_or(ticket.host_name),
                endpoint_addr: ticket.endpoint_addr,
                granted_scopes,
                latest_seq,
                conn: RemoteHostConn { conn },
            }),
            ServerFrame::PairResult {
                ok: false, error, ..
            } => {
                conn.close(1u32.into(), b"pair_rejected");
                bail!("{}", error.unwrap_or_else(|| "配对被宿主机拒绝".to_string()));
            }
            other => {
                conn.close(1u32.into(), b"protocol_error");
                bail!("unexpected pair response: {other:?}");
            }
        }
    }

    pub async fn connect_host(&self, addr: EndpointAddr) -> Result<RemoteHostConn> {
        let conn = self.endpoint.connect(addr, KEEL_SYNC_ALPN).await?;
        Ok(RemoteHostConn { conn })
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

impl RemoteHostConn {
    pub async fn ping(&self) -> Result<u64> {
        let (mut send, mut recv) = self.conn.open_bi().await?;
        let nonce = 42u64;
        write_frame(&mut send, &ClientFrame::Ping { nonce }).await?;
        send.finish()?;
        match read_frame::<_, ServerFrame>(&mut recv).await? {
            Some(ServerFrame::Pong { latest_seq, .. }) => Ok(latest_seq),
            Some(ServerFrame::Error { code, message }) => bail!("{code}: {message}"),
            other => bail!("unexpected ping response: {other:?}"),
        }
    }

    pub async fn call_rpc(&self, method: &str, params: Value) -> Result<Value> {
        let (mut send, mut recv) = self.conn.open_bi().await?;
        let id = uuid::Uuid::new_v4().to_string();
        write_frame(
            &mut send,
            &ClientFrame::Rpc {
                id: id.clone(),
                method: method.to_string(),
                params,
            },
        )
        .await?;
        send.finish()?;

        match read_frame::<_, ServerFrame>(&mut recv).await? {
            Some(ServerFrame::RpcResult {
                ok: true, result, ..
            }) => Ok(result.unwrap_or(Value::Null)),
            Some(ServerFrame::RpcResult {
                ok: false, error, ..
            }) => bail!("{}", error.unwrap_or_else(|| "remote RPC failed".to_string())),
            Some(ServerFrame::Error { code, message }) => bail!("{code}: {message}"),
            other => bail!("unexpected RPC response: {other:?}"),
        }
    }

    pub async fn subscribe_events(&self, since_seq: u64) -> Result<RemoteEventStream> {
        let (mut send, recv) = self.conn.open_bi().await?;
        write_frame(&mut send, &ClientFrame::SubscribeEvents { since_seq }).await?;
        send.finish()?;
        Ok(RemoteEventStream { recv, _send: send })
    }

    pub fn close(&self) {
        self.conn.close(0u32.into(), b"client_close");
    }
}

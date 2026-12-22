//! Reverse duplex bridge hub between NAT-behind desktop workstations (`:8790`)
//! and the public mobile HTTPS/WSS gateway (`:8791`).
//!
//! Architecture & security invariants:
//! - Strictly zero plaintext inspection for workstation-routed RPCs and events:
//!   `MobileE2eeEnvelope` ciphertexts are forwarded verbatim without ever decrypting
//!   or persisting to SQLite/disk.
//! - Every workstation bridge connection is authenticated at `:8790` via mutual
//!   `CertBundle` + Ed25519 PKI (`NodeRole::Admin` or `NodeRole::Workstation` only).
//! - Same-node reconnection atomically preempts the previous handle via stateful
//!   `watch::Sender<bool>` cancellation so stale connections never leak or deadlock.
//! - Control frames (`HelloAck`, `Pong`, `SubscribeEvents`, `UnsubscribeEvents`) use
//!   a dedicated priority channel so high-volume RPC bursts cannot starve heartbeats.
//! - Idle connections exceeding `idle_timeout` (default 45s) are evicted immediately,
//!   failing in-flight RPCs with `WORKSTATION_OFFLINE` and broadcasting
//!   `workstation_status { online: false }` to subscribed mobile WebSockets.

use chrono::Utc;
use keel_mesh::cert::{CertBundle, CertIssuer};
use keel_mesh::identity::{csprng_bytes, NodeId};
use keel_mesh::revocation::RevocationSet;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};

/// HTTP/1.1 Upgrade protocol token for `POST /v1/mesh/workstation-bridge`.
pub const WORKSTATION_BRIDGE_UPGRADE_PROTOCOL: &str = "keel-workstation-bridge/1";

/// Hard upper bound per framed JSON message on the reverse duplex bridge (`12 MiB`).
pub const MAX_BRIDGE_FRAME_BYTES: usize = 12 * 1024 * 1024;

/// Default idle timeout before an unresponsive workstation bridge is evicted (`45s`, Spec §2.5.3).
pub const DEFAULT_BRIDGE_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

/// Per-frame write timeout preventing stalled half-open TCP buffers from hanging bridge shutdown.
const BRIDGE_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum wait for writer task graceful drain before abort fallback.
const BRIDGE_WRITER_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Default timeout waiting for a workstation to answer a proxied mobile RPC (`30s`).
pub const DEFAULT_BRIDGE_RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Default timeout waiting for a workstation to answer a one-time pairing request (`15s`).
pub const DEFAULT_BRIDGE_PAIR_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum TTL for pre-registered one-time pair token hashes (`600s`, Spec §2.2.1).
pub const MAX_PAIR_TOKEN_TTL_SECS: i64 = 600;

/// Maximum concurrent pre-registered one-time pair token hashes per workstation (Spec §2.2.1).
pub const MAX_PAIR_TOKENS_PER_WORKSTATION: usize = 16;

/// Global upper bound on pre-registered pair token hashes in memory.
pub const MAX_GLOBAL_PAIR_TOKENS: usize = 256;

/// Bounded priority control frame queue capacity per workstation bridge connection.
const WORKSTATION_CTRL_QUEUE_CAP: usize = 64;

/// Bounded data frame queue capacity per workstation bridge connection.
const WORKSTATION_DATA_QUEUE_CAP: usize = 256;

/// Bounded outbound event queue capacity per mobile WebSocket subscriber.
const MOBILE_SUB_OUTBOUND_QUEUE_CAP: usize = 256;

/// Maximum remembered offline workstation status entries in memory.
const MAX_TRACKED_WORKSTATIONS: usize = 256;

/// Maximum concurrent mobile WebSocket subscriptions tracked by the hub.
const MAX_MOBILE_SUBSCRIPTIONS: usize = 4096;

/// Maximum in-memory revoked mobile node IDs pushed via bridge `RevokeMobileNode`.
const MAX_REVOKED_MOBILE_IDS: usize = 4096;

/// Reason for forcibly closing an active mobile WebSocket connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobileKickReason {
    /// Device or issuing Admin certificate was revoked -> `Close(4003, "NODE_REVOKED")`.
    Revoked,
    /// Client fell behind outbound event buffer -> `Close(4008, "SLOW_CONSUMER")` (safe to reconnect with `sinceSeq`).
    SlowConsumer,
}

/// Inner E2EE ciphertext envelope exchanged between iPhone and target node (Spec §2.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileE2eeEnvelope {
    pub v: u8,
    pub sender_node_id: String,
    pub recipient_node_id: String,
    pub ts_ms: i64,
    pub nonce: String,
    pub ciphertext_b64: String,
}

/// Standardized mobile gateway / RPC error body (Spec §3.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileErrorBody {
    pub code: String,
    pub message: String,
}

/// Frames sent from HK SuperNode -> Desktop Workstation over `/v1/mesh/workstation-bridge` (Spec §2.5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeDownlinkFrame {
    #[serde(rename_all = "camelCase")]
    HelloAck {
        super_node_id: String,
        super_node_name: String,
        super_node_x25519_pub: String,
        public_url: String,
        server_time_ms: i64,
    },
    #[serde(rename_all = "camelCase")]
    PairRequest { request_id: String, payload: Value },
    #[serde(rename_all = "camelCase")]
    MobileRpcRequest {
        request_id: String,
        caller_cert_b64: String,
        e2ee: MobileE2eeEnvelope,
    },
    #[serde(rename_all = "camelCase")]
    SubscribeEvents {
        subscription_id: String,
        caller_cert_b64: String,
        mobile_node_id: String,
        since_seq: u64,
    },
    #[serde(rename_all = "camelCase")]
    UnsubscribeEvents {
        subscription_id: String,
        mobile_node_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Pong { nonce: u64, server_time_ms: i64 },
}

/// Frames sent from Desktop Workstation -> HK SuperNode over `/v1/mesh/workstation-bridge` (Spec §2.5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeUplinkFrame {
    #[serde(rename_all = "camelCase")]
    Hello {
        workstation_node_id: String,
        workstation_name: String,
        platform: String,
        version: String,
        x25519_pub: String,
    },
    #[serde(rename_all = "camelCase")]
    RegisterPairToken {
        token_sha256: String,
        expires_at: i64,
    },
    #[serde(rename_all = "camelCase")]
    PairResponse {
        request_id: String,
        status: u16,
        body: Value,
    },
    #[serde(rename_all = "camelCase")]
    MobileRpcResponse {
        request_id: String,
        ok: bool,
        #[serde(default)]
        e2ee: Option<MobileE2eeEnvelope>,
        #[serde(default)]
        error: Option<MobileErrorBody>,
    },
    #[serde(rename_all = "camelCase")]
    MobileEvent {
        subscription_id: String,
        mobile_node_id: String,
        seq: u64,
        e2ee: MobileE2eeEnvelope,
    },
    #[serde(rename_all = "camelCase")]
    RevokeMobileNode { mobile_node_id: String },
    #[serde(rename_all = "camelCase")]
    Ping { nonce: u64, client_time_ms: i64 },
}

/// Downlink JSON frames pushed over `GET /api/mobile/v1/events` WebSocket (Spec §2.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MobileWsDownlinkFrame {
    #[serde(rename_all = "camelCase")]
    Connected {
        route_node_id: String,
        workstation_online: bool,
        server_time_ms: i64,
    },
    #[serde(rename_all = "camelCase")]
    WorkstationStatus {
        route_node_id: String,
        workstation_node_id: String,
        online: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        last_seen_ms: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Keepalive { server_time_ms: i64 },
    #[serde(rename_all = "camelCase")]
    E2eeEvent {
        route_node_id: String,
        seq: u64,
        e2ee: MobileE2eeEnvelope,
    },
}

/// Public status snapshot for a desktop workstation returned by `GET /api/mobile/v1/mesh-status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkstationBridgeStatus {
    pub node_id: String,
    pub display_name: String,
    pub platform: String,
    pub version: String,
    pub online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected_since_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_heartbeat_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bridge_rtt_ms: Option<u64>,
}

/// Outcome returned when forwarding a mobile RPC across the workstation reverse bridge.
#[derive(Debug, Clone)]
pub struct BridgeRpcOutcome {
    pub ok: bool,
    pub e2ee: Option<MobileE2eeEnvelope>,
    pub error: Option<MobileErrorBody>,
}

/// Errors encountered when forwarding a request across the reverse bridge.
#[derive(Debug, Clone)]
pub enum BridgeForwardError {
    WorkstationOffline { last_seen_ms: Option<i64> },
    Timeout,
    BridgeClosed,
    QueueFull,
}

/// Writes a 4-byte big-endian length-prefixed JSON frame in a single buffered write syscall.
pub async fn write_bridge_frame<W, T>(writer: &mut W, frame: &T) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let mut buf = Vec::with_capacity(256);
    buf.extend_from_slice(&[0u8; 4]);
    serde_json::to_writer(&mut buf, frame)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    let payload_len = buf.len().saturating_sub(4);
    if payload_len == 0 || payload_len > MAX_BRIDGE_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "bridge frame size {payload_len} outside allowed 1..={MAX_BRIDGE_FRAME_BYTES} bytes"
            ),
        ));
    }
    buf[0..4].copy_from_slice(&(payload_len as u32).to_be_bytes());
    writer.write_all(&buf).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads a 4-byte big-endian length-prefixed JSON frame from the bridge stream.
/// Enforces `0 < len <= MAX_BRIDGE_FRAME_BYTES` BEFORE allocating the frame buffer.
pub async fn read_bridge_frame<R, T>(reader: &mut R) -> std::io::Result<T>
where
    R: AsyncRead + Unpin,
    T: for<'de> Deserialize<'de>,
{
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let frame_len = u32::from_be_bytes(len_buf) as usize;
    if frame_len == 0 || frame_len > MAX_BRIDGE_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "invalid bridge frame length {frame_len} (max {MAX_BRIDGE_FRAME_BYTES})"
            ),
        ));
    }
    let mut buf = vec![0u8; frame_len];
    reader.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
}

async fn wait_watch_true(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    let _ = rx.wait_for(|v| *v).await;
}

struct ActiveWorkstationConn {
    conn_id: u64,
    ctrl_tx: mpsc::Sender<BridgeDownlinkFrame>,
    data_tx: mpsc::Sender<BridgeDownlinkFrame>,
    cancel_tx: watch::Sender<bool>,
}

struct WorkstationEntry {
    node_id_hex: String,
    display_name: String,
    platform: String,
    version: String,
    x25519_pub: String,
    connected_since_ms: Option<i64>,
    last_heartbeat_ms: Option<i64>,
    last_seen_ms: AtomicI64,
    bridge_rtt_ms: Option<u64>,
    active: Option<ActiveWorkstationConn>,
}

impl WorkstationEntry {
    fn to_status(&self) -> WorkstationBridgeStatus {
        WorkstationBridgeStatus {
            node_id: self.node_id_hex.clone(),
            display_name: self.display_name.clone(),
            platform: self.platform.clone(),
            version: self.version.clone(),
            online: self.active.is_some(),
            connected_since_ms: self.connected_since_ms,
            last_heartbeat_ms: self.last_heartbeat_ms,
            bridge_rtt_ms: self.bridge_rtt_ms,
        }
    }
}

#[derive(Debug, Clone)]
struct RegisteredPairToken {
    workstation_node_id: NodeId,
    expires_at_secs: i64,
}

struct PendingRpcWaiter {
    workstation_node_id: NodeId,
    conn_id: u64,
    tx: oneshot::Sender<Result<BridgeRpcOutcome, BridgeForwardError>>,
}

struct PendingPairWaiter {
    workstation_node_id: NodeId,
    conn_id: u64,
    tx: oneshot::Sender<Result<(u16, Value), BridgeForwardError>>,
}

struct MobileSubEntry {
    route_node_id: NodeId,
    mobile_node_id: NodeId,
    mobile_node_hex: String,
    issuer_admin_id: Option<NodeId>,
    caller_cert_b64: String,
    last_seq: AtomicU64,
    tx: mpsc::Sender<MobileWsDownlinkFrame>,
    kick_tx: watch::Sender<Option<MobileKickReason>>,
}

#[derive(Default)]
struct HubState {
    workstations: HashMap<NodeId, WorkstationEntry>,
    pair_tokens: HashMap<[u8; 32], RegisteredPairToken>,
    pending_rpc: HashMap<String, PendingRpcWaiter>,
    pending_pair: HashMap<String, PendingPairWaiter>,
    mobile_subs: HashMap<String, MobileSubEntry>,
    revoked_mobiles: HashSet<NodeId>,
    revoked_mobiles_order: VecDeque<NodeId>,
}

/// Shared hub coordinating live workstation reverse bridges (`:8790`) with the
/// public mobile HTTPS/WSS gateway (`:8791`).
pub struct WorkstationBridgeHub {
    public_url: String,
    idle_timeout: Duration,
    rpc_timeout: Duration,
    pair_timeout: Duration,
    next_conn_id: AtomicU64,
    state: RwLock<HubState>,
}

impl std::fmt::Debug for WorkstationBridgeHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let online_count = self
            .state
            .read()
            .map(|g| g.workstations.values().filter(|w| w.active.is_some()).count())
            .unwrap_or(0);
        f.debug_struct("WorkstationBridgeHub")
            .field("public_url", &self.public_url)
            .field("online_workstations", &online_count)
            .field("idle_timeout_secs", &self.idle_timeout.as_secs())
            .finish()
    }
}

impl Default for WorkstationBridgeHub {
    fn default() -> Self {
        Self::new(crate::config::DEFAULT_PUBLIC_URL.to_string())
    }
}

/// Active mobile WebSocket subscription guard registered in [`WorkstationBridgeHub`].
pub struct MobileSubscriptionHandle {
    hub: Arc<WorkstationBridgeHub>,
    subscription_id: String,
    route_node_id: NodeId,
    mobile_node_id: NodeId,
    pub rx: mpsc::Receiver<MobileWsDownlinkFrame>,
    pub kick_rx: watch::Receiver<Option<MobileKickReason>>,
    active: bool,
}

impl MobileSubscriptionHandle {
    pub fn subscription_id(&self) -> &str {
        &self.subscription_id
    }

    pub fn unsubscribe(mut self) {
        self.cleanup();
    }

    fn cleanup(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.hub.unregister_mobile_subscription(
            &self.subscription_id,
            &self.route_node_id,
            &self.mobile_node_id,
        );
    }
}

impl Drop for MobileSubscriptionHandle {
    fn drop(&mut self) {
        self.cleanup();
    }
}

struct PendingRpcGuard<'a> {
    hub: &'a WorkstationBridgeHub,
    request_id: String,
    armed: bool,
}

impl<'a> Drop for PendingRpcGuard<'a> {
    fn drop(&mut self) {
        if self.armed {
            if let Ok(mut guard) = self.hub.state.write() {
                guard.pending_rpc.remove(&self.request_id);
            }
        }
    }
}

struct PendingPairGuard<'a> {
    hub: &'a WorkstationBridgeHub,
    request_id: String,
    armed: bool,
}

impl<'a> Drop for PendingPairGuard<'a> {
    fn drop(&mut self) {
        if self.armed {
            if let Ok(mut guard) = self.hub.state.write() {
                guard.pending_pair.remove(&self.request_id);
            }
        }
    }
}

impl WorkstationBridgeHub {
    pub fn new(public_url: impl Into<String>) -> Self {
        Self {
            public_url: public_url.into().trim_end_matches('/').to_string(),
            idle_timeout: DEFAULT_BRIDGE_IDLE_TIMEOUT,
            rpc_timeout: DEFAULT_BRIDGE_RPC_TIMEOUT,
            pair_timeout: DEFAULT_BRIDGE_PAIR_TIMEOUT,
            next_conn_id: AtomicU64::new(1),
            state: RwLock::new(HubState::default()),
        }
    }

    /// Overrides the idle heartbeat timeout (primarily for fast deterministic tests).
    pub fn with_idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout.max(Duration::from_millis(50));
        self
    }

    /// Overrides RPC / pairing forwarding timeouts (primarily for fast deterministic tests).
    pub fn with_forward_timeouts(
        mut self,
        rpc_timeout: Duration,
        pair_timeout: Duration,
    ) -> Self {
        self.rpc_timeout = rpc_timeout.max(Duration::from_millis(100));
        self.pair_timeout = pair_timeout.max(Duration::from_millis(100));
        self
    }

    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    pub fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    /// Returns a deterministic snapshot of all known workstations (online first, then by nodeId).
    pub fn list_workstations(&self) -> Vec<WorkstationBridgeStatus> {
        let Ok(guard) = self.state.read() else {
            return Vec::new();
        };
        let mut out: Vec<WorkstationBridgeStatus> =
            guard.workstations.values().map(WorkstationEntry::to_status).collect();
        out.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.node_id.cmp(&b.node_id)));
        out
    }

    pub fn is_workstation_online(&self, node_id: &NodeId) -> bool {
        self.state
            .read()
            .ok()
            .and_then(|g| g.workstations.get(node_id).map(|w| w.active.is_some()))
            .unwrap_or(false)
    }

    pub fn workstation_last_seen_ms(&self, node_id: &NodeId) -> Option<i64> {
        self.state
            .read()
            .ok()
            .and_then(|g| {
                g.workstations
                    .get(node_id)
                    .map(|w| w.last_seen_ms.load(Ordering::Relaxed))
            })
    }

    pub fn has_active_mobile_subs(&self) -> bool {
        self.state
            .read()
            .ok()
            .map(|g| !g.mobile_subs.is_empty())
            .unwrap_or(false)
    }

    pub fn pending_counts(&self) -> (usize, usize) {
        self.state
            .read()
            .ok()
            .map(|g| (g.pending_rpc.len(), g.pending_pair.len()))
            .unwrap_or((0, 0))
    }

    pub fn is_mobile_node_revoked(&self, mobile_node_id: &NodeId) -> bool {
        self.state
            .read()
            .ok()
            .map(|g| g.revoked_mobiles.contains(mobile_node_id))
            .unwrap_or(false)
    }

    /// Marks `mobile_node_id` as revoked and immediately disconnects all active WSS sessions for it.
    pub fn revoke_mobile_node(&self, mobile_node_id: NodeId) {
        let kicks: Vec<watch::Sender<Option<MobileKickReason>>> = {
            let Ok(mut guard) = self.state.write() else {
                return;
            };
            if guard.revoked_mobiles.insert(mobile_node_id) {
                if guard.revoked_mobiles_order.len() >= MAX_REVOKED_MOBILE_IDS {
                    if let Some(evicted) = guard.revoked_mobiles_order.pop_front() {
                        guard.revoked_mobiles.remove(&evicted);
                    }
                }
                guard.revoked_mobiles_order.push_back(mobile_node_id);
            }
            guard
                .mobile_subs
                .values()
                .filter(|sub| sub.mobile_node_id == mobile_node_id)
                .map(|sub| sub.kick_tx.clone())
                .collect()
        };
        for kick in kicks {
            let _ = kick.send(Some(MobileKickReason::Revoked));
        }
    }

    /// Immediately disconnects all active mobile WSS sessions owned by `mobile_node_id` with `Revoked`.
    pub fn kick_mobile_connections(&self, mobile_node_id: &NodeId) {
        let kicks: Vec<watch::Sender<Option<MobileKickReason>>> = {
            let Ok(guard) = self.state.read() else {
                return;
            };
            guard
                .mobile_subs
                .values()
                .filter(|sub| &sub.mobile_node_id == mobile_node_id)
                .map(|sub| sub.kick_tx.clone())
                .collect()
        };
        for kick in kicks {
            let _ = kick.send(Some(MobileKickReason::Revoked));
        }
    }

    /// Scans active mobile WebSockets against a single shared `RevocationSet` snapshot,
    /// enforcing BOTH direct device revocation AND issuing-Admin cascade revocation.
    pub fn kick_revoked_subscribers(&self, revocations: &RevocationSet) -> usize {
        let kicks: Vec<watch::Sender<Option<MobileKickReason>>> = {
            let Ok(guard) = self.state.read() else {
                return 0;
            };
            if guard.mobile_subs.is_empty() {
                return 0;
            }
            guard
                .mobile_subs
                .values()
                .filter(|sub| {
                    guard.revoked_mobiles.contains(&sub.mobile_node_id)
                        || revocations.is_node_revoked(&sub.mobile_node_id)
                        || sub
                            .issuer_admin_id
                            .is_some_and(|adm| revocations.is_issuer_cascaded(&adm))
                })
                .map(|sub| sub.kick_tx.clone())
                .collect()
        };
        let count = kicks.len();
        for kick in kicks {
            let _ = kick.send(Some(MobileKickReason::Revoked));
        }
        count
    }

    /// Checks whether `token_sha256` is pre-registered for `target_node_id` and unexpired.
    pub fn validate_registered_pair_token(
        &self,
        token_sha256: &[u8; 32],
        target_node_id: &NodeId,
        now_secs: i64,
    ) -> bool {
        let Ok(mut guard) = self.state.write() else {
            return false;
        };
        guard
            .pair_tokens
            .retain(|_, entry| entry.expires_at_secs > now_secs);
        guard.pair_tokens.get(token_sha256).is_some_and(|entry| {
            &entry.workstation_node_id == target_node_id && entry.expires_at_secs > now_secs
        })
    }

    /// Removes a redeemed one-time pair token hash from the edge pre-registration pool.
    pub fn consume_pair_token(&self, token_sha256: &[u8; 32]) {
        if let Ok(mut guard) = self.state.write() {
            guard.pair_tokens.remove(token_sha256);
        }
    }

    /// Registers an active mobile WebSocket event subscription and notifies the target workstation
    /// (if online) to begin forwarding events starting from `since_seq`.
    pub fn subscribe_mobile_events(
        self: &Arc<Self>,
        route_node_id: NodeId,
        caller_cert: &CertBundle,
        caller_cert_b64: String,
        since_seq: u64,
    ) -> Result<MobileSubscriptionHandle, &'static str> {
        let mobile_node_id = caller_cert.node_id();
        let mobile_node_hex = mobile_node_id.to_hex();
        let issuer_admin_id = match caller_cert.leaf.payload.issuer {
            CertIssuer::DelegatedAdmin { issuer_node_id } => Some(issuer_node_id),
            CertIssuer::Root => None,
        };
        let subscription_id = format!("sub_{}", hex::encode(csprng_bytes::<16>()));
        let (tx, rx) = mpsc::channel(MOBILE_SUB_OUTBOUND_QUEUE_CAP);
        let (kick_tx, kick_rx) = watch::channel(None);

        let workstation_ctrl_tx = {
            let Ok(mut guard) = self.state.write() else {
                return Err("bridge hub lock poisoned");
            };
            if guard.mobile_subs.len() >= MAX_MOBILE_SUBSCRIPTIONS {
                return Err("mobile WebSocket subscription limit reached");
            }
            guard.mobile_subs.insert(
                subscription_id.clone(),
                MobileSubEntry {
                    route_node_id,
                    mobile_node_id,
                    mobile_node_hex: mobile_node_hex.clone(),
                    issuer_admin_id,
                    caller_cert_b64: caller_cert_b64.clone(),
                    last_seq: AtomicU64::new(since_seq),
                    tx,
                    kick_tx,
                },
            );
            guard
                .workstations
                .get(&route_node_id)
                .and_then(|w| w.active.as_ref().map(|a| a.ctrl_tx.clone()))
        };

        if let Some(ctrl_tx) = workstation_ctrl_tx {
            let _ = ctrl_tx.try_send(BridgeDownlinkFrame::SubscribeEvents {
                subscription_id: subscription_id.clone(),
                caller_cert_b64,
                mobile_node_id: mobile_node_hex,
                since_seq,
            });
        }

        Ok(MobileSubscriptionHandle {
            hub: Arc::clone(self),
            subscription_id,
            route_node_id,
            mobile_node_id,
            rx,
            kick_rx,
            active: true,
        })
    }

    fn unregister_mobile_subscription(
        &self,
        subscription_id: &str,
        route_node_id: &NodeId,
        mobile_node_id: &NodeId,
    ) {
        let workstation_ctrl_tx = {
            let Ok(mut guard) = self.state.write() else {
                return;
            };
            guard.mobile_subs.remove(subscription_id);
            guard
                .workstations
                .get(route_node_id)
                .and_then(|w| w.active.as_ref().map(|a| a.ctrl_tx.clone()))
        };

        if let Some(ctrl_tx) = workstation_ctrl_tx {
            let _ = ctrl_tx.try_send(BridgeDownlinkFrame::UnsubscribeEvents {
                subscription_id: subscription_id.to_string(),
                mobile_node_id: mobile_node_id.to_hex(),
            });
        }
    }

    /// Forwards a pre-validated one-time mobile pairing request to the target online workstation.
    pub async fn forward_pair_request(
        &self,
        target_node_id: &NodeId,
        payload: Value,
    ) -> Result<(u16, Value), BridgeForwardError> {
        let request_id = format!("pair_{}", hex::encode(csprng_bytes::<16>()));
        let (resp_tx, resp_rx) = oneshot::channel();

        let ws_tx = {
            let Ok(mut guard) = self.state.write() else {
                return Err(BridgeForwardError::BridgeClosed);
            };
            let Some(ws) = guard.workstations.get(target_node_id) else {
                return Err(BridgeForwardError::WorkstationOffline { last_seen_ms: None });
            };
            let Some(ref active) = ws.active else {
                return Err(BridgeForwardError::WorkstationOffline {
                    last_seen_ms: Some(ws.last_seen_ms.load(Ordering::Relaxed)),
                });
            };
            let conn_id = active.conn_id;
            let tx = active.data_tx.clone();
            guard.pending_pair.insert(
                request_id.clone(),
                PendingPairWaiter {
                    workstation_node_id: *target_node_id,
                    conn_id,
                    tx: resp_tx,
                },
            );
            tx
        };

        let mut guard = PendingPairGuard {
            hub: self,
            request_id: request_id.clone(),
            armed: true,
        };

        let send_res = tokio::time::timeout(
            Duration::from_secs(2),
            ws_tx.send(BridgeDownlinkFrame::PairRequest {
                request_id,
                payload,
            }),
        )
        .await;

        match send_res {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                return Err(BridgeForwardError::WorkstationOffline {
                    last_seen_ms: self.workstation_last_seen_ms(target_node_id),
                });
            }
            Err(_) => return Err(BridgeForwardError::QueueFull),
        }

        match tokio::time::timeout(self.pair_timeout, resp_rx).await {
            Ok(Ok(res)) => {
                guard.armed = false;
                res
            }
            Ok(Err(_)) => {
                guard.armed = false;
                Err(BridgeForwardError::WorkstationOffline {
                    last_seen_ms: self.workstation_last_seen_ms(target_node_id),
                })
            }
            Err(_) => {
                // Keep `guard.armed = true` so Drop removes the timed-out entry from `pending_pair`.
                Err(BridgeForwardError::Timeout)
            }
        }
    }

    /// Blindly forwards an E2EE mobile RPC envelope to an online workstation without touching plaintext.
    pub async fn forward_mobile_rpc(
        &self,
        target_node_id: &NodeId,
        caller_cert_b64: String,
        e2ee: MobileE2eeEnvelope,
        timeout_override: Option<Duration>,
    ) -> Result<BridgeRpcOutcome, BridgeForwardError> {
        let request_id = format!("rpc_{}", hex::encode(csprng_bytes::<16>()));
        let (resp_tx, resp_rx) = oneshot::channel();

        let ws_tx = {
            let Ok(mut guard) = self.state.write() else {
                return Err(BridgeForwardError::BridgeClosed);
            };
            let Some(ws) = guard.workstations.get(target_node_id) else {
                return Err(BridgeForwardError::WorkstationOffline { last_seen_ms: None });
            };
            let Some(ref active) = ws.active else {
                return Err(BridgeForwardError::WorkstationOffline {
                    last_seen_ms: Some(ws.last_seen_ms.load(Ordering::Relaxed)),
                });
            };
            let conn_id = active.conn_id;
            let tx = active.data_tx.clone();
            guard.pending_rpc.insert(
                request_id.clone(),
                PendingRpcWaiter {
                    workstation_node_id: *target_node_id,
                    conn_id,
                    tx: resp_tx,
                },
            );
            tx
        };

        let mut guard = PendingRpcGuard {
            hub: self,
            request_id: request_id.clone(),
            armed: true,
        };

        let send_res = tokio::time::timeout(
            Duration::from_secs(2),
            ws_tx.send(BridgeDownlinkFrame::MobileRpcRequest {
                request_id,
                caller_cert_b64,
                e2ee,
            }),
        )
        .await;

        match send_res {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                return Err(BridgeForwardError::WorkstationOffline {
                    last_seen_ms: self.workstation_last_seen_ms(target_node_id),
                });
            }
            Err(_) => return Err(BridgeForwardError::QueueFull),
        }

        let effective_timeout = timeout_override
            .unwrap_or(self.rpc_timeout)
            .clamp(Duration::from_millis(100), Duration::from_secs(120));

        match tokio::time::timeout(effective_timeout, resp_rx).await {
            Ok(Ok(res)) => {
                guard.armed = false;
                res
            }
            Ok(Err(_)) => {
                guard.armed = false;
                Err(BridgeForwardError::WorkstationOffline {
                    last_seen_ms: self.workstation_last_seen_ms(target_node_id),
                })
            }
            Err(_) => {
                // Keep `guard.armed = true` so Drop removes the timed-out entry from `pending_rpc`.
                Err(BridgeForwardError::Timeout)
            }
        }
    }

    /// Runs the full-duplex framed reverse bridge session on an upgraded stream from `:8790`.
    pub async fn serve_upgraded_connection<S>(
        self: &Arc<Self>,
        stream: S,
        caller_cert: CertBundle,
        super_node_id: NodeId,
        super_node_name: String,
        super_node_x25519_pub: [u8; 32],
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let workstation_node_id = caller_cert.node_id();
        let workstation_node_hex = workstation_node_id.to_hex();
        let conn_id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
        let now_ms = Utc::now().timestamp_millis();

        let (ctrl_tx, mut ctrl_rx) =
            mpsc::channel::<BridgeDownlinkFrame>(WORKSTATION_CTRL_QUEUE_CAP);
        let (data_tx, mut data_rx) =
            mpsc::channel::<BridgeDownlinkFrame>(WORKSTATION_DATA_QUEUE_CAP);
        let (cancel_tx, mut reader_cancel_rx) = watch::channel(false);
        let mut writer_cancel_rx = cancel_tx.subscribe();

        // Queue HelloAck BEFORE exposing `active` in HubState so it is guaranteed to be frame #1 (Spec §2.5.2).
        let _ = ctrl_tx.try_send(BridgeDownlinkFrame::HelloAck {
            super_node_id: super_node_id.to_hex(),
            super_node_name,
            super_node_x25519_pub: hex::encode(super_node_x25519_pub),
            public_url: self.public_url.clone(),
            server_time_ms: now_ms,
        });

        // Atomically register/preempt workstation handle and collect existing mobile subscriptions.
        let (previous_cancel, resubscribe_frames, online_notify_subs) = {
            let Ok(mut guard) = self.state.write() else {
                return;
            };
            if !guard.workstations.contains_key(&workstation_node_id)
                && guard.workstations.len() >= MAX_TRACKED_WORKSTATIONS
            {
                if let Some(evict_id) = guard
                    .workstations
                    .iter()
                    .filter(|(_, w)| w.active.is_none())
                    .min_by_key(|(_, w)| w.last_seen_ms.load(Ordering::Relaxed))
                    .map(|(id, _)| *id)
                {
                    guard.workstations.remove(&evict_id);
                }
            }

            let prev_cancel = guard
                .workstations
                .get_mut(&workstation_node_id)
                .and_then(|entry| entry.active.take().map(|a| a.cancel_tx));

            let default_platform =
                format!("{:?}", caller_cert.leaf.payload.platform).to_ascii_lowercase();
            let default_x25519 = hex::encode(caller_cert.leaf.payload.enc_pubkey);

            guard.workstations.insert(
                workstation_node_id,
                WorkstationEntry {
                    node_id_hex: workstation_node_hex.clone(),
                    display_name: caller_cert.display_name().to_string(),
                    platform: default_platform,
                    version: String::new(),
                    x25519_pub: default_x25519,
                    connected_since_ms: Some(now_ms),
                    last_heartbeat_ms: Some(now_ms),
                    last_seen_ms: AtomicI64::new(now_ms),
                    bridge_rtt_ms: None,
                    active: Some(ActiveWorkstationConn {
                        conn_id,
                        ctrl_tx: ctrl_tx.clone(),
                        data_tx: data_tx.clone(),
                        cancel_tx: cancel_tx.clone(),
                    }),
                },
            );

            let mut resub = Vec::new();
            let mut notify_subs = Vec::new();
            for (sub_id, sub) in &guard.mobile_subs {
                if sub.route_node_id == workstation_node_id {
                    resub.push(BridgeDownlinkFrame::SubscribeEvents {
                        subscription_id: sub_id.clone(),
                        caller_cert_b64: sub.caller_cert_b64.clone(),
                        mobile_node_id: sub.mobile_node_hex.clone(),
                        since_seq: sub.last_seq.load(Ordering::Relaxed),
                    });
                    notify_subs.push(sub.tx.clone());
                }
            }
            (prev_cancel, resub, notify_subs)
        };

        // Stateful preemption signal: never lost even if old connection is outside `select!`.
        if let Some(prev) = previous_cancel {
            let _ = prev.send(true);
        }

        if !online_notify_subs.is_empty() {
            let status_frame = MobileWsDownlinkFrame::WorkstationStatus {
                route_node_id: workstation_node_hex.clone(),
                workstation_node_id: workstation_node_hex.clone(),
                online: true,
                last_seen_ms: Some(now_ms),
            };
            for sub_tx in online_notify_subs {
                let _ = sub_tx.try_send(status_frame.clone());
            }
        }

        let (mut reader, mut writer) = tokio::io::split(stream);
        let writer_cancel_trigger = cancel_tx.clone();
        let writer_task = tokio::spawn(async move {
            // Drain initial control frames first: HelloAck (already queued) followed by any active resubscriptions.
            let mut initial_resub = resubscribe_frames.into_iter();
            let mut hello_ack_sent = false;
            loop {
                let next_frame = if !hello_ack_sent {
                    tokio::select! {
                        biased;
                        _ = wait_watch_true(&mut writer_cancel_rx) => None,
                        maybe_ctrl = ctrl_rx.recv() => {
                            hello_ack_sent = true;
                            maybe_ctrl
                        }
                    }
                } else if let Some(resub_frame) = initial_resub.next() {
                    if *writer_cancel_rx.borrow() {
                        None
                    } else {
                        Some(resub_frame)
                    }
                } else {
                    tokio::select! {
                        biased;
                        _ = wait_watch_true(&mut writer_cancel_rx) => None,
                        maybe_ctrl = ctrl_rx.recv() => maybe_ctrl,
                        maybe_data = data_rx.recv() => maybe_data,
                    }
                };
                let Some(frame) = next_frame else { break };

                let write_res = tokio::select! {
                    biased;
                    _ = wait_watch_true(&mut writer_cancel_rx) => break,
                    res = tokio::time::timeout(
                        BRIDGE_WRITE_TIMEOUT,
                        write_bridge_frame(&mut writer, &frame),
                    ) => res,
                };
                match write_res {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) | Err(_) => {
                        let _ = writer_cancel_trigger.send(true);
                        break;
                    }
                }
            }
            let _ = tokio::time::timeout(Duration::from_millis(500), writer.shutdown()).await;
        });

        let idle_timeout = self.idle_timeout;
        loop {
            if *reader_cancel_rx.borrow() {
                break;
            }
            let read_result = tokio::select! {
                biased;
                _ = wait_watch_true(&mut reader_cancel_rx) => break,
                res = tokio::time::timeout(idle_timeout, read_bridge_frame::<_, BridgeUplinkFrame>(&mut reader)) => res,
            };

            let frame = match read_result {
                Ok(Ok(f)) => f,
                Ok(Err(err)) => {
                    tracing::debug!(
                        workstation = %workstation_node_id.short_id(),
                        %err,
                        "workstation bridge stream closed"
                    );
                    break;
                }
                Err(_) => {
                    tracing::warn!(
                        workstation = %workstation_node_id.short_id(),
                        idle_secs = idle_timeout.as_secs(),
                        "evicting unresponsive workstation bridge after idle timeout"
                    );
                    break;
                }
            };

            let recv_ms = Utc::now().timestamp_millis();
            if !self.handle_uplink_frame(workstation_node_id, conn_id, &ctrl_tx, frame, recv_ms) {
                break;
            }
        }

        // Teardown order prevents deadlocks:
        // 1. Detach active handle from HubState FIRST (drops HubState's sender clones & marks offline)
        // 2. Drop local sender clones
        // 3. Signal stateful watch cancellation
        // 4. Bounded wait for writer_task with abort fallback
        self.cleanup_disconnected_workstation(workstation_node_id, conn_id);
        drop(ctrl_tx);
        drop(data_tx);
        let _ = cancel_tx.send(true);

        let mut writer_task = writer_task;
        if tokio::time::timeout(BRIDGE_WRITER_DRAIN_TIMEOUT, &mut writer_task)
            .await
            .is_err()
        {
            writer_task.abort();
        }
    }

    /// Processes a single uplink frame. Returns `false` if this connection was preempted and must exit.
    fn handle_uplink_frame(
        &self,
        workstation_node_id: NodeId,
        conn_id: u64,
        ctrl_tx: &mpsc::Sender<BridgeDownlinkFrame>,
        frame: BridgeUplinkFrame,
        now_ms: i64,
    ) -> bool {
        match frame {
            BridgeUplinkFrame::Hello {
                workstation_node_id: claimed_id,
                workstation_name,
                platform,
                version,
                x25519_pub,
            } => {
                let Ok(mut guard) = self.state.write() else {
                    return false;
                };
                let Some(ws) = guard.workstations.get_mut(&workstation_node_id) else {
                    return false;
                };
                if !ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                    return false;
                }
                if !claimed_id.trim().is_empty()
                    && !claimed_id.trim().eq_ignore_ascii_case(&ws.node_id_hex)
                {
                    tracing::warn!(
                        authenticated = %workstation_node_id.short_id(),
                        claimed = %claimed_id,
                        "ignoring mismatched workstationNodeId in BridgeUplinkFrame::Hello"
                    );
                    return true;
                }
                let clean_name = workstation_name.trim();
                if !clean_name.is_empty() && clean_name.len() <= 64 {
                    ws.display_name = clean_name.to_string();
                }
                let clean_platform = platform.trim();
                if !clean_platform.is_empty() && clean_platform.len() <= 32 {
                    ws.platform = clean_platform.to_string();
                }
                let clean_version = version.trim();
                if !clean_version.is_empty() && clean_version.len() <= 32 {
                    ws.version = clean_version.to_string();
                }
                let clean_x25519 = x25519_pub.trim();
                if clean_x25519.len() == 64
                    && clean_x25519.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    ws.x25519_pub = clean_x25519.to_ascii_lowercase();
                }
                ws.last_seen_ms.store(now_ms, Ordering::Relaxed);
                ws.last_heartbeat_ms = Some(now_ms);
                true
            }

            BridgeUplinkFrame::RegisterPairToken {
                token_sha256,
                expires_at,
            } => {
                let Ok(raw) = hex::decode(token_sha256.trim()) else {
                    return true;
                };
                let Ok(hash_arr): Result<[u8; 32], _> = raw.try_into() else {
                    return true;
                };
                let now_secs = now_ms.div_euclid(1000);
                let clamped_expires = expires_at.min(now_secs.saturating_add(MAX_PAIR_TOKEN_TTL_SECS));

                let Ok(mut guard) = self.state.write() else {
                    return false;
                };
                let Some(ws) = guard.workstations.get(&workstation_node_id) else {
                    return false;
                };
                if !ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                    return false;
                }
                ws.last_seen_ms.store(now_ms, Ordering::Relaxed);

                guard
                    .pair_tokens
                    .retain(|_, entry| entry.expires_at_secs > now_secs);
                if clamped_expires <= now_secs {
                    guard.pair_tokens.remove(&hash_arr);
                    return true;
                }
                let ws_count = guard
                    .pair_tokens
                    .values()
                    .filter(|e| e.workstation_node_id == workstation_node_id)
                    .count();
                if ws_count >= MAX_PAIR_TOKENS_PER_WORKSTATION
                    && !guard.pair_tokens.contains_key(&hash_arr)
                {
                    if let Some(oldest_key) = guard
                        .pair_tokens
                        .iter()
                        .filter(|(_, e)| e.workstation_node_id == workstation_node_id)
                        .min_by_key(|(_, e)| e.expires_at_secs)
                        .map(|(k, _)| *k)
                    {
                        guard.pair_tokens.remove(&oldest_key);
                    }
                }
                if guard.pair_tokens.len() >= MAX_GLOBAL_PAIR_TOKENS
                    && !guard.pair_tokens.contains_key(&hash_arr)
                {
                    if let Some(oldest_key) = guard
                        .pair_tokens
                        .iter()
                        .min_by_key(|(_, e)| e.expires_at_secs)
                        .map(|(k, _)| *k)
                    {
                        guard.pair_tokens.remove(&oldest_key);
                    }
                }
                guard.pair_tokens.insert(
                    hash_arr,
                    RegisteredPairToken {
                        workstation_node_id,
                        expires_at_secs: clamped_expires,
                    },
                );
                true
            }

            BridgeUplinkFrame::PairResponse {
                request_id,
                status,
                body,
            } => {
                let (still_active, waiter) = {
                    let Ok(mut guard) = self.state.write() else {
                        return false;
                    };
                    let active = guard
                        .workstations
                        .get(&workstation_node_id)
                        .is_some_and(|ws| {
                            if ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                                ws.last_seen_ms.store(now_ms, Ordering::Relaxed);
                                true
                            } else {
                                false
                            }
                        });
                    if !active {
                        (false, None)
                    } else {
                        let matches_owner = guard.pending_pair.get(&request_id).is_some_and(|w| {
                            w.workstation_node_id == workstation_node_id && w.conn_id == conn_id
                        });
                        let w = if matches_owner {
                            guard.pending_pair.remove(&request_id)
                        } else {
                            None
                        };
                        (true, w)
                    }
                };
                if let Some(w) = waiter {
                    let _ = w.tx.send(Ok((status, body)));
                }
                still_active
            }

            BridgeUplinkFrame::MobileRpcResponse {
                request_id,
                ok,
                e2ee,
                error,
            } => {
                let (still_active, waiter) = {
                    let Ok(mut guard) = self.state.write() else {
                        return false;
                    };
                    let active = guard
                        .workstations
                        .get(&workstation_node_id)
                        .is_some_and(|ws| {
                            if ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                                ws.last_seen_ms.store(now_ms, Ordering::Relaxed);
                                true
                            } else {
                                false
                            }
                        });
                    if !active {
                        (false, None)
                    } else {
                        let matches_owner = guard.pending_rpc.get(&request_id).is_some_and(|w| {
                            w.workstation_node_id == workstation_node_id && w.conn_id == conn_id
                        });
                        let w = if matches_owner {
                            guard.pending_rpc.remove(&request_id)
                        } else {
                            None
                        };
                        (true, w)
                    }
                };
                if let Some(w) = waiter {
                    let _ = w.tx.send(Ok(BridgeRpcOutcome { ok, e2ee, error }));
                }
                still_active
            }

            BridgeUplinkFrame::MobileEvent {
                subscription_id,
                mobile_node_id,
                seq,
                e2ee,
            } => {
                // Read-lock fast path for hot streaming events (atomic last_seen_ms & last_seq).
                let mut kick_slow: Option<watch::Sender<Option<MobileKickReason>>> = None;
                let mut remove_closed = false;

                {
                    let Ok(guard) = self.state.read() else {
                        return false;
                    };
                    let Some(ws) = guard.workstations.get(&workstation_node_id) else {
                        return false;
                    };
                    if !ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                        return false;
                    }
                    ws.last_seen_ms.store(now_ms, Ordering::Relaxed);

                    if let Some(sub) = guard.mobile_subs.get(&subscription_id) {
                        if sub.route_node_id == workstation_node_id
                            && sub
                                .mobile_node_hex
                                .eq_ignore_ascii_case(mobile_node_id.trim())
                            && e2ee
                                .recipient_node_id
                                .trim()
                                .eq_ignore_ascii_case(&sub.mobile_node_hex)
                        {
                            let frame = MobileWsDownlinkFrame::E2eeEvent {
                                route_node_id: ws.node_id_hex.clone(),
                                seq,
                                e2ee,
                            };
                            match sub.tx.try_send(frame) {
                                Ok(()) => {
                                    // Advance cursor ONLY after frame is accepted into subscriber queue!
                                    sub.last_seq.fetch_max(seq, Ordering::Relaxed);
                                }
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    // Distinct SlowConsumer reason so mobile client reconnects with sinceSeq.
                                    kick_slow = Some(sub.kick_tx.clone());
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => {
                                    remove_closed = true;
                                }
                            }
                        }
                    }
                }

                if let Some(kick) = kick_slow {
                    // Never downgrade an existing Revoked reason to SlowConsumer.
                    kick.send_if_modified(|cur| {
                        if matches!(*cur, Some(MobileKickReason::Revoked)) {
                            false
                        } else {
                            *cur = Some(MobileKickReason::SlowConsumer);
                            true
                        }
                    });
                }
                if remove_closed {
                    if let Ok(mut guard) = self.state.write() {
                        guard.mobile_subs.remove(&subscription_id);
                    }
                }
                true
            }

            BridgeUplinkFrame::RevokeMobileNode { mobile_node_id } => {
                let still_active = {
                    let Ok(guard) = self.state.read() else {
                        return false;
                    };
                    guard
                        .workstations
                        .get(&workstation_node_id)
                        .is_some_and(|ws| {
                            if ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                                ws.last_seen_ms.store(now_ms, Ordering::Relaxed);
                                true
                            } else {
                                false
                            }
                        })
                };
                if !still_active {
                    return false;
                }
                if let Ok(node_id) = NodeId::from_hex(mobile_node_id.trim()) {
                    self.revoke_mobile_node(node_id);
                }
                true
            }

            BridgeUplinkFrame::Ping {
                nonce,
                client_time_ms,
            } => {
                let still_active = {
                    let Ok(mut guard) = self.state.write() else {
                        return false;
                    };
                    let Some(ws) = guard.workstations.get_mut(&workstation_node_id) else {
                        return false;
                    };
                    if !ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                        return false;
                    }
                    ws.last_seen_ms.store(now_ms, Ordering::Relaxed);
                    ws.last_heartbeat_ms = Some(now_ms);
                    let diff = now_ms.saturating_sub(client_time_ms);
                    if (0..=10_000).contains(&diff) {
                        ws.bridge_rtt_ms = Some(diff as u64);
                    } else if ws.bridge_rtt_ms.is_none() {
                        ws.bridge_rtt_ms = Some(0);
                    }
                    true
                };
                if !still_active {
                    return false;
                }
                // Priority control queue ensures Pong is never starved by large RPC payloads.
                let _ = ctrl_tx.try_send(BridgeDownlinkFrame::Pong {
                    nonce,
                    server_time_ms: now_ms,
                });
                true
            }
        }
    }

    fn cleanup_disconnected_workstation(&self, workstation_node_id: NodeId, conn_id: u64) {
        let (was_current, failed_rpcs, failed_pairs, notify_subs, last_seen_ms, ws_hex) = {
            let Ok(mut guard) = self.state.write() else {
                return;
            };

            let mut was_current = false;
            let mut last_seen = Utc::now().timestamp_millis();
            let mut ws_hex = workstation_node_id.to_hex();
            if let Some(ws) = guard.workstations.get_mut(&workstation_node_id) {
                ws_hex = ws.node_id_hex.clone();
                // Preserve real last frame timestamp (do NOT overwrite with eviction time!).
                last_seen = ws.last_seen_ms.load(Ordering::Relaxed);
                if ws.active.as_ref().is_some_and(|a| a.conn_id == conn_id) {
                    ws.active = None;
                    was_current = true;
                }
            }

            let rpc_keys: Vec<String> = guard
                .pending_rpc
                .iter()
                .filter(|(_, w)| {
                    w.workstation_node_id == workstation_node_id && w.conn_id == conn_id
                })
                .map(|(k, _)| k.clone())
                .collect();
            let mut failed_rpcs = Vec::with_capacity(rpc_keys.len());
            for k in rpc_keys {
                if let Some(w) = guard.pending_rpc.remove(&k) {
                    failed_rpcs.push(w);
                }
            }

            let pair_keys: Vec<String> = guard
                .pending_pair
                .iter()
                .filter(|(_, w)| {
                    w.workstation_node_id == workstation_node_id && w.conn_id == conn_id
                })
                .map(|(k, _)| k.clone())
                .collect();
            let mut failed_pairs = Vec::with_capacity(pair_keys.len());
            for k in pair_keys {
                if let Some(w) = guard.pending_pair.remove(&k) {
                    failed_pairs.push(w);
                }
            }

            let notify_subs = if was_current {
                guard
                    .mobile_subs
                    .values()
                    .filter(|s| s.route_node_id == workstation_node_id)
                    .map(|s| s.tx.clone())
                    .collect()
            } else {
                Vec::new()
            };

            (was_current, failed_rpcs, failed_pairs, notify_subs, last_seen, ws_hex)
        };

        for waiter in failed_rpcs {
            let _ = waiter.tx.send(Err(BridgeForwardError::WorkstationOffline {
                last_seen_ms: Some(last_seen_ms),
            }));
        }
        for waiter in failed_pairs {
            let _ = waiter.tx.send(Err(BridgeForwardError::WorkstationOffline {
                last_seen_ms: Some(last_seen_ms),
            }));
        }

        if was_current && !notify_subs.is_empty() {
            let offline_frame = MobileWsDownlinkFrame::WorkstationStatus {
                route_node_id: ws_hex.clone(),
                workstation_node_id: ws_hex,
                online: false,
                last_seen_ms: Some(last_seen_ms),
            };
            for sub_tx in notify_subs {
                let _ = sub_tx.try_send(offline_frame.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bridge_frame_json_wire_schema_matches_frozen_spec() {
        let hello_ack = BridgeDownlinkFrame::HelloAck {
            super_node_id: "aa".repeat(32),
            super_node_name: "hk-supernode".to_string(),
            super_node_x25519_pub: "bb".repeat(32),
            public_url: "https://keel.example.com".to_string(),
            server_time_ms: 1_765_955_000_000,
        };
        let v = serde_json::to_value(&hello_ack).unwrap();
        assert_eq!(v["type"], "hello_ack");
        assert_eq!(v["superNodeId"], "aa".repeat(32));
        assert_eq!(v["superNodeName"], "hk-supernode");
        assert_eq!(v["superNodeX25519Pub"], "bb".repeat(32));
        assert_eq!(v["publicUrl"], "https://keel.example.com");
        assert_eq!(v["serverTimeMs"], 1_765_955_000_000i64);

        let hello = BridgeUplinkFrame::Hello {
            workstation_node_id: "cc".repeat(32),
            workstation_name: "Workstation-Mac".to_string(),
            platform: "macos".to_string(),
            version: "0.4.20".to_string(),
            x25519_pub: "dd".repeat(32),
        };
        let hv = serde_json::to_value(&hello).unwrap();
        assert_eq!(hv["type"], "hello");
        assert_eq!(hv["workstationNodeId"], "cc".repeat(32));
        assert_eq!(hv["workstationName"], "Workstation-Mac");
        assert_eq!(hv["x25519Pub"], "dd".repeat(32));

        let reg = BridgeUplinkFrame::RegisterPairToken {
            token_sha256: "ee".repeat(32),
            expires_at: 1_765_955_300,
        };
        let rv = serde_json::to_value(&reg).unwrap();
        assert_eq!(rv["type"], "register_pair_token");
        assert_eq!(rv["tokenSha256"], "ee".repeat(32));
        assert_eq!(rv["expiresAt"], 1_765_955_300i64);

        let sub = BridgeDownlinkFrame::SubscribeEvents {
            subscription_id: "sub-1".to_string(),
            caller_cert_b64: "cert".to_string(),
            mobile_node_id: "ff".repeat(32),
            since_seq: 4820,
        };
        let sv = serde_json::to_value(&sub).unwrap();
        assert_eq!(sv["type"], "subscribe_events");
        assert_eq!(sv["subscriptionId"], "sub-1");
        assert_eq!(sv["callerCertB64"], "cert");
        assert_eq!(sv["mobileNodeId"], "ff".repeat(32));
        assert_eq!(sv["sinceSeq"], 4820);

        let ws_connected = MobileWsDownlinkFrame::Connected {
            route_node_id: "aa".repeat(32),
            workstation_online: true,
            server_time_ms: 1_765_955_123_456,
        };
        let wv = serde_json::to_value(&ws_connected).unwrap();
        assert_eq!(
            wv,
            json!({
                "type": "connected",
                "routeNodeId": "aa".repeat(32),
                "workstationOnline": true,
                "serverTimeMs": 1_765_955_123_456i64
            })
        );
    }

    #[tokio::test]
    async fn framed_io_rejects_zero_and_oversized_frames() {
        let (mut a, mut b) = tokio::io::duplex(128);
        a.write_all(&0u32.to_be_bytes()).await.unwrap();
        let err = read_bridge_frame::<_, BridgeUplinkFrame>(&mut b)
            .await
            .expect_err("zero-length frame must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let (mut a2, mut b2) = tokio::io::duplex(128);
        a2.write_all(&((MAX_BRIDGE_FRAME_BYTES as u32) + 1).to_be_bytes())
            .await
            .unwrap();
        let err2 = read_bridge_frame::<_, BridgeUplinkFrame>(&mut b2)
            .await
            .expect_err("oversized frame must fail before allocation");
        assert_eq!(err2.kind(), std::io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn slow_consumer_sets_slow_consumer_without_advancing_cursor_or_downgrading_revoked() {
        use keel_mesh::cert::{CertConstraints, NodePlatform};
        use keel_mesh::identity::{DeviceKeypair, MeshRootKey};
        use keel_mesh::scope::NodeRole;

        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = Utc::now().timestamp();
        let kp_ws = DeviceKeypair::generate();
        let kp_mob = DeviceKeypair::generate();
        let ws_cert = CertBundle::issue_by_root(
            &root,
            kp_ws.node_id(),
            kp_ws.enc_pubkey(),
            NodeRole::Workstation,
            NodePlatform::MacOs,
            "ws",
            NodeRole::Workstation.default_scopes(),
            now,
            86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();
        let mob_cert = CertBundle::issue_by_root(
            &root,
            kp_mob.node_id(),
            kp_mob.enc_pubkey(),
            NodeRole::Mobile,
            NodePlatform::Ios,
            "mob",
            NodeRole::Mobile.default_scopes(),
            now,
            86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        let hub = Arc::new(WorkstationBridgeHub::new("https://keel.example.com"));
        let (ctrl_tx, _ctrl_rx) = mpsc::channel(8);
        let (data_tx, _data_rx) = mpsc::channel(8);
        let (cancel_tx, _cancel_rx) = watch::channel(false);
        {
            let mut g = hub.state.write().unwrap();
            g.workstations.insert(
                ws_cert.node_id(),
                WorkstationEntry {
                    node_id_hex: ws_cert.node_id().to_hex(),
                    display_name: "ws".to_string(),
                    platform: "macos".to_string(),
                    version: "0.4.20".to_string(),
                    x25519_pub: hex::encode(kp_ws.enc_pubkey()),
                    connected_since_ms: Some(1000),
                    last_heartbeat_ms: Some(1000),
                    last_seen_ms: AtomicI64::new(1000),
                    bridge_rtt_ms: None,
                    active: Some(ActiveWorkstationConn {
                        conn_id: 1,
                        ctrl_tx: ctrl_tx.clone(),
                        data_tx,
                        cancel_tx,
                    }),
                },
            );
        }

        let sub = hub
            .subscribe_mobile_events(ws_cert.node_id(), &mob_cert, "cert".to_string(), 0)
            .unwrap();
        let sub_id = sub.subscription_id().to_string();
        let env = MobileE2eeEnvelope {
            v: 2,
            sender_node_id: ws_cert.node_id().to_hex(),
            recipient_node_id: kp_mob.node_id().to_hex(),
            ts_ms: 1000,
            nonce: "00".repeat(12),
            ciphertext_b64: "AAAA".to_string(),
        };

        // Fill all 256 slots + 1 overflow frame (seq=257)
        for seq in 1..=(MOBILE_SUB_OUTBOUND_QUEUE_CAP as u64 + 1) {
            hub.handle_uplink_frame(
                ws_cert.node_id(),
                1,
                &ctrl_tx,
                BridgeUplinkFrame::MobileEvent {
                    subscription_id: sub_id.clone(),
                    mobile_node_id: kp_mob.node_id().to_hex(),
                    seq,
                    e2ee: env.clone(),
                },
                2000,
            );
        }
        assert_eq!(*sub.kick_rx.borrow(), Some(MobileKickReason::SlowConsumer));
        let recorded_last_seq = hub
            .state
            .read()
            .unwrap()
            .mobile_subs
            .get(&sub_id)
            .unwrap()
            .last_seq
            .load(Ordering::Relaxed);
        assert_eq!(
            recorded_last_seq, MOBILE_SUB_OUTBOUND_QUEUE_CAP as u64,
            "dropped overflow event must NOT advance last_seq cursor"
        );

        // Revoked upgrades SlowConsumer and subsequent SlowConsumer overflow NEVER downgrades Revoked!
        hub.revoke_mobile_node(kp_mob.node_id());
        assert_eq!(*sub.kick_rx.borrow(), Some(MobileKickReason::Revoked));
        hub.handle_uplink_frame(
            ws_cert.node_id(),
            1,
            &ctrl_tx,
            BridgeUplinkFrame::MobileEvent {
                subscription_id: sub_id,
                mobile_node_id: kp_mob.node_id().to_hex(),
                seq: 999,
                e2ee: env,
            },
            3000,
        );
        assert_eq!(
            *sub.kick_rx.borrow(),
            Some(MobileKickReason::Revoked),
            "SlowConsumer must never downgrade Revoked"
        );
    }
}

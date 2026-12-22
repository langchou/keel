use crate::alpn::{
    MeshChannel, ALPN_CTRL_V1, ALPN_MEDIA_V1, ALPN_RPC_V1, ALPN_TUNNEL_V1, MAX_CTRL_FRAME_BYTES,
    MAX_MEDIA_CTRL_FRAME_BYTES, MAX_RPC_FRAME_BYTES,
};
use crate::capability::NodeCapabilityManifest;
use crate::cert::{CertBundle, CertConstraints, CertRenewResponse, NodePlatform};
use crate::config::{MeshConfig, PrivacyMode};
use crate::ctrl::{
    CapabilityFrame, CtrlAuthFrame, CtrlConsentFrame, CtrlMessage, GossipFrame, HeartbeatFrame,
};
use crate::enroll::{
    EnrollAck, EnrollRequest, EnrollResponse, EnrollTicketV2, PendingEnrollmentStore,
};
use crate::error::{MeshCloseCode, MeshError, MeshResult};
use crate::identity::{csprng_bytes, DeviceKeypair, MeshId, NodeId};
use crate::key_rotation::{KeyRotationBundle, KeyRotationStore};
use crate::media::{MediaControlFrame, VideoCodec};
use crate::policy::{
    authorize_operation, LocalInboundPolicy, RemoteControlledGuardMode, SensitiveLocalAction,
    SessionConsentGrant,
};
use crate::revocation::{RevocationBundle, RevocationSet};
use crate::rpc::{
    required_scope_for_method, DefaultRpcHandler, InputControlEnvelope, InputControlEvent,
    RpcFrame, RpcHandler, RpcWireError, PRI_INPUT_CONTROL, PRI_RPC_NORMAL,
};
use crate::scope::{MeshScope, NodeRole, ScopeSet};
use crate::telemetry::{snapshot_from_connection, LinkTelemetrySnapshot};
use crate::tunnel::{handle_inbound_tcp_tunnel, open_tcp_tunnel, DuplexQuicStream};
use crate::wire::{
    frame_flags, frame_types, read_frame, read_json_frame, read_postcard_frame, write_json_frame,
    write_postcard_frame, FrameCodec,
};
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::{
    presets, AfterHandshakeOutcome, BeforeConnectOutcome, Connection, EndpointHooks,
    QuicTransportConfig, RecvStream, SendStream,
};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, RelayUrl, TransportAddr};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::mpsc;

fn now_unix_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn parse_http_proxy_url(raw: Option<&str>) -> Option<url::Url> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && parsed.host_str().is_some_and(|h| !h.is_empty())
    {
        Some(parsed)
    } else {
        None
    }
}

/// Hook state shared with `iroh::EndpointHooks` (deliberately holds NO `Endpoint` handle to prevent cycles).
#[derive(Debug)]
struct MeshEndpointHooks {
    privacy_mode: PrivacyMode,
    private_relays: Vec<RelayUrl>,
    revocations: Arc<RwLock<RevocationSet>>,
}

impl EndpointHooks for MeshEndpointHooks {
    async fn before_connect<'a>(
        &'a self,
        remote_addr: &'a EndpointAddr,
        _alpn: &'a [u8],
    ) -> BeforeConnectOutcome {
        match self
            .privacy_mode
            .check_remote_addr(remote_addr, &self.private_relays)
        {
            Ok(()) => BeforeConnectOutcome::Accept,
            Err(err) => {
                tracing::warn!(%err, "privacy hook rejected outbound connect");
                BeforeConnectOutcome::Reject
            }
        }
    }

    async fn after_handshake<'a>(&'a self, conn: &'a Connection) -> AfterHandshakeOutcome {
        let peer_id = NodeId::from(conn.remote_id());
        let is_revoked = self
            .revocations
            .read()
            .map(|r| r.is_node_revoked(&peer_id))
            .unwrap_or(false);
        if is_revoked {
            tracing::warn!(peer = %peer_id.short_id(), "after_handshake rejected revoked peer");
            return AfterHandshakeOutcome::Reject {
                error_code: MeshCloseCode::NodeRevoked.as_varint(),
                reason: MeshCloseCode::NodeRevoked.reason_bytes().to_vec(),
            };
        }
        AfterHandshakeOutcome::Accept
    }
}

#[derive(Debug, Clone)]
pub struct VerifiedPeer {
    pub cert_bundle: CertBundle,
    pub endpoint_addr: Option<EndpointAddr>,
    pub advertised_inbound_cap: ScopeSet,
    pub capability_manifest: Option<NodeCapabilityManifest>,
    pub last_seen_unix_ms: i64,
}

#[derive(Clone)]
struct TrackedConn {
    channel: MeshChannel,
    conn: Connection,
    cert_bundle: CertBundle,
}

pub const MAX_CLIPBOARD_SYNC_BYTES: usize = 1024 * 1024;

/// Pluggable host-side callback for verified `keel/rpc/1` `InputControlEnvelope` events (`0x0220`).
pub trait InputControlHandler: Send + Sync + std::fmt::Debug + 'static {
    fn on_input_event(&self, caller: &CertBundle, envelope: &InputControlEnvelope);
    fn on_release_all_keys(&self, peer_id: NodeId, reason: &str);
}

#[derive(Debug, Default)]
pub struct NoopInputControlHandler;

impl InputControlHandler for NoopInputControlHandler {
    fn on_input_event(&self, _caller: &CertBundle, _envelope: &InputControlEnvelope) {}
    fn on_release_all_keys(&self, _peer_id: NodeId, _reason: &str) {}
}

/// Pluggable host-side callback for `keel/ctrl/1` `CtrlConsentFrame` signaling (`0x0160`).
pub trait ConsentHandler: Send + Sync + std::fmt::Debug + 'static {
    fn on_consent_frame(&self, caller: &CertBundle, frame: &CtrlConsentFrame);
}

#[derive(Debug, Default)]
pub struct NoopConsentHandler;

impl ConsentHandler for NoopConsentHandler {
    fn on_consent_frame(&self, _caller: &CertBundle, _frame: &CtrlConsentFrame) {}
}

/// Verified inbound `keel/media/1` session offer handed to the host-side [`MediaStreamHandler`].
#[derive(Debug, Clone)]
pub struct InboundMediaSession {
    pub caller: CertBundle,
    pub conn: Connection,
    pub grant_id: [u8; 16],
    pub session_id: u8,
    pub supported_codecs: Vec<VideoCodec>,
    pub max_width: u16,
    pub max_height: u16,
    pub max_fps: u16,
}

/// Host-side negotiation outcome returned to [`MediaProtocolHandler`] for `MediaControlFrame::Answer`.
#[derive(Debug, Clone)]
pub struct MediaSessionAnswer {
    pub accepted: bool,
    pub selected_codec: Option<VideoCodec>,
    pub width: u16,
    pub height: u16,
    pub target_fps: u16,
    pub error: Option<String>,
}

/// Pluggable host-side callback for `keel/media/1` screen capture & frame/cursor transmission.
pub trait MediaStreamHandler: Send + Sync + std::fmt::Debug + 'static {
    fn negotiate_and_start(
        &self,
        session: InboundMediaSession,
        keyframe_rx: mpsc::UnboundedReceiver<u32>,
        shutdown_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> MediaSessionAnswer;
}

/// Default handler preserving pure signaling negotiation for protocol tests / headless peers.
#[derive(Debug, Default)]
pub struct DefaultMediaStreamHandler;

impl MediaStreamHandler for DefaultMediaStreamHandler {
    fn negotiate_and_start(
        &self,
        session: InboundMediaSession,
        _keyframe_rx: mpsc::UnboundedReceiver<u32>,
        _shutdown_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> MediaSessionAnswer {
        let codec = session
            .supported_codecs
            .first()
            .copied()
            .unwrap_or(VideoCodec::H264);
        MediaSessionAnswer {
            accepted: true,
            selected_codec: Some(codec),
            width: session.max_width,
            height: session.max_height,
            target_fps: session.max_fps.min(60),
            error: None,
        }
    }
}

struct MeshState {
    mesh_id: MeshId,
    self_node_id: NodeId,
    device_keys: DeviceKeypair,
    self_bundle: RwLock<CertBundle>,
    config: MeshConfig,
    private_relays: Vec<RelayUrl>,
    revocations: Arc<RwLock<RevocationSet>>,
    key_rotations: RwLock<KeyRotationStore>,
    inbound_policy: RwLock<LocalInboundPolicy>,
    consents: RwLock<Vec<SessionConsentGrant>>,
    verified_peers: RwLock<HashMap<NodeId, VerifiedPeer>>,
    active_conns: RwLock<HashMap<NodeId, Vec<TrackedConn>>>,
    ctrl_senders: RwLock<HashMap<NodeId, mpsc::UnboundedSender<CtrlMessage>>>,
    pending_enrollments: RwLock<PendingEnrollmentStore>,
    rpc_handler: RwLock<Arc<dyn RpcHandler>>,
    input_handler: RwLock<Arc<dyn InputControlHandler>>,
    consent_handler: RwLock<Arc<dyn ConsentHandler>>,
    media_handler: RwLock<Arc<dyn MediaStreamHandler>>,
    memory_lookup: MemoryLookup,
}

impl std::fmt::Debug for MeshState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeshState")
            .field("mesh_id", &self.mesh_id.short_fingerprint())
            .field("self_node_id", &self.self_node_id.short_id())
            .finish_non_exhaustive()
    }
}

impl MeshState {
    fn self_bundle(&self) -> CertBundle {
        self.self_bundle.read().expect("self_bundle lock").clone()
    }

    fn inbound_policy(&self) -> LocalInboundPolicy {
        self.inbound_policy
            .read()
            .expect("inbound_policy lock")
            .clone()
    }

    fn active_consents(&self) -> Vec<SessionConsentGrant> {
        self.consents.read().expect("consents lock").clone()
    }

    fn set_media_stream_active(&self, peer_id: &NodeId, grant_id: Option<[u8; 16]>, active: bool) -> bool {
        let now = now_unix_secs();
        let mut matched = false;
        if let Ok(mut list) = self.consents.write() {
            for grant in list.iter_mut() {
                if &grant.peer_node_id == peer_id
                    && grant.is_active(now)
                    && grant_id.map(|gid| grant.grant_id == gid).unwrap_or(true)
                {
                    grant.media_stream_active = active;
                    if active {
                        grant.touch_activity(now);
                    }
                    matched = true;
                }
            }
        }
        matched
    }

    fn touch_consent_activity(&self, peer_id: &NodeId, grant_id: [u8; 16], now: i64) {
        if let Ok(mut list) = self.consents.write() {
            for grant in list.iter_mut() {
                if &grant.peer_node_id == peer_id && grant.grant_id == grant_id {
                    grant.touch_activity(now);
                }
            }
        }
    }

    fn emit_release_all_keys(&self, peer_id: NodeId, reason: &str) {
        if let Ok(handler) = self.input_handler.read() {
            handler.on_release_all_keys(peer_id, reason);
        }
    }

    fn track_connection(&self, peer_id: NodeId, channel: MeshChannel, conn: Connection, cert_bundle: CertBundle) {
        if let Ok(mut map) = self.active_conns.write() {
            let entry = map.entry(peer_id).or_default();
            entry.retain(|tc| tc.conn.close_reason().is_none());
            entry.push(TrackedConn {
                channel,
                conn,
                cert_bundle,
            });
        }
    }

    fn register_verified_peer(
        &self,
        cert_bundle: CertBundle,
        endpoint_addr: Option<EndpointAddr>,
        advertised_inbound_cap: ScopeSet,
    ) {
        let peer_id = cert_bundle.node_id();
        if let Some(ref addr) = endpoint_addr {
            self.memory_lookup.add_endpoint_info(addr.clone());
        }
        if let Ok(mut peers) = self.verified_peers.write() {
            let prev_cap = peers
                .get(&peer_id)
                .and_then(|p| p.capability_manifest.clone());
            let prev_addr = peers.get(&peer_id).and_then(|p| p.endpoint_addr.clone());
            peers.insert(
                peer_id,
                VerifiedPeer {
                    cert_bundle,
                    endpoint_addr: endpoint_addr.or(prev_addr),
                    advertised_inbound_cap,
                    capability_manifest: prev_cap,
                    last_seen_unix_ms: chrono::Utc::now().timestamp_millis(),
                },
            );
        }
    }

    fn get_verified_peer(&self, peer_id: &NodeId) -> Option<VerifiedPeer> {
        self.verified_peers
            .read()
            .ok()
            .and_then(|m| m.get(peer_id).cloned())
    }

    /// Merges a verified `RevocationBundle`, immediately closes all live QUIC connections for
    /// directly-revoked and cascade-revoked peers (`0x4B10`), clears their consents, and gossips
    /// the revocation to all remaining online peers.
    fn apply_revocation(&self, bundle: RevocationBundle, now_secs: i64) -> MeshResult<bool> {
        let newly_added = {
            let mut rev = self
                .revocations
                .write()
                .map_err(|_| MeshError::ProtocolViolation("revocations lock poisoned".into()))?;
            rev.merge_bundle(bundle.clone(), &self.mesh_id, now_secs)?
        };

        // Always enforce kickout even if revocation was already in set (idempotent safety)
        let kicked_peers = self.enforce_revocation_kickout();

        if newly_added {
            let msg = CtrlMessage::Gossip(GossipFrame::Delta {
                peers: Vec::new(),
                revocations: vec![bundle],
                key_rotations: Vec::new(),
            });
            self.broadcast_ctrl_message(&msg, &kicked_peers);
        }

        Ok(newly_added)
    }

    fn enforce_revocation_kickout(&self) -> Vec<NodeId> {
        let rev_snapshot = match self.revocations.read() {
            Ok(g) => g.clone(),
            Err(_) => return Vec::new(),
        };

        let mut to_kick: Vec<NodeId> = Vec::new();
        if let Ok(peers) = self.verified_peers.read() {
            for (peer_id, peer) in peers.iter() {
                if rev_snapshot.is_cert_bundle_revoked(&peer.cert_bundle) {
                    to_kick.push(*peer_id);
                }
            }
        }
        if let Ok(conns) = self.active_conns.read() {
            for (peer_id, list) in conns.iter() {
                let should_kick = rev_snapshot.is_node_revoked(peer_id)
                    || list
                        .iter()
                        .any(|tc| rev_snapshot.is_cert_bundle_revoked(&tc.cert_bundle));
                if should_kick && !to_kick.contains(peer_id) {
                    to_kick.push(*peer_id);
                }
            }
        }

        if to_kick.is_empty() {
            return to_kick;
        }

        if let Ok(mut conns) = self.active_conns.write() {
            for peer_id in &to_kick {
                if let Some(list) = conns.remove(peer_id) {
                    for tc in list {
                        tracing::info!(
                            peer = %peer_id.short_id(),
                            channel = %tc.channel.alpn_str(),
                            "revocation kickout closing active QUIC connection (0x4B10)"
                        );
                        tc.conn.close(
                            MeshCloseCode::NodeRevoked.as_varint(),
                            MeshCloseCode::NodeRevoked.reason_bytes(),
                        );
                    }
                }
            }
        }

        if let Ok(mut senders) = self.ctrl_senders.write() {
            for peer_id in &to_kick {
                senders.remove(peer_id);
            }
        }

        if let Ok(mut peers) = self.verified_peers.write() {
            for peer_id in &to_kick {
                peers.remove(peer_id);
            }
        }

        if let Ok(mut consents) = self.consents.write() {
            for grant in consents.iter_mut() {
                if to_kick.contains(&grant.peer_node_id) {
                    grant.revoke();
                }
            }
            consents.retain(|g| !to_kick.contains(&g.peer_node_id));
        }

        to_kick
    }

    fn broadcast_ctrl_message(&self, msg: &CtrlMessage, exclude: &[NodeId]) {
        if let Ok(mut senders) = self.ctrl_senders.write() {
            senders.retain(|peer_id, tx| {
                if exclude.contains(peer_id) {
                    return true;
                }
                tx.send(msg.clone()).is_ok()
            });
        }
    }

    fn merge_revocations_and_keys(
        &self,
        revocations: Vec<RevocationBundle>,
        key_rotations: Vec<KeyRotationBundle>,
        now_secs: i64,
    ) -> MeshResult<usize> {
        let mut added_rev = 0usize;
        if !revocations.is_empty() {
            let mut rev = self
                .revocations
                .write()
                .map_err(|_| MeshError::ProtocolViolation("revocations lock poisoned".into()))?;
            let inserted = rev.merge_bundles(revocations, &self.mesh_id, now_secs)?;
            added_rev = inserted.len();
        }
        if added_rev > 0 {
            self.enforce_revocation_kickout();
        }
        if !key_rotations.is_empty() {
            let rev_snap = self
                .revocations
                .read()
                .map_err(|_| MeshError::ProtocolViolation("revocations lock poisoned".into()))?
                .clone();
            let mut kr = self
                .key_rotations
                .write()
                .map_err(|_| MeshError::ProtocolViolation("key_rotations lock poisoned".into()))?;
            for bundle in key_rotations {
                let _ = kr.merge_bundle(bundle, &self.mesh_id, now_secs, &rev_snap)?;
            }
        }
        Ok(added_rev)
    }

    fn verify_active_peer_cert(&self, peer_id: &NodeId, now_secs: i64) -> MeshResult<CertBundle> {
        let peer = self.get_verified_peer(peer_id).ok_or_else(|| {
            MeshError::PeerNotAuthenticated(format!(
                "peer {} has not completed keel/ctrl/1 mutual auth",
                peer_id.short_id()
            ))
        })?;
        let rev = self
            .revocations
            .read()
            .map_err(|_| MeshError::ProtocolViolation("revocations lock poisoned".into()))?;
        peer.cert_bundle
            .verify(&self.mesh_id, peer_id, now_secs, &rev)?;
        Ok(peer.cert_bundle)
    }
}

/// Protocol handler for `keel/ctrl/1`: mutual `CertBundle` handshake, Pre-Auth Delta Sync,
/// enrollment, Gossip, Heartbeat, Capability, and Revocation propagation.
#[derive(Debug, Clone)]
struct CtrlProtocolHandler {
    state: Arc<MeshState>,
}

impl ProtocolHandler for CtrlProtocolHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let state = self.state.clone();
        if let Err(err) = handle_inbound_ctrl(state, conn.clone()).await {
            let code = err.close_code();
            tracing::debug!(
                peer = %NodeId::from(conn.remote_id()).short_id(),
                code = code.as_u32(),
                %err,
                "closing keel/ctrl/1 connection"
            );
            conn.close(code.as_varint(), code.reason_bytes());
        }
        Ok(())
    }
}

/// Protocol handler for `keel/rpc/1`: scope-checked RPC dispatch over live QUIC bi-streams.
#[derive(Debug, Clone)]
struct RpcProtocolHandler {
    state: Arc<MeshState>,
}

impl ProtocolHandler for RpcProtocolHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let peer_id = NodeId::from(conn.remote_id());
        let now = now_unix_secs();
        let peer_cert = match self.state.verify_active_peer_cert(&peer_id, now) {
            Ok(cert) => cert,
            Err(err) => {
                let code = err.close_code();
                conn.close(code.as_varint(), code.reason_bytes());
                return Ok(());
            }
        };
        let policy = self.state.inbound_policy();
        let consents = self.state.active_consents();
        if let Err(err) = authorize_operation(&peer_cert, &policy, &consents, MeshScope::Read, now) {
            let code = err.close_code();
            conn.close(code.as_varint(), code.reason_bytes());
            return Ok(());
        }

        self.state
            .track_connection(peer_id, MeshChannel::Rpc, conn.clone(), peer_cert);

        loop {
            let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                break;
            };
            let state = self.state.clone();
            let conn_clone = conn.clone();
            tokio::spawn(async move {
                let _ = handle_rpc_stream(state, conn_clone, peer_id, &mut send, &mut recv).await;
            });
        }
        Ok(())
    }
}

/// Protocol handler for `keel/tunnel/1`: SSRF-guarded loopback TCP-over-QUIC bidirectional forwarder.
#[derive(Debug, Clone)]
struct TunnelProtocolHandler {
    state: Arc<MeshState>,
}

impl ProtocolHandler for TunnelProtocolHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let peer_id = NodeId::from(conn.remote_id());
        let now = now_unix_secs();
        let peer_cert = match self.state.verify_active_peer_cert(&peer_id, now) {
            Ok(cert) => cert,
            Err(err) => {
                let code = err.close_code();
                conn.close(code.as_varint(), code.reason_bytes());
                return Ok(());
            }
        };
        let policy = self.state.inbound_policy();
        let consents = self.state.active_consents();
        if let Err(err) = authorize_operation(&peer_cert, &policy, &consents, MeshScope::Tunnel, now)
        {
            let code = err.close_code();
            conn.close(code.as_varint(), code.reason_bytes());
            return Ok(());
        }

        self.state
            .track_connection(peer_id, MeshChannel::Tunnel, conn.clone(), peer_cert);

        loop {
            let Ok((send, recv)) = conn.accept_bi().await else {
                break;
            };
            let state = self.state.clone();
            tokio::spawn(async move {
                let policy = state.inbound_policy();
                if let Err(err) = handle_inbound_tcp_tunnel(send, recv, &policy).await {
                    tracing::debug!(peer = %peer_id.short_id(), %err, "tunnel stream ended with error");
                }
            });
        }
        Ok(())
    }
}

/// Protocol handler for `keel/media/1`: forward-compatible remote desktop media control & datagram contract.
#[derive(Debug, Clone)]
struct MediaProtocolHandler {
    state: Arc<MeshState>,
}

impl ProtocolHandler for MediaProtocolHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let peer_id = NodeId::from(conn.remote_id());
        let now = now_unix_secs();
        let peer_cert = match self.state.verify_active_peer_cert(&peer_id, now) {
            Ok(cert) => cert,
            Err(err) => {
                let code = err.close_code();
                conn.close(code.as_varint(), code.reason_bytes());
                return Ok(());
            }
        };
        let policy = self.state.inbound_policy();
        let consents = self.state.active_consents();
        if let Err(err) =
            authorize_operation(&peer_cert, &policy, &consents, MeshScope::DesktopView, now)
        {
            let code = err.close_code();
            conn.close(code.as_varint(), code.reason_bytes());
            return Ok(());
        }

        self.state
            .track_connection(peer_id, MeshChannel::Media, conn.clone(), peer_cert.clone());

        let mut bound_grant_id: Option<[u8; 16]> = None;
        let mut active_shutdown_tx: Option<tokio::sync::oneshot::Sender<()>> = None;
        let mut active_kf_tx: Option<mpsc::UnboundedSender<u32>> = None;

        if let Ok((mut send, mut recv)) = conn.accept_bi().await {
            let _ = send.set_priority(100);
            while let Ok((_, frame)) =
                read_postcard_frame::<_, MediaControlFrame>(&mut recv, MAX_MEDIA_CTRL_FRAME_BYTES)
                    .await
            {
                match frame {
                    MediaControlFrame::Offer {
                        grant_id,
                        session_id,
                        supported_codecs,
                        max_width,
                        max_height,
                        max_fps,
                        ..
                    } => {
                        if let Some(prev_stop) = active_shutdown_tx.take() {
                            let _ = prev_stop.send(());
                        }
                        active_kf_tx = None;

                        let activated = self
                            .state
                            .set_media_stream_active(&peer_id, Some(grant_id), true);
                        let answer = if activated {
                            bound_grant_id = Some(grant_id);
                            let (kf_tx, kf_rx) = mpsc::unbounded_channel();
                            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
                            let handler = self
                                .state
                                .media_handler
                                .read()
                                .expect("media_handler lock")
                                .clone();
                            let negotiated = handler.negotiate_and_start(
                                InboundMediaSession {
                                    caller: peer_cert.clone(),
                                    conn: conn.clone(),
                                    grant_id,
                                    session_id,
                                    supported_codecs,
                                    max_width,
                                    max_height,
                                    max_fps,
                                },
                                kf_rx,
                                stop_rx,
                            );
                            if negotiated.accepted {
                                active_shutdown_tx = Some(stop_tx);
                                active_kf_tx = Some(kf_tx);
                            } else {
                                self.state
                                    .set_media_stream_active(&peer_id, Some(grant_id), false);
                            }
                            MediaControlFrame::Answer {
                                session_id,
                                accepted: negotiated.accepted,
                                selected_codec: negotiated.selected_codec,
                                width: negotiated.width,
                                height: negotiated.height,
                                target_fps: negotiated.target_fps,
                                error: negotiated.error,
                            }
                        } else {
                            MediaControlFrame::Answer {
                                session_id,
                                accepted: false,
                                selected_codec: None,
                                width: 0,
                                height: 0,
                                target_fps: 0,
                                error: Some("grant_id invalid or not active for peer".to_string()),
                            }
                        };
                        if write_postcard_frame(
                            &mut send,
                            frame_types::MEDIA_CONTROL,
                            &answer,
                            frame_flags::PRIORITY_URGENT,
                            MAX_MEDIA_CTRL_FRAME_BYTES,
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                        if !activated {
                            conn.close(
                                MeshCloseCode::ConsentRequired.as_varint(),
                                MeshCloseCode::ConsentRequired.reason_bytes(),
                            );
                            break;
                        }
                    }
                    MediaControlFrame::KeyframeRequest {
                        last_decoded_frame_id,
                        ..
                    } => {
                        if let Some(ref kf_tx) = active_kf_tx {
                            let _ = kf_tx.send(last_decoded_frame_id);
                        }
                    }
                    MediaControlFrame::SessionClose { .. } => {
                        if let Some(stop_tx) = active_shutdown_tx.take() {
                            let _ = stop_tx.send(());
                        }
                        conn.close(
                            MeshCloseCode::NormalClose.as_varint(),
                            MeshCloseCode::NormalClose.reason_bytes(),
                        );
                        break;
                    }
                    _ => {}
                }
            }
        }

        if let Some(stop_tx) = active_shutdown_tx.take() {
            let _ = stop_tx.send(());
        }
        // Media channel ended -> immediately tear down media_stream_active & release all held keys
        self.state
            .set_media_stream_active(&peer_id, bound_grant_id, false);
        self.state
            .emit_release_all_keys(peer_id, "media_stream_closed");
        Ok(())
    }
}

async fn handle_inbound_ctrl(state: Arc<MeshState>, conn: Connection) -> MeshResult<()> {
    let remote_peer_id = NodeId::from(conn.remote_id());
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|e| MeshError::Transport(format!("accept_bi ctrl failed: {e}")))?;
    let _ = send.set_priority(100);

    let (hdr, first): (_, CtrlAuthFrame) =
        read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
    if hdr.frame_type != frame_types::CTRL_AUTH {
        return Err(MeshError::ProtocolViolation(
            "first ctrl frame must be CTRL_AUTH".to_string(),
        ));
    }

    match first {
        CtrlAuthFrame::EnrollRequest(req) => {
            handle_inbound_enroll(state, conn, remote_peer_id, req, &mut send, &mut recv).await
        }
        CtrlAuthFrame::AuthHello {
            cert_bundle: peer_cert,
            rev_epoch: _,
            rev_digest: peer_rev_digest,
            key_rot_digest: peer_key_rot_digest,
            nonce: _,
        } => {
            let now = now_unix_secs();
            let (local_rev_epoch, local_rev_digest, local_key_rot_digest) = {
                let rev = state
                    .revocations
                    .read()
                    .map_err(|_| MeshError::ProtocolViolation("revocations lock poisoned".into()))?;
                let kr = state
                    .key_rotations
                    .read()
                    .map_err(|_| MeshError::ProtocolViolation("key_rotations lock poisoned".into()))?;
                (rev.effective_epoch(), rev.digest(), kr.digest())
            };

            let self_hello = CtrlAuthFrame::AuthHello {
                cert_bundle: state.self_bundle(),
                rev_epoch: local_rev_epoch,
                rev_digest: local_rev_digest,
                key_rot_digest: local_key_rot_digest,
                nonce: csprng_bytes::<32>(),
            };
            write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &self_hello,
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await?;

            // Pre-Auth Delta Sync whenever digests differ
            if peer_rev_digest != local_rev_digest || peer_key_rot_digest != local_key_rot_digest {
                let (_, delta_req): (_, CtrlAuthFrame) =
                    read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
                let (peer_known_rev, peer_known_kr) = match delta_req {
                    CtrlAuthFrame::RevocationAndKeyDeltaRequest {
                        known_rev_hashes,
                        known_key_rot_hashes,
                    } => (known_rev_hashes, known_key_rot_hashes),
                    _ => {
                        return Err(MeshError::ProtocolViolation(
                            "expected RevocationAndKeyDeltaRequest".to_string(),
                        ))
                    }
                };
                let (missing_rev, missing_kr, my_rev_hashes, my_kr_hashes) = {
                    let rev = state.revocations.read().expect("revocations lock");
                    let kr = state.key_rotations.read().expect("key_rotations lock");
                    (
                        rev.missing_for_peer(&peer_known_rev),
                        kr.missing_for_peer(&peer_known_kr),
                        rev.all_hashes(),
                        kr.all_hashes(),
                    )
                };
                let resp = CtrlAuthFrame::RevocationAndKeyDeltaResponse {
                    revocations: missing_rev,
                    key_rotations: missing_kr,
                    responder_known_rev_hashes: my_rev_hashes,
                    responder_known_key_rot_hashes: my_kr_hashes,
                };
                write_postcard_frame(
                    &mut send,
                    frame_types::CTRL_AUTH,
                    &resp,
                    frame_flags::PRIORITY_URGENT,
                    MAX_CTRL_FRAME_BYTES,
                )
                .await?;

                let (_, delta_push): (_, CtrlAuthFrame) =
                    read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
                match delta_push {
                    CtrlAuthFrame::RevocationAndKeyDeltaPush {
                        revocations,
                        key_rotations,
                    } => {
                        state.merge_revocations_and_keys(revocations, key_rotations, now)?;
                    }
                    _ => {
                        return Err(MeshError::ProtocolViolation(
                            "expected RevocationAndKeyDeltaPush".to_string(),
                        ))
                    }
                }
            }

            // Offline deterministic CertBundle verification against merged revocations!
            let verify_res = {
                let rev = state.revocations.read().expect("revocations lock");
                peer_cert.verify(&state.mesh_id, &remote_peer_id, now, &rev)
            };
            if let Err(err) = verify_res {
                let reject = CtrlAuthFrame::AuthReject {
                    code: err.close_code().as_u32(),
                    reason: err.to_string(),
                };
                let _ = write_postcard_frame(
                    &mut send,
                    frame_types::CTRL_AUTH,
                    &reject,
                    frame_flags::PRIORITY_URGENT,
                    MAX_CTRL_FRAME_BYTES,
                )
                .await;
                tokio::time::sleep(Duration::from_millis(10)).await;
                return Err(err);
            }

            // Read initiator's AuthOk (or AuthReject)
            let (_, peer_verdict): (_, CtrlAuthFrame) =
                read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
            let peer_inbound_cap = match peer_verdict {
                CtrlAuthFrame::AuthOk {
                    advertised_inbound_cap,
                    ..
                } => advertised_inbound_cap,
                CtrlAuthFrame::AuthReject { code, reason } => {
                    return Err(error_from_reject(code, reason));
                }
                _ => {
                    return Err(MeshError::ProtocolViolation(
                        "expected AuthOk or AuthReject".to_string(),
                    ))
                }
            };

            let policy = state.inbound_policy();
            let advertised = policy.allowed_scopes_for_peer(&remote_peer_id, peer_cert.role());
            let current_rev_epoch = state
                .revocations
                .read()
                .expect("revocations lock")
                .effective_epoch();
            let ok_frame = CtrlAuthFrame::AuthOk {
                advertised_inbound_cap: advertised,
                current_rev_epoch,
            };
            write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &ok_frame,
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await?;

            // Extract direct remote address hint from connection if available
            let remote_addr_hint = conn.paths().iter().next().map(|p| {
                EndpointAddr::from_parts(conn.remote_id(), [p.remote_addr().clone()])
            });

            state.register_verified_peer(peer_cert.clone(), remote_addr_hint, peer_inbound_cap);
            state.track_connection(remote_peer_id, MeshChannel::Ctrl, conn.clone(), peer_cert);

            let (tx, rx) = mpsc::unbounded_channel::<CtrlMessage>();
            if let Ok(mut senders) = state.ctrl_senders.write() {
                senders.insert(remote_peer_id, tx.clone());
            }
            run_ctrl_session_loop(state, remote_peer_id, conn, send, recv, tx, rx).await;
            Ok(())
        }
        _ => Err(MeshError::ProtocolViolation(
            "expected AuthHello or EnrollRequest as first ctrl frame".to_string(),
        )),
    }
}

fn accept_enroll_request_inner(
    state: &MeshState,
    remote_peer_id: NodeId,
    req: EnrollRequest,
) -> MeshResult<(EnrollResponse, CertBundle)> {
    let now = now_unix_secs();
    req.verify_csr(&remote_peer_id)?;
    let entry = {
        let mut store = state
            .pending_enrollments
            .write()
            .map_err(|_| MeshError::ProtocolViolation("enroll store poisoned".into()))?;
        store.verify_and_consume(&req.token, now)?
    };
    let granted_scopes = req.requested_scopes.intersection(entry.max_scopes);
    let admin_bundle = state.self_bundle();
    let rev_epoch = state
        .revocations
        .read()
        .expect("revocations lock")
        .effective_epoch();
    let issued_bundle = CertBundle::issue_by_admin(
        &admin_bundle,
        &state.device_keys.signing_key(),
        remote_peer_id,
        req.enc_pubkey,
        entry.intended_role,
        req.platform,
        req.display_name,
        granted_scopes,
        now,
        entry.intended_role.default_cert_ttl_secs(),
        rev_epoch,
        CertConstraints::default(),
    )?;

    // Immediately record the newly enrolled peer so Admin UI / peer sync sees it
    // right after `keel-server enroll` (QUIC or pure-SSH) completes.
    if let Ok(mut peers) = state.verified_peers.write() {
        peers.insert(
            remote_peer_id,
            VerifiedPeer {
                cert_bundle: issued_bundle.clone(),
                endpoint_addr: None,
                advertised_inbound_cap: issued_bundle.scopes(),
                capability_manifest: None,
                last_seen_unix_ms: now_unix_secs().saturating_mul(1000),
            },
        );
    }

    let revocations = state.revocations.read().expect("rev lock").all_bundles();
    let key_rotations = state.key_rotations.read().expect("kr lock").all_bundles();
    let peer_hints: Vec<EndpointAddr> = state
        .verified_peers
        .read()
        .expect("peers lock")
        .values()
        .filter_map(|p| p.endpoint_addr.clone())
        .collect();

    let resp = EnrollResponse {
        ok: true,
        cert_bundle: Some(issued_bundle.clone()),
        revocations,
        key_rotations,
        peer_hints,
        error: None,
    };
    Ok((resp, issued_bundle))
}

async fn handle_inbound_enroll(
    state: Arc<MeshState>,
    conn: Connection,
    remote_peer_id: NodeId,
    req: EnrollRequest,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> MeshResult<()> {
    match accept_enroll_request_inner(&state, remote_peer_id, req) {
        Ok((enroll_resp, _issued_bundle)) => {
            let resp = CtrlAuthFrame::EnrollResponse(enroll_resp);
            write_postcard_frame(
                send,
                frame_types::CTRL_AUTH,
                &resp,
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await?;

            // Await optional EnrollAck
            let _ = tokio::time::timeout(
                Duration::from_secs(5),
                read_postcard_frame::<_, CtrlAuthFrame>(recv, MAX_CTRL_FRAME_BYTES),
            )
            .await;
            conn.close(
                MeshCloseCode::NormalClose.as_varint(),
                MeshCloseCode::NormalClose.reason_bytes(),
            );
            Ok(())
        }
        Err(err) => {
            let resp = CtrlAuthFrame::EnrollResponse(EnrollResponse {
                ok: false,
                cert_bundle: None,
                revocations: Vec::new(),
                key_rotations: Vec::new(),
                peer_hints: Vec::new(),
                error: Some(err.to_string()),
            });
            let _ = write_postcard_frame(
                send,
                frame_types::CTRL_AUTH,
                &resp,
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await;
            tokio::time::sleep(Duration::from_millis(10)).await;
            Err(MeshError::EnrollRejected(err.to_string()))
        }
    }
}

async fn run_ctrl_session_loop(
    state: Arc<MeshState>,
    peer_id: NodeId,
    conn: Connection,
    mut send: SendStream,
    mut recv: RecvStream,
    tx: mpsc::UnboundedSender<CtrlMessage>,
    mut rx: mpsc::UnboundedReceiver<CtrlMessage>,
) {

    let send_task = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            let frame_type = match &msg {
                CtrlMessage::Heartbeat(_) => frame_types::CTRL_HEARTBEAT,
                CtrlMessage::Gossip(_) => frame_types::CTRL_GOSSIP,
                CtrlMessage::Capability(_) => frame_types::CTRL_CAPABILITY,
                CtrlMessage::Consent(_) => frame_types::CTRL_CONSENT,
                CtrlMessage::CertRenewRequest(_) | CtrlMessage::CertRenewResponse(_) => {
                    frame_types::CTRL_AUTH
                }
            };
            if write_postcard_frame(
                &mut send,
                frame_type,
                &msg,
                frame_flags::NONE,
                MAX_CTRL_FRAME_BYTES,
            )
            .await
            .is_err()
            {
                break;
            }
        }
    });

    while let Ok((_, msg)) =
        read_postcard_frame::<_, CtrlMessage>(&mut recv, MAX_CTRL_FRAME_BYTES).await
    {
        match msg {
            CtrlMessage::Heartbeat(HeartbeatFrame::Ping {
                seq, sent_mono_us, ..
            }) => {
                let pong = CtrlMessage::Heartbeat(HeartbeatFrame::Pong {
                    seq,
                    echo_mono_us: sent_mono_us,
                    peer_unix_ms: chrono::Utc::now().timestamp_millis(),
                    cpu_load_permille: 0,
                });
                let _ = tx.send(pong);
            }
            CtrlMessage::Heartbeat(HeartbeatFrame::Pong { .. }) => {
                if let Ok(mut peers) = state.verified_peers.write() {
                    if let Some(p) = peers.get_mut(&peer_id) {
                        p.last_seen_unix_ms = chrono::Utc::now().timestamp_millis();
                    }
                }
            }
            CtrlMessage::Gossip(GossipFrame::Delta {
                peers: gossip_peers,
                revocations,
                key_rotations,
            }) => {
                for rec in gossip_peers {
                    if rec.verify().is_ok() {
                        state.memory_lookup.add_endpoint_info(rec.payload.endpoint_addr);
                    }
                }
                let now = now_unix_secs();
                for rev_bundle in revocations {
                    let _ = state.apply_revocation(rev_bundle, now);
                }
                if !key_rotations.is_empty() {
                    let _ = state.merge_revocations_and_keys(Vec::new(), key_rotations, now);
                }
            }
            CtrlMessage::Gossip(GossipFrame::Digest { .. }) => {}
            CtrlMessage::Capability(CapabilityFrame::Manifest(manifest)) => {
                if manifest.node_id == peer_id {
                    if let Ok(mut peers) = state.verified_peers.write() {
                        if let Some(p) = peers.get_mut(&peer_id) {
                            p.capability_manifest = Some(manifest);
                            p.last_seen_unix_ms = chrono::Utc::now().timestamp_millis();
                        }
                    }
                }
            }
            CtrlMessage::CertRenewRequest(renew_req) => {
                let now = now_unix_secs();
                let resp = (|| -> MeshResult<CertBundle> {
                    renew_req.verify_pop()?;
                    let rev = state.revocations.read().expect("rev lock");
                    renew_req
                        .current_bundle
                        .verify(&state.mesh_id, &peer_id, now, &rev)?;
                    let self_bundle = state.self_bundle();
                    CertBundle::issue_by_admin(
                        &self_bundle,
                        &state.device_keys.signing_key(),
                        peer_id,
                        renew_req.current_bundle.enc_pubkey(),
                        renew_req.current_bundle.role(),
                        renew_req.current_bundle.leaf.payload.platform,
                        renew_req.current_bundle.display_name(),
                        renew_req.current_bundle.scopes(),
                        now,
                        renew_req.current_bundle.role().default_cert_ttl_secs(),
                        rev.effective_epoch(),
                        renew_req.current_bundle.leaf.payload.constraints.clone(),
                    )
                })();
                let frame = match resp {
                    Ok(bundle) => CtrlMessage::CertRenewResponse(CertRenewResponse {
                        ok: true,
                        renewed_bundle: Some(bundle),
                        error: None,
                    }),
                    Err(e) => CtrlMessage::CertRenewResponse(CertRenewResponse {
                        ok: false,
                        renewed_bundle: None,
                        error: Some(e.to_string()),
                    }),
                };
                let _ = tx.send(frame);
            }
            CtrlMessage::Consent(consent_frame) => {
                let now = now_unix_secs();
                match &consent_frame {
                    CtrlConsentFrame::RequestConsent { requested_scopes, .. } => {
                        // GuardMode blocks approving or escalating consent while under active remote control
                        let consents = state.active_consents();
                        if let Err(err) = RemoteControlledGuardMode::check_local_action(
                            SensitiveLocalAction::ApproveNewConsent,
                            &consents,
                            now,
                        ) {
                            let _ = tx.send(CtrlMessage::Consent(CtrlConsentFrame::ConsentDecision {
                                approved: false,
                                grant_id: None,
                                granted_scopes: ScopeSet::EMPTY,
                                expires_at: None,
                                deny_reason: Some(err.to_string()),
                            }));
                            continue;
                        }
                        if let Ok(peer_cert) = state.verify_active_peer_cert(&peer_id, now) {
                            let policy = state.inbound_policy();
                            let allowed = policy
                                .allowed_scopes_for_peer(&peer_id, peer_cert.role())
                                .intersection(peer_cert.role().max_allowed_scopes());
                            if !requested_scopes.is_subset_of(allowed) {
                                let _ = tx.send(CtrlMessage::Consent(
                                    CtrlConsentFrame::ConsentDecision {
                                        approved: false,
                                        grant_id: None,
                                        granted_scopes: ScopeSet::EMPTY,
                                        expires_at: None,
                                        deny_reason: Some(format!(
                                            "POLICY_DISABLED: 对方设备未开启允许远端观摩/控制桌面（或角色不允许 {requested_scopes}）",
                                        )),
                                    },
                                ));
                                continue;
                            }
                            if let Ok(handler) = state.consent_handler.read() {
                                handler.on_consent_frame(&peer_cert, &consent_frame);
                            }
                        }
                    }
                    CtrlConsentFrame::DowngradeConsent { grant_id } => {
                        if let Ok(mut list) = state.consents.write() {
                            for g in list.iter_mut() {
                                if g.peer_node_id == peer_id && &g.grant_id == grant_id {
                                    g.downgrade_to_view_only();
                                }
                            }
                        }
                        state.emit_release_all_keys(peer_id, "consent_downgraded");
                        if let Ok(peer_cert) = state.verify_active_peer_cert(&peer_id, now) {
                            if let Ok(handler) = state.consent_handler.read() {
                                handler.on_consent_frame(&peer_cert, &consent_frame);
                            }
                        }
                    }
                    CtrlConsentFrame::RevokeConsent { grant_id, reason } => {
                        if let Ok(mut list) = state.consents.write() {
                            for g in list.iter_mut() {
                                if g.peer_node_id == peer_id && &g.grant_id == grant_id {
                                    g.revoke();
                                }
                            }
                        }
                        if let Ok(mut conns) = state.active_conns.write() {
                            if let Some(list) = conns.get_mut(&peer_id) {
                                list.retain(|tc| {
                                    if tc.channel == MeshChannel::Media {
                                        tc.conn.close(
                                            MeshCloseCode::ConsentRevoked.as_varint(),
                                            MeshCloseCode::ConsentRevoked.reason_bytes(),
                                        );
                                        false
                                    } else {
                                        true
                                    }
                                });
                            }
                        }
                        state.emit_release_all_keys(peer_id, reason);
                        if let Ok(peer_cert) = state.verify_active_peer_cert(&peer_id, now) {
                            if let Ok(handler) = state.consent_handler.read() {
                                handler.on_consent_frame(&peer_cert, &consent_frame);
                            }
                        }
                    }
                    CtrlConsentFrame::ConsentDecision { .. } | CtrlConsentFrame::RenewConsent { .. } => {
                        if let Ok(peer_cert) = state.verify_active_peer_cert(&peer_id, now) {
                            if let Ok(handler) = state.consent_handler.read() {
                                handler.on_consent_frame(&peer_cert, &consent_frame);
                            }
                        }
                    }
                }
            }
            CtrlMessage::CertRenewResponse(_) => {}
        }
    }

    send_task.abort();
    if let Ok(mut senders) = state.ctrl_senders.write() {
        senders.remove(&peer_id);
    }
    let _ = conn.close_reason();
}

async fn handle_rpc_stream(
    state: Arc<MeshState>,
    conn: Connection,
    peer_id: NodeId,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> MeshResult<()> {
    let first = read_frame(recv, MAX_RPC_FRAME_BYTES).await?;
    if first.header.frame_type == frame_types::RPC_INPUT_CONTROL {
        return handle_input_control_stream(state, conn, peer_id, first.payload, recv).await;
    }
    if first.header.frame_type != frame_types::RPC_FRAME
        || first.header.codec != FrameCodec::JsonUtf8
    {
        return Err(MeshError::ProtocolViolation(
            "expected JsonUtf8 RPC_FRAME or Postcard RPC_INPUT_CONTROL".to_string(),
        ));
    }
    let frame: RpcFrame = serde_json::from_slice(&first.payload)
        .map_err(|e| MeshError::Serialization(format!("json decode RpcFrame: {e}")))?;

    let (request_id, method, params, expect_stream) = match frame {
        RpcFrame::Request {
            request_id,
            method,
            params,
            expect_stream,
            ..
        } => (request_id, method, params, expect_stream),
        _ => {
            return Err(MeshError::ProtocolViolation(
                "expected RpcFrame::Request".to_string(),
            ))
        }
    };

    let now = now_unix_secs();
    let peer_cert = match state.verify_active_peer_cert(&peer_id, now) {
        Ok(cert) => cert,
        Err(err) => {
            conn.close(err.close_code().as_varint(), err.close_code().reason_bytes());
            return Err(err);
        }
    };

    let req_scope = required_scope_for_method(&method);
    let policy = state.inbound_policy();
    let consents = state.active_consents();
    let response = match authorize_operation(&peer_cert, &policy, &consents, req_scope, now) {
        Ok(_) => {
            let handler = state.rpc_handler.read().expect("rpc_handler lock").clone();
            let call_res = if expect_stream {
                let (tx, mut rx) = tokio::sync::mpsc::channel(128);
                let stream_sender = crate::rpc::RpcStreamSender::new(tx);
                let handler_fut =
                    handler.handle_stream_request(&peer_cert, &method, params, stream_sender);
                tokio::pin!(handler_fut);
                let mut seq = 0u64;
                let mut rx_open = true;
                let res = loop {
                    tokio::select! {
                        biased;
                        maybe_chunk = rx.recv(), if rx_open => {
                            match maybe_chunk {
                                Some((channel, data)) => {
                                    seq += 1;
                                    let chunk = RpcFrame::StreamChunk {
                                        request_id,
                                        seq,
                                        channel,
                                        data,
                                    };
                                    write_json_frame(
                                        send,
                                        frame_types::RPC_FRAME,
                                        &chunk,
                                        frame_flags::NONE,
                                        MAX_RPC_FRAME_BYTES,
                                    )
                                    .await?;
                                }
                                None => {
                                    rx_open = false;
                                }
                            }
                        }
                        res = &mut handler_fut => {
                            break res;
                        }
                    }
                };
                rx.close();
                while let Some((channel, data)) = rx.recv().await {
                    seq += 1;
                    let chunk = RpcFrame::StreamChunk {
                        request_id,
                        seq,
                        channel,
                        data,
                    };
                    write_json_frame(
                        send,
                        frame_types::RPC_FRAME,
                        &chunk,
                        frame_flags::NONE,
                        MAX_RPC_FRAME_BYTES,
                    )
                    .await?;
                }
                res
            } else {
                handler.handle_request(&peer_cert, &method, params).await
            };
            match call_res {
                Ok(result) => RpcFrame::Response {
                    request_id,
                    ok: true,
                    result: Some(result),
                    error: None,
                },
                Err(err) => RpcFrame::Response {
                    request_id,
                    ok: false,
                    result: None,
                    error: Some(RpcWireError {
                        code: format!("{:?}", err.close_code()),
                        message: err.to_string(),
                    }),
                },
            }
        }
        Err(err) => RpcFrame::Response {
            request_id,
            ok: false,
            result: None,
            error: Some(RpcWireError {
                code: format!("{:?}", err.close_code()),
                message: err.to_string(),
            }),
        },
    };

    write_json_frame(
        send,
        frame_types::RPC_FRAME,
        &response,
        frame_flags::END_OF_MESSAGE,
        MAX_RPC_FRAME_BYTES,
    )
    .await?;
    let _ = send.finish();
    Ok(())
}

/// Persistent high-priority (`PRI +100`) `keel/rpc/1` remote desktop input stream (`0x0220`).
/// Enforces:
/// 1. 3-layer zero-trust `DesktopControl` authorization (`Cert ∩ LocalInboundPolicy ∩ ActiveSessionConsent`),
/// 2. Input-to-media strong binding (`grant.media_stream_active == true`, zero blind input injection),
/// 3. Exact `grant_id` match & strictly increasing `input_seq`,
/// 4. Clipboard payload cap (`<= 1 MiB`) & `grant.allow_clipboard` check,
/// 5. Guaranteed `ReleaseAllKeys` dispatch whenever the stream ends or consent is revoked.
async fn handle_input_control_stream(
    state: Arc<MeshState>,
    conn: Connection,
    peer_id: NodeId,
    first_payload: Vec<u8>,
    recv: &mut RecvStream,
) -> MeshResult<()> {
    let mut last_seq: Option<u32> = None;
    let mut current_payload = Some(first_payload);

    let result: MeshResult<()> = async {
        loop {
            let raw = match current_payload.take() {
                Some(p) => p,
                None => match read_frame(recv, MAX_RPC_FRAME_BYTES).await {
                    Ok(frame) => {
                        if frame.header.frame_type != frame_types::RPC_INPUT_CONTROL
                            || frame.header.codec != FrameCodec::Postcard
                        {
                            return Err(MeshError::ProtocolViolation(
                                "expected Postcard RPC_INPUT_CONTROL".to_string(),
                            ));
                        }
                        frame.payload
                    }
                    Err(MeshError::Io(_)) => break, // clean FIN / EOF
                    Err(e) => return Err(e),
                },
            };

            let envelope: InputControlEnvelope = postcard::from_bytes(&raw)
                .map_err(|e| MeshError::Serialization(format!("decode InputControlEnvelope: {e}")))?;

            let now = now_unix_secs();
            let peer_cert = match state.verify_active_peer_cert(&peer_id, now) {
                Ok(cert) => cert,
                Err(err) => {
                    conn.close(err.close_code().as_varint(), err.close_code().reason_bytes());
                    return Err(err);
                }
            };

            let policy = state.inbound_policy();
            let consents = state.active_consents();

            // ReleaseAllKeys is always safe to execute to avoid stuck modifiers even during teardown.
            if matches!(envelope.event, InputControlEvent::ReleaseAllKeys) {
                state.emit_release_all_keys(peer_id, "peer_release_all_keys");
                continue;
            }

            authorize_operation(&peer_cert, &policy, &consents, MeshScope::DesktopControl, now)?;

            let matching_grant = consents
                .iter()
                .find(|g| {
                    g.peer_node_id == peer_id
                        && g.grant_id == envelope.grant_id
                        && g.is_active(now)
                        && g.media_stream_active
                        && g.granted_scopes.contains(MeshScope::DesktopControl)
                })
                .ok_or_else(|| {
                    MeshError::ConsentRevoked(
                        "input envelope grant_id does not match an active media-bound DesktopControl grant"
                            .to_string(),
                    )
                })?;

            if let Some(prev) = last_seq {
                if envelope.input_seq <= prev {
                    continue; // Drop replayed or out-of-order input events
                }
            }
            last_seq = Some(envelope.input_seq);

            if let InputControlEvent::ClipboardSync { ref payload, .. } = envelope.event {
                if !matching_grant.allow_clipboard {
                    return Err(MeshError::ScopeForbidden(
                        "clipboard sync not permitted by active SessionConsentGrant".to_string(),
                    ));
                }
                if payload.len() > MAX_CLIPBOARD_SYNC_BYTES {
                    return Err(MeshError::FrameTooLarge {
                        size: payload.len(),
                        limit: MAX_CLIPBOARD_SYNC_BYTES,
                    });
                }
            }

            state.touch_consent_activity(&peer_id, envelope.grant_id, now);
            if let Ok(handler) = state.input_handler.read() {
                handler.on_input_event(&peer_cert, &envelope);
            }
        }
        Ok(())
    }
    .await;

    // Guarantee modifier keys are released on stream close, error, or consent revocation
    state.emit_release_all_keys(
        peer_id,
        if result.is_ok() {
            "input_stream_closed"
        } else {
            "input_stream_rejected"
        },
    );
    result
}

fn error_from_reject(code: u32, reason: String) -> MeshError {
    match MeshCloseCode::from_u32(code) {
        Some(MeshCloseCode::NodeRevoked) => MeshError::NodeRevoked(reason),
        Some(MeshCloseCode::CertExpired) => MeshError::CertExpired {
            expires_at: 0,
            now: now_unix_secs(),
        },
        Some(MeshCloseCode::MeshIdMismatch) => MeshError::MeshIdMismatch,
        Some(MeshCloseCode::ScopeForbidden) => MeshError::ScopeForbidden(reason),
        Some(MeshCloseCode::ConsentRequired) => MeshError::ConsentRequired(reason),
        Some(MeshCloseCode::ConsentRevoked) => MeshError::ConsentRevoked(reason),
        Some(MeshCloseCode::EnrollRejected) => MeshError::EnrollRejected(reason),
        _ => MeshError::CertInvalid(reason),
    }
}

/// Symmetric L3 Personal Mesh Node wrapping a single `iroh::Endpoint` + `Router`
/// serving all 4 ALPN channels (`ctrl`, `rpc`, `tunnel`, `media`).
pub struct MeshNode {
    router: Router,
    state: Arc<MeshState>,
}

impl std::fmt::Debug for MeshNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeshNode")
            .field("mesh_id", &self.state.mesh_id.short_fingerprint())
            .field("node_id", &self.state.self_node_id.short_id())
            .finish()
    }
}

impl MeshNode {
    /// Starts a symmetric `MeshNode` with a single `iroh::Endpoint` and 4-channel `Router`.
    pub async fn start(
        device_keys: DeviceKeypair,
        self_bundle: CertBundle,
        config: MeshConfig,
    ) -> MeshResult<Self> {
        let now = now_unix_secs();
        let mesh_id = self_bundle.mesh_id();
        let self_node_id = device_keys.node_id();
        let empty_rev = RevocationSet::new();
        // Verify own certificate (including role privilege ceiling) before opening network sockets
        self_bundle.verify(&mesh_id, &self_node_id, now, &empty_rev)?;

        let private_relays = config.private_relay_urls()?;
        let relay_mode = config.build_relay_mode()?;
        let memory_lookup = MemoryLookup::new();
        let revocations = Arc::new(RwLock::new(RevocationSet::new()));

        let hooks = MeshEndpointHooks {
            privacy_mode: config.privacy_mode,
            private_relays: private_relays.clone(),
            revocations: revocations.clone(),
        };

        let transport_cfg = QuicTransportConfig::builder()
            .keep_alive_interval(Duration::from_secs(config.heartbeat_interval_secs.max(5)))
            .datagram_receive_buffer_size(Some(2 * 1024 * 1024))
            .datagram_send_buffer_size(1024 * 1024)
            .build();

        let secret_copy = {
            let raw = zeroize::Zeroizing::new(device_keys.transport_key.to_bytes());
            iroh::SecretKey::from_bytes(&raw)
        };

        let mut builder = match config.privacy_mode {
            PrivacyMode::LanOnly | PrivacyMode::DirectOrPrivateRelayOnly => {
                Endpoint::builder(presets::Minimal)
            }
            PrivacyMode::Auto | PrivacyMode::PreferPrivateRelay => Endpoint::builder(presets::N0),
        };
        if config.privacy_mode != PrivacyMode::LanOnly {
            if let Some(proxy_url) = parse_http_proxy_url(config.proxy_url.as_deref()) {
                builder = builder.proxy_url(proxy_url);
            }
        }

        let endpoint = builder
            .relay_mode(relay_mode)
            .secret_key(secret_copy)
            .transport_config(transport_cfg)
            .address_lookup(memory_lookup.clone())
            .hooks(hooks)
            .bind()
            .await
            .map_err(|e| MeshError::Transport(format!("failed to bind iroh endpoint: {e}")))?;

        let inbound_policy = config.inbound_policy.clone();
        let state = Arc::new(MeshState {
            mesh_id,
            self_node_id,
            device_keys,
            self_bundle: RwLock::new(self_bundle),
            config,
            private_relays,
            revocations,
            key_rotations: RwLock::new(KeyRotationStore::new()),
            inbound_policy: RwLock::new(inbound_policy),
            consents: RwLock::new(Vec::new()),
            verified_peers: RwLock::new(HashMap::new()),
            active_conns: RwLock::new(HashMap::new()),
            ctrl_senders: RwLock::new(HashMap::new()),
            pending_enrollments: RwLock::new(PendingEnrollmentStore::new()),
            rpc_handler: RwLock::new(Arc::new(DefaultRpcHandler)),
            input_handler: RwLock::new(Arc::new(NoopInputControlHandler)),
            consent_handler: RwLock::new(Arc::new(NoopConsentHandler)),
            media_handler: RwLock::new(Arc::new(DefaultMediaStreamHandler)),
            memory_lookup,
        });

        let router = Router::builder(endpoint)
            .accept(
                ALPN_CTRL_V1,
                CtrlProtocolHandler {
                    state: state.clone(),
                },
            )
            .accept(
                ALPN_RPC_V1,
                RpcProtocolHandler {
                    state: state.clone(),
                },
            )
            .accept(
                ALPN_TUNNEL_V1,
                TunnelProtocolHandler {
                    state: state.clone(),
                },
            )
            .accept(
                ALPN_MEDIA_V1,
                MediaProtocolHandler {
                    state: state.clone(),
                },
            )
            .spawn();

        Ok(Self { router, state })
    }

    pub fn mesh_id(&self) -> MeshId {
        self.state.mesh_id
    }

    pub fn node_id(&self) -> NodeId {
        self.state.self_node_id
    }

    pub fn self_bundle(&self) -> CertBundle {
        self.state.self_bundle()
    }

    pub fn endpoint(&self) -> &Endpoint {
        self.router.endpoint()
    }

    /// Waits briefly (up to `timeout`) for the iroh endpoint to finish connecting to a home relay
    /// when `privacy_mode` allows relays. Returns immediately if already connected or in `LanOnly`.
    pub async fn wait_relay_ready(&self, timeout: Duration) {
        let relay_enabled = match self.state.config.privacy_mode {
            PrivacyMode::LanOnly => false,
            PrivacyMode::DirectOrPrivateRelayOnly => !self.state.private_relays.is_empty(),
            PrivacyMode::Auto | PrivacyMode::PreferPrivateRelay => true,
        };
        if !relay_enabled {
            return;
        }
        // `endpoint().online()` returns immediately if a home relay handshake already completed,
        // otherwise waits until at least one relay is connected (merely picking a URL is not enough).
        let _ = tokio::time::timeout(timeout, self.router.endpoint().online()).await;
    }

    /// Returns this node's `EndpointAddr`, filtering out Clash/VPN `fake-ip` TUN addresses
    /// (`198.18.0.0/15`) and non-permitted addresses under strict privacy modes, while including
    /// explicit loopback socket addresses for deterministic local connectivity.
    pub fn endpoint_addr(&self) -> EndpointAddr {
        let mut addr = self.router.endpoint().addr();
        for sock in self.router.endpoint().bound_sockets() {
            let candidate = if sock.ip().is_unspecified() {
                if sock.is_ipv4() {
                    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), sock.port())
                } else {
                    SocketAddr::new(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), sock.port())
                }
            } else {
                sock
            };
            addr.addrs.insert(TransportAddr::Ip(candidate));
        }

        let privacy = self.state.config.privacy_mode;
        let private_relays = &self.state.private_relays;
        addr.addrs.retain(|taddr| match taddr {
            TransportAddr::Ip(sock) => {
                if crate::config::is_clash_fake_ip(sock.ip()) {
                    return false;
                }
                match privacy {
                    PrivacyMode::LanOnly => crate::config::is_lan_or_loopback_ip(sock.ip()),
                    _ => true,
                }
            }
            TransportAddr::Relay(url) => match privacy {
                PrivacyMode::LanOnly => false,
                PrivacyMode::DirectOrPrivateRelayOnly => private_relays.contains(url),
                PrivacyMode::Auto | PrivacyMode::PreferPrivateRelay => true,
            },
            _ => privacy != PrivacyMode::LanOnly,
        });
        addr
    }

    pub fn set_rpc_handler(&self, handler: Arc<dyn RpcHandler>) {
        if let Ok(mut slot) = self.state.rpc_handler.write() {
            *slot = handler;
        }
    }

    pub fn set_input_control_handler(&self, handler: Arc<dyn InputControlHandler>) {
        if let Ok(mut slot) = self.state.input_handler.write() {
            *slot = handler;
        }
    }

    pub fn set_consent_handler(&self, handler: Arc<dyn ConsentHandler>) {
        if let Ok(mut slot) = self.state.consent_handler.write() {
            *slot = handler;
        }
    }

    pub fn set_media_stream_handler(&self, handler: Arc<dyn MediaStreamHandler>) {
        if let Ok(mut slot) = self.state.media_handler.write() {
            *slot = handler;
        }
    }

    pub fn update_inbound_policy(&self, policy: LocalInboundPolicy) {
        if let Ok(mut slot) = self.state.inbound_policy.write() {
            *slot = policy;
        }
    }

    pub fn inbound_policy(&self) -> LocalInboundPolicy {
        self.state.inbound_policy()
    }

    pub fn active_consents(&self) -> Vec<SessionConsentGrant> {
        self.state.active_consents()
    }

    pub fn is_guard_mode_engaged(&self) -> bool {
        let consents = self.state.active_consents();
        RemoteControlledGuardMode::is_engaged(&consents, now_unix_secs())
    }

    pub fn check_sensitive_local_action(&self, action: SensitiveLocalAction) -> MeshResult<()> {
        let consents = self.state.active_consents();
        RemoteControlledGuardMode::check_local_action(action, &consents, now_unix_secs())
    }

    pub fn grant_consent(&self, grant: SessionConsentGrant) {
        if let Ok(mut list) = self.state.consents.write() {
            list.push(grant);
        }
    }

    pub fn downgrade_consent_for_peer(&self, peer_id: &NodeId) {
        if let Ok(mut list) = self.state.consents.write() {
            for grant in list.iter_mut() {
                if &grant.peer_node_id == peer_id {
                    grant.downgrade_to_view_only();
                }
            }
        }
        self.state
            .emit_release_all_keys(*peer_id, "local_downgrade_to_view_only");
    }

    pub fn revoke_consents_for_peer(&self, peer_id: &NodeId) {
        if let Ok(mut list) = self.state.consents.write() {
            for grant in list.iter_mut() {
                if &grant.peer_node_id == peer_id {
                    grant.revoke();
                }
            }
        }
        // Also close any active media connections for this peer
        if let Ok(mut conns) = self.state.active_conns.write() {
            if let Some(list) = conns.get_mut(peer_id) {
                list.retain(|tc| {
                    if tc.channel == MeshChannel::Media {
                        tc.conn.close(
                            MeshCloseCode::ConsentRevoked.as_varint(),
                            MeshCloseCode::ConsentRevoked.reason_bytes(),
                        );
                        false
                    } else {
                        true
                    }
                });
            }
        }
        self.state
            .emit_release_all_keys(*peer_id, "consent_revoked");
    }

    /// Emergency kill-switch (`Cmd+Shift+Esc` / OS screen lock / sleep): immediately revokes ALL
    /// desktop session consents, closes ALL `keel/media/1` connections with `0x4B17`, and emits
    /// `ReleaseAllKeys` for every affected peer in `< 100ms`.
    pub fn emergency_kill_all_desktop_sessions(&self, reason: &str) -> usize {
        let mut affected_peers: Vec<NodeId> = Vec::new();
        if let Ok(mut list) = self.state.consents.write() {
            for grant in list.iter_mut() {
                if !grant.revoked {
                    grant.revoke();
                    if !affected_peers.contains(&grant.peer_node_id) {
                        affected_peers.push(grant.peer_node_id);
                    }
                }
            }
        }
        if let Ok(mut conns) = self.state.active_conns.write() {
            for (peer_id, list) in conns.iter_mut() {
                let mut had_media = false;
                list.retain(|tc| {
                    if tc.channel == MeshChannel::Media {
                        tc.conn.close(
                            MeshCloseCode::ConsentRevoked.as_varint(),
                            MeshCloseCode::ConsentRevoked.reason_bytes(),
                        );
                        had_media = true;
                        false
                    } else {
                        true
                    }
                });
                if had_media && !affected_peers.contains(peer_id) {
                    affected_peers.push(*peer_id);
                }
            }
        }
        for peer_id in &affected_peers {
            self.state.emit_release_all_keys(*peer_id, reason);
        }
        affected_peers.len()
    }

    /// Sends a `CtrlConsentFrame` (`0x0160`) to an authenticated peer over `keel/ctrl/1`.
    pub fn send_consent_frame(&self, peer_id: &NodeId, frame: CtrlConsentFrame) -> MeshResult<()> {
        let senders = self
            .state
            .ctrl_senders
            .read()
            .map_err(|_| MeshError::ProtocolViolation("ctrl_senders lock poisoned".into()))?;
        let tx = senders.get(peer_id).ok_or_else(|| {
            MeshError::Transport(format!(
                "no active keel/ctrl/1 channel to peer {}",
                peer_id.short_id()
            ))
        })?;
        tx.send(CtrlMessage::Consent(frame)).map_err(|_| {
            MeshError::Transport("keel/ctrl/1 outbound channel closed".to_string())
        })
    }

    /// Opens a persistent high-priority (`PRI +100`) `keel/rpc/1` input control stream and sends
    /// one or more `InputControlEnvelope` events (`0x0220`).
    pub async fn send_input_control_envelopes(
        &self,
        peer_id: &NodeId,
        envelopes: &[InputControlEnvelope],
    ) -> MeshResult<()> {
        let conn = self
            .get_or_connect_channel(peer_id, MeshChannel::Rpc)
            .await?;
        let (mut send, _recv) = conn
            .open_bi()
            .await
            .map_err(|e| MeshError::Transport(format!("open_bi input control failed: {e}")))?;
        let _ = send.set_priority(PRI_INPUT_CONTROL);
        for env in envelopes {
            write_postcard_frame(
                &mut send,
                frame_types::RPC_INPUT_CONTROL,
                env,
                frame_flags::PRIORITY_URGENT,
                MAX_RPC_FRAME_BYTES,
            )
            .await?;
        }
        let _ = send.finish();
        Ok(())
    }

    /// Creates a one-time `EnrollTicketV2` (storing only `BLAKE3(token)` in memory).
    pub fn create_enroll_ticket(
        &self,
        intended_role: NodeRole,
        max_scopes: ScopeSet,
        ttl_secs: i64,
    ) -> MeshResult<EnrollTicketV2> {
        let self_bundle = self.state.self_bundle();
        if self_bundle.role() != NodeRole::Admin
            || !self_bundle.scopes().contains(MeshScope::MeshAdmin)
        {
            return Err(MeshError::ScopeForbidden(
                "only Admin nodes with MeshAdmin scope may issue enrollment tickets".to_string(),
            ));
        }
        let ticket = EnrollTicketV2::new(
            self.state.mesh_id,
            self.state.config.mesh_name.clone(),
            self.endpoint_addr(),
            intended_role,
            max_scopes,
            now_unix_secs(),
            ttl_secs,
        )?;
        self.state
            .pending_enrollments
            .write()
            .expect("pending_enrollments lock")
            .register_ticket(&ticket);
        Ok(ticket)
    }

    /// Enrolls a fresh device using an `EnrollTicketV2` over live `keel/ctrl/1` QUIC.
    pub async fn enroll_with_ticket(
        device_keys: &DeviceKeypair,
        ticket: &EnrollTicketV2,
        display_name: impl Into<String>,
        platform: NodePlatform,
        requested_scopes: ScopeSet,
        privacy_mode: PrivacyMode,
    ) -> MeshResult<(CertBundle, RevocationSet, KeyRotationStore)> {
        Self::enroll_with_ticket_with_proxy(
            device_keys,
            ticket,
            display_name,
            platform,
            requested_scopes,
            privacy_mode,
            None,
        )
        .await
    }

    /// Enrolls a fresh device using an `EnrollTicketV2` over live `keel/ctrl/1` QUIC,
    /// optionally routing HTTPS relay/Pkarr handshakes through `proxy_url` (`http://` or `https://`).
    pub async fn enroll_with_ticket_with_proxy(
        device_keys: &DeviceKeypair,
        ticket: &EnrollTicketV2,
        display_name: impl Into<String>,
        platform: NodePlatform,
        requested_scopes: ScopeSet,
        privacy_mode: PrivacyMode,
        proxy_url: Option<&str>,
    ) -> MeshResult<(CertBundle, RevocationSet, KeyRotationStore)> {
        let now = now_unix_secs();
        ticket.validate(now)?;
        let dial_addr = privacy_mode.filter_remote_addr(&ticket.enroller_addr, &[])?;

        let direct_ip_count = dial_addr.ip_addrs().count();
        let non_loopback_ip_count = dial_addr
            .ip_addrs()
            .filter(|sock| !sock.ip().is_loopback())
            .count();
        let ticket_relays: Vec<RelayUrl> = dial_addr.relay_urls().cloned().collect();
        let relay_count = ticket_relays.len();

        let secret_copy = {
            let raw = zeroize::Zeroizing::new(device_keys.transport_key.to_bytes());
            iroh::SecretKey::from_bytes(&raw)
        };
        let memory_lookup = MemoryLookup::new();
        memory_lookup.add_endpoint_info(dial_addr.clone());

        let has_custom_relay = ticket_relays
            .iter()
            .any(|u| !u.as_str().contains("iroh.link"));

        let mut builder = match privacy_mode {
            PrivacyMode::LanOnly | PrivacyMode::DirectOrPrivateRelayOnly => {
                Endpoint::builder(presets::Minimal).relay_mode(iroh::endpoint::RelayMode::Disabled)
            }
            PrivacyMode::Auto | PrivacyMode::PreferPrivateRelay => {
                let b = Endpoint::builder(presets::N0);
                if has_custom_relay {
                    b.relay_mode(iroh::endpoint::RelayMode::custom(ticket_relays.clone()))
                } else {
                    b
                }
            }
        };
        if privacy_mode != PrivacyMode::LanOnly {
            if let Some(parsed_proxy) = parse_http_proxy_url(proxy_url) {
                builder = builder.proxy_url(parsed_proxy);
            }
        }
        let ep = builder
            .secret_key(secret_copy)
            .address_lookup(memory_lookup)
            .bind()
            .await
            .map_err(|e| MeshError::Transport(format!("enroll temp endpoint bind failed: {e}")))?;

        let conn_res = tokio::time::timeout(
            Duration::from_secs(20),
            ep.connect(dial_addr.clone(), ALPN_CTRL_V1),
        )
        .await;
        let conn = match conn_res {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                ep.close().await;
                return Err(MeshError::Transport(format!(
                    "enroll connect failed (direct_ips={direct_ip_count}, non_loopback_ips={non_loopback_ip_count}, relays={relay_count}): {e}"
                )));
            }
            Err(_) => {
                ep.close().await;
                return Err(MeshError::Timeout(format!(
                    "enroll connect timed out after 20s (direct_ips={direct_ip_count}, non_loopback_ips={non_loopback_ip_count}, relays={relay_count})"
                )));
            }
        };

        let exchange_res = tokio::time::timeout(Duration::from_secs(15), async {
            let (mut send, mut recv) = conn
                .open_bi()
                .await
                .map_err(|e| MeshError::Transport(format!("enroll open_bi failed: {e}")))?;

            let req = EnrollRequest::sign_new(
                ticket.token,
                device_keys.enc_pubkey(),
                display_name,
                platform,
                requested_scopes,
                &device_keys.signing_key(),
            );
            write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &CtrlAuthFrame::EnrollRequest(req),
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await?;

            let (_, frame): (_, CtrlAuthFrame) =
                read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
            let resp = match frame {
                CtrlAuthFrame::EnrollResponse(r) => r,
                _ => {
                    return Err(MeshError::ProtocolViolation(
                        "expected EnrollResponse".to_string(),
                    ));
                }
            };

            if !resp.ok {
                return Err(MeshError::EnrollRejected(
                    resp.error.unwrap_or_else(|| "enrollment denied".to_string()),
                ));
            }

            let bundle = resp.cert_bundle.ok_or_else(|| {
                MeshError::EnrollRejected("EnrollResponse missing cert_bundle".to_string())
            })?;

            let mut rev_set = RevocationSet::new();
            rev_set.merge_bundles(resp.revocations, &ticket.mesh_id, now)?;
            let mut kr_store = KeyRotationStore::new();
            for kr in resp.key_rotations {
                let _ = kr_store.merge_bundle(kr, &ticket.mesh_id, now, &rev_set)?;
            }

            // Verify issued bundle offline against ticket.mesh_id
            bundle.verify(&ticket.mesh_id, &device_keys.node_id(), now, &rev_set)?;

            let _ = write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &CtrlAuthFrame::EnrollAck(EnrollAck { ok: true }),
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await;
            let _ = send.finish();
            Ok((bundle, rev_set, kr_store))
        })
        .await;

        ep.close().await;
        match exchange_res {
            Ok(inner) => inner,
            Err(_) => Err(MeshError::Timeout(
                "enroll handshake timed out after 15s waiting for remote PC response".to_string(),
            )),
        }
    }

    /// Connects to a peer on `keel/ctrl/1`, completes mutual `CertBundle` + Pre-Auth Delta Sync
    /// verification offline (zero server required!), and starts the persistent control session.
    pub async fn connect_peer(&self, peer_addr: EndpointAddr) -> MeshResult<CertBundle> {
        let peer_addr = self
            .state
            .config
            .privacy_mode
            .filter_remote_addr(&peer_addr, &self.state.private_relays)?;
        let peer_id = NodeId::from(peer_addr.id);
        self.state.memory_lookup.add_endpoint_info(peer_addr.clone());

        let timeout = Duration::from_secs(self.state.config.auth_timeout_secs.max(3));
        let conn = tokio::time::timeout(
            timeout,
            self.router.endpoint().connect(peer_addr.clone(), ALPN_CTRL_V1),
        )
        .await
        .map_err(|_| MeshError::Timeout("keel/ctrl/1 connect timed out".to_string()))?
        .map_err(|e| MeshError::Transport(format!("keel/ctrl/1 connect failed: {e}")))?;

        let handshake_res = tokio::time::timeout(
            timeout,
            self.run_ctrl_handshake_initiator(&conn, peer_id, peer_addr),
        )
        .await
        .map_err(|_| MeshError::Timeout("keel/ctrl/1 handshake timed out".to_string()))?;

        match handshake_res {
            Ok((peer_cert, send, recv)) => {
                let (tx, rx) = mpsc::unbounded_channel::<CtrlMessage>();
                if let Ok(mut senders) = self.state.ctrl_senders.write() {
                    senders.insert(peer_id, tx.clone());
                }
                let state = self.state.clone();
                let conn_clone = conn.clone();
                tokio::spawn(async move {
                    run_ctrl_session_loop(state, peer_id, conn_clone, send, recv, tx, rx).await;
                });
                Ok(peer_cert)
            }
            Err(err) => {
                conn.close(err.close_code().as_varint(), err.close_code().reason_bytes());
                Err(err)
            }
        }
    }

    async fn run_ctrl_handshake_initiator(
        &self,
        conn: &Connection,
        peer_id: NodeId,
        peer_addr: EndpointAddr,
    ) -> MeshResult<(CertBundle, SendStream, RecvStream)> {
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| MeshError::Transport(format!("open_bi ctrl failed: {e}")))?;
        let _ = send.set_priority(100);

        let now = now_unix_secs();
        let (local_rev_epoch, local_rev_digest, local_key_rot_digest) = {
            let rev = self.state.revocations.read().expect("revocations lock");
            let kr = self.state.key_rotations.read().expect("key_rotations lock");
            (rev.effective_epoch(), rev.digest(), kr.digest())
        };

        let my_hello = CtrlAuthFrame::AuthHello {
            cert_bundle: self.state.self_bundle(),
            rev_epoch: local_rev_epoch,
            rev_digest: local_rev_digest,
            key_rot_digest: local_key_rot_digest,
            nonce: csprng_bytes::<32>(),
        };
        write_postcard_frame(
            &mut send,
            frame_types::CTRL_AUTH,
            &my_hello,
            frame_flags::PRIORITY_URGENT,
            MAX_CTRL_FRAME_BYTES,
        )
        .await?;

        let (_, resp): (_, CtrlAuthFrame) =
            read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
        let (peer_cert, peer_rev_digest, peer_key_rot_digest) = match resp {
            CtrlAuthFrame::AuthHello {
                cert_bundle,
                rev_digest,
                key_rot_digest,
                ..
            } => (cert_bundle, rev_digest, key_rot_digest),
            CtrlAuthFrame::AuthReject { code, reason } => {
                return Err(error_from_reject(code, reason));
            }
            _ => {
                return Err(MeshError::ProtocolViolation(
                    "expected responder AuthHello".to_string(),
                ))
            }
        };

        // Pre-Auth Delta Sync whenever digests differ
        if peer_rev_digest != local_rev_digest || peer_key_rot_digest != local_key_rot_digest {
            let (my_rev_hashes, my_kr_hashes) = {
                let rev = self.state.revocations.read().expect("rev lock");
                let kr = self.state.key_rotations.read().expect("kr lock");
                (rev.all_hashes(), kr.all_hashes())
            };
            write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &CtrlAuthFrame::RevocationAndKeyDeltaRequest {
                    known_rev_hashes: my_rev_hashes,
                    known_key_rot_hashes: my_kr_hashes,
                },
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await?;

            let (_, delta_resp): (_, CtrlAuthFrame) =
                read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
            let (
                responder_rev,
                responder_kr,
                responder_known_rev,
                responder_known_kr,
            ) = match delta_resp {
                CtrlAuthFrame::RevocationAndKeyDeltaResponse {
                    revocations,
                    key_rotations,
                    responder_known_rev_hashes,
                    responder_known_key_rot_hashes,
                } => (
                    revocations,
                    key_rotations,
                    responder_known_rev_hashes,
                    responder_known_key_rot_hashes,
                ),
                CtrlAuthFrame::AuthReject { code, reason } => {
                    return Err(error_from_reject(code, reason));
                }
                _ => {
                    return Err(MeshError::ProtocolViolation(
                        "expected RevocationAndKeyDeltaResponse".to_string(),
                    ))
                }
            };

            self.state
                .merge_revocations_and_keys(responder_rev, responder_kr, now)?;

            let (push_rev, push_kr) = {
                let rev = self.state.revocations.read().expect("rev lock");
                let kr = self.state.key_rotations.read().expect("kr lock");
                (
                    rev.missing_for_peer(&responder_known_rev),
                    kr.missing_for_peer(&responder_known_kr),
                )
            };
            write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &CtrlAuthFrame::RevocationAndKeyDeltaPush {
                    revocations: push_rev,
                    key_rotations: push_kr,
                },
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await?;
        }

        // Offline deterministic CertBundle verification against merged revocations!
        let verify_res = {
            let rev = self.state.revocations.read().expect("revocations lock");
            peer_cert.verify(&self.state.mesh_id, &peer_id, now, &rev)
        };
        if let Err(err) = verify_res {
            let reject = CtrlAuthFrame::AuthReject {
                code: err.close_code().as_u32(),
                reason: err.to_string(),
            };
            let _ = write_postcard_frame(
                &mut send,
                frame_types::CTRL_AUTH,
                &reject,
                frame_flags::PRIORITY_URGENT,
                MAX_CTRL_FRAME_BYTES,
            )
            .await;
            return Err(err);
        }

        let policy = self.state.inbound_policy();
        let advertised = policy.allowed_scopes_for_peer(&peer_id, peer_cert.role());
        let current_rev_epoch = self
            .state
            .revocations
            .read()
            .expect("rev lock")
            .effective_epoch();
        write_postcard_frame(
            &mut send,
            frame_types::CTRL_AUTH,
            &CtrlAuthFrame::AuthOk {
                advertised_inbound_cap: advertised,
                current_rev_epoch,
            },
            frame_flags::PRIORITY_URGENT,
            MAX_CTRL_FRAME_BYTES,
        )
        .await?;

        let (_, peer_verdict): (_, CtrlAuthFrame) =
            read_postcard_frame(&mut recv, MAX_CTRL_FRAME_BYTES).await?;
        let peer_inbound_cap = match peer_verdict {
            CtrlAuthFrame::AuthOk {
                advertised_inbound_cap,
                ..
            } => advertised_inbound_cap,
            CtrlAuthFrame::AuthReject { code, reason } => {
                return Err(error_from_reject(code, reason));
            }
            _ => {
                return Err(MeshError::ProtocolViolation(
                    "expected responder AuthOk or AuthReject".to_string(),
                ))
            }
        };

        self.state
            .register_verified_peer(peer_cert.clone(), Some(peer_addr), peer_inbound_cap);
        self.state
            .track_connection(peer_id, MeshChannel::Ctrl, conn.clone(), peer_cert.clone());

        Ok((peer_cert, send, recv))
    }

    /// Invokes a live `keel/rpc/1` method on an authenticated peer.
    pub async fn call_rpc(
        &self,
        peer_id: &NodeId,
        method: impl Into<String>,
        params: serde_json::Value,
    ) -> MeshResult<serde_json::Value> {
        let conn = self.get_or_connect_channel(peer_id, MeshChannel::Rpc).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| MeshError::Transport(format!("open_bi keel/rpc/1 failed: {e}")))?;
        let _ = send.set_priority(PRI_RPC_NORMAL);

        let request_id = csprng_bytes::<16>();
        let req = RpcFrame::Request {
            request_id,
            idempotency_key: None,
            method: method.into(),
            params,
            expect_stream: false,
            fencing_token: None,
            deadline_ms: 30_000,
        };
        write_json_frame(
            &mut send,
            frame_types::RPC_FRAME,
            &req,
            frame_flags::END_OF_MESSAGE,
            MAX_RPC_FRAME_BYTES,
        )
        .await?;
        let _ = send.finish();

        let (_, resp): (_, RpcFrame) = read_json_frame(&mut recv, MAX_RPC_FRAME_BYTES).await?;
        match resp {
            RpcFrame::Response {
                ok: true, result, ..
            } => Ok(result.unwrap_or(serde_json::Value::Null)),
            RpcFrame::Response {
                ok: false, error, ..
            } => {
                let err = error.unwrap_or(RpcWireError {
                    code: "RPC_ERROR".to_string(),
                    message: "remote RPC failed".to_string(),
                });
                Err(MeshError::ScopeForbidden(format!(
                    "{}: {}",
                    err.code, err.message
                )))
            }
            _ => Err(MeshError::ProtocolViolation(
                "expected RpcFrame::Response".to_string(),
            )),
        }
    }

    /// Invokes a live streaming `keel/rpc/1` method (`expect_stream: true`) on an authenticated peer.
    /// Each incoming `RpcFrame::StreamChunk` is delivered immediately to `on_chunk` until the final
    /// `RpcFrame::Response` arrives or `deadline_ms` elapses.
    pub async fn call_rpc_stream<F>(
        &self,
        peer_id: &NodeId,
        method: impl Into<String>,
        params: serde_json::Value,
        deadline_ms: u32,
        mut on_chunk: F,
    ) -> MeshResult<serde_json::Value>
    where
        F: FnMut(crate::rpc::ExecOutputChannel, Vec<u8>) + Send,
    {
        let conn = self.get_or_connect_channel(peer_id, MeshChannel::Rpc).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| MeshError::Transport(format!("open_bi keel/rpc/1 failed: {e}")))?;
        let _ = send.set_priority(PRI_RPC_NORMAL);

        let effective_deadline_ms = deadline_ms.max(5_000);
        let request_id = csprng_bytes::<16>();
        let req = RpcFrame::Request {
            request_id,
            idempotency_key: None,
            method: method.into(),
            params,
            expect_stream: true,
            fencing_token: None,
            deadline_ms: effective_deadline_ms,
        };
        write_json_frame(
            &mut send,
            frame_types::RPC_FRAME,
            &req,
            frame_flags::END_OF_MESSAGE,
            MAX_RPC_FRAME_BYTES,
        )
        .await?;
        let _ = send.finish();

        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_millis(effective_deadline_ms as u64);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(MeshError::Timeout(format!(
                    "streaming RPC exceeded deadline ({effective_deadline_ms}ms)"
                )));
            }
            let (_, frame): (_, RpcFrame) = tokio::time::timeout(
                remaining,
                read_json_frame(&mut recv, MAX_RPC_FRAME_BYTES),
            )
            .await
            .map_err(|_| {
                MeshError::Timeout(format!(
                    "streaming RPC exceeded deadline ({effective_deadline_ms}ms)"
                ))
            })??;

            match frame {
                RpcFrame::StreamChunk { channel, data, .. } => {
                    on_chunk(channel, data);
                }
                RpcFrame::Response {
                    ok: true, result, ..
                } => return Ok(result.unwrap_or(serde_json::Value::Null)),
                RpcFrame::Response {
                    ok: false, error, ..
                } => {
                    let err = error.unwrap_or(RpcWireError {
                        code: "RPC_ERROR".to_string(),
                        message: "remote streaming RPC failed".to_string(),
                    });
                    return Err(MeshError::ScopeForbidden(format!(
                        "{}: {}",
                        err.code, err.message
                    )));
                }
                _ => {
                    return Err(MeshError::ProtocolViolation(
                        "expected RpcFrame::StreamChunk or RpcFrame::Response".to_string(),
                    ));
                }
            }
        }
    }

    /// Opens an SSRF-guarded loopback TCP tunnel stream to `target_host:target_port` on an authenticated peer.
    pub async fn open_tcp_tunnel(
        &self,
        peer_id: &NodeId,
        target_host: impl Into<String>,
        target_port: u16,
    ) -> MeshResult<DuplexQuicStream> {
        let conn = self
            .get_or_connect_channel(peer_id, MeshChannel::Tunnel)
            .await?;
        open_tcp_tunnel(&conn, target_host, target_port, None).await
    }

    /// Opens the `keel/media/1` channel to an authenticated peer (requires peer-side `DesktopView` consent).
    pub async fn open_media_channel(&self, peer_id: &NodeId) -> MeshResult<Connection> {
        self.get_or_connect_channel(peer_id, MeshChannel::Media)
            .await
    }

    async fn get_or_connect_channel(
        &self,
        peer_id: &NodeId,
        channel: MeshChannel,
    ) -> MeshResult<Connection> {
        let peer_cert = self
            .state
            .verify_active_peer_cert(peer_id, now_unix_secs())?;

        // Reuse live connection if already open
        if let Ok(conns) = self.state.active_conns.read() {
            if let Some(list) = conns.get(peer_id) {
                if let Some(tc) = list
                    .iter()
                    .find(|tc| tc.channel == channel && tc.conn.close_reason().is_none())
                {
                    return Ok(tc.conn.clone());
                }
            }
        }

        let peer_addr = self
            .state
            .get_verified_peer(peer_id)
            .and_then(|p| p.endpoint_addr)
            .unwrap_or_else(|| EndpointAddr::new(peer_id.to_endpoint_id().expect("valid node_id")));

        let conn = self
            .router
            .endpoint()
            .connect(peer_addr, channel.alpn())
            .await
            .map_err(|e| {
                MeshError::Transport(format!("connect {} failed: {e}", channel.alpn_str()))
            })?;

        self.state
            .track_connection(*peer_id, channel, conn.clone(), peer_cert);
        Ok(conn)
    }

    /// Merges a signed `RevocationBundle`, immediately drops all live connections for any revoked or
    /// cascade-revoked peers (`0x4B10`), and gossips the revocation to remaining connected peers.
    pub fn apply_revocation(&self, bundle: RevocationBundle) -> MeshResult<bool> {
        self.state.apply_revocation(bundle, now_unix_secs())
    }

    /// Merges a signed `KeyRotationBundle` into this node's rotation store.
    pub fn apply_key_rotation(&self, bundle: KeyRotationBundle) -> MeshResult<bool> {
        let now = now_unix_secs();
        let rev = self.state.revocations.read().expect("rev lock").clone();
        let mut kr = self.state.key_rotations.write().expect("kr lock");
        kr.merge_bundle(bundle, &self.state.mesh_id, now, &rev)
    }

    /// Pushes this node's capability manifest to all connected peers over `keel/ctrl/1`.
    pub fn broadcast_capability_manifest(&self, manifest: NodeCapabilityManifest) {
        self.state.broadcast_ctrl_message(
            &CtrlMessage::Capability(CapabilityFrame::Manifest(manifest)),
            &[],
        );
    }

    pub fn revocations_snapshot(&self) -> RevocationSet {
        self.state.revocations.read().expect("rev lock").clone()
    }

    pub fn verified_peers(&self) -> Vec<VerifiedPeer> {
        self.state
            .verified_peers
            .read()
            .expect("peers lock")
            .values()
            .cloned()
            .collect()
    }

    pub fn is_peer_connected(&self, peer_id: &NodeId) -> bool {
        self.state
            .active_conns
            .read()
            .map(|m| {
                m.get(peer_id)
                    .map(|v| v.iter().any(|tc| tc.conn.close_reason().is_none()))
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    /// Returns a live `LinkTelemetrySnapshot` for a connected peer.
    pub fn peer_telemetry(&self, peer_id: &NodeId) -> Option<LinkTelemetrySnapshot> {
        let peer = self.state.get_verified_peer(peer_id)?;
        let conns = self.state.active_conns.read().ok()?;
        let list = conns.get(peer_id)?;
        let active: Vec<&TrackedConn> = list
            .iter()
            .filter(|tc| tc.conn.close_reason().is_none())
            .collect();
        let primary = active
            .iter()
            .find(|tc| tc.channel == MeshChannel::Ctrl)
            .or_else(|| active.first())?;
        let active_channels: Vec<String> = active
            .iter()
            .map(|tc| tc.channel.alpn_str().to_string())
            .collect();
        Some(snapshot_from_connection(
            &primary.conn,
            peer.cert_bundle.display_name(),
            peer.cert_bundle.role(),
            &self.state.private_relays,
            active_channels,
            peer.cert_bundle.scopes().contains(MeshScope::DesktopView),
        ))
    }

    /// Returns the first active `Connection` to `peer_id` on `channel` (useful for awaiting `closed()` in tests).
    pub fn active_connection(&self, peer_id: &NodeId, channel: MeshChannel) -> Option<Connection> {
        self.state.active_conns.read().ok().and_then(|m| {
            m.get(peer_id).and_then(|list| {
                list.iter()
                    .find(|tc| tc.channel == channel && tc.conn.close_reason().is_none())
                    .map(|tc| tc.conn.clone())
            })
        })
    }

    /// Transport-agnostic Admin enrollment handler (shared by live QUIC `keel/ctrl/1` and
    /// pure-SSH zero-UDP first-time enrollment): verifies CSR proof-of-possession, consumes the
    /// one-time token from `PendingEnrollmentStore`, issues a role-capped `CertBundle`, and
    /// registers the peer in `verified_peers`.
    pub fn accept_enroll_request(
        &self,
        remote_peer_id: NodeId,
        req: EnrollRequest,
    ) -> MeshResult<(EnrollResponse, CertBundle)> {
        accept_enroll_request_inner(&self.state, remote_peer_id, req)
    }

    /// Signs outbound loopback-HTTP request headers (`POST /v1/mesh/rpc` or `/v1/mesh/tunnel`)
    /// using this node's `DeviceKeypair` and active `CertBundle`.
    pub fn sign_http_request_headers(
        &self,
        target_node_id: &NodeId,
        method_ascii: &str,
        path_ascii: &str,
        body: &[u8],
    ) -> MeshResult<crate::http_sig::SignedHttpRequestHeaders> {
        let bundle = self.self_bundle();
        let ts_ms = chrono::Utc::now().timestamp_millis();
        crate::http_sig::sign_http_request(
            &self.state.device_keys,
            &bundle,
            target_node_id,
            method_ascii,
            path_ascii,
            body,
            ts_ms,
        )
    }

    /// Signs inbound loopback-HTTP response headers (`X-Keel-Server-Cert` & `X-Keel-Server-Sig`)
    /// proving this `MeshNode` holds the expected `NodeId` private key.
    pub fn sign_http_response_headers(
        &self,
        nonce: &[u8; 16],
        http_status: u16,
    ) -> MeshResult<crate::http_sig::SignedHttpResponseHeaders> {
        let bundle = self.self_bundle();
        crate::http_sig::sign_http_response(&self.state.device_keys, &bundle, nonce, http_status)
    }

    /// Gracefully shuts down the `Router` and closes the underlying `iroh::Endpoint`.
    pub async fn shutdown(self) -> MeshResult<()> {
        self.router
            .shutdown()
            .await
            .map_err(|e| MeshError::Transport(format!("router shutdown error: {e}")))?;
        Ok(())
    }
}

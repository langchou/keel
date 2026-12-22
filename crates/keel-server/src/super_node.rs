use crate::acp_runtime::{probe_acp_engines, AcpEngineId, RemoteAcpPromptRequest};
use crate::bot_runner::BotRunner;
use crate::config::{write_file_atomic, ServerConfig};
use crate::error::{ServerError, ServerResult};
use crate::hub_store::{HubPeerRecord, HubStoreStats, KeelHubStore, SharedBotSpec};
use chrono::Utc;
use iroh::EndpointAddr;
use keel_mesh::capability::{DesktopMediaCaps, NodeCapabilityManifest, NodeDiskBudget};
use keel_mesh::cert::{CertBundle, NodePlatform};
use keel_mesh::config::{MeshConfig, PrivacyMode};
use keel_mesh::enroll::{
    EnrollRequest, EnrollResponse, EnrollTicketV2, SshEnrollChallenge, SshEnrollClientEnvelope,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use keel_mesh::error::MeshError;
use keel_mesh::identity::{DeviceKeypair, MeshId, NodeId};
use keel_mesh::key_rotation::KeyRotationStore;
use keel_mesh::node::MeshNode;
use keel_mesh::policy::LocalInboundPolicy;
use keel_mesh::revocation::{RevocationBundle, RevocationSet};
use keel_mesh::rpc::{BoxRpcFuture, RpcHandler, RpcStreamSender};
use keel_mesh::scope::{MeshScope, NodeRole};
use keel_sync::{BlobHash, EncryptedBlob, EncryptedEventBatch, LeaseCasRequest, VectorFrontier};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};
use std::time::Instant;

/// Scopes that a Tier-2 `SuperNode` is unconditionally forbidden from holding.
pub const SUPERNODE_FORBIDDEN_SCOPES: [MeshScope; 4] = [
    MeshScope::MeshAdmin,
    MeshScope::Approve,
    MeshScope::DesktopView,
    MeshScope::DesktopControl,
];

/// Strictly validates that `bundle` belongs to `NodeRole::SuperNode` and holds ZERO forbidden
/// scopes (`MeshAdmin`, `Approve`, `DesktopView`, `DesktopControl`).
pub fn enforce_super_node_privilege_ceiling(bundle: &CertBundle) -> ServerResult<()> {
    if bundle.role() != NodeRole::SuperNode {
        return Err(ServerError::PrivilegeViolation(format!(
            "keel-server requires NodeRole::SuperNode certificate, got '{}'",
            bundle.role()
        )));
    }

    let scopes = bundle.scopes();
    NodeRole::SuperNode
        .validate_scopes(scopes)
        .map_err(|e| ServerError::PrivilegeViolation(e.to_string()))?;

    for forbidden in SUPERNODE_FORBIDDEN_SCOPES {
        if scopes.contains(forbidden) {
            return Err(ServerError::PrivilegeViolation(format!(
                "SuperNode certificate illegally carries forbidden scope '{forbidden}'"
            )));
        }
    }
    Ok(())
}

/// Persists a verified `SuperNode` `CertBundle` to disk with `0o600` permissions.
pub fn persist_super_node_cert(path: &Path, bundle: &CertBundle) -> ServerResult<()> {
    enforce_super_node_privilege_ceiling(bundle)?;
    let bytes = serde_json::to_vec_pretty(bundle)?;
    write_file_atomic(path, &bytes, true)
}

/// Loads and validates a `SuperNode` `CertBundle` from disk.
pub fn load_super_node_cert(path: &Path) -> ServerResult<CertBundle> {
    if !path.exists() {
        return Err(ServerError::NotFound(format!(
            "SuperNode certificate not found at '{}' — run `keel-server enroll --ticket <uri>` first",
            path.display()
        )));
    }
    let raw = std::fs::read_to_string(path)?;
    let bundle: CertBundle = serde_json::from_str(&raw)?;
    enforce_super_node_privilege_ceiling(&bundle)?;
    Ok(bundle)
}

/// Persists signed `RevocationBundle`s for offline continuity across restarts.
pub fn persist_revocations(path: &Path, revocations: &[RevocationBundle]) -> ServerResult<()> {
    let bytes = serde_json::to_vec_pretty(revocations)?;
    write_file_atomic(path, &bytes, false)
}

/// Loads persisted `RevocationBundle`s if present.
pub fn load_revocations(path: &Path) -> ServerResult<Vec<RevocationBundle>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(path)?;
    let bundles: Vec<RevocationBundle> = serde_json::from_str(&raw)?;
    Ok(bundles)
}

/// Enrolls this headless server into a Personal Mesh using a one-time `EnrollTicketV2` URI,
/// enforcing `NodeRole::SuperNode` privilege ceiling both before and after enrollment.
pub async fn enroll_super_node_from_ticket(
    device_keys: &DeviceKeypair,
    ticket_uri: &str,
    display_name: impl Into<String>,
    privacy_mode: PrivacyMode,
) -> ServerResult<(CertBundle, RevocationSet, KeyRotationStore, EnrollTicketV2)> {
    let ticket = EnrollTicketV2::from_uri(ticket_uri)?;
    if ticket.intended_role != NodeRole::SuperNode {
        return Err(ServerError::PrivilegeViolation(format!(
            "refusing enrollment: ticket intended_role is '{}', but keel-server ONLY enrolls as 'super_node'",
            ticket.intended_role
        )));
    }
    NodeRole::SuperNode
        .validate_scopes(ticket.max_scopes)
        .map_err(|e| ServerError::PrivilegeViolation(e.to_string()))?;

    let requested_scopes = NodeRole::SuperNode
        .default_scopes()
        .intersection(ticket.max_scopes);

    let (bundle, revocations, key_rotations) = MeshNode::enroll_with_ticket(
        device_keys,
        &ticket,
        display_name,
        NodePlatform::current(),
        requested_scopes,
        privacy_mode,
    )
    .await?;

    enforce_super_node_privilege_ceiling(&bundle)?;
    Ok((bundle, revocations, key_rotations, ticket))
}

const MAX_SSH_ENROLL_LINE_BYTES: usize = 512 * 1024;

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> ServerResult<String> {
    let mut buf = Vec::with_capacity(256);
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len().saturating_add(pos) > max_bytes {
                return Err(ServerError::InvalidRequest(format!(
                    "stdio enrollment line exceeded {max_bytes} bytes"
                )));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len().saturating_add(available.len()) > max_bytes {
            return Err(ServerError::InvalidRequest(format!(
                "stdio enrollment line exceeded {max_bytes} bytes"
            )));
        }
        buf.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
    }
    String::from_utf8(buf)
        .map(|s| s.trim().to_string())
        .map_err(|e| ServerError::InvalidRequest(format!("invalid UTF-8 on stdio enroll: {e}")))
}

/// Step 1 of pure-SSH zero-UDP first-time enrollment: reads the one-time `SshEnrollChallenge`
/// JSON line sent by Keel Desktop over encrypted SSH stdin (never passed in process argv).
pub async fn read_ssh_enroll_challenge<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> ServerResult<SshEnrollChallenge> {
    let line = read_bounded_line(reader, 64 * 1024).await?;
    if line.is_empty() {
        return Err(ServerError::InvalidRequest(
            "empty stdin waiting for SshEnrollChallenge".to_string(),
        ));
    }
    let challenge: SshEnrollChallenge = serde_json::from_str(&line)?;
    if challenge.ticket_uri.trim().is_empty() {
        return Err(ServerError::InvalidRequest(
            "SshEnrollChallenge missing ticketUri".to_string(),
        ));
    }
    Ok(challenge)
}

/// Steps 2–3 of pure-SSH zero-UDP first-time enrollment:
/// - Validates the `EnrollTicketV2` and enforces `NodeRole::SuperNode` privilege ceiling
/// - Signs an Ed25519 CSR `EnrollRequest` proving possession of `device_keys` and writes
///   `SshEnrollClientEnvelope` to `writer`
/// - Reads `EnrollResponse` from `reader`, verifies the issued `CertBundle` offline against
///   `ticket.mesh_id` & `device_keys.node_id()`, and enforces `SuperNode` privilege ceiling.
pub async fn complete_ssh_enroll_over_stdio<R, W>(
    device_keys: &DeviceKeypair,
    challenge: &SshEnrollChallenge,
    effective_host_name: &str,
    reader: &mut R,
    writer: &mut W,
) -> ServerResult<(CertBundle, RevocationSet, KeyRotationStore, EnrollTicketV2)>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let now = Utc::now().timestamp();
    let ticket = EnrollTicketV2::from_uri(challenge.ticket_uri.trim())?;
    ticket.validate(now)?;
    if ticket.intended_role != NodeRole::SuperNode {
        return Err(ServerError::PrivilegeViolation(format!(
            "refusing enrollment: ticket intended_role is '{}', but keel-server ONLY enrolls as 'super_node'",
            ticket.intended_role
        )));
    }
    NodeRole::SuperNode
        .validate_scopes(ticket.max_scopes)
        .map_err(|e| ServerError::PrivilegeViolation(e.to_string()))?;

    let requested_scopes = NodeRole::SuperNode
        .default_scopes()
        .intersection(ticket.max_scopes);
    let req = EnrollRequest::sign_new(
        ticket.token,
        device_keys.enc_pubkey(),
        effective_host_name.to_string(),
        NodePlatform::current(),
        requested_scopes,
        &device_keys.signing_key(),
    );
    let envelope = SshEnrollClientEnvelope {
        node_id: device_keys.node_id().to_hex(),
        request: req,
    };
    let mut out_line = serde_json::to_string(&envelope)?;
    out_line.push('\n');
    writer.write_all(out_line.as_bytes()).await?;
    writer.flush().await?;

    let resp_line = read_bounded_line(reader, MAX_SSH_ENROLL_LINE_BYTES).await?;
    if resp_line.is_empty() {
        return Err(ServerError::InvalidRequest(
            "unexpected EOF waiting for EnrollResponse on stdin".to_string(),
        ));
    }
    let resp: EnrollResponse = serde_json::from_str(&resp_line)?;
    if !resp.ok {
        return Err(ServerError::Unauthorized(
            resp.error
                .unwrap_or_else(|| "Admin rejected pure-SSH enrollment".to_string()),
        ));
    }

    let bundle = resp.cert_bundle.ok_or_else(|| {
        ServerError::InvalidRequest("EnrollResponse missing cert_bundle".to_string())
    })?;
    let mut rev_set = RevocationSet::new();
    rev_set.merge_bundles(resp.revocations, &ticket.mesh_id, now)?;
    let mut kr_store = KeyRotationStore::new();
    for kr in resp.key_rotations {
        let _ = kr_store.merge_bundle(kr, &ticket.mesh_id, now, &rev_set)?;
    }

    bundle.verify(&ticket.mesh_id, &device_keys.node_id(), now, &rev_set)?;
    enforce_super_node_privilege_ceiling(&bundle)?;

    Ok((bundle, rev_set, kr_store, ticket))
}

/// Convenience helper combining [`read_ssh_enroll_challenge`] and [`complete_ssh_enroll_over_stdio`].
pub async fn enroll_super_node_over_stdio<R, W>(
    device_keys: &DeviceKeypair,
    default_host_name: &str,
    reader: &mut R,
    writer: &mut W,
) -> ServerResult<(CertBundle, RevocationSet, KeyRotationStore, EnrollTicketV2, String, Option<String>)>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let challenge = read_ssh_enroll_challenge(reader).await?;
    let effective_host_name = challenge
        .host_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_host_name.to_string());
    let (bundle, rev_set, kr_store, ticket) = complete_ssh_enroll_over_stdio(
        device_keys,
        &challenge,
        &effective_host_name,
        reader,
        writer,
    )
    .await?;
    Ok((
        bundle,
        rev_set,
        kr_store,
        ticket,
        effective_host_name,
        challenge.data_dir,
    ))
}

/// Persists the Admin enroller's `EndpointAddr` into `hub_peer_directory` so that
/// subsequent `keel-server run` startups automatically reconnect to the Admin peer
/// and advertise this Super-Node's capability manifest.
pub fn persist_enroller_peer(
    store: &KeelHubStore,
    bundle: &CertBundle,
    ticket: &EnrollTicketV2,
) -> ServerResult<()> {
    let enroller_node_id = NodeId::from(ticket.enroller_addr.id).to_hex();
    let display_name = if ticket.mesh_name.trim().is_empty() {
        "Admin".to_string()
    } else {
        format!("{} (Admin)", ticket.mesh_name.trim())
    };
    store.upsert_peer(&HubPeerRecord {
        node_id: enroller_node_id,
        mesh_id: bundle.mesh_id().to_hex(),
        display_name,
        role: NodeRole::Admin.as_str().to_string(),
        platform: "admin".to_string(),
        endpoint_addr: serde_json::to_value(&ticket.enroller_addr).unwrap_or(Value::Null),
        capabilities: None,
        incarnation: 1,
        presence: "online".to_string(),
        last_seen_at: Utc::now().to_rfc3339(),
    })
}

/// Live status snapshot of the running Tier-2 `SuperNodeRuntime`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperNodeStatus {
    pub service: String,
    pub version: String,
    pub host_name: String,
    pub mesh_id: String,
    pub mesh_fingerprint: String,
    pub node_id: String,
    pub role: String,
    pub granted_scopes: Vec<String>,
    pub cert_expires_at: i64,
    pub endpoint_addr: Value,
    pub uptime_secs: u64,
    pub connected_peer_count: usize,
    pub hub_stats: HubStoreStats,
    pub capabilities: NodeCapabilityManifest,
}

/// Probes host OS, arch, CPU cores, installed ops tools, and SuperNode capability tags.
pub fn probe_super_node_capabilities(
    node_id: NodeId,
    host_name: &str,
    config: &ServerConfig,
) -> NodeCapabilityManifest {
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get().min(u16::MAX as usize) as u16)
        .unwrap_or(1);

    let candidate_tools = [
        "docker",
        "git",
        "systemctl",
        "iroh-relay",
        "cargo",
        "rustc",
        "node",
        "python3",
        "curl",
    ];
    let mut tools: Vec<String> = candidate_tools
        .iter()
        .filter(|tool| binary_in_path(tool))
        .map(|t| (*t).to_string())
        .collect();

    let acp_engines = probe_acp_engines();
    let mut engines: Vec<String> = Vec::new();
    let mut any_acp_ready = false;
    for eng in &acp_engines {
        if eng.installed && !tools.iter().any(|t| t.eq_ignore_ascii_case(&eng.cli_slug)) {
            tools.push(eng.cli_slug.clone());
        }
        if eng.acp_ready {
            any_acp_ready = true;
            engines.push(eng.id.clone());
        }
    }
    engines.push("DIAGNOSTIC".to_string());
    engines.push("OPS_CLI".to_string());

    let mut tags = vec![
        format!("os:{os}"),
        format!("arch:{arch}"),
        "always-on-24x7".to_string(),
        "super-node".to_string(),
        "keel-hub".to_string(),
        "ops-bot".to_string(),
        "acp-capable".to_string(),
        "rendezvous".to_string(),
        "zero-knowledge-mailbox".to_string(),
        "lease-witness".to_string(),
    ];
    if any_acp_ready {
        tags.push("acp-bot-host".to_string());
    }
    if !config.relays.is_empty() || binary_in_path("iroh-relay") {
        tags.push("keel-relay".to_string());
    }

    let mut disk_budget = NodeDiskBudget::for_role(NodeRole::SuperNode);
    disk_budget.max_blob_cache_bytes = config.blob_quota_bytes;

    NodeCapabilityManifest {
        node_id,
        role: NodeRole::SuperNode,
        platform: NodePlatform::current(),
        os,
        arch,
        hostname: host_name.to_string(),
        cpu_cores,
        total_ram_mb: detect_total_ram_mb(),
        tools,
        engines,
        tags,
        bound_repos: Vec::new(),
        disk_budget,
        // SuperNode is strictly headless (ZERO GUI, ZERO desktop capture/input!)
        desktop_media: DesktopMediaCaps {
            can_capture_screen: false,
            can_inject_input: false,
            video_codecs: Vec::new(),
            max_fps: 0,
        },
        forwardable_ports: config.allow_tunnel_ports.clone(),
        probed_at_unix_ms: Utc::now().timestamp_millis(),
    }
}

fn binary_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

fn detect_total_ram_mb() -> u64 {
    #[cfg(target_os = "linux")]
    if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                if let Some(kb_str) = rest.split_whitespace().next() {
                    if let Ok(kb) = kb_str.parse::<u64>() {
                        return kb / 1024;
                    }
                }
            }
        }
    }
    0
}

/// Builds a hardened `LocalInboundPolicy` for a Tier-2 Super-Node (zero desktop, zero shell exec).
pub fn build_super_node_inbound_policy(config: &ServerConfig) -> LocalInboundPolicy {
    LocalInboundPolicy {
        allow_remote_exec: false,
        allow_supernode_exec: false,
        allow_supernode_tunnel: false,
        allow_tunnel_ports: config.allow_tunnel_ports.clone(),
        allow_non_loopback_tunnel: false,
        allow_desktop_view: false,
        allow_desktop_control: false,
        ephemeral_disk_budget_gb: 0,
        peer_scope_overrides: BTreeMap::new(),
    }
}

/// Headless Tier-2 Super-Node hosting a real `keel_mesh::MeshNode`, `KeelHubStore`, and `BotRunner`.
pub struct SuperNodeRuntime {
    mesh_node: Arc<MeshNode>,
    rpc_handler: Arc<SuperNodeRpcHandler>,
    store: KeelHubStore,
    bot_runner: Arc<BotRunner>,
    host_name: String,
    capabilities: NodeCapabilityManifest,
    started_at: Instant,
}

impl std::fmt::Debug for SuperNodeRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SuperNodeRuntime")
            .field("host_name", &self.host_name)
            .field("node_id", &self.mesh_node.node_id().short_id())
            .finish()
    }
}

impl SuperNodeRuntime {
    /// Starts a live `MeshNode` strictly enforcing `NodeRole::SuperNode` privilege ceilings,
    /// wires `SuperNodeRpcHandler`, and registers this SuperNode in the hub peer directory.
    pub async fn start(
        device_keys: DeviceKeypair,
        self_bundle: CertBundle,
        config: ServerConfig,
        store: KeelHubStore,
        bot_runner: Arc<BotRunner>,
        persisted_revocations: Vec<RevocationBundle>,
    ) -> ServerResult<Self> {
        enforce_super_node_privilege_ceiling(&self_bundle)?;

        let node_id = device_keys.node_id();
        let mesh_id = self_bundle.mesh_id();
        let host_name = config.host_name.clone();
        let capabilities = probe_super_node_capabilities(node_id, &host_name, &config);

        let mesh_cfg = MeshConfig {
            mesh_name: "Personal Mesh".to_string(),
            display_name: host_name.clone(),
            role: NodeRole::SuperNode,
            platform: NodePlatform::current(),
            privacy_mode: config.privacy_mode,
            relays: config.relays.clone(),
            inbound_policy: build_super_node_inbound_policy(&config),
            enable_legacy_sync_v1: false,
            heartbeat_interval_secs: 15,
            auth_timeout_secs: 15,
            disk_budget: capabilities.disk_budget.clone(),
            proxy_url: None,
        };

        let mesh_node = Arc::new(MeshNode::start(device_keys, self_bundle, mesh_cfg).await?);

        for rev in persisted_revocations {
            let _ = mesh_node.apply_revocation(rev);
        }

        let started_at = Instant::now();
        let rpc_handler = Arc::new(SuperNodeRpcHandler::new(
            mesh_id,
            node_id,
            host_name.clone(),
            store.clone(),
            bot_runner.clone(),
            capabilities.clone(),
            started_at,
        ));
        rpc_handler.attach_mesh_node(Arc::downgrade(&mesh_node));
        mesh_node.set_rpc_handler(rpc_handler.clone());

        // Register self in the persistent peer directory for visibility.
        let self_addr = mesh_node.endpoint_addr();
        let _ = store.upsert_peer(&HubPeerRecord {
            node_id: node_id.to_hex(),
            mesh_id: mesh_id.to_hex(),
            display_name: host_name.clone(),
            role: NodeRole::SuperNode.as_str().to_string(),
            platform: format!("{:?}", NodePlatform::current()).to_ascii_lowercase(),
            endpoint_addr: serde_json::to_value(&self_addr).unwrap_or(Value::Null),
            capabilities: serde_json::to_value(&capabilities).ok(),
            incarnation: 1,
            presence: "online".to_string(),
            last_seen_at: Utc::now().to_rfc3339(),
        });

        Ok(Self {
            mesh_node,
            rpc_handler,
            store,
            bot_runner,
            host_name,
            capabilities,
            started_at,
        })
    }

    pub fn mesh_node(&self) -> &Arc<MeshNode> {
        &self.mesh_node
    }

    pub fn rpc_handler(&self) -> &Arc<SuperNodeRpcHandler> {
        &self.rpc_handler
    }

    pub fn store(&self) -> &KeelHubStore {
        &self.store
    }

    pub fn bot_runner(&self) -> &Arc<BotRunner> {
        &self.bot_runner
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    pub fn capabilities(&self) -> &NodeCapabilityManifest {
        &self.capabilities
    }

    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.mesh_node.endpoint_addr()
    }

    pub fn status_snapshot(&self) -> ServerResult<SuperNodeStatus> {
        let bundle = self.mesh_node.self_bundle();
        let stats = self.store.stats()?;
        let connected_peer_count = self.mesh_node.verified_peers().len();
        Ok(SuperNodeStatus {
            service: "keel-server".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            host_name: self.host_name.clone(),
            mesh_id: self.mesh_node.mesh_id().to_hex(),
            mesh_fingerprint: self.mesh_node.mesh_id().short_fingerprint(),
            node_id: self.mesh_node.node_id().to_hex(),
            role: bundle.role().as_str().to_string(),
            granted_scopes: bundle
                .scopes()
                .to_names()
                .into_iter()
                .map(str::to_string)
                .collect(),
            cert_expires_at: bundle.leaf.payload.expires_at,
            endpoint_addr: serde_json::to_value(self.mesh_node.endpoint_addr())?,
            uptime_secs: self.started_at.elapsed().as_secs(),
            connected_peer_count,
            hub_stats: stats,
            capabilities: self.capabilities.clone(),
        })
    }

    /// Attempts one pass of connecting to all persisted non-self mesh peers (e.g. the Admin
    /// enroller) that are not currently connected, broadcasting our capability manifest once
    /// authenticated so the Admin UI marks this server online immediately.
    pub async fn connect_known_peers_once(&self) -> usize {
        let mesh_id_hex = self.mesh_node.mesh_id().to_hex();
        let self_id_hex = self.mesh_node.node_id().to_hex();
        let peers = match self.store.list_peers(Some(&mesh_id_hex)) {
            Ok(list) => list,
            Err(err) => {
                tracing::debug!(%err, "failed to load persisted mesh peers for reconnect");
                return 0;
            }
        };

        let mut newly_connected = 0usize;
        for peer in peers {
            if peer.node_id == self_id_hex {
                continue;
            }
            let Ok(peer_addr) = serde_json::from_value::<EndpointAddr>(peer.endpoint_addr.clone())
            else {
                continue;
            };
            let peer_id = NodeId::from(peer_addr.id);
            if self.mesh_node.is_peer_connected(&peer_id) {
                continue;
            }
            match self.mesh_node.connect_peer(peer_addr).await {
                Ok(peer_cert) => {
                    newly_connected += 1;
                    tracing::info!(
                        peer = %peer_id.short_id(),
                        display_name = %peer_cert.display_name(),
                        role = %peer_cert.role(),
                        "Super-Node connected to mesh peer"
                    );
                    let _ = self.store.upsert_peer(&HubPeerRecord {
                        node_id: peer_id.to_hex(),
                        mesh_id: mesh_id_hex.clone(),
                        display_name: peer_cert.display_name().to_string(),
                        role: peer_cert.role().as_str().to_string(),
                        platform: format!("{:?}", peer_cert.leaf.payload.platform)
                            .to_ascii_lowercase(),
                        endpoint_addr: peer.endpoint_addr,
                        capabilities: peer.capabilities,
                        incarnation: peer.incarnation.saturating_add(1),
                        presence: "online".to_string(),
                        last_seen_at: Utc::now().to_rfc3339(),
                    });
                }
                Err(err) => {
                    tracing::debug!(
                        peer = %peer_id.short_id(),
                        %err,
                        "Super-Node peer reconnect attempt failed (will retry)"
                    );
                }
            }
        }

        if newly_connected > 0 {
            self.mesh_node
                .broadcast_capability_manifest(self.capabilities.clone());
        }
        newly_connected
    }

    /// Spawns a background task that waits briefly for relay readiness, dials persisted peers
    /// immediately on boot, and periodically reconnects until `shutdown_rx` signals `true`.
    /// Every awaited step is raced against `shutdown_rx` so shutdown never stalls.
    pub fn spawn_peer_connector(
        self: &Arc<Self>,
        mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
        retry_interval: std::time::Duration,
    ) -> tokio::task::JoinHandle<()> {
        let runtime = Arc::clone(self);
        tokio::spawn(async move {
            if *shutdown_rx.borrow() {
                return;
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        return;
                    }
                }
                _ = runtime.mesh_node.wait_relay_ready(std::time::Duration::from_secs(3)) => {}
            }

            if *shutdown_rx.borrow() {
                return;
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        return;
                    }
                }
                _ = runtime.connect_known_peers_once() => {}
            }

            let interval = retry_interval.max(std::time::Duration::from_secs(2));
            loop {
                tokio::select! {
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = tokio::time::sleep(interval) => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        tokio::select! {
                            changed = shutdown_rx.changed() => {
                                if changed.is_err() || *shutdown_rx.borrow() {
                                    break;
                                }
                            }
                            _ = runtime.connect_known_peers_once() => {}
                        }
                    }
                }
            }
        })
    }

    /// Shuts down the live `MeshNode` router & endpoint cleanly.
    pub async fn shutdown(self) -> ServerResult<()> {
        match Arc::try_unwrap(self.mesh_node) {
            Ok(node) => {
                node.shutdown().await?;
            }
            Err(arc_node) => {
                arc_node.endpoint().close().await;
            }
        }
        Ok(())
    }
}

/// `keel/rpc/1` dispatcher mounted on the Tier-2 `SuperNode` `MeshNode`.
pub struct SuperNodeRpcHandler {
    mesh_id: MeshId,
    self_node_id: NodeId,
    host_name: String,
    store: KeelHubStore,
    bot_runner: Arc<BotRunner>,
    capabilities: NodeCapabilityManifest,
    started_at: Instant,
    mesh_node: OnceLock<Weak<MeshNode>>,
}

impl std::fmt::Debug for SuperNodeRpcHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SuperNodeRpcHandler")
            .field("host_name", &self.host_name)
            .field("node_id", &self.self_node_id.short_id())
            .finish()
    }
}

impl SuperNodeRpcHandler {
    pub fn new(
        mesh_id: MeshId,
        self_node_id: NodeId,
        host_name: String,
        store: KeelHubStore,
        bot_runner: Arc<BotRunner>,
        capabilities: NodeCapabilityManifest,
        started_at: Instant,
    ) -> Self {
        Self {
            mesh_id,
            self_node_id,
            host_name,
            store,
            bot_runner,
            capabilities,
            started_at,
            mesh_node: OnceLock::new(),
        }
    }

    pub fn attach_mesh_node(&self, node: Weak<MeshNode>) {
        let _ = self.mesh_node.set(node);
    }

    fn live_mesh_node(&self) -> Option<Arc<MeshNode>> {
        self.mesh_node.get().and_then(Weak::upgrade)
    }

    fn require_scope(caller: &CertBundle, scope: MeshScope) -> Result<(), MeshError> {
        if !caller.scopes().contains(scope) {
            return Err(MeshError::ScopeForbidden(format!(
                "caller {} ({}) lacks required scope '{scope}'",
                caller.node_id().short_id(),
                caller.role()
            )));
        }
        Ok(())
    }

    fn map_server_err(err: ServerError) -> MeshError {
        match err {
            ServerError::Mesh(m) => m,
            ServerError::PrivilegeViolation(msg) | ServerError::Unauthorized(msg) => {
                MeshError::ScopeForbidden(msg)
            }
            ServerError::QuotaExceeded {
                requested,
                available,
            } => MeshError::DiskBudgetExceeded {
                requested,
                available,
            },
            other => MeshError::ProtocolViolation(other.to_string()),
        }
    }
}

impl RpcHandler for SuperNodeRpcHandler {
    fn handle_request<'a>(
        &'a self,
        caller: &'a CertBundle,
        method: &'a str,
        params: Value,
    ) -> BoxRpcFuture<'a> {
        self.dispatch_rpc(caller, method, params, RpcStreamSender::noop())
    }

    fn handle_stream_request<'a>(
        &'a self,
        caller: &'a CertBundle,
        method: &'a str,
        params: Value,
        stream: RpcStreamSender,
    ) -> BoxRpcFuture<'a> {
        self.dispatch_rpc(caller, method, params, stream)
    }
}

impl SuperNodeRpcHandler {
    fn dispatch_rpc<'a>(
        &'a self,
        caller: &'a CertBundle,
        method: &'a str,
        params: Value,
        stream: RpcStreamSender,
    ) -> BoxRpcFuture<'a> {
        Box::pin(async move {
            if caller.mesh_id() != self.mesh_id {
                return Err(MeshError::MeshIdMismatch);
            }

            let caller_id_hex = caller.node_id().to_hex();

            match method {
                // ---- Health, Status & Capability Manifest ----
                "ping" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    Ok(json!({
                        "pong": true,
                        "nodeId": self.self_node_id.to_hex(),
                        "role": NodeRole::SuperNode.as_str(),
                        "hostName": self.host_name,
                        "callerNodeId": caller_id_hex,
                        "timestampMs": Utc::now().timestamp_millis(),
                    }))
                }

                "hub_capabilities" | "capability_manifest" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    serde_json::to_value(&self.capabilities)
                        .map_err(|e| MeshError::Serialization(e.to_string()))
                }

                "hub_status" | "host_info" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let stats = self.store.stats().map_err(Self::map_server_err)?;
                    let connected_peers = self
                        .live_mesh_node()
                        .map(|n| n.verified_peers().len())
                        .unwrap_or(0);
                    Ok(json!({
                        "service": "keel-server",
                        "version": env!("CARGO_PKG_VERSION"),
                        "hostName": self.host_name,
                        "meshId": self.mesh_id.to_hex(),
                        "meshFingerprint": self.mesh_id.short_fingerprint(),
                        "nodeId": self.self_node_id.to_hex(),
                        "role": NodeRole::SuperNode.as_str(),
                        "uptimeSecs": self.started_at.elapsed().as_secs(),
                        "connectedPeerCount": connected_peers,
                        "hubStats": stats,
                        "capabilities": self.capabilities,
                    }))
                }

                // ---- Zero-Knowledge Hub Mailbox (Events, Blobs, CAS Leases) ----
                "hub_push_events" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let batch_val = params.get("batch").cloned().unwrap_or(params);
                    let batch: EncryptedEventBatch = serde_json::from_value(batch_val)
                        .map_err(|e| MeshError::Serialization(format!("invalid EncryptedEventBatch: {e}")))?;
                    let store = self.store.clone();
                    let receipt = tokio::task::spawn_blocking(move || store.push_event_batch(batch))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    serde_json::to_value(receipt).map_err(|e| MeshError::Serialization(e.to_string()))
                }

                "hub_pull_events" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let frontier: VectorFrontier = match params.get("frontier") {
                        None | Some(Value::Null) => VectorFrontier::default(),
                        Some(Value::Object(map)) if map.is_empty() => VectorFrontier::default(),
                        Some(val) => serde_json::from_value(val.clone()).map_err(|e| {
                            MeshError::Serialization(format!("invalid VectorFrontier: {e}"))
                        })?,
                    };
                    let limit = params
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(100) as usize;
                    let mesh_filter = params
                        .get("meshId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let store = self.store.clone();
                    let batches = tokio::task::spawn_blocking(move || {
                        store.pull_event_batches(&frontier, mesh_filter.as_deref(), limit)
                    })
                    .await
                    .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                    .map_err(Self::map_server_err)?;
                    Ok(json!({ "batches": batches }))
                }

                "hub_put_blob" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let blob_val = params.get("blob").cloned().unwrap_or(params);
                    let blob: EncryptedBlob = serde_json::from_value(blob_val)
                        .map_err(|e| MeshError::Serialization(format!("invalid EncryptedBlob: {e}")))?;
                    let hash_hex = blob.blob_hash.to_hex();
                    let store = self.store.clone();
                    tokio::task::spawn_blocking(move || store.put_blob(blob))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "stored": true, "blobHash": hash_hex }))
                }

                "hub_get_blob" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let hash_str = params
                        .get("blobHash")
                        .or_else(|| params.get("hash"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation("hub_get_blob requires 'blobHash'".into())
                        })?;
                    let hash = BlobHash::from_hex(hash_str)
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?;
                    let store = self.store.clone();
                    let blob = tokio::task::spawn_blocking(move || store.get_blob(&hash))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    Ok(json!({
                        "found": blob.is_some(),
                        "blob": blob,
                    }))
                }

                "hub_cas_lease" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let req_val = params.get("request").cloned().unwrap_or(params);
                    let req: LeaseCasRequest = serde_json::from_value(req_val)
                        .map_err(|e| MeshError::Serialization(format!("invalid LeaseCasRequest: {e}")))?;
                    let store = self.store.clone();
                    let outcome = tokio::task::spawn_blocking(move || store.cas_lease(req))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    serde_json::to_value(outcome).map_err(|e| MeshError::Serialization(e.to_string()))
                }

                "hub_read_lease" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let thread_id = params
                        .get("threadId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation("hub_read_lease requires 'threadId'".into())
                        })?
                        .to_string();
                    let store = self.store.clone();
                    let lease = tokio::task::spawn_blocking(move || store.read_lease(&thread_id))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "lease": lease }))
                }

                // ---- Rendezvous Peer Directory ----
                "hub_register_peer" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let endpoint_addr = params
                        .get("endpointAddr")
                        .cloned()
                        .unwrap_or(Value::Null);
                    let capabilities = params.get("capabilities").cloned();
                    let incarnation = params
                        .get("incarnation")
                        .and_then(Value::as_u64)
                        .unwrap_or(1);
                    let presence = params
                        .get("presence")
                        .and_then(Value::as_str)
                        .unwrap_or("online")
                        .to_string();

                    // Anti-spoofing: bind peer directory entry strictly to authenticated TLS/Cert NodeId.
                    let record = HubPeerRecord {
                        node_id: caller_id_hex.clone(),
                        mesh_id: self.mesh_id.to_hex(),
                        display_name: caller.display_name().to_string(),
                        role: caller.role().as_str().to_string(),
                        platform: format!("{:?}", caller.leaf.payload.platform).to_ascii_lowercase(),
                        endpoint_addr,
                        capabilities,
                        incarnation,
                        presence,
                        last_seen_at: Utc::now().to_rfc3339(),
                    };
                    let store = self.store.clone();
                    let saved = record.clone();
                    tokio::task::spawn_blocking(move || store.upsert_peer(&saved))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "ok": true, "peer": record }))
                }

                "hub_lookup_peer" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let node_id_str = params
                        .get("nodeId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation("hub_lookup_peer requires 'nodeId'".into())
                        })?
                        .to_string();
                    let store = self.store.clone();
                    let mut peer = tokio::task::spawn_blocking(move || store.get_peer(&node_id_str))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;

                    if peer.is_none() {
                        if let Some(node) = self.live_mesh_node() {
                            if let Some(target_str) = params.get("nodeId").and_then(Value::as_str) {
                                peer = node
                                    .verified_peers()
                                    .into_iter()
                                    .find(|p| p.cert_bundle.node_id().to_hex() == target_str)
                                    .map(|vp| HubPeerRecord {
                                        node_id: vp.cert_bundle.node_id().to_hex(),
                                        mesh_id: vp.cert_bundle.mesh_id().to_hex(),
                                        display_name: vp.cert_bundle.display_name().to_string(),
                                        role: vp.cert_bundle.role().as_str().to_string(),
                                        platform: format!("{:?}", vp.cert_bundle.leaf.payload.platform)
                                            .to_ascii_lowercase(),
                                        endpoint_addr: vp
                                            .endpoint_addr
                                            .and_then(|a| serde_json::to_value(a).ok())
                                            .unwrap_or(Value::Null),
                                        capabilities: vp
                                            .capability_manifest
                                            .and_then(|c| serde_json::to_value(c).ok()),
                                        incarnation: 0,
                                        presence: "online".to_string(),
                                        last_seen_at: Utc::now().to_rfc3339(),
                                    });
                            }
                        }
                    }

                    Ok(json!({
                        "found": peer.is_some(),
                        "peer": peer,
                    }))
                }

                "hub_list_peers" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let mesh_hex = self.mesh_id.to_hex();
                    let store = self.store.clone();
                    let mut peers = tokio::task::spawn_blocking(move || {
                        store.list_peers(Some(&mesh_hex))
                    })
                    .await
                    .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                    .map_err(Self::map_server_err)?;

                    if let Some(node) = self.live_mesh_node() {
                        for vp in node.verified_peers() {
                            let nid = vp.cert_bundle.node_id().to_hex();
                            if !peers.iter().any(|p| p.node_id == nid) {
                                peers.push(HubPeerRecord {
                                    node_id: nid,
                                    mesh_id: vp.cert_bundle.mesh_id().to_hex(),
                                    display_name: vp.cert_bundle.display_name().to_string(),
                                    role: vp.cert_bundle.role().as_str().to_string(),
                                    platform: format!("{:?}", vp.cert_bundle.leaf.payload.platform)
                                        .to_ascii_lowercase(),
                                    endpoint_addr: vp
                                        .endpoint_addr
                                        .and_then(|a| serde_json::to_value(a).ok())
                                        .unwrap_or(Value::Null),
                                    capabilities: vp
                                        .capability_manifest
                                        .and_then(|c| serde_json::to_value(c).ok()),
                                    incarnation: 0,
                                    presence: "online".to_string(),
                                    last_seen_at: Utc::now().to_rfc3339(),
                                });
                            }
                        }
                    }

                    Ok(json!({ "peers": peers }))
                }

                // ---- Shared BOT Management & Execution ----
                "bot_list" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let store = self.store.clone();
                    let bots = tokio::task::spawn_blocking(move || store.list_bots())
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "bots": bots }))
                }

                "bot_upsert" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let bot_val = params.get("bot").cloned().unwrap_or(params);
                    let mut bot: SharedBotSpec = serde_json::from_value(bot_val)
                        .map_err(|e| MeshError::Serialization(format!("invalid SharedBotSpec: {e}")))?;
                    if bot.host_node_id.is_empty() {
                        bot.host_node_id = self.self_node_id.to_hex();
                    }
                    if bot.host_node_name.is_empty() {
                        bot.host_node_name = self.host_name.clone();
                    }
                    let store = self.store.clone();
                    let saved = tokio::task::spawn_blocking(move || store.upsert_bot(bot))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    serde_json::to_value(saved).map_err(|e| MeshError::Serialization(e.to_string()))
                }

                "bot_delete" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let bot_id = params
                        .get("botId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation("bot_delete requires 'botId'".into())
                        })?
                        .to_string();
                    let store = self.store.clone();
                    let deleted = tokio::task::spawn_blocking(move || store.delete_bot(&bot_id))
                        .await
                        .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "deleted": deleted }))
                }

                "bot_trigger" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let bot_id = params
                        .get("botId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation("bot_trigger requires 'botId'".into())
                        })?;
                    let prompt_override = params
                        .get("prompt")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let run = self
                        .bot_runner
                        .trigger_bot_with_prompt(
                            bot_id,
                            "rpc",
                            Some(caller_id_hex),
                            prompt_override,
                        )
                        .await
                        .map_err(Self::map_server_err)?;
                    serde_json::to_value(run).map_err(|e| MeshError::Serialization(e.to_string()))
                }

                // ---- Universal Remote ACP Interactive Bot Engine ----
                "bot_acp_list_engines" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let engines = self.bot_runner.acp_runtime().probe_engines();
                    Ok(json!({ "engines": engines }))
                }

                "bot_acp_list_sessions" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let sessions = self.bot_runner.acp_runtime().list_sessions().await;
                    Ok(json!({ "sessions": sessions }))
                }

                "bot_acp_pending_permissions" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let permissions = self
                        .bot_runner
                        .acp_runtime()
                        .list_pending_permissions()
                        .await;
                    Ok(json!({ "permissions": permissions }))
                }

                "bot_acp_prompt" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let mut req: RemoteAcpPromptRequest = serde_json::from_value(params)
                        .map_err(|e| {
                            MeshError::Serialization(format!("invalid RemoteAcpPromptRequest: {e}"))
                        })?;

                    // Hydrate omitted defaults from stored `SharedBotSpec` when present.
                    if let Ok(Some(stored_bot)) = self.store.get_bot(&req.bot_id) {
                        if req.engine.trim().is_empty() {
                            req.engine = stored_bot.engine.clone();
                        }
                        let same_engine = match (
                            AcpEngineId::from_str_lossy(&req.engine),
                            AcpEngineId::from_str_lossy(&stored_bot.engine),
                        ) {
                            (Some(a), Some(b)) => a == b,
                            _ => req
                                .engine
                                .trim()
                                .eq_ignore_ascii_case(stored_bot.engine.trim()),
                        };
                        if same_engine {
                            let explicit_model_differs = match (
                                req.model_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                                stored_bot
                                    .model_id
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty()),
                            ) {
                                (Some(m), Some(bm)) => !m.eq_ignore_ascii_case(bm),
                                (Some(_), None) => true,
                                _ => false,
                            };
                            if req.model_id.is_none() {
                                req.model_id = stored_bot.model_id.clone();
                            }
                            if req.effort.is_none() && !explicit_model_differs {
                                req.effort = stored_bot.effort.clone();
                            }
                        }
                        if req.working_dir.is_none() {
                            req.working_dir = stored_bot.working_dir.clone();
                        }
                        if req.permission_mode.is_none() {
                            req.permission_mode = Some(stored_bot.permission_mode.clone());
                        }
                        if req.system_prompt.is_none() {
                            req.system_prompt = stored_bot.system_prompt.clone();
                        }
                        if req.author.is_none() {
                            req.author = Some(stored_bot.name.clone());
                        }
                        if req.bot_handle.is_none() {
                            req.bot_handle = Some(stored_bot.handle.clone());
                        }
                    }

                    let bot_id_for_state = req.bot_id.clone();
                    let resp = self
                        .bot_runner
                        .acp_runtime()
                        .send_prompt(req, stream)
                        .await
                        .map_err(Self::map_server_err)?;

                    let now_iso = Utc::now().to_rfc3339();
                    let summary_preview: String = resp
                        .text
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("completed")
                        .trim()
                        .chars()
                        .take(160)
                        .collect();
                    let _ = self.store.update_bot_run_state(
                        &bot_id_for_state,
                        "idle",
                        Some(&now_iso),
                        Some(&summary_preview),
                    );

                    serde_json::to_value(resp)
                        .map_err(|e| MeshError::Serialization(e.to_string()))
                }

                "bot_acp_respond_permission" => {
                    Self::require_scope(caller, MeshScope::Approve)?;
                    let request_id = params
                        .get("requestId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation(
                                "bot_acp_respond_permission requires 'requestId'".into(),
                            )
                        })?;
                    let option_id = params
                        .get("optionId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation(
                                "bot_acp_respond_permission requires 'optionId'".into(),
                            )
                        })?;
                    self.bot_runner
                        .acp_runtime()
                        .respond_permission(request_id, option_id)
                        .await
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "ok": true, "requestId": request_id, "optionId": option_id }))
                }

                "bot_acp_cancel" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let thread_id = params.get("threadId").and_then(Value::as_str);
                    let session_id = params.get("sessionId").and_then(Value::as_str);
                    let cancelled = self
                        .bot_runner
                        .acp_runtime()
                        .cancel_session(thread_id, session_id)
                        .await
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "cancelled": cancelled }))
                }

                "bot_acp_close" => {
                    Self::require_scope(caller, MeshScope::Interact)?;
                    let thread_id = params.get("threadId").and_then(Value::as_str);
                    let session_id = params.get("sessionId").and_then(Value::as_str);
                    let closed = self
                        .bot_runner
                        .acp_runtime()
                        .close_session(thread_id, session_id)
                        .await
                        .map_err(Self::map_server_err)?;
                    Ok(json!({ "closed": closed }))
                }

                "bot_status" => {
                    Self::require_scope(caller, MeshScope::Read)?;
                    let bot_id = params
                        .get("botId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            MeshError::ProtocolViolation("bot_status requires 'botId'".into())
                        })?
                        .to_string();
                    let runs_limit = params
                        .get("runsLimit")
                        .and_then(Value::as_u64)
                        .unwrap_or(10) as usize;
                    let store = self.store.clone();
                    let (bot, runs) = tokio::task::spawn_blocking(move || {
                        let bot = store.get_bot(&bot_id)?;
                        let runs = store.list_bot_runs(&bot_id, runs_limit)?;
                        Ok::<_, ServerError>((bot, runs))
                    })
                    .await
                    .map_err(|e| MeshError::ProtocolViolation(e.to_string()))?
                    .map_err(Self::map_server_err)?;

                    let Some(bot) = bot else {
                        return Err(MeshError::ProtocolViolation("shared bot not found".into()));
                    };
                    Ok(json!({
                        "bot": bot,
                        "runs": runs,
                    }))
                }

                other => Err(MeshError::ProtocolViolation(format!(
                    "unhandled SuperNode RPC method '{other}'"
                ))),
            }
        })
    }
}

use crate::remote::capability_probe::{
    capability_tags_from_manifest, detect_arch, detect_free_disk_gb, detect_hostname, detect_os,
    probe_local_capabilities,
};
use crate::remote::desktop_media::DesktopMediaManager;
use crate::remote::ssh_transport::{
    enroll_server_over_ssh, validate_ssh_target, validate_ssh_transport_config, PrefixedTcpStream,
    SshAuthContext, SshRpcCallError, SshTransportClient, SshTunnelState, DIAG_SSH_CONNECTING,
    DIAG_SSH_NETWORK_UNREACHABLE,
};
use crate::store::mesh_store::enforce_role_scope_ceiling;
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPermissionOption, AcpPermissionRequestEvent, AcpPromptRequest, AcpPromptResponse,
    AcpSessionClosedEvent, AcpSessionUpdateEvent, ActiveTunnelRecord, CreateThreadRequest,
    DiskBudgetStatusSnapshot, DiskGcResult, EngineId, EphemeralDiskEntry, LocalInboundPolicy,
    MemoryQueryRequest, MeshConfigureNodeTransportRequest, MeshEnrollServerViaSshRequest,
    MeshEnrollServerViaSshResult, MeshNodeRecord, MeshNodeTransportConfig,
    MeshPrebindServerSshRequest, MeshProbeNodeTransportResult, MeshStatusSnapshot,
    MeshSyncNowRequest, MeshSyncStatusSnapshot, MeshTakeOverResult, MeshTakeOverThreadRequest,
    MeshTransportMode, OpenTunnelRequest, ProjectRun, SharedBotRecord, SharedBotRunResult,
    SshHostKeyPolicy, StreamItem, ThreadLeaseSummary, TurnMetrics, UpsertSharedBotRequest,
    DEFAULT_REMOTE_API_PORT,
};
use anyhow::{anyhow, bail, Context, Result};
use keel_mesh::enroll::MAX_MESH_NAME_BYTES;
use keel_mesh::{
    rank_candidates, validate_tunnel_target, CapabilityQuery, CertBundle, CertConstraints,
    DesktopMediaCaps, DeviceKeypair, ExecOutputChannel, FileKeyVault, KeyVault,
    LocalInboundPolicy as MeshPolicy, MemoryKeyVault, MeshConfig, MeshNode, MeshRootKey, MeshScope,
    NodeCapabilityManifest as MeshCapabilityManifest, NodeDiskBudget, NodeId as MeshNodeId,
    NodePlatform, NodeRole, PathKind, PrivacyMode, RelayEndpointSpec, RevocationSet, ScopeSet,
    ALPN_TUNNEL_V1,
};
use keel_sync::{
    DataEpochKey, EventPayload, FolderMailbox, GitRefMailbox, HybridLogicalClock, KeyRing,
    LeaseCoordinator, MemorySnippet, MeshId as SyncMeshId, NodeId as SyncNodeId, PendingNoteItem,
    ProjectKey, RehydrationInput, RehydrationPackBuilder, ResolvedDecisionItem, ShadowWipEngine,
    SkippedFile, SyncEvent, SyncEventLog, SyncMailbox, ThreadIdentitySection, VerbatimTurn,
    WorkspaceSnapshotSection, MAX_REHYDRATION_PACK_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Mutex, RwLock};
use tokio::task::JoinHandle;

const GIB_BYTES: u64 = 1024 * 1024 * 1024;
const GIB_F64: f64 = 1024.0 * 1024.0 * 1024.0;
const HOST_FREE_FLOOR_GB: f64 = 10.0;
const TUNNEL_SPLICE_BUF_BYTES: usize = 64 * 1024;
const SYNC_KEY_SLOT_ID: [u8; 16] = *b"keel.sync.key.v1";

/// Embedded canonical one-line installer/enroller script for headless Linux `keel-server`.
/// Materialized to `<data_dir>/scripts/install-keel-server.sh` so Agents can deploy over SSH
/// even when Keel is installed from a packaged bundle without a local source checkout.
pub const EMBEDDED_KEEL_SERVER_INSTALL_SCRIPT: &str =
    include_str!("../../../scripts/install-keel-server.sh");

pub fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

fn is_shell_safe_unquoted_url(raw: &str) -> bool {
    !raw.is_empty()
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-' | '_' | '~'))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerOnboardingCommands {
    pub install_script_url: String,
    pub one_line_install_command: String,
    pub ssh_pipe_fallback_command: String,
    pub manual_commands: String,
}

pub fn build_server_onboarding_commands(
    ticket_uri: &str,
    gitea_url: &str,
    gitea_repo: &str,
    host_name: Option<&str>,
    relay_url: Option<&str>,
    local_script_path: Option<&Path>,
) -> ServerOnboardingCommands {
    let base_url = gitea_url.trim().trim_end_matches('/');
    let base_url = if base_url.is_empty() {
        crate::types::DEFAULT_UPDATE_URL
    } else {
        base_url
    };
    let repo = gitea_repo.trim().trim_matches('/');
    let repo = if repo.is_empty() {
        crate::types::DEFAULT_UPDATE_REPO
    } else {
        repo
    };

    let mut env_parts = vec![format!("KEEL_ENROLL_TICKET={}", shell_single_quote(ticket_uri))];
    if let Some(hn) = host_name.map(str::trim).filter(|s| !s.is_empty()) {
        env_parts.push(format!("KEEL_HOST_NAME={}", shell_single_quote(hn)));
    }
    if let Some(ru) = relay_url.map(str::trim).filter(|s| !s.is_empty()) {
        env_parts.push(format!("KEEL_RELAY_URL={}", shell_single_quote(ru)));
    }

    let install_script_url = match crate::updater::classify_update_source(base_url) {
        crate::types::UpdateSourceKind::Github => {
            if repo != crate::types::DEFAULT_UPDATE_REPO {
                env_parts.push(format!("KEEL_REPO={}", shell_single_quote(repo)));
            }
            format!("https://github.com/{repo}/releases/latest/download/install-keel-server.sh")
        }
        crate::types::UpdateSourceKind::GithubMirror => {
            let script_url = if base_url.to_ascii_lowercase().ends_with("/latest.json") {
                format!("https://github.com/{repo}/releases/latest/download/install-keel-server.sh")
            } else {
                env_parts.push(format!("KEEL_GITHUB_URL={}", shell_single_quote(base_url)));
                format!("{base_url}/{repo}/releases/latest/download/install-keel-server.sh")
            };
            if repo != crate::types::DEFAULT_UPDATE_REPO {
                env_parts.push(format!("KEEL_REPO={}", shell_single_quote(repo)));
            }
            script_url
        }
        crate::types::UpdateSourceKind::Gitea => {
            env_parts.push("KEEL_SOURCE='gitea'".to_string());
            env_parts.push(format!("KEEL_GITEA_URL={}", shell_single_quote(base_url)));
            if repo != crate::types::DEFAULT_UPDATE_REPO {
                env_parts.push(format!("KEEL_GITEA_REPO={}", shell_single_quote(repo)));
            }
            format!("{base_url}/{repo}/raw/branch/main/scripts/install-keel-server.sh")
        }
    };
    let env_prefix = env_parts.join(" ");

    let curl_target = if is_shell_safe_unquoted_url(&install_script_url) {
        install_script_url.clone()
    } else {
        shell_single_quote(&install_script_url)
    };
    let one_line_install_command =
        format!("curl -fsSL {curl_target} | {env_prefix} bash");

    // Stream env exports + script over stdin so the one-time ticket NEVER appears in ssh argv (`ps`).
    let export_lines = env_parts
        .iter()
        .map(|kv| format!("export {kv}"))
        .collect::<Vec<_>>()
        .join("; ");
    let local_script_display = local_script_path
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "~/.keel/scripts/install-keel-server.sh".to_string());
    let ssh_pipe_fallback_command = format!(
        "{{ printf '%s\\n' {}; cat {}; }} | ssh <TARGET_HOST> bash -s",
        shell_single_quote(&export_lines),
        shell_single_quote(&local_script_display)
    );

    let host_arg = host_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(shell_single_quote)
        .unwrap_or_else(|| "\"$(hostname)\"".to_string());
    let manual_commands = format!(
        "keel-server init --host-name {host_arg}\nprintf '%s\\n' {} | keel-server enroll --ticket-stdin\nkeel-server run",
        shell_single_quote(ticket_uri)
    );

    ServerOnboardingCommands {
        install_script_url,
        one_line_install_command,
        ssh_pipe_fallback_command,
        manual_commands,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedKnownPeer {
    node_id_hex: String,
    display_name: String,
    role: String,
    endpoint_addr: iroh::EndpointAddr,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedLiveMeshState {
    version: u8,
    mesh_id_hex: String,
    mesh_name: String,
    self_cert: CertBundle,
    #[serde(default)]
    known_peers: Vec<PersistedKnownPeer>,
}

fn truncate_mesh_name_utf8(raw: &str, max_bytes: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Personal Mesh".to_string();
    }
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let out = trimmed[..end].trim();
    if out.is_empty() {
        "Personal Mesh".to_string()
    } else {
        out.to_string()
    }
}

#[cfg(not(test))]
fn resolve_mesh_http_proxy() -> Option<String> {
    let proxy = crate::acp::registry::detect_system_proxy();
    if !proxy.enabled {
        return None;
    }
    for cand in [proxy.https_proxy.as_deref(), proxy.http_proxy.as_deref()] {
        if let Some(raw) = cand.map(str::trim).filter(|s| !s.is_empty()) {
            let lower = raw.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                return Some(raw.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
fn resolve_mesh_http_proxy() -> Option<String> {
    None
}

fn to_mesh_capability_manifest(
    node_id: MeshNodeId,
    role: NodeRole,
    caps: &crate::types::NodeCapabilityManifest,
    policy: &LocalInboundPolicy,
) -> MeshCapabilityManifest {
    let tags = capability_tags_from_manifest(caps);
    MeshCapabilityManifest {
        node_id,
        role,
        platform: NodePlatform::current(),
        os: caps.os.clone(),
        arch: caps.arch.clone(),
        hostname: caps.hostname.clone(),
        cpu_cores: std::thread::available_parallelism()
            .map(|n| n.get().min(u16::MAX as usize) as u16)
            .unwrap_or(1),
        total_ram_mb: 0,
        tools: caps.tools.clone(),
        engines: caps.engines.clone(),
        tags,
        bound_repos: caps.bound_repos.clone(),
        disk_budget: NodeDiskBudget::for_role(role),
        desktop_media: DesktopMediaCaps {
            can_capture_screen: policy.allow_desktop_view,
            can_inject_input: policy.allow_desktop_view && policy.allow_desktop_control,
            video_codecs: vec!["h264".to_string()],
            max_fps: 30,
        },
        forwardable_ports: policy.allow_tunnel_ports.clone(),
        probed_at_unix_ms: chrono::Utc::now().timestamp_millis(),
    }
}

fn format_live_enroll_error(err: &keel_mesh::MeshError) -> String {
    let raw = err.to_string();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("expired") {
        return format!("配对码已过期（有效期 10 分钟），请在另一台电脑重新点击「添加设备」生成新的配对码。（{raw}）");
    }
    if lower.contains("invalid or already consumed") || lower.contains("already consumed") {
        return format!("该配对码已使用过或另一台电脑已重启 Keel（配对码一次性且仅在对方在线时有效），请在另一台电脑重新生成。（{raw}）");
    }
    if lower.contains("privacy policy") || lower.contains("blocked under") {
        return format!("当前「网络连接模式」限制了该配对码的连接方式（例如处于仅局域网或仅自建中继模式），请将两台电脑的网络模式设为「自动（推荐）」后重试。（{raw}）");
    }
    if lower.contains("relays=0") {
        return format!("未能直连另一台电脑，且该配对码未携带中继地址（对方可能未升级到最新版或未连通中继）。请确保两台电脑在同一局域网且防火墙放行 Keel，或更新双方 Keel 后重新生成配对码。（{raw}）");
    }
    if lower.contains("timed out") || lower.contains("connect failed") {
        return format!("无法连接到另一台电脑：请确认①对方 Keel 保持打开在线，②对方防火墙未拦截 Keel 网络连接，③若跨网连接，双方网络可访问中继或开启系统代理。（{raw}）");
    }
    format!("实时 P2P 配对失败：{raw}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSyncConfig {
    mailbox_mode: String,
    #[serde(default)]
    mailbox_path: Option<String>,
}

impl Default for PersistedSyncConfig {
    fn default() -> Self {
        Self {
            mailbox_mode: "folder".to_string(),
            mailbox_path: None,
        }
    }
}

struct ManagedTunnel {
    record: ActiveTunnelRecord,
    bytes_tx: Arc<AtomicU64>,
    bytes_rx: Arc<AtomicU64>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl ManagedTunnel {
    fn snapshot(&self) -> ActiveTunnelRecord {
        let mut rec = self.record.clone();
        rec.bytes_tx = self.bytes_tx.load(Ordering::Relaxed);
        rec.bytes_rx = self.bytes_rx.load(Ordering::Relaxed);
        rec
    }

    fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

/// Live registry of active loopback-only TCP forwarders (`keel/tunnel/1`).
pub struct ActiveTunnelRegistry {
    tunnels: RwLock<HashMap<String, ManagedTunnel>>,
}

impl ActiveTunnelRegistry {
    pub fn new() -> Self {
        Self {
            tunnels: RwLock::new(HashMap::new()),
        }
    }

    pub async fn list(&self) -> Vec<ActiveTunnelRecord> {
        let guard = self.tunnels.read().await;
        let mut out: Vec<ActiveTunnelRecord> = guard.values().map(ManagedTunnel::snapshot).collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.tunnel_id.cmp(&b.tunnel_id)));
        out
    }

    pub async fn close(&self, tunnel_id: &str) -> bool {
        let removed = {
            let mut guard = self.tunnels.write().await;
            guard.remove(tunnel_id)
        };
        if let Some(managed) = removed {
            managed.shutdown();
            true
        } else {
            false
        }
    }

    pub async fn close_for_node(&self, node_id: &str) -> usize {
        let target = node_id.trim();
        let removed: Vec<ManagedTunnel> = {
            let mut guard = self.tunnels.write().await;
            let keys: Vec<String> = guard
                .iter()
                .filter(|(_, m)| m.record.node_id == target)
                .map(|(k, _)| k.clone())
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(m) = guard.remove(&k) {
                    out.push(m);
                }
            }
            out
        };
        let count = removed.len();
        for managed in removed {
            managed.shutdown();
        }
        count
    }

    async fn insert(&self, managed: ManagedTunnel) {
        let mut guard = self.tunnels.write().await;
        guard.insert(managed.record.tunnel_id.clone(), managed);
    }
}

impl Default for ActiveTunnelRegistry {
    fn default() -> Self {
        Self::new()
    }
}

struct RemoteBotAcpTurnOutcome {
    session_id: String,
    acp_session_id: Option<String>,
    text: String,
    thought: Option<String>,
    duration_ms: u64,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    total_tokens: Option<u64>,
    model: Option<String>,
    effort: Option<String>,
}

struct SyncEngineState {
    config: PersistedSyncConfig,
    event_log: SyncEventLog,
    hlc: HybridLogicalClock,
    key_ring: KeyRing,
    next_origin_seq: u64,
    pushed_fingerprints: HashMap<String, String>,
    last_synced_at: Option<String>,
}

/// Live M3 Personal Mesh Runtime hosting:
/// - `keel_mesh` cryptographic identity (`FileKeyVault` + `DeviceKeypair`) & optional running `MeshNode`
/// - `ActiveTunnelRegistry` managing real loopback-only TCP listeners with strict SSRF guard
/// - Real `keel_sync` E2EE mailbox sync (`FolderMailbox` / `GitRefMailbox`), 2-Tree `ShadowWipEngine`,
///   `LeaseCoordinator`, and bounded `<= 32 KiB` `ContextRehydrationPack`
/// - Real `~/.keel/ephemeral/` disk budget scanner + LRU GC (`Pinned` & `Primary` repos never touched)
/// TTL for cached local capability manifest (`probe_local_capabilities`) so event-driven
/// `mesh_get_status` / `mesh_list_nodes` refreshes never spam `scutil` / `df` / `powershell`
/// subprocesses or PATH scans.
const LOCAL_CAPS_CACHE_TTL: Duration = Duration::from_secs(60);

pub struct MeshRuntime {
    store: Arc<Store>,
    events: Arc<dyn EventSink>,
    acp: Option<Arc<crate::acp::AcpRouter>>,
    vault: Arc<dyn KeyVault>,
    device_keys: DeviceKeypair,
    live_node: RwLock<Option<Arc<MeshNode>>>,
    live_node_sync: Arc<std::sync::RwLock<Option<Arc<MeshNode>>>>,
    ssh_transport: Arc<SshTransportClient>,
    cached_caps: RwLock<Option<(Instant, crate::types::NodeCapabilityManifest)>>,
    caps_refresh_lock: Mutex<()>,
    caps_cache_gen: AtomicU64,
    tunnels: Arc<ActiveTunnelRegistry>,
    desktop_media: Arc<DesktopMediaManager>,
    sync_state: Mutex<SyncEngineState>,
    remote_permissions: Arc<std::sync::RwLock<HashMap<String, MeshNodeId>>>,
    remote_active_threads: Arc<std::sync::RwLock<HashMap<String, MeshNodeId>>>,
    remote_active_sessions: Arc<std::sync::RwLock<HashMap<String, MeshNodeId>>>,
}

/// Unified duplex TCP stream for `open_peer_tcp_stream` across SSH Upgrade and `iroh` QUIC.
pub enum PeerTcpStream {
    Ssh(PrefixedTcpStream),
    Quic(keel_mesh::DuplexQuicStream),
}

impl tokio::io::AsyncRead for PeerTcpStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Ssh(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            Self::Quic(q) => std::pin::Pin::new(q).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for PeerTcpStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Ssh(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            Self::Quic(q) => std::pin::Pin::new(q).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Ssh(s) => std::pin::Pin::new(s).poll_flush(cx),
            Self::Quic(q) => std::pin::Pin::new(q).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Ssh(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            Self::Quic(q) => std::pin::Pin::new(q).poll_shutdown(cx),
        }
    }
}

impl MeshRuntime {
    pub fn new(store: Arc<Store>, events: Arc<dyn EventSink>) -> Self {
        let vault_dir = store.data_dir().join("mesh-vault");
        let vault: Arc<dyn KeyVault> = match FileKeyVault::new(&vault_dir) {
            Ok(file_vault) => Arc::new(file_vault),
            Err(err) => {
                tracing::warn!("Falling back to MemoryKeyVault (vault init error: {err})");
                Arc::new(MemoryKeyVault::new())
            }
        };

        let device_keys = vault
            .load_or_create_device_keys()
            .unwrap_or_else(|_| DeviceKeypair::generate());

        let sync_epoch_key = load_or_create_sync_epoch_key(vault.as_ref());
        let key_ring = KeyRing::new(sync_epoch_key);

        let sync_cfg = load_persisted_sync_config(store.data_dir());
        let initial_node_id = SyncNodeId::new(device_keys.node_id().to_hex());
        let desktop_media = Arc::new(DesktopMediaManager::new(store.clone(), events.clone()));
        let live_node_sync: Arc<std::sync::RwLock<Option<Arc<MeshNode>>>> =
            Arc::new(std::sync::RwLock::new(None));
        let ssh_transport = Arc::new(SshTransportClient::new(
            store.data_dir().clone(),
            device_keys.clone(),
        ));
        {
            let node_ref = live_node_sync.clone();
            ssh_transport.set_auth_lookup(Arc::new(move || {
                let guard = node_ref.read().ok()?;
                let node = guard.as_ref()?;
                Some(SshAuthContext {
                    mesh_id: node.mesh_id(),
                    self_bundle: node.self_bundle(),
                    revocations: node.revocations_snapshot(),
                })
            }));
        }
        {
            let events_cb = events.clone();
            ssh_transport.set_on_status_change(Arc::new(move |snap| {
                events_cb.emit_json(
                    "mesh:status_updated",
                    json!({
                        "reason": "ssh_transport_changed",
                        "nodeId": snap.node_id,
                        "state": snap.state.as_str(),
                        "pathKind": if snap.state == SshTunnelState::Ready {
                            Some("ssh_direct")
                        } else {
                            None
                        },
                        "rttMs": snap.rtt_ms,
                        "diagCode": snap.diag_code,
                    }),
                );
            }));
        }

        // Self-heal stale `localhost` self display_name and any local/native Bots orphaned
        // by an earlier mesh identity switch (`sync_live_self_identity`).
        let canonical_host = crate::remote::capability_probe::detect_hostname();
        let host_aliases = crate::remote::capability_probe::detect_local_hostname_aliases();
        let _ = store.reconcile_local_self_identity_and_bots(&canonical_host, &host_aliases);

        Self {
            store,
            events,
            acp: None,
            vault,
            device_keys,
            live_node: RwLock::new(None),
            live_node_sync,
            ssh_transport,
            cached_caps: RwLock::new(None),
            caps_refresh_lock: Mutex::new(()),
            caps_cache_gen: AtomicU64::new(0),
            tunnels: Arc::new(ActiveTunnelRegistry::new()),
            desktop_media,
            sync_state: Mutex::new(SyncEngineState {
                config: sync_cfg,
                event_log: SyncEventLog::new(),
                hlc: HybridLogicalClock::new(initial_node_id),
                key_ring,
                next_origin_seq: 1,
                pushed_fingerprints: HashMap::new(),
                last_synced_at: None,
            }),
            remote_permissions: Arc::new(std::sync::RwLock::new(HashMap::new())),
            remote_active_threads: Arc::new(std::sync::RwLock::new(HashMap::new())),
            remote_active_sessions: Arc::new(std::sync::RwLock::new(HashMap::new())),
        }
    }

    pub fn ssh_transport(&self) -> &Arc<SshTransportClient> {
        &self.ssh_transport
    }

    /// Returns a TTL-cached local `NodeCapabilityManifest` (60s) with single-flight refresh
    /// coalescing and generation-checked write-back so concurrent invalidations are never clobbered.
    pub async fn cached_local_capabilities(&self) -> crate::types::NodeCapabilityManifest {
        {
            let guard = self.cached_caps.read().await;
            if let Some((fetched_at, ref manifest)) = *guard {
                if fetched_at.elapsed() < LOCAL_CAPS_CACHE_TTL {
                    return manifest.clone();
                }
            }
        }
        let _refresh_guard = self.caps_refresh_lock.lock().await;
        {
            let guard = self.cached_caps.read().await;
            if let Some((fetched_at, ref manifest)) = *guard {
                if fetched_at.elapsed() < LOCAL_CAPS_CACHE_TTL {
                    return manifest.clone();
                }
            }
        }
        let cache_gen = self.caps_cache_gen.load(Ordering::Acquire);
        let fresh = probe_local_capabilities(self.store.clone()).await;
        let mut guard = self.cached_caps.write().await;
        if self.caps_cache_gen.load(Ordering::Acquire) == cache_gen {
            *guard = Some((Instant::now(), fresh.clone()));
        }
        fresh
    }

    /// Forces a fresh `probe_local_capabilities()` scan and updates the runtime cache.
    pub async fn refresh_local_capabilities(&self) -> crate::types::NodeCapabilityManifest {
        let _refresh_guard = self.caps_refresh_lock.lock().await;
        let cache_gen = self.caps_cache_gen.load(Ordering::Acquire);
        let fresh = probe_local_capabilities(self.store.clone()).await;
        let mut guard = self.cached_caps.write().await;
        if self.caps_cache_gen.load(Ordering::Acquire) == cache_gen {
            *guard = Some((Instant::now(), fresh.clone()));
        }
        fresh
    }

    /// Invalidates the cached capability manifest (e.g. after inbound policy or disk GC updates).
    pub async fn invalidate_capabilities_cache(&self) {
        self.caps_cache_gen.fetch_add(1, Ordering::AcqRel);
        let mut guard = self.cached_caps.write().await;
        *guard = None;
    }

    pub fn emit_mesh_status_updated(&self, reason: &str, node_id: Option<&str>) {
        self.events.emit_json(
            "mesh:status_updated",
            json!({
                "reason": reason,
                "nodeId": node_id,
            }),
        );
    }

    pub fn shutdown_all_ssh_tunnels_sync(&self) {
        self.ssh_transport.shutdown_all_sync();
    }

    pub async fn shutdown_all_ssh_tunnels(&self) {
        self.ssh_transport.shutdown_all().await;
    }

    pub async fn stop_ssh_tunnel_for_node(&self, node_id: &str) {
        self.ssh_transport.stop_node(node_id).await;
    }

    /// Reconciles background SSH tunnels for all non-revoked nodes configured with `auto`/`ssh`.
    pub async fn reconcile_ssh_tunnels_from_store(&self) {
        let configs = match self.store.list_node_transports() {
            Ok(list) => list,
            Err(_) => return,
        };
        if configs.is_empty() {
            return;
        }
        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        let revoked_ids: HashSet<String> = known_nodes
            .into_iter()
            .filter(|n| n.is_revoked)
            .map(|n| n.node_id)
            .collect();
        for cfg in configs {
            if revoked_ids.contains(&cfg.node_id)
                || cfg.transport_mode == MeshTransportMode::P2p
                || cfg
                    .ssh_target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                self.ssh_transport.stop_node_if_tracked(&cfg.node_id).await;
            } else {
                let _ = self.ssh_transport.reconcile_node_config(cfg).await;
            }
        }
    }

    pub fn with_acp(mut self, acp: Arc<crate::acp::AcpRouter>) -> Self {
        self.acp = Some(acp);
        self
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn desktop_media(&self) -> &Arc<DesktopMediaManager> {
        &self.desktop_media
    }

    pub async fn live_mesh_node(&self) -> Option<Arc<MeshNode>> {
        self.live_node.read().await.clone()
    }

    pub fn device_node_id(&self) -> MeshNodeId {
        self.device_keys.node_id()
    }

    pub fn ephemeral_root(&self) -> PathBuf {
        self.store.data_dir().join("ephemeral")
    }

    fn live_state_path(&self) -> PathBuf {
        self.store
            .data_dir()
            .join("mesh-vault")
            .join("live_state.v2.json")
    }

    /// Returns true if this desktop instance has a persisted live mesh certificate/state on disk.
    pub fn has_persisted_live_state(&self) -> bool {
        self.live_state_path().is_file()
    }

    fn load_persisted_live_state(&self) -> Option<PersistedLiveMeshState> {
        let path = self.live_state_path();
        let raw = std::fs::read_to_string(&path).ok()?;
        let parsed: PersistedLiveMeshState = serde_json::from_str(&raw).ok()?;
        let now = chrono::Utc::now().timestamp();
        let mesh_id = parsed.self_cert.mesh_id();
        if parsed
            .self_cert
            .verify(&mesh_id, &self.device_keys.node_id(), now, &RevocationSet::new())
            .is_err()
        {
            return None;
        }
        Some(parsed)
    }

    fn save_persisted_live_state(&self, state: &PersistedLiveMeshState) -> Result<()> {
        let path = self.live_state_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json_bytes = serde_json::to_vec_pretty(state)?;
        let tmp = path.with_file_name(format!(
            ".live_state.v2.json.tmp.{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&tmp, &json_bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &path).with_context(|| {
            let _ = std::fs::remove_file(&tmp);
            format!("failed to persist live mesh state '{}'", path.display())
        })?;
        Ok(())
    }

    fn spawn_reconnect_known_peers(
        node: Arc<MeshNode>,
        store: Arc<Store>,
        events: Arc<dyn EventSink>,
        peers: Vec<PersistedKnownPeer>,
    ) {
        if peers.is_empty() {
            return;
        }
        tokio::spawn(async move {
            node.wait_relay_ready(Duration::from_secs(4)).await;
            let policy = store.get_inbound_policy().unwrap_or_default();
            let caps = probe_local_capabilities(store.clone()).await;
            let manifest = to_mesh_capability_manifest(
                node.node_id(),
                node.self_bundle().role(),
                &caps,
                &policy,
            );
            for peer in peers {
                match node.connect_peer(peer.endpoint_addr.clone()).await {
                    Ok(cert) => {
                        tracing::info!(
                            peer = %cert.display_name(),
                            node_id = %peer.node_id_hex,
                            "Reconnected to persisted Keel Connect peer"
                        );
                        node.broadcast_capability_manifest(manifest.clone());
                        events.emit_json(
                            "mesh:status_updated",
                            json!({
                                "reason": "peer_reconnected",
                                "nodeId": peer.node_id_hex,
                            }),
                        );
                    }
                    Err(err) => {
                        tracing::debug!(
                            peer = %peer.display_name,
                            node_id = %peer.node_id_hex,
                            %err,
                            "Persisted Keel Connect peer currently unreachable on startup"
                        );
                    }
                }
            }
        });
    }

    /// Materializes the bundled `install-keel-server.sh` script under `<data_dir>/scripts/`
    /// with executable permissions (`0o755` on Unix) so Agents can always deploy it via SSH
    /// even when running from a packaged desktop app without a local source checkout.
    pub fn ensure_local_server_install_script(&self) -> Result<PathBuf> {
        let scripts_dir = self.store.data_dir().join("scripts");
        std::fs::create_dir_all(&scripts_dir)
            .with_context(|| format!("failed to create scripts dir '{}'", scripts_dir.display()))?;
        let script_path = scripts_dir.join("install-keel-server.sh");
        let needs_write = match std::fs::read_to_string(&script_path) {
            Ok(existing) => existing != EMBEDDED_KEEL_SERVER_INSTALL_SCRIPT,
            Err(_) => true,
        };
        if needs_write {
            let tmp_path = scripts_dir.join(format!(
                ".install-keel-server.sh.tmp.{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::write(&tmp_path, EMBEDDED_KEEL_SERVER_INSTALL_SCRIPT).with_context(|| {
                format!("failed to write temp script '{}'", tmp_path.display())
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755));
            }
            std::fs::rename(&tmp_path, &script_path).with_context(|| {
                let _ = std::fs::remove_file(&tmp_path);
                format!(
                    "failed to atomically replace '{}'",
                    script_path.display()
                )
            })?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755));
        }
        Ok(script_path)
    }

    /// Ensures the local SQLite mesh identity exists (zero-friction auto-init for MCP callers).
    pub async fn ensure_mesh_identity_initialized(&self) -> Result<()> {
        let caps = probe_local_capabilities(self.store.clone()).await;
        let status = self.store.get_mesh_status(caps.clone(), None)?;
        if !status.initialized {
            self.store
                .init_mesh_identity(Some("Keel Connect".to_string()), caps, None)?;
        }
        Ok(())
    }

    /// Starts (or returns the already-running) live `keel_mesh::MeshNode` backed by this
    /// runtime's `DeviceKeypair` and persisted `CertBundle` / sealed `MeshRootKey` entropy.
    pub async fn ensure_live_mesh_node(&self) -> Result<Arc<MeshNode>> {
        if let Some(existing) = self.live_node.read().await.as_ref() {
            return Ok(existing.clone());
        }

        let policy = self.store.get_inbound_policy().unwrap_or_default();
        let mesh_policy = to_keel_mesh_policy(&policy);
        let privacy_mode = to_keel_mesh_privacy_mode(&policy.privacy_mode);
        let proxy_url = resolve_mesh_http_proxy();
        let display_name = detect_hostname();

        let (self_bundle, mesh_name, known_peers) =
            if let Some(persisted) = self.load_persisted_live_state() {
                (
                    persisted.self_cert,
                    truncate_mesh_name_utf8(&persisted.mesh_name, MAX_MESH_NAME_BYTES),
                    persisted.known_peers,
                )
            } else {
                let (root_key, _phrase) = MeshRootKey::generate("")
                    .map_err(|e| anyhow!("failed to generate keel-mesh root key: {e}"))?;
                let mesh_id = root_key.mesh_id();
                let _ = self
                    .vault
                    .store_sealed_root_entropy(&mesh_id, &root_key.entropy());

                let now_secs = chrono::Utc::now().timestamp();
                let bundle = CertBundle::issue_by_root(
                    &root_key,
                    self.device_keys.node_id(),
                    self.device_keys.enc_pubkey(),
                    NodeRole::Admin,
                    NodePlatform::current(),
                    display_name.clone(),
                    NodeRole::Admin.default_scopes(),
                    now_secs,
                    NodeRole::Admin.default_cert_ttl_secs(),
                    1,
                    CertConstraints::default(),
                )
                .map_err(|e| anyhow!("failed to issue keel-mesh self cert: {e}"))?;

                let raw_name = self
                    .store
                    .get_mesh_status(
                        crate::types::NodeCapabilityManifest {
                            os: detect_os().to_string(),
                            arch: detect_arch().to_string(),
                            hostname: display_name.clone(),
                            tools: Vec::new(),
                            engines: Vec::new(),
                            bound_repos: Vec::new(),
                            free_disk_gb: 0.0,
                            disk_budget_gb: policy.ephemeral_disk_budget_gb,
                            probed_at: chrono::Utc::now().to_rfc3339(),
                        },
                        None,
                    )
                    .ok()
                    .map(|s| s.mesh_name)
                    .unwrap_or_default();
                let clean_mesh_name = truncate_mesh_name_utf8(&raw_name, MAX_MESH_NAME_BYTES);

                let _ = self.save_persisted_live_state(&PersistedLiveMeshState {
                    version: 2,
                    mesh_id_hex: mesh_id.to_hex(),
                    mesh_name: clean_mesh_name.clone(),
                    self_cert: bundle.clone(),
                    known_peers: Vec::new(),
                });
                (bundle, clean_mesh_name, Vec::new())
            };

        let role = self_bundle.role();
        let config = MeshConfig {
            mesh_name,
            display_name,
            role,
            platform: NodePlatform::current(),
            privacy_mode,
            relays: Vec::new(),
            inbound_policy: mesh_policy,
            enable_legacy_sync_v1: false,
            heartbeat_interval_secs: 15,
            auth_timeout_secs: 15,
            disk_budget: NodeDiskBudget::for_role(role),
            proxy_url,
        };

        let node = Arc::new(
            MeshNode::start(self.device_keys.clone(), self_bundle, config)
                .await
                .map_err(|e| anyhow!("failed to start live keel-mesh node: {e}"))?,
        );
        self.desktop_media.attach_live_node_handlers(&node);

        let mut guard = self.live_node.write().await;
        if let Some(existing) = guard.as_ref().cloned() {
            // Another caller raced and started the live node first; close our duplicate cleanly.
            drop(guard);
            if let Ok(owned) = Arc::try_unwrap(node) {
                let _ = owned.shutdown().await;
            }
            return Ok(existing);
        }
        *guard = Some(node.clone());
        drop(guard);
        if let Ok(mut sync_guard) = self.live_node_sync.write() {
            *sync_guard = Some(node.clone());
        }

        if !known_peers.is_empty() {
            Self::spawn_reconnect_known_peers(
                node.clone(),
                self.store.clone(),
                self.events.clone(),
                known_peers,
            );
        }
        self.reconcile_ssh_tunnels_from_store().await;
        self.ssh_transport.wake_all_nodes().await;
        self.emit_mesh_status_updated("live_node_ready", None);

        Ok(node)
    }

    /// Issues a live `keel_mesh::EnrollTicketV2` (Postcard + real QUIC `EndpointAddr`)
    /// backed by the running `MeshNode`, so both headless `keel-server enroll --ticket-stdin`
    /// and desktop/mobile peers can complete real end-to-end enrollment.
    pub async fn create_live_enroll_ticket(
        &self,
        target_role: &str,
        requested_scopes: Option<&[String]>,
        ttl_secs: i64,
    ) -> Result<crate::types::MeshEnrollTicketResult> {
        let node = self.ensure_live_mesh_node().await?;
        let self_bundle = node.self_bundle();
        if self_bundle.role() != NodeRole::Admin {
            bail!("NON_ADMIN_ENROLLER: 当前电脑已作为成员节点加入其他设备网络，请在主控电脑（管理员节点）上点击「添加设备」生成新的配对码");
        }
        // Wait briefly so freshly started nodes finish connecting to their home relay before
        // embedding EndpointAddr in EnrollTicketV2 (needed for cross-NAT PC / Linux pairing).
        node.wait_relay_ready(Duration::from_secs(6)).await;

        let caps = probe_local_capabilities(self.store.clone()).await;
        let self_scopes: Vec<String> = self_bundle
            .scopes()
            .to_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        let mesh_name = self
            .load_persisted_live_state()
            .map(|s| s.mesh_name)
            .unwrap_or_else(|| "Keel Connect".to_string());
        let active_relay = node
            .endpoint_addr()
            .relay_urls()
            .next()
            .map(|u| u.to_string());
        if let Err(err) = self.store.sync_live_self_identity(
            &node.mesh_id().to_hex(),
            &mesh_name,
            &node.node_id().to_hex(),
            &hex::encode(self.device_keys.enc_pubkey()),
            self_bundle.role().as_str(),
            &self_scopes,
            &caps,
            active_relay,
            self_bundle.leaf.payload.issued_at,
            self_bundle.leaf.payload.expires_at,
            self_bundle.leaf.payload.epoch,
        ) {
            tracing::warn!("sync_live_self_identity failed while issuing ticket: {err}");
        }

        let role = parse_node_role(target_role);
        let scope_set = match requested_scopes {
            Some(list) if !list.is_empty() => parse_keel_mesh_scopes(list),
            _ => role.default_scopes(),
        };
        if role == NodeRole::Mobile {
            return crate::remote::workstation_bridge::create_mobile_pair_ticket(
                self, &node, &mesh_name, scope_set, ttl_secs,
            )
            .await;
        }
        let ticket = node
            .create_enroll_ticket(role, scope_set, ttl_secs)
            .map_err(|e| anyhow!("live MeshNode create_enroll_ticket failed: {e}"))?;
        let ticket_uri = ticket
            .to_uri()
            .map_err(|e| anyhow!("encode live EnrollTicketV2 URI failed: {e}"))?;
        let sas_code = ticket.ticket_sas_code();
        let expires_at = chrono::DateTime::<chrono::Utc>::from_timestamp(ticket.expires_at, 0)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        Ok(crate::types::MeshEnrollTicketResult {
            ticket_uri,
            sas_code,
            expires_at,
            target_role: role.as_str().to_string(),
        })
    }

    /// Synchronizes all peers authenticated on the live `MeshNode` (including newly enrolled
    /// headless Linux `keel-server` SuperNodes and paired personal PCs) into SQLite `mesh_node_certs`.
    pub async fn sync_live_peers_into_store(&self) {
        let Some(node) = self.live_node.read().await.clone() else {
            if self.has_persisted_live_state() {
                self.reconcile_ssh_tunnels_from_store().await;
            }
            return;
        };
        let mesh_id_hex = node.mesh_id().to_hex();
        let existing_node_ids: HashSet<String> = self
            .store
            .list_mesh_nodes(None)
            .unwrap_or_default()
            .into_iter()
            .map(|n| n.node_id)
            .collect();
        let peers = node.verified_peers();
        for peer in peers {
            let bundle = &peer.cert_bundle;
            let peer_id = bundle.node_id();
            let node_id_hex = peer_id.to_hex();
            let role = bundle.role().as_str();
            let platform = match bundle.leaf.payload.platform {
                NodePlatform::MacOs => "macos",
                NodePlatform::Windows => "windows",
                NodePlatform::Linux => "linux",
                NodePlatform::Ios => "ios",
                NodePlatform::Android => "android",
                NodePlatform::Unknown => "unknown",
            };
            let scopes: Vec<String> = bundle
                .scopes()
                .to_names()
                .into_iter()
                .map(str::to_string)
                .collect();
            let connected = node.is_peer_connected(&peer_id);
            let telemetry = node.peer_telemetry(&peer_id);
            let path_kind = if !connected {
                "offline"
            } else if let Some(ref t) = telemetry {
                match t.path_kind {
                    PathKind::SshDirect => "ssh_direct",
                    PathKind::LanDirect => "lan_direct",
                    PathKind::WanDirect => "wan_direct",
                    PathKind::PrivateRelay => "private_relay",
                    PathKind::PublicRelay => "public_relay",
                    PathKind::Offline => "offline",
                }
            } else {
                "lan_direct"
            };
            let rtt_ms = telemetry.and_then(|t| t.rtt_ms);
            let (os, arch, caps, bound_repos) = if let Some(ref m) = peer.capability_manifest {
                (
                    m.os.clone(),
                    m.arch.clone(),
                    m.tags.clone(),
                    m.bound_repos.clone(),
                )
            } else {
                (
                    platform.to_string(),
                    "unknown".to_string(),
                    Vec::new(),
                    Vec::new(),
                )
            };

            if let Err(err) = self.store.upsert_live_mesh_peer(
                &mesh_id_hex,
                &node_id_hex,
                role,
                platform,
                bundle.display_name(),
                &scopes,
                &os,
                &arch,
                connected,
                path_kind,
                rtt_ms,
                &caps,
                &bound_repos,
                bundle.leaf.payload.issued_at,
                bundle.leaf.payload.expires_at,
                bundle.leaf.payload.epoch,
            ) {
                tracing::warn!(
                    node_id = %node_id_hex,
                    "upsert_live_mesh_peer failed during live peer sync: {err}"
                );
            } else if role == "super_node" && !existing_node_ids.contains(&node_id_hex) {
                // Auto-apply pending SSH pre-bind ONLY to a newly discovered `super_node`
                // (prevents an already-enrolled super_node without SSH config from stealing it).
                if self.store.get_node_transport(&node_id_hex).ok().flatten().is_none() {
                    if let Ok(Some(prebind)) = self.store.take_pending_ssh_prebind() {
                        let cfg = MeshNodeTransportConfig {
                            node_id: node_id_hex.clone(),
                            transport_mode: MeshTransportMode::Auto,
                            ssh_target: Some(prebind.ssh_target),
                            ssh_port: prebind.ssh_port,
                            ssh_identity_file: prebind.ssh_identity_file,
                            remote_api_port: prebind
                                .remote_api_port
                                .filter(|&p| p > 0)
                                .unwrap_or(DEFAULT_REMOTE_API_PORT),
                            host_key_policy: prebind.host_key_policy.unwrap_or_default(),
                        };
                        if let Ok(validated) = validate_ssh_transport_config(&cfg) {
                            if let Ok(saved) = self.store.upsert_node_transport(&validated) {
                                let _ = self.ssh_transport.apply_node_config(saved).await;
                            }
                        }
                    }
                }
            }
        }
        self.reconcile_ssh_tunnels_from_store().await;
    }

    /// Merges live `SshTransportClient` state (`ssh_direct`, `rtt_ms`, degradation diagnostics)
    /// onto `MeshNodeRecord`s returned to the UI and capability ranker.
    pub async fn enrich_nodes_with_transport_telemetry(&self, nodes: &mut [MeshNodeRecord]) {
        let statuses = self.ssh_transport.all_statuses().await;
        for node in nodes.iter_mut() {
            if node.is_self || node.is_revoked {
                continue;
            }
            let mode = node.transport_mode.unwrap_or(MeshTransportMode::P2p);
            let has_ssh = node
                .ssh_target
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some();
            if mode == MeshTransportMode::P2p || !has_ssh {
                node.transport_diag_code = None;
                node.transport_warning = None;
                continue;
            }
            if let Some(snap) = statuses.get(&node.node_id) {
                match snap.state {
                    SshTunnelState::Ready => {
                        node.online = true;
                        node.path_kind = "ssh_direct".to_string();
                        node.rtt_ms = snap.rtt_ms;
                        node.transport_diag_code = None;
                        node.transport_warning = None;
                    }
                    SshTunnelState::Connecting => {
                        if mode == MeshTransportMode::Ssh {
                            node.online = false;
                            node.path_kind = "offline".to_string();
                            node.rtt_ms = None;
                        }
                        node.transport_diag_code = snap
                            .diag_code
                            .clone()
                            .or_else(|| Some(DIAG_SSH_CONNECTING.to_string()));
                        node.transport_warning = snap
                            .warning
                            .clone()
                            .or_else(|| Some("正在建立 SSH 隧道连接…".to_string()));
                    }
                    _ => {
                        if mode == MeshTransportMode::Ssh {
                            node.online = false;
                            node.path_kind = "offline".to_string();
                            node.rtt_ms = None;
                        }
                        node.transport_diag_code = snap.diag_code.clone();
                        node.transport_warning = snap.warning.clone();
                    }
                }
            } else if mode == MeshTransportMode::Ssh {
                node.online = false;
                node.path_kind = "offline".to_string();
                node.rtt_ms = None;
                node.transport_diag_code = Some(DIAG_SSH_CONNECTING.to_string());
                node.transport_warning = Some("SSH 隧道尚未就绪".to_string());
            }
        }
    }

    /// Enriches all nodes inside a `MeshStatusSnapshot` with live SSH transport telemetry and
    /// recomputes `online_count` so every Tauri IPC command matches MCP `keel_mesh_list_nodes`.
    pub async fn enrich_status_snapshot(&self, status: &mut MeshStatusSnapshot) {
        self.enrich_nodes_with_transport_telemetry(&mut status.nodes)
            .await;
        status.online_count = status
            .nodes
            .iter()
            .filter(|n| n.online && !n.is_revoked)
            .count();
    }

    /// Unified live mesh status snapshot used by desktop UI IPC (`mesh_get_status`) so UI and MCP
    /// share the exact same live peer sync + SSH transport enrichment pipeline.
    pub async fn get_mesh_status_live(
        &self,
        self_caps: crate::types::NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshStatusSnapshot> {
        self.sync_live_peers_into_store().await;
        let mut status = self.store.get_mesh_status(self_caps, relay_url)?;
        self.enrich_status_snapshot(&mut status).await;
        Ok(status)
    }

    /// Unified live node list used by desktop UI IPC (`mesh_list_nodes`).
    pub async fn list_mesh_nodes_for_ipc(
        &self,
        self_caps: &crate::types::NodeCapabilityManifest,
    ) -> Result<Vec<MeshNodeRecord>> {
        self.sync_live_peers_into_store().await;
        let mut nodes = self.store.list_mesh_nodes(Some(self_caps))?;
        self.enrich_nodes_with_transport_telemetry(&mut nodes).await;
        Ok(nodes)
    }

    /// Configures per-node SSH/P2P transport (`mesh_node_transports`), hot-reloads `SshTransportClient`,
    /// and returns a refreshed `MeshStatusSnapshot`.
    pub async fn configure_node_transport(
        &self,
        req: MeshConfigureNodeTransportRequest,
        self_caps: crate::types::NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshStatusSnapshot> {
        let node_id = req.node_id.trim().to_string();
        if node_id.is_empty() {
            bail!("nodeId 不能为空");
        }
        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        if let Some(node) = known_nodes.iter().find(|n| n.node_id == node_id) {
            if node.is_self {
                bail!("不能为本机节点配置 SSH 通道");
            }
            if node.is_revoked {
                bail!("NODE_REVOKED: 节点已移除，无法配置传输通道");
            }
        }

        let existing = self.store.get_node_transport(&node_id).ok().flatten();
        let cfg = MeshNodeTransportConfig {
            node_id: node_id.clone(),
            transport_mode: req.transport_mode,
            ssh_target: req
                .ssh_target
                .or_else(|| existing.as_ref().and_then(|e| e.ssh_target.clone())),
            ssh_port: req.ssh_port,
            ssh_identity_file: req.ssh_identity_file,
            remote_api_port: req
                .remote_api_port
                .filter(|&p| p > 0)
                .unwrap_or_else(|| {
                    existing
                        .as_ref()
                        .map(|e| e.remote_api_port)
                        .unwrap_or(DEFAULT_REMOTE_API_PORT)
                }),
            host_key_policy: req.host_key_policy.unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|e| e.host_key_policy)
                    .unwrap_or(SshHostKeyPolicy::AcceptNew)
            }),
        };

        let validated = validate_ssh_transport_config(&cfg)?;
        let saved = self.store.upsert_node_transport(&validated)?;

        if saved.transport_mode != MeshTransportMode::P2p && saved.ssh_target.is_some() {
            // Ensure local MeshNode is booted so supervisor can sign `/v1/mesh/rpc` pings.
            let _ = self.ensure_live_mesh_node().await;
        }
        self.ssh_transport.apply_node_config(saved).await?;

        let status = self.get_mesh_status_live(self_caps, relay_url).await?;
        self.emit_mesh_status_updated("transport_configured", Some(&node_id));
        Ok(status)
    }

    /// Triggers an immediate probe (backoff reset + `/healthz` + signed `ping`) for `node_id`.
    pub async fn probe_node_transport(&self, node_id: &str) -> Result<MeshProbeNodeTransportResult> {
        let trimmed = node_id.trim();
        if trimmed.is_empty() {
            bail!("nodeId 不能为空");
        }
        let peer_id = MeshNodeId::from_hex(trimmed)
            .map_err(|e| anyhow!("无效的节点 ID '{trimmed}': {e}"))?;
        let cfg = self.store.get_node_transport(trimmed)?;
        let mesh_node = self.ensure_live_mesh_node().await?;
        let auth = SshAuthContext {
            mesh_id: mesh_node.mesh_id(),
            self_bundle: mesh_node.self_bundle(),
            revocations: mesh_node.revocations_snapshot(),
        };

        if let Some(ref c) = cfg {
            if c.transport_mode != MeshTransportMode::P2p && c.ssh_target.is_some() {
                // Ensure tunnel supervisor is registered if not already active
                if self.ssh_transport.node_status(trimmed).await.is_none() {
                    self.ssh_transport.apply_node_config(c.clone()).await?;
                }
                let snap = self.ssh_transport.probe_node(trimmed, &peer_id, &auth).await;
                if snap.state == SshTunnelState::Ready {
                    let rtt_str = snap
                        .rtt_ms
                        .map(|r| format!("{r}ms"))
                        .unwrap_or_else(|| "已连通".to_string());
                    let ver_str = snap
                        .server_version
                        .as_deref()
                        .map(|v| format!(" · keel-server {v}"))
                        .unwrap_or_default();
                    self.emit_mesh_status_updated("transport_probed", Some(trimmed));
                    return Ok(MeshProbeNodeTransportResult {
                        node_id: trimmed.to_string(),
                        ok: true,
                        active_path_kind: "ssh_direct".to_string(),
                        rtt_ms: snap.rtt_ms,
                        server_version: snap.server_version,
                        diag_code: None,
                        message: format!("SSH 直连正常 · {rtt_str}{ver_str}"),
                    });
                }

                // SSH failed — if `auto` and P2P is connected, report graceful fallback!
                if c.transport_mode == MeshTransportMode::Auto
                    && mesh_node.is_peer_connected(&peer_id)
                {
                    let p2p_tel = mesh_node.peer_telemetry(&peer_id);
                    let active_path = p2p_tel
                        .as_ref()
                        .map(|t| match t.path_kind {
                            PathKind::SshDirect => "ssh_direct",
                            PathKind::LanDirect => "lan_direct",
                            PathKind::WanDirect => "wan_direct",
                            PathKind::PrivateRelay => "private_relay",
                            PathKind::PublicRelay => "public_relay",
                            PathKind::Offline => "offline",
                        })
                        .unwrap_or("wan_direct")
                        .to_string();
                    self.emit_mesh_status_updated("transport_probed", Some(trimmed));
                    return Ok(MeshProbeNodeTransportResult {
                        node_id: trimmed.to_string(),
                        ok: true,
                        active_path_kind: active_path,
                        rtt_ms: p2p_tel.and_then(|t| t.rtt_ms),
                        server_version: snap.server_version,
                        diag_code: snap.diag_code,
                        message: snap
                            .warning
                            .unwrap_or_else(|| "SSH 暂不可达，已零停机回退 P2P 通道".to_string()),
                    });
                }

                self.emit_mesh_status_updated("transport_probed", Some(trimmed));
                return Ok(MeshProbeNodeTransportResult {
                    node_id: trimmed.to_string(),
                    ok: false,
                    active_path_kind: "offline".to_string(),
                    rtt_ms: None,
                    server_version: snap.server_version,
                    diag_code: snap.diag_code,
                    message: snap
                        .warning
                        .unwrap_or_else(|| "SSH 隧道探测失败".to_string()),
                });
            }
        }

        // P2P-only probe
        if mesh_node.is_peer_connected(&peer_id) {
            let started = Instant::now();
            let _ = mesh_node.call_rpc(&peer_id, "ping", json!({})).await?;
            let rtt = started.elapsed().as_millis().min(u32::MAX as u128).max(1) as u32;
            let active_path = mesh_node
                .peer_telemetry(&peer_id)
                .map(|t| match t.path_kind {
                    PathKind::SshDirect => "ssh_direct",
                    PathKind::LanDirect => "lan_direct",
                    PathKind::WanDirect => "wan_direct",
                    PathKind::PrivateRelay => "private_relay",
                    PathKind::PublicRelay => "public_relay",
                    PathKind::Offline => "offline",
                })
                .unwrap_or("wan_direct")
                .to_string();
            let res = MeshProbeNodeTransportResult {
                node_id: trimmed.to_string(),
                ok: true,
                active_path_kind: active_path,
                rtt_ms: Some(rtt),
                server_version: None,
                diag_code: None,
                message: format!("P2P 通道正常 · {rtt}ms"),
            };
            self.emit_mesh_status_updated("transport_probed", Some(trimmed));
            return Ok(res);
        }

        self.emit_mesh_status_updated("transport_probed", Some(trimmed));
        Ok(MeshProbeNodeTransportResult {
            node_id: trimmed.to_string(),
            ok: false,
            active_path_kind: "offline".to_string(),
            rtt_ms: None,
            server_version: None,
            diag_code: Some(DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
            message: "节点当前离线（未配置 SSH 且 P2P 未连接）".to_string(),
        })
    }

    /// Saves a temporary SSH pre-bind for an upcoming headless Linux server onboarding.
    pub fn prebind_server_ssh(&self, req: MeshPrebindServerSshRequest) -> Result<bool> {
        let trimmed = req.ssh_target.trim();
        if trimmed.is_empty() {
            self.store.set_pending_ssh_prebind(&req)?;
            return Ok(false);
        }
        let validated_target = validate_ssh_target(trimmed)?;
        let clean = MeshPrebindServerSshRequest {
            ssh_target: validated_target,
            ssh_port: req.ssh_port.filter(|&p| p > 0),
            ssh_identity_file: req.ssh_identity_file,
            remote_api_port: Some(
                req.remote_api_port
                    .filter(|&p| p > 0)
                    .unwrap_or(DEFAULT_REMOTE_API_PORT),
            ),
            host_key_policy: Some(req.host_key_policy.unwrap_or(SshHostKeyPolicy::AcceptNew)),
        };
        self.store.set_pending_ssh_prebind(&clean)?;
        Ok(true)
    }

    /// Pure-SSH zero-UDP first-time enrollment for a headless Linux `keel-server` (Owner Decision #3):
    /// Executes `keel-server enroll --stdio` over hardened `ssh -T`, verifies CSR & issues a
    /// role-capped `SuperNode` `CertBundle` directly on this Admin node without ANY UDP or iroh Relay,
    /// persists the peer and its `mesh_node_transports` SSH binding (`auto` by default), and probes
    /// the SSH tunnel immediately.
    pub async fn enroll_server_via_ssh(
        &self,
        req: MeshEnrollServerViaSshRequest,
        self_caps: crate::types::NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshEnrollServerViaSshResult> {
        let target = validate_ssh_target(&req.ssh_target)?;
        let host_key_policy = req.host_key_policy.unwrap_or(SshHostKeyPolicy::AcceptNew);
        let transport_mode = req.transport_mode.unwrap_or(MeshTransportMode::Auto);
        let remote_api_port = req
            .remote_api_port
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_REMOTE_API_PORT);

        let node = self.ensure_live_mesh_node().await?;
        let self_bundle = node.self_bundle();
        if self_bundle.role() != NodeRole::Admin {
            bail!("NON_ADMIN_ENROLLER: 当前电脑已作为成员节点加入其他设备网络，请在主控电脑（管理员节点）上执行服务器纯 SSH 入网");
        }

        // Sync local admin identity into SQLite without blocking on UDP/relay readiness!
        let self_scopes: Vec<String> = self_bundle
            .scopes()
            .to_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        let mesh_name = self
            .load_persisted_live_state()
            .map(|s| s.mesh_name)
            .unwrap_or_else(|| "Keel Connect".to_string());
        let active_relay = node
            .endpoint_addr()
            .relay_urls()
            .next()
            .map(|u| u.to_string())
            .or_else(|| relay_url.clone());
        let _ = self.store.sync_live_self_identity(
            &node.mesh_id().to_hex(),
            &mesh_name,
            &node.node_id().to_hex(),
            &hex::encode(self.device_keys.enc_pubkey()),
            self_bundle.role().as_str(),
            &self_scopes,
            &self_caps,
            active_relay.clone(),
            self_bundle.leaf.payload.issued_at,
            self_bundle.leaf.payload.expires_at,
            self_bundle.leaf.payload.epoch,
        );

        let ticket = node
            .create_enroll_ticket(
                NodeRole::SuperNode,
                NodeRole::SuperNode.default_scopes(),
                300,
            )
            .map_err(|e| anyhow!("签发服务器一次性入网票据失败：{e}"))?;
        let ticket_uri = ticket
            .to_uri()
            .map_err(|e| anyhow!("编码入网票据失败：{e}"))?;

        let outcome = enroll_server_over_ssh(
            &node,
            &target,
            req.ssh_port,
            req.ssh_identity_file.as_deref(),
            host_key_policy,
            &ticket_uri,
            req.host_name.clone(),
            req.data_dir.clone(),
        )
        .await?;

        let enrolled_bundle = outcome.cert_bundle;
        let enrolled_node_id = enrolled_bundle.node_id().to_hex();
        let mesh_id_hex = enrolled_bundle.mesh_id().to_hex();
        let display_name = enrolled_bundle.display_name().to_string();
        let granted_scopes: Vec<String> = enrolled_bundle
            .scopes()
            .to_names()
            .into_iter()
            .map(str::to_string)
            .collect();

        // Persist the newly enrolled SuperNode peer immediately in SQLite
        self.store.upsert_live_mesh_peer(
            &mesh_id_hex,
            &enrolled_node_id,
            NodeRole::SuperNode.as_str(),
            "linux",
            &display_name,
            &granted_scopes,
            "linux",
            "unknown",
            false,
            "offline",
            None,
            &["super-node".to_string(), "ssh-enrolled".to_string()],
            &[],
            enrolled_bundle.leaf.payload.issued_at,
            enrolled_bundle.leaf.payload.expires_at,
            enrolled_bundle.leaf.payload.epoch,
        )?;

        // Bind SSH transport config immediately
        let transport_cfg = validate_ssh_transport_config(&MeshNodeTransportConfig {
            node_id: enrolled_node_id.clone(),
            transport_mode,
            ssh_target: Some(target),
            ssh_port: req.ssh_port.filter(|&p| p > 0),
            ssh_identity_file: req.ssh_identity_file,
            remote_api_port,
            host_key_policy,
        })?;
        let saved_cfg = self.store.upsert_node_transport(&transport_cfg)?;
        self.ssh_transport.apply_node_config(saved_cfg).await?;

        // Probe immediately to detect if `keel-server run` is already active on 127.0.0.1:8790
        let probe = self
            .probe_node_transport(&enrolled_node_id)
            .await
            .unwrap_or(MeshProbeNodeTransportResult {
                node_id: enrolled_node_id.clone(),
                ok: false,
                active_path_kind: "offline".to_string(),
                rtt_ms: None,
                server_version: None,
                diag_code: Some(DIAG_SSH_NETWORK_UNREACHABLE.to_string()),
                message: "已完成纯 SSH 证书签发入网，请在服务器启动或重启 keel-server 服务"
                    .to_string(),
            });

        let daemon_ready = probe.ok && probe.active_path_kind == "ssh_direct";
        let message = if daemon_ready {
            format!(
                "已完成纯 SSH 免 UDP 入网并连通节点「{display_name}」（{}）",
                probe.message
            )
        } else {
            format!(
                "已完成纯 SSH 免 UDP 入网并绑定 SSH 通道（安全核对码 {}），请在服务器启动或重启 keel-server 服务即可自动上线",
                outcome.report.sas_code
            )
        };

        let mut status = self.store.get_mesh_status(self_caps, active_relay)?;
        self.enrich_status_snapshot(&mut status).await;
        self.emit_mesh_status_updated("ssh_enrolled", Some(&enrolled_node_id));

        Ok(MeshEnrollServerViaSshResult {
            ok: true,
            node_id: enrolled_node_id,
            display_name,
            mesh_id: mesh_id_hex,
            sas_code: outcome.report.sas_code,
            daemon_ready,
            active_path_kind: probe.active_path_kind,
            rtt_ms: probe.rtt_ms,
            server_version: probe.server_version,
            diag_code: probe.diag_code,
            message,
            status,
        })
    }

    /// Completes live QUIC enrollment against an Admin node using a Postcard `EnrollTicketV2` URI,
    /// then restarts the local `MeshNode` with the issued `CertBundle`, persists the enrolled state,
    /// and immediately establishes a persistent mutual `keel/ctrl/1` session back to the Admin PC.
    pub async fn enroll_with_live_ticket(
        &self,
        req: &crate::types::MeshEnrollDeviceRequest,
        self_caps: crate::types::NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<crate::types::MeshStatusSnapshot> {
        let ticket = keel_mesh::EnrollTicketV2::from_uri(&req.ticket_uri)
            .map_err(|e| anyhow!("无效的配对码格式：{e}"))?;
        let display_name = req
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(detect_hostname);
        let policy = self.store.get_inbound_policy().unwrap_or_default();
        let mesh_policy = to_keel_mesh_policy(&policy);
        let privacy_mode = to_keel_mesh_privacy_mode(&policy.privacy_mode);
        let proxy_url = resolve_mesh_http_proxy();
        let requested_scopes = ticket
            .intended_role
            .default_scopes()
            .intersection(ticket.max_scopes);

        let (bundle, revocations, key_rotations) = MeshNode::enroll_with_ticket_with_proxy(
            &self.device_keys,
            &ticket,
            display_name.clone(),
            NodePlatform::current(),
            requested_scopes,
            privacy_mode,
            proxy_url.as_deref(),
        )
        .await
        .map_err(|e| anyhow!("{}", format_live_enroll_error(&e)))?;

        // Replace any previously running solitary MeshNode with a live node holding the new CertBundle.
        let prev_node = {
            let mut guard = self.live_node.write().await;
            guard.take()
        };
        if let Ok(mut sync_guard) = self.live_node_sync.write() {
            *sync_guard = None;
        }
        if let Some(old) = prev_node {
            match Arc::try_unwrap(old) {
                Ok(owned) => {
                    let _ = owned.shutdown().await;
                }
                Err(shared) => {
                    shared.endpoint().close().await;
                }
            }
        }

        let ticket_relays: Vec<RelayEndpointSpec> = ticket
            .enroller_addr
            .relay_urls()
            .filter(|u| !u.as_str().contains("iroh.link"))
            .map(|u| RelayEndpointSpec {
                url: u.to_string(),
                quic_port: None,
                pinned_bootstrap_ips: Vec::new(),
                is_private: true,
            })
            .collect();

        let role = bundle.role();
        let clean_mesh_name = truncate_mesh_name_utf8(&ticket.mesh_name, MAX_MESH_NAME_BYTES);
        let config = MeshConfig {
            mesh_name: clean_mesh_name.clone(),
            display_name: display_name.clone(),
            role,
            platform: NodePlatform::current(),
            privacy_mode,
            relays: ticket_relays,
            inbound_policy: mesh_policy,
            enable_legacy_sync_v1: false,
            heartbeat_interval_secs: 15,
            auth_timeout_secs: 15,
            disk_budget: NodeDiskBudget::for_role(role),
            proxy_url,
        };

        let new_node = Arc::new(
            MeshNode::start(self.device_keys.clone(), bundle.clone(), config)
                .await
                .map_err(|e| anyhow!("启动本机 P2P 网格节点失败：{e}"))?,
        );
        self.desktop_media.attach_live_node_handlers(&new_node);
        for rev in revocations.all_bundles() {
            let _ = new_node.apply_revocation(rev);
        }
        for kr in key_rotations.all_bundles() {
            let _ = new_node.apply_key_rotation(kr);
        }

        if ticket.enroller_addr.relay_urls().next().is_some() {
            new_node.wait_relay_ready(Duration::from_secs(4)).await;
        }

        // Establish persistent mutual `keel/ctrl/1` link back to the Admin PC so BOTH sides show online.
        let connected_enroller = new_node.connect_peer(ticket.enroller_addr.clone()).await;
        let enroller_display_name = match &connected_enroller {
            Ok(peer_cert) => {
                let manifest = to_mesh_capability_manifest(
                    new_node.node_id(),
                    role,
                    &self_caps,
                    &policy,
                );
                new_node.broadcast_capability_manifest(manifest);
                peer_cert.display_name().to_string()
            }
            Err(err) => {
                tracing::warn!(
                    enroller = %ticket.enroller_node_id().to_hex(),
                    %err,
                    "Enrolled successfully, but immediate control link to Admin PC failed; will retry in background"
                );
                clean_mesh_name.clone()
            }
        };

        let enroller_hex = ticket.enroller_node_id().to_hex();
        let known_peer = PersistedKnownPeer {
            node_id_hex: enroller_hex.clone(),
            display_name: enroller_display_name.clone(),
            role: "admin".to_string(),
            endpoint_addr: ticket.enroller_addr.clone(),
        };

        {
            let mut guard = self.live_node.write().await;
            *guard = Some(new_node.clone());
        }
        if let Ok(mut sync_guard) = self.live_node_sync.write() {
            *sync_guard = Some(new_node.clone());
        }

        let mesh_id_hex = bundle.mesh_id().to_hex();
        if let Err(err) = self.save_persisted_live_state(&PersistedLiveMeshState {
            version: 2,
            mesh_id_hex: mesh_id_hex.clone(),
            mesh_name: clean_mesh_name.clone(),
            self_cert: bundle.clone(),
            known_peers: vec![known_peer.clone()],
        }) {
            tracing::warn!("Failed to persist enrolled live mesh state: {err}");
        }

        let self_scopes: Vec<String> = bundle
            .scopes()
            .to_names()
            .into_iter()
            .map(str::to_string)
            .collect();
        let active_relay = new_node
            .endpoint_addr()
            .relay_urls()
            .next()
            .map(|u| u.to_string())
            .or_else(|| relay_url.clone());

        self.store.sync_live_self_identity(
            &mesh_id_hex,
            &clean_mesh_name,
            &self.device_keys.node_id().to_hex(),
            &hex::encode(self.device_keys.enc_pubkey()),
            role.as_str(),
            &self_scopes,
            &self_caps,
            active_relay.clone(),
            bundle.leaf.payload.issued_at,
            bundle.leaf.payload.expires_at,
            bundle.leaf.payload.epoch,
        )?;

        self.sync_live_peers_into_store().await;

        if connected_enroller.is_err() {
            let admin_scopes: Vec<String> = NodeRole::Admin
                .default_scopes()
                .to_names()
                .into_iter()
                .map(str::to_string)
                .collect();
            let _ = self.store.upsert_live_mesh_peer(
                &mesh_id_hex,
                &enroller_hex,
                "admin",
                "desktop",
                &enroller_display_name,
                &admin_scopes,
                "unknown",
                "unknown",
                false,
                "offline",
                None,
                &[],
                &[],
                bundle.leaf.payload.issued_at,
                bundle.leaf.payload.expires_at,
                bundle.leaf.payload.epoch,
            );
            Self::spawn_reconnect_known_peers(
                new_node,
                self.store.clone(),
                self.events.clone(),
                vec![known_peer],
            );
        }

        let mut status = self.store.get_mesh_status(self_caps, active_relay)?;
        self.enrich_status_snapshot(&mut status).await;
        self.emit_mesh_status_updated("device_enrolled", None);
        Ok(status)
    }

    /// Synchronizes an updated `LocalInboundPolicy` to the live `MeshNode` if active.
    pub async fn sync_inbound_policy_to_node(&self, policy: &LocalInboundPolicy) {
        if let Some(node) = self.live_node.read().await.as_ref() {
            node.update_inbound_policy(to_keel_mesh_policy(policy));
        }
    }

    /// Returns whether a live `keel_mesh::MeshNode` is currently active.
    pub async fn is_mesh_node_running(&self) -> bool {
        self.live_node.read().await.is_some()
    }

    /* ── 1. Loopback-Only SSRF-Guarded Active Tunnels (`keel/tunnel/1`) ── */

    pub async fn list_tunnels(&self) -> Vec<ActiveTunnelRecord> {
        self.tunnels.list().await
    }

    pub async fn open_tunnel(&self, req: OpenTunnelRequest) -> Result<ActiveTunnelRecord> {
        let node_id = req.node_id.trim().to_string();
        if node_id.is_empty() {
            bail!("nodeId is required to open a loopback tunnel");
        }

        // Enforce strict revocation & scope check against registered mesh nodes
        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        let matched_node = known_nodes.iter().find(|n| n.node_id == node_id);
        if let Some(node) = matched_node {
            if node.is_revoked {
                bail!("NODE_REVOKED: cannot open tunnel to revoked mesh node '{node_id}'");
            }
            let effective_scopes = enforce_role_scope_ceiling(&node.role, &node.scopes);
            if !effective_scopes.iter().any(|s| s == "tunnel") {
                bail!(
                    "SCOPE_FORBIDDEN: node '{}' (role={}) does not hold 'tunnel' scope",
                    node.display_name,
                    node.role
                );
            }
        }

        // Enforce strict SSRF guard (127.0.0.1 / ::1 IP literals ONLY + allow_tunnel_ports allowlist)
        let policy = self.store.get_inbound_policy()?;
        let raw_host = req
            .remote_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1");
        let (canonical_host, target_addr) =
            validate_strict_loopback_tunnel_target(raw_host, req.remote_port, &policy)?;

        // Bind real loopback-only TCP listener (127.0.0.1:0 or requested local port)
        let bind_port = req.local_port.unwrap_or(0);
        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), bind_port);
        let listener = TcpListener::bind(bind_addr).await.with_context(|| {
            format!("failed to bind loopback tunnel listener on 127.0.0.1:{bind_port}")
        })?;
        let actual_addr = listener.local_addr()?;
        let actual_local_port = actual_addr.port();

        let node_name = matched_node
            .map(|n| n.display_name.clone())
            .unwrap_or_else(|| {
                if node_id == "local" || node_id == self.device_keys.node_id().to_hex() {
                    detect_hostname()
                } else {
                    format!("node-{}", &node_id[..node_id.len().min(8)])
                }
            });

        let label = req
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Loopback TCP :{}", req.remote_port));

        let tunnel_id = format!("tun-{}", &uuid::Uuid::new_v4().to_string()[..12]);
        let created_at = chrono::Utc::now().to_rfc3339();
        let record = ActiveTunnelRecord {
            tunnel_id: tunnel_id.clone(),
            node_id: node_id.clone(),
            node_name,
            target_host: canonical_host.clone(),
            remote_port: req.remote_port,
            local_bind_addr: actual_addr.to_string(),
            local_port: actual_local_port,
            preview_url: format!("http://127.0.0.1:{actual_local_port}"),
            label,
            status: "active".to_string(),
            alpn: std::str::from_utf8(ALPN_TUNNEL_V1)
                .unwrap_or("keel/tunnel/1")
                .to_string(),
            bytes_tx: 0,
            bytes_rx: 0,
            created_at,
        };

        let bytes_tx = Arc::new(AtomicU64::new(0));
        let bytes_rx = Arc::new(AtomicU64::new(0));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let tx_counter = bytes_tx.clone();
        let rx_counter = bytes_rx.clone();
        let live_node_sync = self.live_node_sync.clone();
        let ssh_client = self.ssh_transport.clone();
        let store_ref = self.store.clone();
        let node_id_for_conn = node_id.clone();
        let peer_mesh_id = MeshNodeId::from_hex(&node_id).ok();
        let remote_port = req.remote_port;
        let forward_host = canonical_host;

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
                    }
                    accepted = listener.accept() => {
                        let Ok((mut local_tcp, _)) = accepted else {
                            break;
                        };
                        let tx_c = tx_counter.clone();
                        let rx_c = rx_counter.clone();
                        let live_sync = live_node_sync.clone();
                        let ssh_c = ssh_client.clone();
                        let st_c = store_ref.clone();
                        let nid_c = node_id_for_conn.clone();
                        let host_for_conn = forward_host.clone();
                        tokio::spawn(async move {
                            let _ = local_tcp.set_nodelay(true);
                            let transport_cfg = st_c.get_node_transport(&nid_c).ok().flatten();
                            let mode = transport_cfg
                                .as_ref()
                                .map(|c| c.transport_mode)
                                .unwrap_or(MeshTransportMode::P2p);
                            let has_ssh = transport_cfg
                                .as_ref()
                                .and_then(|c| c.ssh_target.as_deref())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .is_some();

                            // 1. Prefer SSH Upgrade `/v1/mesh/tunnel` when `auto`/`ssh` with `ssh_target`
                            if mode != MeshTransportMode::P2p && has_ssh {
                                if let (Some(peer_id), Some(auth)) =
                                    (peer_mesh_id, ssh_c.current_auth_context())
                                {
                                    let wait = if mode == MeshTransportMode::Ssh {
                                        Duration::from_secs(10)
                                    } else {
                                        Duration::from_millis(500)
                                    };
                                    match ssh_c
                                        .open_tcp_tunnel(
                                            &nid_c,
                                            &peer_id,
                                            &auth,
                                            &host_for_conn,
                                            remote_port,
                                            wait,
                                        )
                                        .await
                                    {
                                        Ok(mut ssh_stream) => {
                                            if let Ok((sent, recvd)) =
                                                tokio::io::copy_bidirectional_with_sizes(
                                                    &mut local_tcp,
                                                    &mut ssh_stream,
                                                    TUNNEL_SPLICE_BUF_BYTES,
                                                    TUNNEL_SPLICE_BUF_BYTES,
                                                )
                                                .await
                                            {
                                                tx_c.fetch_add(sent, Ordering::Relaxed);
                                                rx_c.fetch_add(recvd, Ordering::Relaxed);
                                            }
                                            return;
                                        }
                                        Err(SshRpcCallError::RemoteRejected { .. }) => {
                                            // Policy/SSRF rejection (e.g. PORT_NOT_ALLOWED) — do NOT bypass!
                                            return;
                                        }
                                        Err(SshRpcCallError::TransportUnavailable { .. }) => {
                                            if mode == MeshTransportMode::Ssh {
                                                return;
                                            }
                                            // `auto` mode falls through to `iroh` P2P
                                        }
                                    }
                                } else if mode == MeshTransportMode::Ssh {
                                    return;
                                }
                            }

                            // 2. Live QUIC `keel/tunnel/1` stream when connected to target peer
                            let node_ref = live_sync.read().ok().and_then(|g| g.clone());
                            if let (Some(mesh_node), Some(peer_id)) = (node_ref, peer_mesh_id) {
                                if mesh_node.is_peer_connected(&peer_id) {
                                    if let Ok(mut quic) = mesh_node
                                        .open_tcp_tunnel(&peer_id, host_for_conn, remote_port)
                                        .await
                                    {
                                        if let Ok((sent, recvd)) = tokio::io::copy_bidirectional_with_sizes(
                                            &mut local_tcp,
                                            &mut quic,
                                            TUNNEL_SPLICE_BUF_BYTES,
                                            TUNNEL_SPLICE_BUF_BYTES,
                                        )
                                        .await
                                        {
                                            tx_c.fetch_add(sent, Ordering::Relaxed);
                                            rx_c.fetch_add(recvd, Ordering::Relaxed);
                                        }
                                        return;
                                    }
                                }
                            }

                            // 3. Direct loopback fallback (local self-forward / unit tests)
                            if let Ok(mut upstream) = TcpStream::connect(target_addr).await {
                                let _ = upstream.set_nodelay(true);
                                if let Ok((sent, recvd)) = tokio::io::copy_bidirectional_with_sizes(
                                    &mut local_tcp,
                                    &mut upstream,
                                    TUNNEL_SPLICE_BUF_BYTES,
                                    TUNNEL_SPLICE_BUF_BYTES,
                                )
                                .await
                                {
                                    tx_c.fetch_add(sent, Ordering::Relaxed);
                                    rx_c.fetch_add(recvd, Ordering::Relaxed);
                                }
                            }
                        });
                    }
                }
            }
        });

        self.tunnels
            .insert(ManagedTunnel {
                record: record.clone(),
                bytes_tx,
                bytes_rx,
                shutdown_tx: Some(shutdown_tx),
                task,
            })
            .await;

        self.emit_tunnels_updated().await;
        Ok(record)
    }

    pub async fn close_tunnel(&self, tunnel_id: &str) -> bool {
        let closed = self.tunnels.close(tunnel_id.trim()).await;
        if closed {
            self.emit_tunnels_updated().await;
        }
        closed
    }

    /// Immediately terminates all active loopback tunnels targeting `node_id` (used by `mesh_revoke_node`).
    pub async fn close_tunnels_for_node(&self, node_id: &str) -> usize {
        let closed = self.tunnels.close_for_node(node_id).await;
        if closed > 0 {
            self.emit_tunnels_updated().await;
        }
        closed
    }

    async fn emit_tunnels_updated(&self) {
        let list = self.tunnels.list().await;
        self.events.emit_json(
            "mesh:tunnels_updated",
            json!({
                "tunnels": list,
            }),
        );
    }

    /* ── 2. Real `keel_sync` Mailbox Sync & Thread Takeover ── */

    async fn open_configured_mailbox(
        &self,
        mode_override: Option<&str>,
        path_override: Option<&str>,
    ) -> Result<(String, String, Arc<dyn SyncMailbox>)> {
        let (mode, target_opt) = {
            let mut st = self.sync_state.lock().await;
            if let Some(m) = mode_override.map(str::trim).filter(|s| !s.is_empty()) {
                st.config.mailbox_mode = normalize_mailbox_mode(m);
            }
            if let Some(p) = path_override.map(str::trim) {
                if p.is_empty() {
                    st.config.mailbox_path = None;
                } else {
                    st.config.mailbox_path = Some(p.to_string());
                }
            }
            let _ = save_persisted_sync_config(self.store.data_dir(), &st.config);
            (st.config.mailbox_mode.clone(), st.config.mailbox_path.clone())
        };

        match mode.as_str() {
            "git_ref" => {
                let staging_dir = self.store.data_dir().join("sync-git-staging.git");
                let remote_target = match target_opt {
                    Some(raw) if !raw.trim().is_empty() => expand_tilde_string(raw.trim()),
                    _ => {
                        let local_bare = self.store.data_dir().join("sync-git-remote.git");
                        ensure_bare_git_repo(&local_bare).await?;
                        local_bare.to_string_lossy().to_string()
                    }
                };
                let mb = GitRefMailbox::open("keel-git-ref", &remote_target, &staging_dir)
                    .await
                    .map_err(|e| anyhow!("failed to open GitRefMailbox ({remote_target}): {e}"))?;
                Ok((mode, remote_target, Arc::new(mb)))
            }
            "super_node_hub" => {
                let hub_target = target_opt
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "supernode://local-hub-spool".to_string());
                let spool_dir = self.store.data_dir().join("sync-hub-spool");
                let mb = FolderMailbox::open("keel-supernode-hub", &spool_dir)
                    .map_err(|e| anyhow!("failed to open SuperNode Hub spool: {e}"))?;
                Ok((mode, hub_target, Arc::new(mb)))
            }
            _ => {
                let folder_path = target_opt
                    .filter(|s| !s.trim().is_empty())
                    .map(|p| PathBuf::from(expand_tilde_string(&p)))
                    .unwrap_or_else(|| self.store.data_dir().join("sync-mailbox"));
                let mb = FolderMailbox::open("keel-folder-mailbox", &folder_path).map_err(|e| {
                    anyhow!(
                        "failed to open FolderMailbox ({}): {e}",
                        folder_path.display()
                    )
                })?;
                Ok((
                    "folder".to_string(),
                    folder_path.to_string_lossy().to_string(),
                    Arc::new(mb),
                ))
            }
        }
    }

    fn resolve_mesh_and_self_ids(&self) -> (SyncMeshId, SyncNodeId) {
        let fallback_node = self.device_keys.node_id().to_hex();
        let status = self
            .store
            .get_mesh_status(
                crate::remote::capability_probe::probe_local_capabilities_sync(&self.store),
                None,
            )
            .ok();
        let mesh_id = status
            .as_ref()
            .and_then(|s| s.mesh_id.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("mesh-local-{}", &fallback_node[..16]));
        let self_node_id = status
            .as_ref()
            .and_then(|s| s.self_node_id.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_node);
        (SyncMeshId::new(mesh_id), SyncNodeId::new(self_node_id))
    }

    fn node_display_map(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        if let Ok(nodes) = self.store.list_mesh_nodes(None) {
            for n in nodes {
                map.insert(n.node_id, n.display_name);
            }
        }
        map
    }

    pub async fn sync_now(&self, req: Option<MeshSyncNowRequest>) -> Result<MeshSyncStatusSnapshot> {
        let req = req.unwrap_or_default();
        let dry_run = req.dry_run.unwrap_or(false);
        let (mailbox_mode, mailbox_target, mailbox) = self
            .open_configured_mailbox(req.mailbox_mode.as_deref(), req.mailbox_path.as_deref())
            .await?;

        let (mesh_id, self_node_id) = self.resolve_mesh_and_self_ids();
        let target_threads: Vec<ProjectRun> = if let Some(tid) = req
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.store.get_thread(tid).ok().flatten().into_iter().collect()
        } else {
            self.store.list_threads_full().unwrap_or_default()
        };

        let repos = self.store.list_repos().unwrap_or_default();
        let mut pushed_events = 0usize;
        let mut pulled_events = 0usize;

        if !dry_run {
            let encrypted_batch_opt = {
                let mut st = self.sync_state.lock().await;
                let mut new_events: Vec<SyncEvent> = Vec::new();
                for thread in &target_threads {
                    let fingerprint = format!(
                        "{}:{}:{}:{}",
                        thread.slug,
                        thread.project_state,
                        thread.stream.len(),
                        thread.notes.len()
                    );
                    if st.pushed_fingerprints.get(&thread.id) == Some(&fingerprint) {
                        continue;
                    }
                    let project_key = resolve_thread_project_key(thread, &repos);
                    let seq = st.next_origin_seq;
                    st.next_origin_seq += 1;
                    let hlc = st.hlc.tick_now();
                    let ev = SyncEvent::new(
                        mesh_id.clone(),
                        self_node_id.clone(),
                        seq,
                        hlc,
                        Vec::new(),
                        thread.id.clone(),
                        None,
                        Vec::new(),
                        EventPayload::ThreadCreated {
                            thread_id: thread.id.clone(),
                            project_key,
                            slug: thread.slug.clone(),
                            title: Some(thread.slug.clone()),
                            parent_thread_id: thread.parent_thread_id.clone(),
                            branch_name: thread.branch_name.clone(),
                            swarm_goal: thread.swarm_goal.clone(),
                        },
                    )
                    .map_err(|e| anyhow!("failed to build SyncEvent: {e}"))?;
                    st.event_log
                        .append(ev.clone())
                        .map_err(|e| anyhow!("failed to append SyncEvent: {e}"))?;
                    new_events.push(ev);

                    // Also capture the most recent turns into the causal log
                    let tail_start = thread.stream.len().saturating_sub(4);
                    for (offset, item) in thread.stream[tail_start..].iter().enumerate() {
                        if let Some((role, content, msg_id)) = extract_stream_turn(item) {
                            let m_seq = st.next_origin_seq;
                            st.next_origin_seq += 1;
                            let m_hlc = st.hlc.tick_now();
                            let m_ev = SyncEvent::new(
                                mesh_id.clone(),
                                self_node_id.clone(),
                                m_seq,
                                m_hlc,
                                Vec::new(),
                                thread.id.clone(),
                                None,
                                Vec::new(),
                                EventPayload::MessageAppended {
                                    thread_id: thread.id.clone(),
                                    message_id: msg_id,
                                    role,
                                    content_inline: Some(content),
                                    content_blob: None,
                                    turn_index: (tail_start + offset) as u64,
                                },
                            )
                            .map_err(|e| anyhow!("failed to build MessageAppended event: {e}"))?;
                            st.event_log
                                .append(m_ev.clone())
                                .map_err(|e| anyhow!("failed to append MessageAppended: {e}"))?;
                            new_events.push(m_ev);
                        }
                    }

                    st.pushed_fingerprints.insert(thread.id.clone(), fingerprint);
                }

                if new_events.is_empty() {
                    None
                } else {
                    let batch_id = format!("batch-{}", &uuid::Uuid::new_v4().to_string()[..12]);
                    let enc = st
                        .key_ring
                        .encrypt_event_batch(&mesh_id, batch_id, &self_node_id, &new_events)
                        .map_err(|e| anyhow!("failed to encrypt SyncEvent batch: {e}"))?;
                    pushed_events = new_events.len();
                    Some(enc)
                }
            };

            if let Some(batch) = encrypted_batch_opt {
                mailbox
                    .push_events(batch)
                    .await
                    .map_err(|e| anyhow!("mailbox push_events failed: {e}"))?;
            }

            // Pull any unseen encrypted batches from the mailbox and merge into local SyncEventLog
            let frontier = {
                let st = self.sync_state.lock().await;
                st.event_log.frontier().clone()
            };
            let pulled_batches = mailbox
                .pull_events(&frontier, 64)
                .await
                .map_err(|e| anyhow!("mailbox pull_events failed: {e}"))?;

            if !pulled_batches.is_empty() {
                let mut st = self.sync_state.lock().await;
                for batch in pulled_batches {
                    if let Ok(events) = st.key_ring.decrypt_event_batch(&batch) {
                        if let Ok(stats) = st.event_log.merge(events) {
                            pulled_events += stats.inserted;
                        }
                    }
                }
            }
        }

        // Read active thread leases from the mailbox
        let node_names = self.node_display_map();
        let mut active_leases = Vec::new();
        for thread in &target_threads {
            if let Ok(Some(lease)) = mailbox.read_lease(&thread.id).await {
                let holder_id = lease.holder_node_id.as_str().to_string();
                let is_local_holder = holder_id == self_node_id.as_str();
                let holder_name = node_names
                    .get(&holder_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        if is_local_holder {
                            detect_hostname()
                        } else {
                            format!("node-{}", &holder_id[..holder_id.len().min(8)])
                        }
                    });
                active_leases.push(ThreadLeaseSummary {
                    thread_id: lease.thread_id,
                    holder_node_id: holder_id,
                    holder_node_name: holder_name,
                    lease_epoch: lease.lease_epoch,
                    fencing_token: lease.fencing_token,
                    is_local_holder,
                    released: lease.released,
                    wip_commit_oid: lease.wip_commit_oid,
                    updated_at: lease.updated_at.to_rfc3339(),
                });
            }
        }

        let now_iso = chrono::Utc::now().to_rfc3339();
        {
            let mut st = self.sync_state.lock().await;
            st.last_synced_at = Some(now_iso.clone());
        }

        let caps = mailbox.capabilities();
        let summary = if dry_run {
            format!(
                "信箱已就绪（{} · {} 个线程，{} 条活跃租约）",
                mailbox_mode,
                target_threads.len(),
                active_leases.len()
            )
        } else {
            format!(
                "同步完成：推送 {} 条加密事件，拉取 {} 条，核验 {} 个线程",
                pushed_events,
                pulled_events,
                target_threads.len()
            )
        };

        let snapshot = MeshSyncStatusSnapshot {
            ok: true,
            mailbox_mode,
            mailbox_target,
            atomic_cas_lease: caps.atomic_cas_lease,
            pushed_events,
            pulled_events,
            synced_threads: target_threads.len(),
            active_leases,
            last_synced_at: now_iso,
            summary,
            error: None,
        };

        self.events
            .emit_json("mesh:sync_status", serde_json::to_value(&snapshot)?);
        Ok(snapshot)
    }

    pub async fn take_over_thread(
        &self,
        req: MeshTakeOverThreadRequest,
    ) -> Result<MeshTakeOverResult> {
        let thread_id = req.thread_id.trim().to_string();
        if thread_id.is_empty() {
            bail!("threadId is required for mesh_take_over_thread");
        }

        let (_mode, _target, mailbox) = self
            .open_configured_mailbox(req.mailbox_mode.as_deref(), req.mailbox_path.as_deref())
            .await?;

        let (mesh_id, self_node_id) = self.resolve_mesh_and_self_ids();
        let thread_opt = self.store.get_thread(&thread_id)?;
        let repos = self.store.list_repos().unwrap_or_default();

        // Resolve repo path & firewall status
        let resolved_repo = req
            .repo_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                thread_opt
                    .as_ref()
                    .and_then(|t| t.worktree_path.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
            })
            .or_else(|| {
                thread_opt.as_ref().and_then(|t| {
                    repos
                        .iter()
                        .find(|r| r.id == t.repo || r.name == t.repo)
                        .map(|r| PathBuf::from(&r.path))
                })
            });

        let repo_firewall = thread_opt
            .as_ref()
            .and_then(|t| repos.iter().find(|r| r.id == t.repo || r.name == t.repo))
            .map(|r| r.firewall)
            .unwrap_or(false);

        let existing_lease = mailbox
            .read_lease(&thread_id)
            .await
            .map_err(|e| anyhow!("failed to read thread lease: {e}"))?;
        let next_epoch_hint = existing_lease
            .as_ref()
            .map(|l| l.lease_epoch + 1)
            .unwrap_or(1);

        // Capture non-polluting 2-Tree Shadow WIP snapshot when a valid Git repo is available
        let capture_wip = req.capture_shadow_wip.unwrap_or(true);
        let mut wip_ref: Option<String> = None;
        let mut wip_commit_oid: Option<String> = None;
        let mut wip_base_oid: Option<String> = None;
        let mut wip_diff_stat = String::new();
        let mut skipped_files: Vec<SkippedFile> = Vec::new();
        let mut diverged_ref: Option<String> = None;

        if capture_wip {
            if let Some(ref repo_dir) = resolved_repo {
                if is_git_repo_with_head(repo_dir) {
                    let repo_clone = repo_dir.clone();
                    let tid_clone = thread_id.clone();
                    let node_clone = self_node_id.clone();
                    let snap_res = tokio::task::spawn_blocking(move || {
                        let engine = ShadowWipEngine::default();
                        engine.snapshot(&repo_clone, &tid_clone, next_epoch_hint, &node_clone)
                    })
                    .await
                    .map_err(|e| anyhow!("shadow wip task join error: {e}"))?;

                    if let Ok(snap) = snap_res {
                        wip_ref = Some(snap.ref_name);
                        wip_commit_oid = Some(snap.wip_commit_oid);
                        wip_base_oid = Some(snap.base_commit_oid);
                        wip_diff_stat = snap.diff_stat;
                        skipped_files = snap.skipped_files;
                    }
                }
            }
        }

        // Perform real CAS takeover via `keel_sync::LeaseCoordinator`
        let takeover = LeaseCoordinator::take_over_locally(
            mailbox.as_ref(),
            &thread_id,
            &self_node_id,
            wip_commit_oid.clone(),
        )
        .await
        .map_err(|e| anyhow!("CAS lease takeover failed for thread '{thread_id}': {e}"))?;

        // Check for split-brain / stale local lease preservation when taking over from a remote holder
        if let (Some(prev), Some(repo_dir)) = (&takeover.previous, &resolved_repo) {
            if prev.holder_node_id != self_node_id
                && prev.lease_epoch == takeover.lease.lease_epoch
                && is_git_repo_with_head(repo_dir)
            {
                let repo_clone = repo_dir.clone();
                let local_lease = takeover.lease.clone();
                let remote_lease = prev.clone();
                if let Ok(Ok(res)) = tokio::task::spawn_blocking(move || {
                    let engine = ShadowWipEngine::default();
                    LeaseCoordinator::resolve_split_brain_non_destructive(
                        &repo_clone,
                        &local_lease,
                        &remote_lease,
                        &engine,
                        None,
                    )
                })
                .await
                {
                    diverged_ref = res.diverged_ref;
                }
            }
        }

        // Build deterministic 6-section `ContextRehydrationPack` strictly <= 32 KiB
        let project_key = resolved_repo
            .as_deref()
            .and_then(|p| ProjectKey::from_repo_dir(p).ok())
            .unwrap_or_else(|| {
                thread_opt
                    .as_ref()
                    .map(|t| resolve_thread_project_key(t, &repos))
                    .unwrap_or_else(ProjectKey::global)
            });

        let identity = ThreadIdentitySection {
            thread_id: thread_id.clone(),
            slug: thread_opt
                .as_ref()
                .map(|t| t.slug.clone())
                .unwrap_or_else(|| thread_id.clone()),
            project_key: project_key.clone(),
            title: thread_opt.as_ref().map(|t| t.slug.clone()),
            branch_name: thread_opt.as_ref().and_then(|t| t.branch_name.clone()),
            pr_url: thread_opt.as_ref().and_then(|t| t.pr_url.clone()),
            swarm_goal: thread_opt.as_ref().and_then(|t| t.swarm_goal.clone()),
        };

        let mut rehydration_input = RehydrationInput::new(identity);
        rehydration_input.firewall = repo_firewall;
        rehydration_input.max_bytes = MAX_REHYDRATION_PACK_BYTES;
        rehydration_input.workspace = WorkspaceSnapshotSection {
            base_commit_oid: wip_base_oid,
            wip_commit_oid: takeover.lease.wip_commit_oid.clone(),
            diff_stat: wip_diff_stat,
            skipped_files: skipped_files.clone(),
        };

        if let Some(ref thread) = thread_opt {
            for (idx, item) in thread.stream.iter().enumerate() {
                match item {
                    StreamItem::ProductDecision {
                        id,
                        title,
                        resolved: Some(opt_id),
                        ..
                    } => {
                        rehydration_input.resolved_decisions.push(ResolvedDecisionItem {
                            decision_id: id.clone(),
                            title: title.clone(),
                            option_id: opt_id.clone(),
                            rationale: None,
                            resolved_by_node: self_node_id.clone(),
                        });
                    }
                    other => {
                        if let Some((role, content, _)) = extract_stream_turn(other) {
                            rehydration_input.all_turns.push(VerbatimTurn {
                                turn_index: idx as u64,
                                role,
                                content,
                                tool_outputs: Vec::new(),
                            });
                        }
                    }
                }
            }

            for note in &thread.notes {
                if !note.dispatched {
                    let file_path = thread
                        .files
                        .get(note.file_idx)
                        .map(|f| f.path.clone());
                    rehydration_input.pending_notes.push(PendingNoteItem {
                        note_id: note.id.clone(),
                        file_path,
                        line: u32::try_from(note.line).ok(),
                        body: note.text.clone(),
                    });
                }
            }

            let memories = self
                .store
                .query_memories(&MemoryQueryRequest {
                    repo: Some(thread.repo.clone()),
                    include_cross_project: Some(!repo_firewall),
                    limit: Some(16),
                    ..Default::default()
                })
                .unwrap_or_default();
            for m in memories {
                if !m.enabled {
                    continue;
                }
                let mem_project_key = m
                    .source_repo
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "*")
                    .map(|r| {
                        if r == thread.repo {
                            project_key.clone()
                        } else {
                            ProjectKey::local_from_seed(r)
                        }
                    });
                rehydration_input.memories.push(MemorySnippet {
                    memory_id: m.id,
                    project_key: mem_project_key,
                    tier: m.tier.as_str().to_string(),
                    content: m.text,
                });
            }
        }

        let pack = RehydrationPackBuilder::build(rehydration_input);
        debug_assert!(pack.byte_len() <= MAX_REHYDRATION_PACK_BYTES);

        // Append LeaseAcquired event and push encrypted batch to mailbox
        let lease_batch = {
            let mut st = self.sync_state.lock().await;
            let seq = st.next_origin_seq;
            st.next_origin_seq += 1;
            let hlc = st.hlc.tick_now();
            let ev = SyncEvent::new(
                mesh_id.clone(),
                self_node_id.clone(),
                seq,
                hlc,
                Vec::new(),
                thread_id.clone(),
                Some(takeover.lease.lease_epoch),
                Vec::new(),
                EventPayload::LeaseAcquired {
                    thread_id: thread_id.clone(),
                    holder_node_id: self_node_id.clone(),
                    lease_epoch: takeover.lease.lease_epoch,
                    fencing_token: takeover.lease.fencing_token.clone(),
                    base_wip_oid: takeover.lease.wip_commit_oid.clone(),
                    ttl_ms: 300_000,
                },
            )
            .map_err(|e| anyhow!("failed to build LeaseAcquired event: {e}"))?;
            st.event_log
                .append(ev.clone())
                .map_err(|e| anyhow!("failed to append LeaseAcquired: {e}"))?;
            let batch_id = format!("lease-{}", &uuid::Uuid::new_v4().to_string()[..12]);
            st.key_ring
                .encrypt_event_batch(&mesh_id, batch_id, &self_node_id, &[ev])
                .map_err(|e| anyhow!("failed to encrypt LeaseAcquired batch: {e}"))?
        };
        let _ = mailbox.push_events(lease_batch).await;

        let previous_holder_node_id = takeover
            .previous
            .as_ref()
            .map(|p| p.holder_node_id.as_str().to_string());
        let skipped_secret_files: Vec<String> =
            skipped_files.iter().map(|s| s.path.clone()).collect();
        let taken_over_at = chrono::Utc::now().to_rfc3339();
        let rehydration_preview = truncate_utf8_preview(pack.render_markdown(), 2048);

        let message = format!(
            "已接管会话写租约（Epoch {}，重水合上下文 {} B / ~{} tokens）",
            takeover.lease.lease_epoch,
            pack.byte_len(),
            pack.estimated_tokens()
        );

        let result = MeshTakeOverResult {
            ok: true,
            thread_id,
            previous_holder_node_id,
            holder_node_id: takeover.lease.holder_node_id.as_str().to_string(),
            lease_epoch: takeover.lease.lease_epoch,
            fencing_token: takeover.lease.fencing_token,
            wip_ref,
            wip_commit_oid: takeover.lease.wip_commit_oid,
            diverged_ref,
            rehydration_pack_bytes: pack.byte_len(),
            rehydration_estimated_tokens: pack.estimated_tokens(),
            rehydration_was_compressed: pack.was_compressed,
            rehydration_preview,
            skipped_secret_files,
            taken_over_at,
            message,
        };

        self.events
            .emit_json("mesh:thread_taken_over", serde_json::to_value(&result)?);
        Ok(result)
    }

    /* ── 3. Real `~/.keel/ephemeral/` Disk Budget Scanner + LRU GC ── */

    pub async fn disk_budget_status(&self) -> Result<DiskBudgetStatusSnapshot> {
        let store = self.store.clone();
        let root = self.ephemeral_root();
        tokio::task::spawn_blocking(move || scan_disk_budget_sync(&store, &root))
            .await
            .map_err(|e| anyhow!("disk budget scan join error: {e}"))?
    }

    pub async fn run_disk_gc(&self) -> Result<DiskGcResult> {
        self.run_disk_gc_to_target(0).await
    }

    /// Evicts unprotected (`warm` / `ephemeral`) entries under `~/.keel/ephemeral/` in strict
    /// LRU order (oldest access/mtime first) until total unprotected usage is `<= target_bytes`.
    /// `Pinned` and `Primary` repos are NEVER touched.
    pub async fn run_disk_gc_to_target(&self, target_bytes: u64) -> Result<DiskGcResult> {
        let store = self.store.clone();
        let root = self.ephemeral_root();
        let result = tokio::task::spawn_blocking(move || {
            run_disk_gc_sync(&store, &root, target_bytes)
        })
        .await
        .map_err(|e| anyhow!("disk GC join error: {e}"))??;

        self.events
            .emit_json("mesh:disk_budget_updated", serde_json::to_value(&result.status)?);
        Ok(result)
    }

    /* ── 4. Shared BOT Immediate Execution (`run_shared_bot`) ── */

    pub async fn run_shared_bot(
        &self,
        bot_id: &str,
        prompt: Option<String>,
    ) -> Result<SharedBotRunResult> {
        let started = Instant::now();
        let trimmed_id = bot_id.trim();
        if trimmed_id.is_empty() {
            bail!("botId cannot be empty");
        }

        let bot = self
            .store
            .get_shared_bot(trimmed_id)?
            .ok_or_else(|| anyhow!("shared bot not found: {trimmed_id}"))?;

        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        let (_, self_node_id) = self.resolve_mesh_and_self_ids();
        let host_node = known_nodes
            .iter()
            .find(|n| n.node_id == bot.host_node_id);

        if let Some(node) = host_node {
            if node.is_revoked {
                bail!(
                    "NODE_REVOKED: shared bot '{}' host node '{}' has been revoked",
                    bot.name,
                    node.display_name
                );
            }
        }

        let executed_locally = bot.host_node_id == "local"
            || bot.host_node_id == self_node_id.as_str()
            || bot.host_node_id == self.device_keys.node_id().to_hex()
            || host_node.is_some_and(|n| n.is_self);

        if executed_locally {
            let acp_router = self.acp.clone().unwrap_or_else(|| {
                Arc::new(crate::acp::AcpRouter::new(
                    self.store.clone(),
                    self.events.clone(),
                ))
            });
            let run = crate::bot_scheduler::execute_bot_with_acp(
                self.store.clone(),
                acp_router,
                self.events.clone(),
                trimmed_id,
                prompt,
                "manual",
            )
            .await?;

            let thread_id = run
                .thread_id
                .clone()
                .unwrap_or_else(|| format!("bot-thread-{}", bot.id));
            let ran_at = run
                .finished_at
                .clone()
                .unwrap_or_else(|| run.started_at.clone());
            let summary = run.output_summary.clone();

            // Record SharedBotEvent in the causal sync log
            {
                let (mesh_id, self_id) = self.resolve_mesh_and_self_ids();
                let mut st = self.sync_state.lock().await;
                let seq = st.next_origin_seq;
                st.next_origin_seq += 1;
                let hlc = st.hlc.tick_now();
                if let Ok(ev) = SyncEvent::new(
                    mesh_id,
                    self_id,
                    seq,
                    hlc,
                    Vec::new(),
                    thread_id.clone(),
                    None,
                    Vec::new(),
                    EventPayload::SharedBotEvent {
                        bot_id: bot.id.clone(),
                        bot_handle: bot.handle.clone(),
                        thread_id: thread_id.clone(),
                        host_node_id: SyncNodeId::new(bot.host_node_id.clone()),
                        event_kind: "manual_run".to_string(),
                        summary: summary.clone(),
                        metadata_json: None,
                    },
                ) {
                    let _ = st.event_log.append(ev);
                }
            }

            let updated_bot = self
                .store
                .get_shared_bot(&bot.id)?
                .unwrap_or(bot);
            let duration_ms = run
                .duration_ms
                .map(|d| d.max(1) as u64)
                .unwrap_or_else(|| started.elapsed().as_millis().max(1) as u64);
            let result = SharedBotRunResult {
                ok: run.status == "ok",
                bot: updated_bot,
                thread_id,
                executed_locally: true,
                summary,
                ran_at,
                duration_ms,
            };

            self.events
                .emit_json("mesh:shared_bot_run", serde_json::to_value(&result)?);
            return Ok(result);
        }

        let prompt_clean = prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if !bot.description.trim().is_empty() {
                    format!("立即执行共享 BOT 例行任务：{}", bot.description.trim())
                } else {
                    format!("立即执行共享 BOT {} 状态巡检与汇报。", bot.handle)
                }
            });

        // Ensure a dedicated persistent thread exists for this Shared BOT
        let thread_id = if let Some(ref existing_tid) = bot.thread_id {
            if self.store.get_thread(existing_tid)?.is_some() {
                existing_tid.clone()
            } else {
                let created = self.store.create_thread(CreateThreadRequest {
                    id: Some(existing_tid.clone()),
                    slug: format!("{} ({})", bot.name, bot.handle),
                    repo: "global".to_string(),
                    title_source: Some("user".to_string()),
                    thread_source: Some("bot".to_string()),
                    delegated_agent_handle: Some(bot.handle.clone()),
                })?;
                created.id
            }
        } else {
            let candidate_id = format!("bot-thread-{}", bot.id);
            if self.store.get_thread(&candidate_id)?.is_some() {
                candidate_id
            } else {
                let created = self.store.create_thread(CreateThreadRequest {
                    id: Some(candidate_id),
                    slug: format!("{} ({})", bot.name, bot.handle),
                    repo: "global".to_string(),
                    title_source: Some("user".to_string()),
                    thread_source: Some("bot".to_string()),
                    delegated_agent_handle: Some(bot.handle.clone()),
                })?;
                created.id
            }
        };

        let now_hhmm = chrono::Local::now().format("%H:%M").to_string();
        let _ = self.store.append_stream_item(
            &thread_id,
            StreamItem::User {
                id: format!("u-bot-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                time: now_hhmm.clone(),
                text: prompt_clean.clone(),
                mention: Some(bot.handle.clone()),
                attachments: Vec::new(),
            },
        );

        let engine_id = EngineId::from_str_lossy(&bot.engine);
        let is_shell_only = matches!(
            bot.engine.trim().to_ascii_uppercase().as_str(),
            "DIAGNOSTIC" | "OPS_CLI"
        );

        let (summary, reply_text, ok_flag) = if is_shell_only {
            let rpc_res = self
                .call_peer_rpc(
                    &bot.host_node_id,
                    &bot.host_node_name,
                    "bot_trigger",
                    json!({
                        "botId": bot.id,
                        "prompt": prompt_clean,
                    }),
                    60_000,
                )
                .await
                .map_err(|e| anyhow!("remote bot_trigger failed on '{}': {e}", bot.host_node_name))?;
            let status_str = rpc_res
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("succeeded");
            let stdout_log = rpc_res
                .get("stdoutLog")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let stderr_log = rpc_res
                .get("stderrLog")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let rpc_summary = rpc_res
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("completed")
                .trim();
            let full_text = if !stdout_log.is_empty() {
                stdout_log.to_string()
            } else if !stderr_log.is_empty() {
                stderr_log.to_string()
            } else {
                rpc_summary.to_string()
            };
            (
                truncate_utf8_preview(rpc_summary, 200),
                full_text,
                status_str == "succeeded",
            )
        } else {
            let resp = self
                .execute_remote_bot_acp_turn(
                    &bot,
                    &thread_id,
                    engine_id,
                    &prompt_clean,
                    None,
                    None,
                )
                .await?;
            let clean_reply = crate::acp::sanitize::sanitize_assistant_text(&resp.text);
            let preview = clean_reply
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("completed")
                .trim();
            (
                truncate_utf8_preview(preview, 200),
                clean_reply,
                true,
            )
        };

        let ran_at = chrono::Utc::now().to_rfc3339();
        let clean_reply_text = crate::acp::sanitize::sanitize_assistant_text(&reply_text);
        if !clean_reply_text.trim().is_empty() {
            let _ = self.store.append_stream_item(
                &thread_id,
                StreamItem::Assistant {
                    id: format!("a-bot-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                    engine: engine_id,
                    author: Some(bot.name.clone()),
                    badge: Some(format!("远端 · {}", bot.host_node_name)),
                    time: now_hhmm,
                    text: clean_reply_text,
                    thought: None,
                    thought_sec: None,
                    tool_calls: None,
                    artifact_id: None,
                    artifact_ids: None,
                    memory_refs: None,
                    memory_write: None,
                    metrics: None,
                },
            );
        }

        // Record SharedBotEvent in the causal sync log
        {
            let (mesh_id, self_id) = self.resolve_mesh_and_self_ids();
            let mut st = self.sync_state.lock().await;
            let seq = st.next_origin_seq;
            st.next_origin_seq += 1;
            let hlc = st.hlc.tick_now();
            if let Ok(ev) = SyncEvent::new(
                mesh_id,
                self_id,
                seq,
                hlc,
                Vec::new(),
                thread_id.clone(),
                None,
                Vec::new(),
                EventPayload::SharedBotEvent {
                    bot_id: bot.id.clone(),
                    bot_handle: bot.handle.clone(),
                    thread_id: thread_id.clone(),
                    host_node_id: SyncNodeId::new(bot.host_node_id.clone()),
                    event_kind: "manual_run".to_string(),
                    summary: summary.clone(),
                    metadata_json: None,
                },
            ) {
                let _ = st.event_log.append(ev);
            }
        }

        let updated_bot = self.store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some(bot.id),
            name: bot.name,
            handle: bot.handle,
            description: Some(bot.description),
            host_node_id: Some(bot.host_node_id),
            host_node_name: Some(bot.host_node_name),
            engine: bot.engine,
            model_id: bot.model_id,
            effort: bot.effort,
            schedule_cron: bot.schedule_cron,
            status: Some("online".to_string()),
            scope_summary: Some(bot.scope_summary),
            thread_id: Some(thread_id.clone()),
            last_run_at: Some(ran_at.clone()),
            last_summary: Some(summary.clone()),
            is_supervisor: None,
        })?;

        let duration_ms = started.elapsed().as_millis().max(1) as u64;
        let result = SharedBotRunResult {
            ok: ok_flag,
            bot: updated_bot,
            thread_id,
            executed_locally,
            summary,
            ran_at,
            duration_ms,
        };

        self.events
            .emit_json("mesh:shared_bot_run", serde_json::to_value(&result)?);
        Ok(result)
    }

    /* ── 4b. Remote Interactive ACP Bot Routing (`keel/rpc/1` Streaming + Remote Approval) ── */

    /// Returns `true` when `host_node_id` refers to a remote peer rather than this local workstation.
    pub fn is_remote_host(&self, host_node_id: &str) -> bool {
        let trimmed = host_node_id.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("local") {
            return false;
        }
        let (_, self_node_id) = self.resolve_mesh_and_self_ids();
        if trimmed == self_node_id.as_str() || trimmed == self.device_keys.node_id().to_hex() {
            return false;
        }
        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        if known_nodes
            .iter()
            .any(|n| n.node_id == trimmed && n.is_self)
        {
            return false;
        }
        true
    }

    /// Resolves whether an incoming `AcpPromptRequest` targets a Bot hosted on a remote Mesh node.
    pub fn resolve_remote_bot_for_prompt(&self, req: &AcpPromptRequest) -> Option<SharedBotRecord> {
        let bots = self.store.list_shared_bots().ok()?;
        let thread_snapshot = self.store.get_thread(&req.thread_id).ok().flatten();
        let effective_handle = req
            .agent_handle
            .as_deref()
            .or(req.mention.as_deref())
            .or_else(|| {
                thread_snapshot
                    .as_ref()
                    .and_then(|t| t.delegated_agent_handle.as_deref())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let matched = if let Some(handle) = effective_handle {
            let norm = handle.trim_start_matches('@').to_ascii_lowercase();
            bots.into_iter().find(|b| {
                b.handle
                    .trim()
                    .trim_start_matches('@')
                    .to_ascii_lowercase()
                    == norm
                    || b.id == handle
            })
        } else {
            bots.into_iter()
                .find(|b| b.thread_id.as_deref() == Some(req.thread_id.as_str()))
        }?;

        if self.is_remote_host(&matched.host_node_id) {
            // Defense-in-depth: if the Bot's `host_node_id` doesn't exist in `mesh_node_certs`
            // at all and its `host_node_name` matches this machine's own hostname aliases,
            // heal it back to the local self node instead of failing as an offline remote peer.
            let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
            let exists_in_mesh = known_nodes
                .iter()
                .any(|n| n.node_id == matched.host_node_id.trim());
            if !exists_in_mesh {
                let aliases = crate::remote::capability_probe::detect_local_hostname_aliases();
                if aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(matched.host_node_name.trim()))
                {
                    let canonical = crate::remote::capability_probe::detect_hostname();
                    let _ = self
                        .store
                        .reconcile_local_self_identity_and_bots(&canonical, &aliases);
                    return None;
                }
            }
            Some(matched)
        } else {
            None
        }
    }

    async fn resolve_connected_remote_peer(
        &self,
        host_node_id: &str,
        host_name: &str,
    ) -> Result<(Arc<MeshNode>, MeshNodeId)> {
        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        if let Some(node) = known_nodes.iter().find(|n| n.node_id == host_node_id) {
            if node.is_revoked {
                bail!(
                    "NODE_REVOKED: remote host '{}' has been revoked",
                    node.display_name
                );
            }
        }

        let peer_id = MeshNodeId::from_hex(host_node_id).map_err(|e| {
            anyhow!(
                "invalid remote host node ID '{}' ({host_name}): {e}",
                host_node_id
            )
        })?;
        let mesh_node = self.ensure_live_mesh_node().await?;

        if !mesh_node.is_peer_connected(&peer_id) {
            if let Some(persisted) = self.load_persisted_live_state() {
                if let Some(kp) = persisted
                    .known_peers
                    .into_iter()
                    .find(|p| p.node_id_hex == host_node_id)
                {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        mesh_node.connect_peer(kp.endpoint_addr),
                    )
                    .await;
                }
            }
        }

        if !mesh_node.is_peer_connected(&peer_id) {
            bail!(
                "远端节点「{host_name}」当前离线或未建立实时 P2P 连接，请先确认 Keel Connect 中该服务器在线。"
            );
        }

        Ok((mesh_node, peer_id))
    }

    async fn resolve_peer_transport_context(
        &self,
        host_node_id: &str,
        host_name: &str,
    ) -> Result<(
        Arc<MeshNode>,
        MeshNodeId,
        SshAuthContext,
        MeshTransportMode,
        Option<MeshNodeTransportConfig>,
    )> {
        let known_nodes = self.store.list_mesh_nodes(None).unwrap_or_default();
        if let Some(node) = known_nodes.iter().find(|n| n.node_id == host_node_id) {
            if node.is_revoked {
                bail!(
                    "NODE_REVOKED: remote host '{}' has been revoked",
                    node.display_name
                );
            }
        }

        let peer_id = MeshNodeId::from_hex(host_node_id).map_err(|e| {
            anyhow!(
                "invalid remote host node ID '{}' ({host_name}): {e}",
                host_node_id
            )
        })?;
        let mesh_node = self.ensure_live_mesh_node().await?;
        let auth = SshAuthContext {
            mesh_id: mesh_node.mesh_id(),
            self_bundle: mesh_node.self_bundle(),
            revocations: mesh_node.revocations_snapshot(),
        };
        let transport_cfg = self.store.get_node_transport(host_node_id).ok().flatten();
        let mode = transport_cfg
            .as_ref()
            .filter(|c| {
                c.ssh_target
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_some()
            })
            .map(|c| c.transport_mode)
            .unwrap_or(MeshTransportMode::P2p);

        if mode != MeshTransportMode::P2p {
            if let Some(ref cfg) = transport_cfg {
                if self.ssh_transport.node_status(host_node_id).await.is_none() {
                    let _ = self.ssh_transport.apply_node_config(cfg.clone()).await;
                }
            }
        }

        Ok((mesh_node, peer_id, auth, mode, transport_cfg))
    }

    /// Unified dual-channel unary RPC facade (`auto` -> SSH priority + zero-downtime P2P fallback;
    /// `ssh` -> SSH only; `p2p` -> `iroh` P2P only).
    pub async fn call_peer_rpc(
        &self,
        host_node_id: &str,
        host_name: &str,
        method: &str,
        params: serde_json::Value,
        deadline_ms: u32,
    ) -> Result<serde_json::Value> {
        let (_mesh_node, peer_id, auth, mode, _cfg) = self
            .resolve_peer_transport_context(host_node_id, host_name)
            .await?;

        if mode != MeshTransportMode::P2p {
            let wait = if mode == MeshTransportMode::Ssh {
                Duration::from_secs(12)
            } else {
                Duration::from_millis(800)
            };
            match self
                .ssh_transport
                .call_rpc(
                    host_node_id,
                    &peer_id,
                    &auth,
                    method,
                    params.clone(),
                    deadline_ms,
                    wait,
                )
                .await
            {
                Ok(val) => return Ok(val),
                Err(SshRpcCallError::RemoteRejected { code, message }) => {
                    bail!("{code}: {message}");
                }
                Err(SshRpcCallError::TransportUnavailable { diag_code, message }) => {
                    if mode == MeshTransportMode::Ssh {
                        bail!("远端节点「{host_name}」SSH 通道不可用（{diag_code}）：{message}");
                    }
                    tracing::info!(
                        node_id = %host_node_id,
                        diag_code = %diag_code,
                        method = %method,
                        "SSH channel unavailable in auto mode; falling back to iroh P2P"
                    );
                }
            }
        }

        let (mesh_node, peer_id) = self
            .resolve_connected_remote_peer(host_node_id, host_name)
            .await?;
        mesh_node
            .call_rpc(&peer_id, method, params)
            .await
            .map_err(|e| anyhow!("{e}"))
    }

    /// Unified dual-channel streaming RPC facade (`auto` / `ssh` / `p2p`).
    /// Guarantees per-request non-preemption: once a stream starts on either transport it runs to
    /// completion without mid-turn cutover; if SSH is unavailable before stream start in `auto`
    /// mode, transparently falls back to `iroh` P2P.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_peer_rpc_stream<F>(
        &self,
        host_node_id: &str,
        host_name: &str,
        method: &str,
        params: serde_json::Value,
        deadline_ms: u32,
        mut on_chunk: F,
    ) -> Result<serde_json::Value>
    where
        F: FnMut(ExecOutputChannel, Vec<u8>) + Send,
    {
        let (_mesh_node, peer_id, auth, mode, _cfg) = self
            .resolve_peer_transport_context(host_node_id, host_name)
            .await?;

        if mode != MeshTransportMode::P2p {
            let wait = if mode == MeshTransportMode::Ssh {
                Duration::from_secs(12)
            } else {
                Duration::from_millis(800)
            };
            match self
                .ssh_transport
                .call_rpc_stream(
                    host_node_id,
                    &peer_id,
                    &auth,
                    method,
                    params.clone(),
                    deadline_ms,
                    wait,
                    &mut on_chunk,
                )
                .await
            {
                Ok(val) => return Ok(val),
                Err(SshRpcCallError::RemoteRejected { code, message }) => {
                    bail!("{code}: {message}");
                }
                Err(SshRpcCallError::TransportUnavailable { diag_code, message }) => {
                    if mode == MeshTransportMode::Ssh {
                        bail!("远端节点「{host_name}」SSH 通道不可用（{diag_code}）：{message}");
                    }
                    tracing::info!(
                        node_id = %host_node_id,
                        diag_code = %diag_code,
                        method = %method,
                        "SSH streaming channel unavailable in auto mode; falling back to iroh P2P"
                    );
                }
            }
        }

        let (mesh_node, peer_id) = self
            .resolve_connected_remote_peer(host_node_id, host_name)
            .await?;
        mesh_node
            .call_rpc_stream(&peer_id, method, params, deadline_ms, &mut on_chunk)
            .await
            .map_err(|e| anyhow!("{e}"))
    }

    /// Unified dual-channel loopback TCP stream opener (`POST /v1/mesh/tunnel` Upgrade vs `keel/tunnel/1`).
    pub async fn open_peer_tcp_stream(
        &self,
        host_node_id: &str,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<PeerTcpStream> {
        let (_mesh_node, peer_id, auth, mode, _cfg) = self
            .resolve_peer_transport_context(host_node_id, host_node_id)
            .await?;

        if mode != MeshTransportMode::P2p {
            let wait = if mode == MeshTransportMode::Ssh {
                Duration::from_secs(12)
            } else {
                Duration::from_millis(800)
            };
            match self
                .ssh_transport
                .open_tcp_tunnel(host_node_id, &peer_id, &auth, remote_host, remote_port, wait)
                .await
            {
                Ok(stream) => return Ok(PeerTcpStream::Ssh(stream)),
                Err(SshRpcCallError::RemoteRejected { code, message }) => {
                    bail!("{code}: {message}");
                }
                Err(SshRpcCallError::TransportUnavailable { diag_code, message }) => {
                    if mode == MeshTransportMode::Ssh {
                        bail!("SSH 端口转发不可用（{diag_code}）：{message}");
                    }
                }
            }
        }

        let (mesh_node, peer_id) = self
            .resolve_connected_remote_peer(host_node_id, host_node_id)
            .await?;
        let quic = mesh_node
            .open_tcp_tunnel(&peer_id, remote_host.to_string(), remote_port)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        Ok(PeerTcpStream::Quic(quic))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_remote_bot_acp_turn(
        &self,
        bot: &SharedBotRecord,
        thread_id: &str,
        engine: EngineId,
        prompt: &str,
        model_override: Option<String>,
        effort_override: Option<String>,
    ) -> Result<RemoteBotAcpTurnOutcome> {
        let peer_id = MeshNodeId::from_hex(&bot.host_node_id).map_err(|e| {
            anyhow!(
                "invalid remote host node ID '{}' ({}): {e}",
                bot.host_node_id,
                bot.host_node_name
            )
        })?;
        let repos = self.store.list_repos().unwrap_or_default();
        let matched_agent = self
            .store
            .list_global_agents()
            .ok()
            .and_then(|agents| {
                let norm = bot.handle.trim().trim_start_matches('@').to_ascii_lowercase();
                agents.into_iter().find(|a| {
                    a.handle
                        .trim()
                        .trim_start_matches('@')
                        .eq_ignore_ascii_case(&norm)
                })
            });
        let bot_chat_ctx = crate::bot_scheduler::build_bot_chat_context(
            Some(self.store.data_dir()),
            bot,
            matched_agent.as_ref(),
            &repos,
        );

        let same_engine_as_bot =
            !bot.engine.trim().is_empty() && EngineId::from_str_lossy(&bot.engine) == engine;
        let explicit_model = model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let explicit_effort = effort_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let bot_default_model = if same_engine_as_bot {
            bot.model_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let bot_default_effort = if same_engine_as_bot {
            bot.effort
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let explicit_model_differs_from_bot = match (
            explicit_model.as_deref(),
            bot_default_model.as_deref(),
        ) {
            (Some(explicit), Some(bot_m)) => !explicit.eq_ignore_ascii_case(bot_m),
            (Some(_), None) => true,
            _ => false,
        };
        let effective_model = explicit_model.or(bot_default_model);
        let effective_effort = explicit_effort.or_else(|| {
            if explicit_model_differs_from_bot {
                None
            } else {
                bot_default_effort
            }
        });

        let payload = json!({
            "botId": bot.id,
            "threadId": thread_id,
            "engine": engine.as_str(),
            "prompt": prompt,
            "systemPrompt": if bot_chat_ctx.persona_prompt.trim().is_empty() {
                None
            } else {
                Some(bot_chat_ctx.persona_prompt)
            },
            "modelId": effective_model,
            "effort": effective_effort,
            "permissionMode": bot_chat_ctx.permission_mode,
            "author": bot.name,
            "botHandle": bot.handle,
            "timeoutSecs": 300,
            "permissionTimeoutSecs": 300,
        });

        if let Ok(mut map) = self.remote_active_threads.write() {
            map.insert(thread_id.to_string(), peer_id);
        }

        let events = self.events.clone();
        let remote_perms = self.remote_permissions.clone();
        let remote_sessions = self.remote_active_sessions.clone();
        let tid_owned = thread_id.to_string();
        let default_author = bot.name.clone();
        let stream_sanitizer = Arc::new(std::sync::Mutex::new(
            crate::acp::sanitize::StreamingAssistantSanitizer::new(),
        ));

        let rpc_res = self
            .call_peer_rpc_stream(
                &bot.host_node_id,
                &bot.host_node_name,
                "bot_acp_prompt",
                payload,
                310_000,
                move |channel, data| {
                    if channel != ExecOutputChannel::AcpDelta {
                        return;
                    }
                    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&data) else {
                        return;
                    };
                    let ev_kind = val
                        .get("event")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    match ev_kind {
                        "session_update" => {
                            let sid = val
                                .get("sessionId")
                                .and_then(|v| v.as_str())
                                .unwrap_or("remote")
                                .to_string();
                            if let Ok(mut smap) = remote_sessions.write() {
                                smap.insert(sid.clone(), peer_id);
                            }
                            let update_tid = val
                                .get("threadId")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&tid_owned)
                                .to_string();
                            let update_engine = val
                                .get("engine")
                                .and_then(|v| v.as_str())
                                .map(EngineId::from_str_lossy)
                                .unwrap_or(engine);
                            let update_kind = val
                                .get("kind")
                                .and_then(|v| v.as_str())
                                .unwrap_or("status")
                                .to_string();
                            let update_author = val
                                .get("author")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                                .or_else(|| Some(default_author.clone()));
                            let mut update_text = val
                                .get("text")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);

                            if update_kind == "text_delta" {
                                if let Some(raw_chunk) = update_text.as_deref() {
                                    let clean_chunk = stream_sanitizer
                                        .lock()
                                        .unwrap_or_else(|p| p.into_inner())
                                        .push(raw_chunk);
                                    if clean_chunk.is_empty() {
                                        return;
                                    }
                                    update_text = Some(clean_chunk);
                                }
                            } else if update_kind == "done" {
                                let tail = stream_sanitizer
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .finish();
                                if !tail.is_empty() {
                                    let tail_ev = AcpSessionUpdateEvent {
                                        session_id: sid.clone(),
                                        thread_id: update_tid.clone(),
                                        engine: update_engine,
                                        kind: "text_delta".to_string(),
                                        text: Some(tail),
                                        tool_name: None,
                                        status: None,
                                        author: update_author.clone(),
                                        metrics: None,
                                    };
                                    if let Ok(v) = serde_json::to_value(&tail_ev) {
                                        events.emit_json("acp:session_update", v);
                                    }
                                }
                            }

                            let ev = AcpSessionUpdateEvent {
                                session_id: sid,
                                thread_id: update_tid,
                                engine: update_engine,
                                kind: update_kind,
                                text: update_text,
                                tool_name: val
                                    .get("toolName")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string),
                                status: val
                                    .get("status")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string),
                                author: update_author,
                                metrics: None,
                            };
                            if let Ok(v) = serde_json::to_value(&ev) {
                                events.emit_json("acp:session_update", v);
                            }
                        }
                        "permission_request" => {
                            let req_id = val
                                .get("requestId")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            if req_id.is_empty() {
                                return;
                            }
                            if let Ok(mut pmap) = remote_perms.write() {
                                pmap.insert(req_id.clone(), peer_id);
                            }
                            let options: Vec<AcpPermissionOption> = val
                                .get("options")
                                .and_then(|v| serde_json::from_value(v.clone()).ok())
                                .unwrap_or_default();
                            let ev = AcpPermissionRequestEvent {
                                request_id: req_id,
                                session_id: val
                                    .get("sessionId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("remote")
                                    .to_string(),
                                thread_id: val
                                    .get("threadId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&tid_owned)
                                    .to_string(),
                                engine: val
                                    .get("engine")
                                    .and_then(|v| v.as_str())
                                    .map(EngineId::from_str_lossy)
                                    .unwrap_or(engine),
                                title: val
                                    .get("title")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Remote Bot Permission Request")
                                    .to_string(),
                                description: val
                                    .get("description")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                options,
                            };
                            if let Ok(v) = serde_json::to_value(&ev) {
                                events.emit_json("acp:permission_request", v);
                            }
                        }
                        "session_closed" => {
                            let ev = AcpSessionClosedEvent {
                                session_id: val
                                    .get("sessionId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("remote")
                                    .to_string(),
                                thread_id: val
                                    .get("threadId")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or(&tid_owned)
                                    .to_string(),
                                engine: val
                                    .get("engine")
                                    .and_then(|v| v.as_str())
                                    .map(EngineId::from_str_lossy)
                                    .unwrap_or(engine),
                                reason: val
                                    .get("reason")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("closed")
                                    .to_string(),
                            };
                            if let Ok(v) = serde_json::to_value(&ev) {
                                events.emit_json("acp:session_closed", v);
                            }
                        }
                        _ => {}
                    }
                },
            )
            .await;

        if let Ok(mut map) = self.remote_active_threads.write() {
            map.remove(thread_id);
        }

        let res_val = rpc_res.map_err(|e| {
            self.events.on_thread_permissions_cleared(thread_id);
            anyhow!(
                "远端节点「{}」执行 ACP 对话失败：{e}",
                bot.host_node_name
            )
        })?;
        self.events.on_thread_permissions_cleared(thread_id);

        let session_id = res_val
            .get("sessionId")
            .and_then(|v| v.as_str())
            .unwrap_or("remote")
            .to_string();
        if let Ok(mut smap) = self.remote_active_sessions.write() {
            smap.insert(session_id.clone(), peer_id);
        }

        Ok(RemoteBotAcpTurnOutcome {
            session_id,
            acp_session_id: res_val
                .get("acpSessionId")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            text: crate::acp::sanitize::sanitize_assistant_text(
                res_val
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            ),
            thought: res_val
                .get("thought")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            duration_ms: res_val
                .get("durationMs")
                .and_then(|v| v.as_u64())
                .unwrap_or(1),
            input_tokens: res_val.get("inputTokens").and_then(|v| v.as_u64()),
            output_tokens: res_val.get("outputTokens").and_then(|v| v.as_u64()),
            total_tokens: res_val.get("totalTokens").and_then(|v| v.as_u64()),
            model: effective_model,
            effort: effective_effort,
        })
    }

    /// Routes an interactive `send_acp_prompt` turn to a Bot hosted on a remote `keel-server`
    /// over streaming `keel/rpc/1`, emitting standard `acp:session_update` & `acp:permission_request`
    /// events and persisting the completed assistant message locally.
    pub async fn send_remote_bot_prompt(
        &self,
        req: AcpPromptRequest,
        bot: SharedBotRecord,
    ) -> Result<AcpPromptResponse> {
        // Repository firewall enforcement: never forward prompts bound to a firewalled local repo
        // (checked on thread repo, explicit cwd, AND any linked Bot Todo repo).
        let thread_snapshot = self.store.get_thread(&req.thread_id).ok().flatten();
        let thread_repo = thread_snapshot.as_ref().map(|t| t.repo.clone());
        let linked_todo_repo = thread_snapshot
            .as_ref()
            .and_then(|t| t.linked_todo_id.as_deref())
            .and_then(|tid| self.store.bot_todo_get_detail(tid, None).ok().flatten())
            .and_then(|d| d.todo.repo_id);
        if let Ok(repos) = self.store.list_repos() {
            if let Some(repo) = repos.iter().find(|r| {
                r.firewall
                    && (thread_repo
                        .as_deref()
                        .is_some_and(|rid| r.id == rid || r.name.eq_ignore_ascii_case(rid))
                        || linked_todo_repo
                            .as_deref()
                            .is_some_and(|rid| r.id == rid || r.name.eq_ignore_ascii_case(rid))
                        || req.cwd.as_deref().is_some_and(|cwd| {
                            let rpath = r.path.trim();
                            !rpath.is_empty() && Path::new(cwd).starts_with(Path::new(rpath))
                        }))
            }) {
                bail!(
                    "FIREWALL_BLOCKED: repository '{}' has firewall=true and cannot be dispatched to remote Bot '{}' on '{}'",
                    repo.name,
                    bot.name,
                    bot.host_node_name
                );
            }
        }

        let engine = req.engine;
        let outcome = self
            .execute_remote_bot_acp_turn(
                &bot,
                &req.thread_id,
                engine,
                &req.text,
                req.model_override.clone(),
                req.effort_override.clone(),
            )
            .await?;

        let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
        let metrics = TurnMetrics {
            ttft_ms: None,
            duration_ms: Some(outcome.duration_ms),
            tps: None,
            input_tokens: outcome.input_tokens,
            output_tokens: outcome.output_tokens,
            cached_read_tokens: None,
            cached_write_tokens: None,
            thought_tokens: None,
            total_tokens: outcome.total_tokens,
            cache_hit_rate: None,
            context_used: None,
            context_size: None,
            model: outcome.model,
            effort: outcome.effort,
        };

        let clean_text = crate::acp::sanitize::sanitize_assistant_text(&outcome.text);
        let safe_thought = outcome.thought.and_then(|t| {
            let redacted = crate::security::redact_secrets(&t).redacted_text;
            let trimmed = redacted.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.len() == redacted.len() {
                Some(redacted)
            } else {
                Some(trimmed.to_string())
            }
        });
        let has_thought = safe_thought.is_some();
        let assistant_item = StreamItem::Assistant {
            id: format!("a-{}", uuid::Uuid::new_v4()),
            engine,
            author: Some(bot.name.clone()),
            badge: Some(format!("远端 · {}", bot.host_node_name)),
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: clean_text.clone(),
            thought: safe_thought,
            thought_sec: None,
            tool_calls: None,
            artifact_id: None,
            artifact_ids: None,
            memory_refs: None,
            memory_write: None,
            metrics: Some(metrics),
        };

        if !clean_text.trim().is_empty() || has_thought {
            let _ = self
                .store
                .append_stream_item(&req.thread_id, assistant_item.clone());
            if let Ok(Some(mut thread)) = self.store.get_thread(&req.thread_id) {
                let bot_norm = bot.handle.trim().trim_start_matches('@');
                let owns_thread = bot.thread_id.as_deref() == Some(req.thread_id.as_str())
                    || thread.delegated_agent_handle.as_deref().is_some_and(|h| {
                        h.trim()
                            .trim_start_matches('@')
                            .eq_ignore_ascii_case(bot_norm)
                    });
                if owns_thread {
                    let mut changed = false;
                    if thread.acp_engine != Some(engine) {
                        thread.acp_engine = Some(engine);
                        changed = true;
                    }
                    if let Some(ref remote_sid) = outcome.acp_session_id {
                        if thread.acp_session_id.as_deref() != Some(remote_sid.as_str()) {
                            thread.acp_session_id = Some(remote_sid.clone());
                            changed = true;
                        }
                    }
                    if changed {
                        let _ = self.store.save_thread(&thread);
                    }
                }
            }
        }

        let preview = clean_text
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("completed")
            .trim();
        let _ = self.store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some(bot.id),
            name: bot.name,
            handle: bot.handle,
            description: Some(bot.description),
            host_node_id: Some(bot.host_node_id),
            host_node_name: Some(bot.host_node_name),
            engine: bot.engine,
            model_id: bot.model_id,
            effort: bot.effort,
            schedule_cron: bot.schedule_cron,
            status: Some("online".to_string()),
            scope_summary: Some(bot.scope_summary),
            thread_id: bot.thread_id.or_else(|| Some(req.thread_id.clone())),
            last_run_at: Some(chrono::Utc::now().to_rfc3339()),
            last_summary: Some(truncate_utf8_preview(preview, 200)),
            is_supervisor: None,
        });

        Ok(AcpPromptResponse {
            session_id: outcome.session_id,
            turn_id,
            assistant_item,
            is_simulated: false,
            injected_memory_count: 0,
            acp_session_id: outcome.acp_session_id,
            cancelled: false,
        })
    }

    /// Forwards a user's Allow/Deny decision to a remote `keel-server` if `request_id` belongs
    /// to an active remote Bot permission prompt. Returns `Ok(true)` if handled remotely.
    pub async fn try_respond_remote_permission(
        &self,
        request_id: &str,
        option_id: &str,
    ) -> Result<bool> {
        let peer_id = {
            let mut guard = self
                .remote_permissions
                .write()
                .map_err(|_| anyhow!("remote_permissions lock poisoned"))?;
            guard.remove(request_id)
        };
        let Some(peer_id) = peer_id else {
            return Ok(false);
        };

        let peer_hex = peer_id.to_hex();
        self.call_peer_rpc(
            &peer_hex,
            &peer_hex,
            "bot_acp_respond_permission",
            json!({
                "requestId": request_id,
                "optionId": option_id,
            }),
            15_000,
        )
        .await
        .map_err(|e| anyhow!("remote bot_acp_respond_permission failed: {e}"))?;
        self.events.on_permission_resolved(request_id);
        Ok(true)
    }

    /// Best-effort cancels an active remote Bot turn by `thread_id` (works over SSH or P2P).
    pub async fn cancel_remote_bot_thread(&self, thread_id: &str) -> Result<bool> {
        let peer_id = self
            .remote_active_threads
            .read()
            .ok()
            .and_then(|map| map.get(thread_id).copied());
        let Some(peer_id) = peer_id else {
            return Ok(false);
        };
        let peer_hex = peer_id.to_hex();
        let res = self
            .call_peer_rpc(
                &peer_hex,
                &peer_hex,
                "bot_acp_cancel",
                json!({ "threadId": thread_id }),
                10_000,
            )
            .await
            .map_err(|e| anyhow!("remote bot_acp_cancel failed: {e}"))?;
        Ok(res
            .get("cancelled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true))
    }

    /// Best-effort cancels an active remote Bot session by `session_id` (works over SSH or P2P).
    pub async fn cancel_remote_bot_session(&self, session_id: &str) -> Result<bool> {
        let peer_id = self
            .remote_active_sessions
            .read()
            .ok()
            .and_then(|map| map.get(session_id).copied());
        let Some(peer_id) = peer_id else {
            return Ok(false);
        };
        let peer_hex = peer_id.to_hex();
        let res = self
            .call_peer_rpc(
                &peer_hex,
                &peer_hex,
                "bot_acp_cancel",
                json!({ "sessionId": session_id }),
                10_000,
            )
            .await
            .map_err(|e| anyhow!("remote bot_acp_cancel failed: {e}"))?;
        Ok(res
            .get("cancelled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true))
    }

    /// Best-effort syncs a newly created or updated remote-hosted `SharedBotRecord` to its
    /// target `keel-server` SuperNode (`bot_upsert` RPC) so 7x24 cron schedules and permissions stay aligned.
    pub async fn sync_shared_bot_to_remote(&self, bot: &SharedBotRecord) {
        if !self.is_remote_host(&bot.host_node_id) {
            return;
        }

        let repos = self.store.list_repos().unwrap_or_default();
        let bctx = crate::bot_scheduler::build_bot_chat_context(
            Some(self.store.data_dir()),
            bot,
            None,
            &repos,
        );
        let spec = json!({
            "id": bot.id,
            "name": bot.name,
            "handle": bot.handle,
            "description": bot.description,
            "hostNodeId": bot.host_node_id,
            "hostNodeName": bot.host_node_name,
            "engine": bot.engine,
            "modelId": bot.model_id,
            "effort": bot.effort,
            "permissionMode": bctx.permission_mode,
            "systemPrompt": if bctx.persona_prompt.trim().is_empty() {
                None
            } else {
                Some(bctx.persona_prompt)
            },
            "command": [],
            "timeoutSecs": 300,
            "scheduleCron": bot.schedule_cron,
            "enabled": bot.status.to_ascii_lowercase() != "paused",
            "status": bot.status,
            "scopeSummary": bot.scope_summary,
            "threadId": bot.thread_id,
        });

        if let Err(err) = self
            .call_peer_rpc(
                &bot.host_node_id,
                &bot.host_node_name,
                "bot_upsert",
                spec,
                15_000,
            )
            .await
        {
            tracing::debug!(
                bot_id = %bot.id,
                host = %bot.host_node_name,
                %err,
                "best-effort remote bot_upsert sync skipped"
            );
        }
    }

    /// Best-effort deletes a remote-hosted Bot from its target `keel-server` SuperNode.
    pub async fn delete_shared_bot_on_remote(&self, bot: &SharedBotRecord) {
        if !self.is_remote_host(&bot.host_node_id) {
            return;
        }
        let _ = self
            .call_peer_rpc(
                &bot.host_node_id,
                &bot.host_node_name,
                "bot_delete",
                json!({ "botId": bot.id }),
                15_000,
            )
            .await;
    }

    /* ── 5. Capability Routing & Security-Guarded Helpers for Mesh MCP Tools ── */

    pub async fn list_mesh_nodes_live(&self) -> Result<Vec<MeshNodeRecord>> {
        self.sync_live_peers_into_store().await;
        let caps = self.cached_local_capabilities().await;
        let mut nodes = self.store.list_mesh_nodes(Some(&caps))?;
        if nodes.is_empty() {
            // Even before formal mesh initialization, expose local workstation self-view for MCP discovery
            let self_scopes = enforce_role_scope_ceiling(
                "admin",
                &[
                    "read".into(),
                    "interact".into(),
                    "approve".into(),
                    "exec".into(),
                    "tunnel".into(),
                    "repo_sync".into(),
                    "mesh_admin".into(),
                ],
            );
            nodes.push(MeshNodeRecord {
                node_id: self.device_keys.node_id().to_hex(),
                display_name: caps.hostname.clone(),
                role: "admin".to_string(),
                platform: caps.os.clone(),
                os: caps.os.clone(),
                arch: caps.arch.clone(),
                online: true,
                path_kind: "local".to_string(),
                rtt_ms: Some(0),
                scopes: self_scopes,
                capabilities: capability_tags_from_manifest(&caps),
                bound_repos: caps.bound_repos.clone(),
                is_self: true,
                is_revoked: false,
                last_seen_at: caps.probed_at.clone(),
                transport_mode: None,
                ssh_target: None,
                ssh_port: None,
                ssh_identity_file: None,
                remote_api_port: None,
                host_key_policy: None,
                transport_diag_code: None,
                transport_warning: None,
            });
        }
        self.enrich_nodes_with_transport_telemetry(&mut nodes).await;
        Ok(nodes)
    }

    /// Ranks online mesh nodes matching `required_tags` / `preferred_tags` / `project_key` /
    /// `required_scope` using `keel_mesh::rank_candidates` while strictly enforcing role privilege
    /// ceilings (`SuperNode` NEVER holds `mesh_admin`, `approve`, `desktop_view`, `desktop_control`).
    pub async fn find_capability_matches(
        &self,
        required_tags: Vec<String>,
        preferred_tags: Vec<String>,
        project_key: Option<String>,
        required_scope_str: &str,
        min_free_disk_mb: u64,
        max_rtt_ms: Option<u32>,
        allow_ephemeral_borrow: bool,
    ) -> Result<Vec<serde_json::Value>> {
        let required_scope = parse_mesh_scope(required_scope_str)?;
        let nodes = self.list_mesh_nodes_live().await?;
        let policy = self.store.get_inbound_policy().unwrap_or_default();
        let disk_status = self.disk_budget_status().await.ok();

        let mut manifests: Vec<(MeshNodeRecord, MeshCapabilityManifest, ScopeSet, PathKind, Option<u32>)> =
            Vec::new();

        for node in nodes {
            if node.is_revoked || !node.online {
                continue;
            }
            let role = parse_node_role(&node.role);
            let effective_scope_names = enforce_role_scope_ceiling(&node.role, &node.scopes);
            let mut scope_set = ScopeSet::EMPTY;
            for name in &effective_scope_names {
                if let Some(parsed) = MeshScope::from_v1_or_v2_str(name) {
                    scope_set = scope_set.union(parsed);
                }
            }
            // Enforce hard keel-mesh role privilege ceiling
            scope_set = scope_set.intersection(role.max_allowed_scopes());

            let mesh_node_id = MeshNodeId::from_hex(&node.node_id)
                .unwrap_or_else(|_| synthetic_mesh_node_id(&node.node_id));
            let mut disk_budget = NodeDiskBudget::for_role(role);
            if node.is_self {
                disk_budget.max_ephemeral_bytes =
                    (policy.ephemeral_disk_budget_gb.max(1) as u64) * GIB_BYTES;
                if let Some(ref ds) = disk_status {
                    disk_budget.used_ephemeral_bytes = ds.used_bytes;
                    disk_budget.host_free_bytes = (ds.host_free_gb.max(0.0) * GIB_F64) as u64;
                }
            }

            let manifest = MeshCapabilityManifest {
                node_id: mesh_node_id,
                role,
                platform: parse_node_platform(&node.platform),
                os: node.os.clone(),
                arch: node.arch.clone(),
                hostname: node.display_name.clone(),
                cpu_cores: 8,
                total_ram_mb: 16_384,
                tools: node.capabilities.clone(),
                engines: Vec::new(),
                tags: node.capabilities.clone(),
                bound_repos: node.bound_repos.clone(),
                disk_budget,
                desktop_media: DesktopMediaCaps::default(),
                forwardable_ports: if node.is_self {
                    policy.allow_tunnel_ports.clone()
                } else {
                    Vec::new()
                },
                probed_at_unix_ms: chrono::Utc::now().timestamp_millis(),
            };

            let path_kind = parse_path_kind(&node.path_kind);
            let rtt_ms = node.rtt_ms;
            manifests.push((node, manifest, scope_set, path_kind, rtt_ms));
        }

        let query = CapabilityQuery {
            project_key,
            required_tags,
            preferred_tags,
            required_scope,
            min_free_disk_mb,
            max_rtt_ms,
            allow_ephemeral_borrow,
        };

        let candidates: Vec<(&MeshCapabilityManifest, ScopeSet, PathKind, Option<u32>)> = manifests
            .iter()
            .map(|(_, m, s, pk, rtt)| (m, *s, *pk, *rtt))
            .collect();

        let ranked = rank_candidates(&query, &candidates);
        let mut out = Vec::with_capacity(ranked.len());
        for score in ranked {
            if let Some((node, manifest, scopes, _, _)) = manifests
                .iter()
                .find(|(_, m, _, _, _)| m.node_id == score.node_id)
            {
                out.push(json!({
                    "nodeId": node.node_id,
                    "displayName": node.display_name,
                    "role": node.role,
                    "os": node.os,
                    "arch": node.arch,
                    "score": score.score,
                    "hasPrimaryRepo": score.has_primary_repo,
                    "pathKind": node.path_kind,
                    "rttMs": score.rtt_ms,
                    "effectiveScopes": scopes.to_names(),
                    "capabilities": node.capabilities,
                    "boundRepos": node.bound_repos,
                    "freeDiskMb": manifest.disk_budget.free_disk_mb(),
                    "isSelf": node.is_self,
                }));
            }
        }
        Ok(out)
    }

    /// Executes a borrowed command with strict multi-layer security enforcement:
    /// 1. Repo `firewall` guard (firewalled repos NEVER leave the local node)
    /// 2. `SuperNode` / `Mobile` role privilege ceiling + `LocalInboundPolicy.allow_remote_exec`
    /// 3. Revocation check (`is_revoked` strictly rejected)
    pub async fn exec_borrowed_command(
        &self,
        node_id: &str,
        command: &str,
        repo_id: Option<&str>,
        requested_scope: Option<&str>,
        caller_role: Option<&str>,
    ) -> Result<serde_json::Value> {
        let target_node_id = node_id.trim();
        let cmd_trimmed = command.trim();
        if target_node_id.is_empty() {
            bail!("keel_mesh_exec_borrowed requires 'node_id'");
        }
        if cmd_trimmed.is_empty() {
            bail!("keel_mesh_exec_borrowed requires non-empty 'command'");
        }

        let policy = self.store.get_inbound_policy().unwrap_or_default();
        let mesh_policy = to_keel_mesh_policy(&policy);

        // Enforce inbound caller role ceiling if specified (SuperNode inbound exec is blocked by default)
        if let Some(c_role_raw) = caller_role.map(str::trim).filter(|s| !s.is_empty()) {
            let c_role = parse_node_role(c_role_raw);
            let allowed_for_caller =
                mesh_policy.allowed_scopes_for_peer(&self.device_keys.node_id(), c_role);
            if !allowed_for_caller.contains(MeshScope::Exec) {
                bail!(
                    "ROLE_PRIVILEGE_CEILING: caller role '{}' is not permitted to invoke borrowed exec under LocalInboundPolicy",
                    c_role.as_str()
                );
            }
        }

        let nodes = self.list_mesh_nodes_live().await?;
        let target = nodes
            .iter()
            .find(|n| n.node_id == target_node_id)
            .ok_or_else(|| anyhow!("mesh node not found: {target_node_id}"))?;

        if target.is_revoked {
            bail!(
                "NODE_REVOKED: refused borrowed execution on revoked node '{}'",
                target.display_name
            );
        }

        let role = parse_node_role(&target.role);

        // Enforce hard protocol privilege ceiling (e.g. SuperNode NEVER holds mesh_admin/approve/desktop_*)
        if let Some(req_scope_raw) = requested_scope.map(str::trim).filter(|s| !s.is_empty()) {
            let parsed_set = MeshScope::from_v1_or_v2_str(req_scope_raw)
                .ok_or_else(|| anyhow!("unknown scope '{req_scope_raw}'"))?;
            role.validate_scopes(parsed_set)
                .map_err(|e| anyhow!("ROLE_PRIVILEGE_CEILING: {e}"))?;
        }
        // Check that target role is allowed to hold `Exec` at protocol level
        role.validate_scopes(ScopeSet::from_scope(MeshScope::Exec))
            .map_err(|e| anyhow!("ROLE_PRIVILEGE_CEILING: {e}"))?;

        let effective_scopes = enforce_role_scope_ceiling(&target.role, &target.scopes);
        if !effective_scopes.iter().any(|s| s == "exec") {
            bail!(
                "SCOPE_FORBIDDEN: node '{}' (role={}) does not hold 'exec' scope (SuperNode/restricted nodes require explicit exec grant)",
                target.display_name,
                target.role
            );
        }

        if !policy.allow_remote_exec {
            bail!("POLICY_DENIED: local inbound policy has allowRemoteExec=false");
        }

        // Strict repo firewall guard: firewalled repos are NEVER dispatched to remote borrowed nodes!
        let mut resolved_cwd: Option<String> = None;
        if let Some(rid) = repo_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(repos) = self.store.list_repos() {
                if let Some(repo) = repos
                    .iter()
                    .find(|r| r.id == rid || r.name.eq_ignore_ascii_case(rid))
                {
                    if repo.firewall && !target.is_self {
                        bail!(
                            "FIREWALL_BLOCKED: repository '{}' has firewall=true and cannot be dispatched to remote node '{}'",
                            repo.name,
                            target.display_name
                        );
                    }
                    if Path::new(&repo.path).is_dir() {
                        resolved_cwd = Some(repo.path.clone());
                    }
                }
            }
        }

        // On self node, execute command with strict timeout; on remote node, dispatch over live
        // MeshNode `keel/rpc/1` if connected or report queued borrowed execution plan.
        if target.is_self {
            let cmd_owned = cmd_trimmed.to_string();
            let cwd_owned = resolved_cwd.clone();
            let output = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || run_local_shell_command(&cmd_owned, cwd_owned.as_deref())),
            )
            .await
            .map_err(|_| anyhow!("borrowed command timed out after 15s"))?
            .map_err(|e| anyhow!("borrowed command join error: {e}"))??;

            return Ok(json!({
                "ok": output.exit_code == Some(0),
                "nodeId": target.node_id,
                "nodeName": target.display_name,
                "role": target.role,
                "executedLocally": true,
                "cwd": resolved_cwd,
                "exitCode": output.exit_code,
                "stdout": output.stdout,
                "stderr": output.stderr,
            }));
        }

        // Dispatch over unified dual-channel transport (SSH direct tunnel or live QUIC `keel/rpc/1`)
        let has_ssh_ready = self
            .ssh_transport
            .node_status(&target.node_id)
            .await
            .is_some_and(|s| s.state == SshTunnelState::Ready);
        let has_quic_ready = if let (Some(mesh_node), Ok(peer_id)) = (
            self.live_node.read().await.clone(),
            MeshNodeId::from_hex(&target.node_id),
        ) {
            mesh_node.is_peer_connected(&peer_id)
        } else {
            false
        };
        if has_ssh_ready || has_quic_ready {
            let rpc_res = self
                .call_peer_rpc(
                    &target.node_id,
                    &target.display_name,
                    "mesh_exec_borrowed",
                    json!({
                        "command": cmd_trimmed,
                        "repo": repo_id,
                    }),
                    60_000,
                )
                .await
                .map_err(|e| anyhow!("remote mesh_exec_borrowed failed: {e}"))?;
            return Ok(json!({
                "ok": true,
                "nodeId": target.node_id,
                "nodeName": target.display_name,
                "role": target.role,
                "executedLocally": false,
                "transport": if has_ssh_ready { "ssh_direct" } else { "keel/rpc/1" },
                "result": rpc_res,
            }));
        }

        Ok(json!({
            "ok": true,
            "nodeId": target.node_id,
            "nodeName": target.display_name,
            "role": target.role,
            "executedLocally": false,
            "dispatched": true,
            "command": cmd_trimmed,
            "repo": repo_id,
            "note": "Authorization checks passed (SuperNode ceiling, firewall guard, exec scope); peer QUIC channel is currently standby.",
        }))
    }
}

/* ── Strict SSRF Validation Helper ── */

/// Strict SSRF guard for `keel/tunnel/1`:
/// - ONLY permits literal `"127.0.0.1"` or `"::1"` IP addresses.
/// - REJECTS `169.254.169.254`, LAN IPs (`10/8`, `172.16/12`, `192.168/16`), public IPs,
///   ALL hostnames (including `"localhost"` and internal DNS names), and unlisted remote ports!
pub fn validate_strict_loopback_tunnel_target(
    raw_host: &str,
    remote_port: u16,
    policy: &LocalInboundPolicy,
) -> Result<(String, SocketAddr)> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() {
        bail!("PORT_NOT_ALLOWED: SSRF guard requires explicit 127.0.0.1 or ::1 target host");
    }
    if remote_port == 0 {
        bail!("PORT_NOT_ALLOWED: port 0 is forbidden");
    }

    // Reject ALL hostnames (no DNS resolution, no "localhost" bypass) — literal IP only
    let ip: IpAddr = trimmed.parse::<IpAddr>().map_err(|_| {
        anyhow!(
            "PORT_NOT_ALLOWED: SSRF guard rejected hostname '{trimmed}' — only literal 127.0.0.1 or ::1 allowed"
        )
    })?;

    let is_exact_loopback =
        ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == IpAddr::V6(Ipv6Addr::LOCALHOST);
    if !is_exact_loopback {
        bail!(
            "PORT_NOT_ALLOWED: SSRF guard rejected non-loopback IP '{ip}' (only 127.0.0.1 / ::1 allowed)"
        );
    }

    // Also run `keel_mesh::validate_tunnel_target` for canonical allowlist verification
    let canonical = ip.to_string();
    let mesh_policy = to_keel_mesh_policy(policy);
    let addr = validate_tunnel_target(&canonical, remote_port, &mesh_policy)
        .map_err(|e| anyhow!("PORT_NOT_ALLOWED: {e}"))?;

    Ok((canonical, addr))
}

/* ── Disk Budget Scanner & LRU GC Implementation ── */

struct ScannedEntry {
    entry: EphemeralDiskEntry,
    mtime_secs: u64,
}

fn scan_disk_budget_entries(store: &Store, ephemeral_root: &Path) -> Result<(Vec<ScannedEntry>, usize)> {
    let repos = store.list_repos().unwrap_or_default();
    let bindings = store.list_project_bindings().unwrap_or_default();

    let mut primary_paths: HashSet<PathBuf> = HashSet::new();
    for repo in &repos {
        if !repo.path.trim().is_empty() {
            let p = PathBuf::from(&repo.path);
            primary_paths.insert(p.canonicalize().unwrap_or(p));
        }
    }
    let mut pinned_keys: HashSet<String> = HashSet::new();
    for b in &bindings {
        if b.binding_role == "primary" || b.binding_role == "pinned" {
            pinned_keys.insert(b.project_key.to_ascii_lowercase());
            if let Some(ref lp) = b.local_path {
                let p = PathBuf::from(lp);
                primary_paths.insert(p.canonicalize().unwrap_or(p));
            }
        }
    }

    let mut entries = Vec::new();
    if ephemeral_root.is_dir() {
        for dir_item in std::fs::read_dir(ephemeral_root)? {
            let dir_item = dir_item?;
            let path = dir_item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            let is_primary = primary_paths.contains(&canonical);
            let is_pinned = !is_primary
                && (name.to_ascii_lowercase().starts_with("pinned-")
                    || path.join(".keel-pin").exists()
                    || path.join("pinned").exists()
                    || pinned_keys.contains(&name.to_ascii_lowercase()));

            let (size_bytes, latest_mtime) = measure_path_size_and_mtime(&path);
            let mtime_secs = latest_mtime
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let last_accessed_at = chrono::DateTime::<chrono::Utc>::from_timestamp(mtime_secs as i64, 0)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());

            let (tier, protected) = if is_primary {
                ("primary".to_string(), true)
            } else if is_pinned {
                ("pinned".to_string(), true)
            } else {
                ("warm".to_string(), false)
            };

            entries.push(ScannedEntry {
                entry: EphemeralDiskEntry {
                    id: format!("eph-{name}"),
                    name,
                    path: path.to_string_lossy().to_string(),
                    tier,
                    protected,
                    size_bytes,
                    last_accessed_at,
                },
                mtime_secs,
            });
        }
    }

    entries.sort_by(|a, b| {
        b.entry
            .protected
            .cmp(&a.entry.protected)
            .then_with(|| a.mtime_secs.cmp(&b.mtime_secs))
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });

    Ok((entries, repos.len()))
}

fn scan_disk_budget_sync(store: &Store, ephemeral_root: &Path) -> Result<DiskBudgetStatusSnapshot> {
    let policy = store.get_inbound_policy().unwrap_or_default();
    let budget_gb = policy.ephemeral_disk_budget_gb.max(1);
    let budget_bytes = (budget_gb as u64) * GIB_BYTES;

    let (scanned, primary_repo_count) = scan_disk_budget_entries(store, ephemeral_root)?;
    let used_bytes: u64 = scanned.iter().map(|s| s.entry.size_bytes).sum();
    let used_gb = round_two_decimals(used_bytes as f64 / GIB_F64);
    let usage_percent = if budget_bytes > 0 {
        round_one_decimal(((used_bytes as f64 / budget_bytes as f64) * 100.0).min(100.0))
    } else {
        0.0
    };

    let ephemeral_pinned = scanned.iter().filter(|s| s.entry.protected).count();
    let warm_count = scanned.iter().filter(|s| !s.entry.protected).count();
    let pinned_count = ephemeral_pinned + primary_repo_count;

    let host_free_gb = detect_free_disk_gb(store.data_dir());
    let needs_gc =
        used_bytes > budget_bytes || (host_free_gb > 0.0 && host_free_gb < HOST_FREE_FLOOR_GB);

    Ok(DiskBudgetStatusSnapshot {
        ephemeral_root: ephemeral_root.to_string_lossy().to_string(),
        budget_gb,
        budget_bytes,
        used_bytes,
        used_gb,
        usage_percent,
        host_free_gb,
        host_free_floor_gb: HOST_FREE_FLOOR_GB,
        pinned_count,
        warm_count,
        entries: scanned.into_iter().map(|s| s.entry).collect(),
        needs_gc,
        scanned_at: chrono::Utc::now().to_rfc3339(),
    })
}

fn run_disk_gc_sync(
    store: &Store,
    ephemeral_root: &Path,
    target_unprotected_bytes: u64,
) -> Result<DiskGcResult> {
    let (scanned, primary_repo_count) = scan_disk_budget_entries(store, ephemeral_root)?;
    let canonical_root = if ephemeral_root.exists() {
        ephemeral_root
            .canonicalize()
            .unwrap_or_else(|_| ephemeral_root.to_path_buf())
    } else {
        ephemeral_root.to_path_buf()
    };

    let ephemeral_pinned = scanned.iter().filter(|s| s.entry.protected).count();
    let preserved_pinned_count = ephemeral_pinned + primary_repo_count;

    let mut unprotected: Vec<ScannedEntry> = scanned
        .into_iter()
        .filter(|s| !s.entry.protected)
        .collect();
    // Strict LRU order: oldest mtime first
    unprotected.sort_by(|a, b| {
        a.mtime_secs
            .cmp(&b.mtime_secs)
            .then_with(|| a.entry.name.cmp(&b.entry.name))
    });

    let mut remaining_unprotected: u64 = unprotected.iter().map(|s| s.entry.size_bytes).sum();
    let mut reclaimed_bytes = 0u64;
    let mut evicted_paths = Vec::new();

    for item in unprotected {
        if remaining_unprotected <= target_unprotected_bytes && target_unprotected_bytes > 0 {
            break;
        }
        let path = PathBuf::from(&item.entry.path);
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        // Defense-in-depth: NEVER delete outside `~/.keel/ephemeral/`
        if !canonical.starts_with(&canonical_root) || canonical == canonical_root {
            continue;
        }
        let remove_res = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else if path.exists() {
            std::fs::remove_file(&path)
        } else {
            Ok(())
        };
        if remove_res.is_ok() {
            reclaimed_bytes = reclaimed_bytes.saturating_add(item.entry.size_bytes);
            remaining_unprotected = remaining_unprotected.saturating_sub(item.entry.size_bytes);
            evicted_paths.push(item.entry.path);
        }
    }

    let status = scan_disk_budget_sync(store, ephemeral_root)?;
    let reclaimed_gb = round_two_decimals(reclaimed_bytes as f64 / GIB_F64);
    let message = if evicted_paths.is_empty() {
        format!(
            "借调缓存干净，无可回收临时目录（已保护 {} 个 Pinned/Primary 仓库）",
            preserved_pinned_count
        )
    } else {
        format!(
            "已按 LRU 清理 {} 个借调缓存，回收 {:.2} GB（已保护 {} 个 Pinned/Primary 仓库）",
            evicted_paths.len(),
            reclaimed_gb,
            preserved_pinned_count
        )
    };

    Ok(DiskGcResult {
        ok: true,
        reclaimed_bytes,
        reclaimed_gb,
        evicted_paths,
        preserved_pinned_count,
        status,
        message,
    })
}

fn measure_path_size_and_mtime(path: &Path) -> (u64, SystemTime) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (0, UNIX_EPOCH);
    };
    let mut latest = meta.modified().unwrap_or(UNIX_EPOCH);
    if meta.file_type().is_symlink() {
        return (0, latest);
    }
    if meta.is_file() {
        return (meta.len(), latest);
    }
    let mut total = 0u64;
    if meta.is_dir() {
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in entries.flatten() {
                let p = item.path();
                let Ok(m) = std::fs::symlink_metadata(&p) else {
                    continue;
                };
                if m.file_type().is_symlink() {
                    continue;
                }
                if let Ok(mt) = m.modified() {
                    if mt > latest {
                        latest = mt;
                    }
                }
                if m.is_dir() {
                    stack.push(p);
                } else if m.is_file() {
                    total = total.saturating_add(m.len());
                }
            }
        }
    }
    (total, latest)
}

/* ── Internal Conversion & Utility Helpers ── */

fn load_or_create_sync_epoch_key(vault: &dyn KeyVault) -> DataEpochKey {
    if let Ok(Some(raw)) = vault.load_data_epoch_key(&SYNC_KEY_SLOT_ID) {
        return DataEpochKey::from_bytes(*raw);
    }
    let fresh = DataEpochKey::generate();
    let _ = vault.store_data_epoch_key(&SYNC_KEY_SLOT_ID, fresh.key_bytes());
    fresh
}

fn sync_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mesh-sync-config.json")
}

fn load_persisted_sync_config(data_dir: &Path) -> PersistedSyncConfig {
    let path = sync_config_path(data_dir);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_persisted_sync_config(data_dir: &Path, cfg: &PersistedSyncConfig) -> Result<()> {
    let path = sync_config_path(data_dir);
    let data = serde_json::to_vec_pretty(cfg)?;
    std::fs::write(path, data)?;
    Ok(())
}

fn normalize_mailbox_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "git_ref" | "git-ref" | "git" => "git_ref".to_string(),
        "super_node_hub" | "supernode_hub" | "hub" | "supernode" => "super_node_hub".to_string(),
        _ => "folder".to_string(),
    }
}

fn to_keel_mesh_policy(policy: &LocalInboundPolicy) -> MeshPolicy {
    MeshPolicy {
        allow_remote_exec: policy.allow_remote_exec,
        allow_supernode_exec: false,
        allow_supernode_tunnel: false,
        allow_tunnel_ports: policy.allow_tunnel_ports.clone(),
        allow_non_loopback_tunnel: false,
        allow_desktop_view: policy.allow_desktop_view,
        allow_desktop_control: policy.allow_desktop_control && policy.allow_desktop_view,
        ephemeral_disk_budget_gb: policy.ephemeral_disk_budget_gb as u64,
        peer_scope_overrides: Default::default(),
    }
}

fn to_keel_mesh_privacy_mode(raw: &str) -> PrivacyMode {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lan_only" | "lan_direct_only" | "lan" => PrivacyMode::LanOnly,
        "direct_or_private_relay" | "direct_or_private_relay_only" => {
            PrivacyMode::DirectOrPrivateRelayOnly
        }
        _ => PrivacyMode::Auto,
    }
}

fn parse_keel_mesh_scopes(scopes: &[String]) -> ScopeSet {
    let mut set = ScopeSet::EMPTY;
    for s in scopes {
        if let Some(parsed) = MeshScope::from_v1_or_v2_str(s) {
            set = set.union(parsed);
        }
    }
    set
}

fn parse_node_role(raw: &str) -> NodeRole {
    match raw.trim().to_ascii_lowercase().as_str() {
        "admin" => NodeRole::Admin,
        "mobile" | "ios" | "android" => NodeRole::Mobile,
        "runner" | "headless" => NodeRole::Runner,
        "super_node" | "supernode" | "super-node" => NodeRole::SuperNode,
        _ => NodeRole::Workstation,
    }
}

fn parse_node_platform(raw: &str) -> NodePlatform {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "darwin" => NodePlatform::MacOs,
        "windows" | "win32" => NodePlatform::Windows,
        "linux" | "server" => NodePlatform::Linux,
        "ios" => NodePlatform::Ios,
        "android" => NodePlatform::Android,
        _ => NodePlatform::Unknown,
    }
}

fn parse_path_kind(raw: &str) -> PathKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ssh_direct" => PathKind::SshDirect,
        "local" | "lan_direct" => PathKind::LanDirect,
        "wan_direct" => PathKind::WanDirect,
        "private_relay" => PathKind::PrivateRelay,
        "public_relay" => PathKind::PublicRelay,
        _ => PathKind::Offline,
    }
}

fn parse_mesh_scope(raw: &str) -> Result<MeshScope> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "read" => Ok(MeshScope::Read),
        "interact" | "chat" => Ok(MeshScope::Interact),
        "approve" => Ok(MeshScope::Approve),
        "exec" | "terminal" => Ok(MeshScope::Exec),
        "tunnel" => Ok(MeshScope::Tunnel),
        "repo_sync" | "reposync" => Ok(MeshScope::RepoSync),
        "desktop_view" | "desktop:view" => Ok(MeshScope::DesktopView),
        "desktop_control" | "desktop:control" => Ok(MeshScope::DesktopControl),
        "mesh_admin" | "admin" => Ok(MeshScope::MeshAdmin),
        other => bail!("unknown mesh scope '{other}'"),
    }
}

fn synthetic_mesh_node_id(raw: &str) -> MeshNodeId {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(raw.as_bytes());
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(&digest);
    MeshNodeId(bytes)
}

fn resolve_thread_project_key(
    thread: &ProjectRun,
    repos: &[crate::types::RepoWorkspace],
) -> ProjectKey {
    if thread.repo.trim().is_empty()
        || thread.repo == "global"
        || thread.repo == "free"
        || thread.repo == "自由空间"
    {
        return ProjectKey::global();
    }
    if let Some(repo) = repos
        .iter()
        .find(|r| r.id == thread.repo || r.name == thread.repo)
    {
        let p = Path::new(&repo.path);
        if p.is_dir() {
            if let Ok(pk) = ProjectKey::from_repo_dir(p) {
                return pk;
            }
        }
    }
    ProjectKey::local_from_seed(&thread.repo)
}

fn extract_stream_turn(item: &StreamItem) -> Option<(String, String, String)> {
    match item {
        StreamItem::User { id, text, .. } => Some(("user".to_string(), text.clone(), id.clone())),
        StreamItem::Assistant { id, text, .. } => {
            Some(("assistant".to_string(), text.clone(), id.clone()))
        }
        StreamItem::Deliverable { id, text, .. } => {
            Some(("assistant".to_string(), text.clone(), id.clone()))
        }
        _ => None,
    }
}

fn is_git_repo_with_head(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--verify", "HEAD"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

async fn ensure_bare_git_repo(dir: &Path) -> Result<()> {
    if dir.join("HEAD").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let out = tokio::process::Command::new("git")
        .args(["init", "--bare"])
        .arg(dir)
        .output()
        .await?;
    if !out.status.success() {
        bail!(
            "failed to init local bare git mailbox: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn expand_tilde_string(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    raw.to_string()
}

fn truncate_utf8_preview(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn round_two_decimals(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn round_one_decimal(val: f64) -> f64 {
    (val * 10.0).round() / 10.0
}

struct ShellCommandOutput {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_local_shell_command(command: &str, cwd: Option<&str>) -> Result<ShellCommandOutput> {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", command]);
        c
    };
    if let Some(dir) = cwd {
        if Path::new(dir).is_dir() {
            cmd.current_dir(dir);
        }
    }
    let out = cmd.output()?;
    Ok(ShellCommandOutput {
        exit_code: out.status.code(),
        stdout: truncate_utf8_preview(&String::from_utf8_lossy(&out.stdout), 4096),
        stderr: truncate_utf8_preview(&String::from_utf8_lossy(&out.stderr), 2048),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::NoopEventSink;
    use crate::types::{
        MeshCreateEnrollTicketRequest, MeshEnrollDeviceRequest, MeshRevokeNodeRequest,
    };
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn run_git(repo: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Keel Test")
            .env("GIT_AUTHOR_EMAIL", "test@keel.local")
            .env("GIT_COMMITTER_NAME", "Keel Test")
            .env("GIT_COMMITTER_EMAIL", "test@keel.local")
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_sample_git_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        run_git(dir, &["init"]);
        std::fs::write(dir.join("README.md"), "# Keel M3 Test\n").unwrap();
        run_git(dir, &["add", "README.md"]);
        run_git(dir, &["commit", "-m", "initial commit"]);
    }

    #[test]
    fn test_ssrf_tunnel_guard_rejects_metadata_lan_hostnames_and_unlisted_ports() {
        let policy = LocalInboundPolicy {
            allow_tunnel_ports: vec![5173, 80, 9229],
            ..LocalInboundPolicy::default()
        };

        // Allowed exact loopback literals on allowlisted ports
        let (host4, addr4) =
            validate_strict_loopback_tunnel_target("127.0.0.1", 5173, &policy).unwrap();
        assert_eq!(host4, "127.0.0.1");
        assert_eq!(addr4, "127.0.0.1:5173".parse::<SocketAddr>().unwrap());

        let (host6, addr6) = validate_strict_loopback_tunnel_target("::1", 9229, &policy).unwrap();
        assert_eq!(host6, "::1");
        assert_eq!(addr6, "[::1]:9229".parse::<SocketAddr>().unwrap());

        // Cloud metadata IP strictly rejected EVEN WHEN port 80 is in allowlist
        let err_meta = validate_strict_loopback_tunnel_target("169.254.169.254", 80, &policy)
            .expect_err("169.254.169.254 must be rejected");
        assert!(err_meta.to_string().contains("PORT_NOT_ALLOWED"));

        // LAN IPs strictly rejected
        for lan in ["192.168.1.50", "10.0.0.5", "172.16.0.10", "0.0.0.0"] {
            let err = validate_strict_loopback_tunnel_target(lan, 80, &policy)
                .expect_err(&format!("{lan} must be rejected"));
            assert!(err.to_string().contains("PORT_NOT_ALLOWED"));
        }

        // ALL hostnames rejected (including localhost and internal DNS)
        for host in ["localhost", "internal.corp", "metadata.google.internal"] {
            let err = validate_strict_loopback_tunnel_target(host, 5173, &policy)
                .expect_err(&format!("hostname {host} must be rejected"));
            assert!(err.to_string().contains("PORT_NOT_ALLOWED"));
        }

        // Unlisted remote port on 127.0.0.1 strictly rejected
        let err_port = validate_strict_loopback_tunnel_target("127.0.0.1", 5432, &policy)
            .expect_err("unlisted port 5432 must be rejected");
        assert!(err_port.to_string().contains("PORT_NOT_ALLOWED"));
    }

    #[tokio::test]
    async fn test_live_loopback_tunnel_open_forward_close_and_revocation_teardown() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);

        // Initialize mesh and enroll a workstation peer
        let caps = probe_local_capabilities(store.clone()).await;
        let init = store.init_mesh_identity(Some("Tunnel Mesh".into()), caps.clone(), None)?;
        let self_node_id = init.status.self_node_id.clone().unwrap();

        let ticket = store.create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("workstation".into()),
            ttl_secs: Some(300),
            scopes: None,
            relay_url: None,
        }))?;
        let enrolled = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri,
                display_name: Some("Win DevBox".into()),
                platform: Some("windows".into()),
                sas_code: Some(ticket.sas_code),
            },
            caps.clone(),
            None,
        )?;
        let peer_node_id = enrolled
            .nodes
            .iter()
            .find(|n| !n.is_self)
            .unwrap()
            .node_id
            .clone();

        // Start a real local loopback echo server
        let echo_listener = TcpListener::bind("127.0.0.1:0").await?;
        let echo_port = echo_listener.local_addr()?.port();
        let echo_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = echo_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    if let Ok(n) = sock.read(&mut buf).await {
                        if n > 0 {
                            let _ = sock.write_all(&buf[..n]).await;
                        }
                    }
                });
            }
        });

        // Unlisted port must fail before allowlisting
        assert!(runtime
            .open_tunnel(OpenTunnelRequest {
                node_id: self_node_id.clone(),
                remote_host: Some("127.0.0.1".into()),
                remote_port: echo_port,
                local_port: Some(0),
                label: Some("Echo".into()),
            })
            .await
            .is_err());

        // Allowlist the echo port in LocalInboundPolicy
        store.update_inbound_policy(LocalInboundPolicy {
            allow_tunnel_ports: vec![echo_port],
            ..LocalInboundPolicy::default()
        })?;

        // Open real loopback tunnel (ephemeral local_port=0)
        let tun = runtime
            .open_tunnel(OpenTunnelRequest {
                node_id: self_node_id.clone(),
                remote_host: Some("127.0.0.1".into()),
                remote_port: echo_port,
                local_port: Some(0),
                label: Some("Live Echo".into()),
            })
            .await?;
        assert_eq!(tun.target_host, "127.0.0.1");
        assert_eq!(tun.remote_port, echo_port);
        assert!(tun.local_port > 0);
        assert_eq!(tun.alpn, "keel/tunnel/1");
        assert_eq!(runtime.list_tunnels().await.len(), 1);

        // Send live TCP bytes through the tunnel listener and verify echo round-trip!
        let mut client = TcpStream::connect(&tun.local_bind_addr).await?;
        client.write_all(b"keel-m3-tunnel-ping").await?;
        client.shutdown().await?;
        let mut reply = Vec::new();
        client.read_to_end(&mut reply).await?;
        assert_eq!(reply, b"keel-m3-tunnel-ping");

        // Close tunnel and verify listener is removed
        assert!(runtime.close_tunnel(&tun.tunnel_id).await);
        assert!(!runtime.close_tunnel(&tun.tunnel_id).await);
        assert!(runtime.list_tunnels().await.is_empty());

        // Open tunnel for peer_node_id, then revoke peer & confirm teardown + re-open blocked
        let peer_tun = runtime
            .open_tunnel(OpenTunnelRequest {
                node_id: peer_node_id.clone(),
                remote_host: None,
                remote_port: echo_port,
                local_port: None,
                label: Some("Peer Tunnel".into()),
            })
            .await?;
        assert_eq!(peer_tun.node_id, peer_node_id);
        assert_eq!(runtime.list_tunnels().await.len(), 1);

        store.revoke_mesh_node(
            MeshRevokeNodeRequest {
                node_id: peer_node_id.clone(),
                reason: Some("lost_device".into()),
                cascade: Some(true),
            },
            caps,
            None,
        )?;
        let closed_count = runtime.close_tunnels_for_node(&peer_node_id).await;
        assert_eq!(closed_count, 1);
        assert!(runtime.list_tunnels().await.is_empty());

        let reopen_err = runtime
            .open_tunnel(OpenTunnelRequest {
                node_id: peer_node_id,
                remote_host: Some("127.0.0.1".into()),
                remote_port: echo_port,
                local_port: None,
                label: None,
            })
            .await
            .expect_err("revoked node must not be able to open new tunnels");
        assert!(reopen_err.to_string().contains("NODE_REVOKED"));

        echo_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn test_mesh_sync_now_and_take_over_thread_with_keel_sync_folder_and_git_ref() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);

        // Initialize a real git repo with dirty work + secret files (.env & id_ed25519)
        let repo_dir = tmp.path().join("demo-repo");
        init_sample_git_repo(&repo_dir);
        std::fs::write(repo_dir.join("feature.rs"), "pub fn m3_ok() -> bool { true }\n")?;
        std::fs::write(repo_dir.join(".env"), "API_KEY=super-secret-value\n")?;
        std::fs::write(repo_dir.join("id_ed25519"), "PRIVATE KEY MATERIAL\n")?;

        let repo = store.add_repo("demo-repo".into(), repo_dir.to_string_lossy().to_string())?;
        let thread = store.create_thread(CreateThreadRequest {
            id: Some("thread-sync-m3".into()),
            slug: "sync-handoff-test".into(),
            repo: repo.id.clone(),
            ..Default::default()
        })?;

        // Append bloated conversation history (> 48 KiB) to verify ContextRehydrationPack <= 32 KiB cap
        let big_chunk = "A".repeat(8000);
        for i in 0..7 {
            store.append_stream_item(
                &thread.id,
                StreamItem::User {
                    id: format!("u-{i}"),
                    time: "10:00".into(),
                    text: format!("Turn {i}: {big_chunk}"),
                    mention: None,
                    attachments: Vec::new(),
                },
            )?;
        }

        // 1. FolderMailbox sync + remote lease -> CAS takeover (Epoch 1 -> 2)
        let folder_mb_dir = tmp.path().join("folder-mailbox");
        let mb = FolderMailbox::open("seed-folder", &folder_mb_dir)?;
        let remote_holder = SyncNodeId::new("remote-peer-node-01");
        LeaseCoordinator::acquire_initial(&mb, &thread.id, &remote_holder, None).await?;

        let sync_snap = runtime
            .sync_now(Some(MeshSyncNowRequest {
                mailbox_mode: Some("folder".into()),
                mailbox_path: Some(folder_mb_dir.to_string_lossy().to_string()),
                thread_id: Some(thread.id.clone()),
                dry_run: Some(false),
            }))
            .await?;
        assert!(sync_snap.ok);
        assert_eq!(sync_snap.mailbox_mode, "folder");
        assert!(!sync_snap.atomic_cas_lease);
        assert!(sync_snap.pushed_events >= 1);
        assert_eq!(sync_snap.active_leases.len(), 1);
        assert_eq!(sync_snap.active_leases[0].holder_node_id, "remote-peer-node-01");
        assert!(!sync_snap.active_leases[0].is_local_holder);

        // Execute Take Over Locally via keel_sync LeaseCoordinator + ShadowWipEngine + RehydrationPackBuilder
        let takeover = runtime
            .take_over_thread(MeshTakeOverThreadRequest {
                thread_id: thread.id.clone(),
                mailbox_mode: Some("folder".into()),
                mailbox_path: Some(folder_mb_dir.to_string_lossy().to_string()),
                repo_path: None,
                capture_shadow_wip: Some(true),
            })
            .await?;
        assert!(takeover.ok);
        assert_eq!(
            takeover.previous_holder_node_id.as_deref(),
            Some("remote-peer-node-01")
        );
        assert_eq!(takeover.lease_epoch, 2);
        assert!(takeover.fencing_token.starts_with("fence:e2:"));
        assert_eq!(
            takeover.wip_ref.as_deref(),
            Some("refs/keel/wip/thread-sync-m3")
        );
        assert!(takeover.wip_commit_oid.is_some());
        assert!(
            takeover.rehydration_pack_bytes <= MAX_REHYDRATION_PACK_BYTES,
            "pack bytes {} must be <= 32 KiB",
            takeover.rehydration_pack_bytes
        );
        assert!(takeover.rehydration_was_compressed);
        assert!(
            takeover.skipped_secret_files.iter().any(|p| p == ".env"),
            "expected .env in skipped_secret_files: {:?}",
            takeover.skipped_secret_files
        );
        assert!(
            takeover
                .skipped_secret_files
                .iter()
                .any(|p| p == "id_ed25519"),
            "expected id_ed25519 in skipped_secret_files: {:?}",
            takeover.skipped_secret_files
        );
        // Real working tree files must remain untouched
        assert!(repo_dir.join("feature.rs").exists());
        assert!(repo_dir.join(".env").exists());

        // 2. GitRefMailbox mode (linearizable atomic_cas_lease = true!)
        let bare_remote = tmp.path().join("mailbox-remote.git");
        ensure_bare_git_repo(&bare_remote).await?;
        let git_sync = runtime
            .sync_now(Some(MeshSyncNowRequest {
                mailbox_mode: Some("git_ref".into()),
                mailbox_path: Some(bare_remote.to_string_lossy().to_string()),
                thread_id: Some(thread.id.clone()),
                dry_run: Some(false),
            }))
            .await?;
        assert!(git_sync.ok);
        assert_eq!(git_sync.mailbox_mode, "git_ref");
        assert!(git_sync.atomic_cas_lease);

        let git_takeover = runtime
            .take_over_thread(MeshTakeOverThreadRequest {
                thread_id: thread.id.clone(),
                mailbox_mode: Some("git_ref".into()),
                mailbox_path: Some(bare_remote.to_string_lossy().to_string()),
                repo_path: None,
                capture_shadow_wip: Some(false),
            })
            .await?;
        assert!(git_takeover.ok);
        assert_eq!(git_takeover.lease_epoch, 1);
        assert!(git_takeover.rehydration_pack_bytes <= MAX_REHYDRATION_PACK_BYTES);

        Ok(())
    }

    #[tokio::test]
    async fn test_disk_budget_status_and_lru_gc_preserves_pinned_and_primary_repos() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone())?);
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);

        // Register a Primary repo outside ephemeral/
        let primary_dir = tmp.path().join("primary-app");
        std::fs::create_dir_all(&primary_dir)?;
        std::fs::write(primary_dir.join("main.rs"), "fn main() {}\n")?;
        store.add_repo("primary-app".into(), primary_dir.to_string_lossy().to_string())?;

        // Populate ~/.keel/ephemeral/ with:
        // - warm-oldest (10 KiB, oldest)
        // - warm-newer  (12 KiB, newer)
        // - pinned-cache (8 KiB, marked with .keel-pin)
        let eph = runtime.ephemeral_root();
        let warm_old = eph.join("warm-oldest");
        let warm_new = eph.join("warm-newer");
        let pinned_dir = eph.join("pinned-cache");
        std::fs::create_dir_all(&warm_old)?;
        std::fs::write(warm_old.join("blob.bin"), vec![1u8; 10 * 1024])?;

        // Sleep briefly to guarantee distinct filesystem mtimes (1+ second for coarse mtimes)
        std::thread::sleep(Duration::from_millis(1100));

        std::fs::create_dir_all(&warm_new)?;
        std::fs::write(warm_new.join("blob.bin"), vec![2u8; 12 * 1024])?;

        std::fs::create_dir_all(&pinned_dir)?;
        std::fs::write(pinned_dir.join(".keel-pin"), b"pinned")?;
        std::fs::write(pinned_dir.join("keep.bin"), vec![3u8; 8 * 1024])?;

        let status = runtime.disk_budget_status().await?;
        assert_eq!(status.warm_count, 2);
        assert!(status.pinned_count >= 2, "expected pinned entry + primary repos");
        assert!(status.used_bytes >= 30 * 1024);

        // Partial LRU GC targeting <= 15 KiB unprotected: MUST evict `warm-oldest` first,
        // keep `warm-newer` (12 KiB <= 15 KiB), and NEVER touch `pinned-cache` or `primary-app`!
        let partial_gc = runtime.run_disk_gc_to_target(15 * 1024).await?;
        assert!(partial_gc.ok);
        assert_eq!(partial_gc.evicted_paths.len(), 1);
        assert!(partial_gc.evicted_paths[0].ends_with("warm-oldest"));
        assert!(!warm_old.exists());
        assert!(warm_new.exists());
        assert!(pinned_dir.exists());
        assert!(primary_dir.join("main.rs").exists());

        // Full GC (mesh_run_disk_gc): evicts remaining `warm-newer`, still NEVER touches `pinned-cache` or `primary-app`!
        let full_gc = runtime.run_disk_gc().await?;
        assert!(full_gc.ok);
        assert_eq!(full_gc.evicted_paths.len(), 1);
        assert!(full_gc.evicted_paths[0].ends_with("warm-newer"));
        assert!(!warm_new.exists());
        assert!(pinned_dir.join("keep.bin").exists());
        assert!(primary_dir.join("main.rs").exists());
        assert_eq!(full_gc.status.warm_count, 0);
        assert!(full_gc.preserved_pinned_count >= 2);

        Ok(())
    }

    #[tokio::test]
    async fn test_run_shared_bot_persists_summary_and_rejects_revoked_host() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);

        // Configure a real mock ACP stdio script on CDX so `run_shared_bot` proves live ACP
        // execution via `bot_scheduler::execute_bot_with_acp` (never a synthetic stub).
        let python_bin = which::which("python3").ok();
        if let Some(ref py) = python_bin {
            let script_path = tmp.path().join("mock_mesh_bot_acp.py");
            std::fs::write(
                &script_path,
                r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "mesh-bot-sess-1"}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "mesh-bot-sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "@health-check LIVE_ACP_BOT_OK"}
                }
            }
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
            )?;
            let mut settings = store.get_settings()?;
            settings.acp_overrides.insert(
                "CDX".to_string(),
                crate::types::AcpEngineOverride {
                    engine_id: EngineId::Cdx,
                    enabled: true,
                    binary_path: py.to_string_lossy().to_string(),
                    extra_args: vec![script_path.to_string_lossy().to_string()],
                    env: HashMap::new(),
                },
            );
            store.update_settings(settings)?;
        }

        let acp = Arc::new(crate::acp::AcpRouter::new(store.clone(), events.clone()));
        let runtime = MeshRuntime::new(store.clone(), events).with_acp(acp);

        let caps = probe_local_capabilities(store.clone()).await;
        let init = store.init_mesh_identity(Some("Bot Mesh".into()), caps.clone(), None)?;
        let self_node_id = init.status.self_node_id.clone().unwrap();

        let bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-health-check".into()),
            name: "健康巡检".into(),
            handle: "@health-check".into(),
            description: Some("检查本机工具链与可用磁盘空间".into()),
            host_node_id: Some(self_node_id),
            host_node_name: Some("Mac Studio".into()),
            engine: "CDX".into(),
            model_id: None,
            effort: Some("medium".into()),
            schedule_cron: Some("*/15 * * * *".into()),
            status: Some("idle".into()),
            scope_summary: Some("只读巡检".into()),
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;

        let run_res = runtime
            .run_shared_bot(&bot.id, Some("检查集群健康".into()))
            .await?;
        assert!(run_res.executed_locally);
        assert!(!run_res.thread_id.is_empty());
        assert!(run_res.bot.last_run_at.is_some());

        if python_bin.is_some() {
            assert!(run_res.ok);
            assert_eq!(run_res.bot.status, "online");
            assert!(run_res.summary.contains("LIVE_ACP_BOT_OK"));
            assert!(run_res
                .bot
                .last_summary
                .as_deref()
                .unwrap_or("")
                .contains("@health-check"));
        }

        // Verify execution persisted a real `bot_runs` row in SQLite
        let persisted_runs =
            crate::bot_scheduler::list_bot_runs_from_db(store.data_dir(), Some(&bot.id), Some(10))?;
        assert_eq!(persisted_runs.len(), 1);

        // Thread should now exist with both User + Assistant stream items
        let bot_thread = store.get_thread(&run_res.thread_id)?.expect("bot thread created");
        assert!(bot_thread.stream.len() >= 2);

        // Enroll & revoke a remote node, bind a bot to it, and verify run_shared_bot rejects it
        let ticket = store.create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("super_node".into()),
            ttl_secs: Some(300),
            scopes: None,
            relay_url: None,
        }))?;
        let enrolled = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri,
                display_name: Some("Revoked VPS".into()),
                platform: Some("linux".into()),
                sas_code: Some(ticket.sas_code),
            },
            caps.clone(),
            None,
        )?;
        let remote_id = enrolled
            .nodes
            .iter()
            .find(|n| !n.is_self)
            .unwrap()
            .node_id
            .clone();
        let remote_bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-revoked".into()),
            name: "远端巡检".into(),
            handle: "@remote-check".into(),
            description: None,
            host_node_id: Some(remote_id.clone()),
            host_node_name: Some("Revoked VPS".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;
        store.revoke_mesh_node(
            MeshRevokeNodeRequest {
                node_id: remote_id,
                reason: Some("compromised".into()),
                cascade: Some(true),
            },
            caps,
            None,
        )?;
        let err = runtime
            .run_shared_bot(&remote_bot.id, None)
            .await
            .expect_err("bot on revoked node must be rejected");
        assert!(err.to_string().contains("NODE_REVOKED"));

        Ok(())
    }

    #[tokio::test]
    async fn test_live_keel_mesh_node_starts_and_syncs_inbound_policy() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        store.update_inbound_policy(LocalInboundPolicy {
            privacy_mode: "lan_only".into(),
            allow_tunnel_ports: vec![5173],
            ..LocalInboundPolicy::default()
        })?;
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);

        assert!(!runtime.is_mesh_node_running().await);
        let node = runtime.ensure_live_mesh_node().await?;
        assert!(runtime.is_mesh_node_running().await);
        assert_eq!(node.node_id(), runtime.device_node_id());
        assert_eq!(node.inbound_policy().allow_tunnel_ports, vec![5173]);

        let updated = store.update_inbound_policy(LocalInboundPolicy {
            privacy_mode: "lan_only".into(),
            allow_tunnel_ports: vec![3000, 5173],
            ..LocalInboundPolicy::default()
        })?;
        runtime.sync_inbound_policy_to_node(&updated).await;
        assert_eq!(node.inbound_policy().allow_tunnel_ports, vec![3000, 5173]);

        Ok(())
    }

    #[tokio::test]
    async fn test_two_desktop_runtimes_live_pc_to_pc_enroll_connect_and_persist() -> Result<()> {
        let tmp_a = TempDir::new()?;
        let tmp_b = TempDir::new()?;
        let store_a = Arc::new(Store::open_in_dir(tmp_a.path().join(".keel"))?);
        let store_b = Arc::new(Store::open_in_dir(tmp_b.path().join(".keel"))?);
        for st in [&store_a, &store_b] {
            st.update_inbound_policy(LocalInboundPolicy {
                privacy_mode: "lan_only".into(),
                ..LocalInboundPolicy::default()
            })?;
        }
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime_a = MeshRuntime::new(store_a.clone(), events.clone());
        let runtime_b = MeshRuntime::new(store_b.clone(), events.clone());

        let caps_a = probe_local_capabilities(store_a.clone()).await;
        let caps_b = probe_local_capabilities(store_b.clone()).await;

        // Simulate real UI auto-init on BOTH PCs before pairing (previously broke enrollment!)
        store_a.init_mesh_identity(Some("我的个人网络".into()), caps_a.clone(), None)?;
        store_b.init_mesh_identity(Some("Keel Connect".into()), caps_b.clone(), None)?;

        // PC-A creates live workstation enrollment ticket
        let ticket = runtime_a
            .create_live_enroll_ticket("workstation", None, 600)
            .await?;
        assert!(ticket.ticket_uri.starts_with("keel://enroll?v=2&t="));

        // PC-B enrolls using PC-A's ticket
        let status_b = runtime_b
            .enroll_with_live_ticket(
                &MeshEnrollDeviceRequest {
                    ticket_uri: ticket.ticket_uri.clone(),
                    display_name: Some("Workstation-PC-B".into()),
                    platform: None,
                    sas_code: None,
                },
                caps_b.clone(),
                None,
            )
            .await?;

        assert!(status_b.initialized);
        assert_eq!(status_b.self_role, "workstation");
        assert_eq!(status_b.nodes.len(), 2, "PC-B must see itself and PC-A");
        assert_eq!(status_b.online_count, 2, "both PC-B and PC-A must be online");
        assert!(runtime_b.has_persisted_live_state());

        // Give PC-A's inbound ctrl handler a brief moment to register PC-B's live connection
        tokio::time::sleep(Duration::from_millis(120)).await;
        runtime_a.sync_live_peers_into_store().await;
        let status_a = store_a.get_mesh_status(caps_a, None)?;
        assert_eq!(status_a.mesh_id, status_b.mesh_id);
        assert_eq!(status_a.nodes.len(), 2, "PC-A must see itself and PC-B");
        let peer_b = status_a
            .nodes
            .iter()
            .find(|n| !n.is_self)
            .expect("PC-A should list PC-B");
        assert_eq!(peer_b.display_name, "Workstation-PC-B");
        assert!(peer_b.online, "PC-B must show as online on PC-A");

        // Simulate PC-B app restart: persisted live_state.v2.json must preserve mesh_id & role
        let restarted_b = MeshRuntime::new(store_b.clone(), events);
        assert!(restarted_b.has_persisted_live_state());
        let restored_node_b = restarted_b.ensure_live_mesh_node().await?;
        assert_eq!(
            restored_node_b.mesh_id().to_hex(),
            status_a.mesh_id.unwrap(),
            "restarted PC-B must keep the enrolled mesh_id instead of generating a new root key"
        );
        assert_eq!(restored_node_b.self_bundle().role(), NodeRole::Workstation);

        Ok(())
    }

    #[tokio::test]
    async fn ac3_dual_channel_ssh_priority_auto_fallback_and_strict_ssh_mode() -> Result<()> {
        use axum::body::Bytes;
        use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};
        use axum::Router;
        use keel_mesh::http_sig::{
            sign_http_response, verify_http_request, HttpNonceReplayCache, RawHttpAuthHeaders,
            HEADER_MESH_CERT, HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET,
            HEADER_MESH_TS, HEADER_SERVER_CERT, HEADER_SERVER_SIG,
        };
        use keel_mesh::rpc::{BoxRpcFuture, RpcHandler};
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        #[derive(Debug)]
        struct P2pTagRpc(Arc<AtomicUsize>);
        impl RpcHandler for P2pTagRpc {
            fn handle_request<'a>(
                &'a self,
                _caller: &'a CertBundle,
                method: &'a str,
                _params: serde_json::Value,
            ) -> BoxRpcFuture<'a> {
                let count = self.0.clone();
                let m = method.to_string();
                Box::pin(async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({ "channel": "iroh_p2p", "method": m }))
                })
            }
        }

        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        store.update_inbound_policy(LocalInboundPolicy {
            privacy_mode: "lan_only".into(),
            ..LocalInboundPolicy::default()
        })?;
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);
        let caps = probe_local_capabilities(store.clone()).await;
        store.init_mesh_identity(Some("DualChannelMesh".into()), caps, None)?;

        let admin_node = runtime.ensure_live_mesh_node().await?;
        let ticket = admin_node
            .create_enroll_ticket(NodeRole::SuperNode, NodeRole::SuperNode.default_scopes(), 300)
            .unwrap();
        let kp_sup = DeviceKeypair::generate();
        let req = keel_mesh::EnrollRequest::sign_new(
            ticket.token,
            kp_sup.enc_pubkey(),
            "hk-dual-server",
            NodePlatform::Linux,
            NodeRole::SuperNode.default_scopes(),
            &kp_sup.signing_key(),
        );
        let (_resp, sup_bundle) = admin_node
            .accept_enroll_request(kp_sup.node_id(), req)
            .unwrap();

        let p2p_hits = Arc::new(AtomicUsize::new(0));
        let sup_node = Arc::new(
            MeshNode::start(
                kp_sup.clone(),
                sup_bundle.clone(),
                MeshConfig::local_test("hk-dual-server", NodeRole::SuperNode),
            )
            .await
            .unwrap(),
        );
        sup_node.set_rpc_handler(Arc::new(P2pTagRpc(p2p_hits.clone())));
        admin_node.connect_peer(sup_node.endpoint_addr()).await.unwrap();
        runtime.sync_live_peers_into_store().await;

        let sup_id_hex = kp_sup.node_id().to_hex();

        // Start a mock SSH-forwarded loopback HTTP server supporting mutual PKI `/v1/mesh/rpc`
        let ssh_hits = Arc::new(AtomicUsize::new(0));
        let simulate_404 = Arc::new(AtomicBool::new(false));
        let replay_cache = Arc::new(HttpNonceReplayCache::default());

        let ssh_hits_c = ssh_hits.clone();
        let sim_404_c = simulate_404.clone();
        let kp_sup_c = kp_sup.clone();
        let sup_bundle_c = sup_bundle.clone();
        let mesh_id = admin_node.mesh_id();
        let sup_node_id = kp_sup.node_id();
        let cache_c = replay_cache.clone();

        let app = Router::new()
            .route(
                "/healthz",
                get(|| async { axum::Json(json!({"ok": true, "version": "0.4.18"})) }),
            )
            .route(
                "/v1/mesh/rpc",
                post(move |headers: HeaderMap, body: Bytes| {
                    let ssh_hits = ssh_hits_c.clone();
                    let sim_404 = sim_404_c.clone();
                    let kp_sup = kp_sup_c.clone();
                    let sup_bundle = sup_bundle_c.clone();
                    let cache = cache_c.clone();
                    async move {
                        if sim_404.load(Ordering::SeqCst) {
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let raw = RawHttpAuthHeaders {
                            cert_b64: headers.get(HEADER_MESH_CERT).unwrap().to_str().unwrap(),
                            target_hex: headers.get(HEADER_MESH_TARGET).unwrap().to_str().unwrap(),
                            ts_ms_str: headers.get(HEADER_MESH_TS).unwrap().to_str().unwrap(),
                            nonce_hex: headers.get(HEADER_MESH_NONCE).unwrap().to_str().unwrap(),
                            sig_b64: headers.get(HEADER_MESH_SIG).unwrap().to_str().unwrap(),
                        };
                        let verified = verify_http_request(
                            raw,
                            &mesh_id,
                            &sup_node_id,
                            &RevocationSet::new(),
                            &cache,
                            "POST",
                            "/v1/mesh/rpc",
                            &body,
                            chrono::Utc::now().timestamp_millis(),
                        )
                        .expect("valid signed desktop request");
                        ssh_hits.fetch_add(1, Ordering::SeqCst);
                        let req_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let method = req_val["method"].as_str().unwrap_or("");
                        let signed_resp =
                            sign_http_response(&kp_sup, &sup_bundle, &verified.nonce, 200).unwrap();
                        let mut resp = (
                            StatusCode::OK,
                            axum::Json(json!({
                                "ok": true,
                                "result": { "channel": "ssh_direct", "method": method }
                            })),
                        )
                            .into_response();
                        resp.headers_mut().insert(
                            HeaderName::from_static(HEADER_SERVER_CERT),
                            HeaderValue::from_str(&signed_resp.server_cert_b64).unwrap(),
                        );
                        resp.headers_mut().insert(
                            HeaderName::from_static(HEADER_SERVER_SIG),
                            HeaderValue::from_str(&signed_resp.server_sig_b64).unwrap(),
                        );
                        resp
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mock_ssh_port = listener.local_addr()?.port();
        let mock_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // Persist transportMode = auto + sshTarget and register direct forwarded port
        store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: sup_id_hex.clone(),
            transport_mode: MeshTransportMode::Auto,
            ssh_target: Some("hk-dual".to_string()),
            ssh_port: None,
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;
        runtime.ssh_transport().register_direct_loopback_endpoint(
            &sup_id_hex,
            mock_ssh_port,
            18,
            Some("0.4.18".to_string()),
        );

        // 1. `auto` + Ready SSH -> list_mesh_nodes_live reports `ssh_direct` with `rtt_ms`, RPC uses SSH
        let live_nodes = runtime.list_mesh_nodes_live().await?;
        let sup_rec = live_nodes.iter().find(|n| n.node_id == sup_id_hex).unwrap();
        assert_eq!(sup_rec.path_kind, "ssh_direct");
        assert_eq!(sup_rec.rtt_ms, Some(18));

        let res_ssh = runtime
            .call_peer_rpc(&sup_id_hex, "hk-dual-server", "ping", json!({}), 10_000)
            .await?;
        assert_eq!(res_ssh["channel"].as_str(), Some("ssh_direct"));
        assert_eq!(ssh_hits.load(Ordering::SeqCst), 1);
        assert_eq!(p2p_hits.load(Ordering::SeqCst), 0);

        // 2. Simulate legacy keel-server (404 on `/v1/mesh/rpc`): `auto` seamlessly falls back to iroh P2P
        simulate_404.store(true, Ordering::SeqCst);
        let res_fallback = runtime
            .call_peer_rpc(&sup_id_hex, "hk-dual-server", "ping", json!({}), 10_000)
            .await?;
        assert_eq!(res_fallback["channel"].as_str(), Some("iroh_p2p"));
        assert_eq!(p2p_hits.load(Ordering::SeqCst), 1);

        let nodes_after_404 = runtime.list_mesh_nodes_live().await?;
        let sup_after_404 = nodes_after_404
            .iter()
            .find(|n| n.node_id == sup_id_hex)
            .unwrap();
        assert_eq!(
            sup_after_404.transport_diag_code.as_deref(),
            Some("SERVER_UPGRADE_REQUIRED")
        );
        assert!(sup_after_404.transport_warning.is_some());

        // 3. Switch to strict `ssh` mode: MUST fail loudly without falling back to P2P
        store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: sup_id_hex.clone(),
            transport_mode: MeshTransportMode::Ssh,
            ssh_target: Some("hk-dual".to_string()),
            ssh_port: None,
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;
        let strict_err = runtime
            .call_peer_rpc(&sup_id_hex, "hk-dual-server", "ping", json!({}), 5_000)
            .await
            .expect_err("strict ssh mode must NOT fall back to P2P");
        assert!(strict_err.to_string().contains("SERVER_UPGRADE_REQUIRED"));
        assert_eq!(p2p_hits.load(Ordering::SeqCst), 1, "P2P must not be called in ssh-only mode");

        mock_task.abort();
        if let Ok(sn) = Arc::try_unwrap(sup_node) {
            let _ = sn.shutdown().await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn ac5_chief_delegate_remote_bot_routes_via_ssh_and_enforces_firewall() -> Result<()> {
        use axum::body::Bytes;
        use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
        use axum::response::IntoResponse;
        use axum::routing::post;
        use axum::Router;
        use keel_mesh::http_sig::{
            sign_http_response, verify_http_request, HttpNonceReplayCache, RawHttpAuthHeaders,
            HEADER_MESH_CERT, HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET,
            HEADER_MESH_TS, HEADER_SERVER_CERT, HEADER_SERVER_SIG,
        };
        use std::sync::atomic::AtomicUsize;

        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let logs = Arc::new(crate::diagnostics::LogRingBuffer::default_capacity());
        let kernel = crate::remote::KernelServices::open_in_dir(data_dir, logs, None)?;

        let caps = probe_local_capabilities(kernel.store.clone()).await;
        kernel
            .store
            .init_mesh_identity(Some("ChiefMesh".into()), caps, None)?;
        let admin_node = kernel.mesh_runtime.ensure_live_mesh_node().await?;

        // Enroll remote SuperNode via pure-SSH acceptance
        let ticket = admin_node
            .create_enroll_ticket(NodeRole::SuperNode, NodeRole::SuperNode.default_scopes(), 300)
            .unwrap();
        let kp_sup = DeviceKeypair::generate();
        let req = keel_mesh::EnrollRequest::sign_new(
            ticket.token,
            kp_sup.enc_pubkey(),
            "hk-ops-node",
            NodePlatform::Linux,
            NodeRole::SuperNode.default_scopes(),
            &kp_sup.signing_key(),
        );
        let (_resp, sup_bundle) = admin_node
            .accept_enroll_request(kp_sup.node_id(), req)
            .unwrap();
        let sup_id_hex = kp_sup.node_id().to_hex();
        let mesh_id = admin_node.mesh_id();
        let sup_node_id = kp_sup.node_id();

        kernel.store.upsert_live_mesh_peer(
            &mesh_id.to_hex(),
            &sup_id_hex,
            "super_node",
            "linux",
            "hk-ops-node",
            &["read".into(), "interact".into()],
            "linux",
            "x86_64",
            true,
            "ssh_direct",
            Some(22),
            &["super-node".into()],
            &[],
            sup_bundle.leaf.payload.issued_at,
            sup_bundle.leaf.payload.expires_at,
            1,
        )?;

        // Mock SSH-forwarded `keel-server` handling streaming NDJSON `bot_acp_prompt`
        let remote_prompt_hits = Arc::new(AtomicUsize::new(0));
        let hits_c = remote_prompt_hits.clone();
        let cache = Arc::new(HttpNonceReplayCache::default());
        let app = Router::new().route(
            "/v1/mesh/rpc",
            post(move |headers: HeaderMap, body: Bytes| {
                let hits = hits_c.clone();
                let kp_sup = kp_sup.clone();
                let sup_bundle = sup_bundle.clone();
                let cache = cache.clone();
                async move {
                    let raw = RawHttpAuthHeaders {
                        cert_b64: headers.get(HEADER_MESH_CERT).unwrap().to_str().unwrap(),
                        target_hex: headers.get(HEADER_MESH_TARGET).unwrap().to_str().unwrap(),
                        ts_ms_str: headers.get(HEADER_MESH_TS).unwrap().to_str().unwrap(),
                        nonce_hex: headers.get(HEADER_MESH_NONCE).unwrap().to_str().unwrap(),
                        sig_b64: headers.get(HEADER_MESH_SIG).unwrap().to_str().unwrap(),
                    };
                    let verified = verify_http_request(
                        raw,
                        &mesh_id,
                        &sup_node_id,
                        &RevocationSet::new(),
                        &cache,
                        "POST",
                        "/v1/mesh/rpc",
                        &body,
                        chrono::Utc::now().timestamp_millis(),
                    )
                    .expect("valid signed request");
                    let req_val: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(req_val["method"].as_str(), Some("bot_acp_prompt"));
                    hits.fetch_add(1, Ordering::SeqCst);
                    let signed_resp =
                        sign_http_response(&kp_sup, &sup_bundle, &verified.nonce, 200).unwrap();
                    let ndjson = format!(
                        "{}\n",
                        json!({
                            "type": "response",
                            "ok": true,
                            "result": {
                                "sessionId": "rem-sess-hk-1",
                                "text": "HK_REMOTE_OPS_OK",
                                "durationMs": 42
                            }
                        })
                    );
                    let mut resp = (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")],
                        ndjson,
                    )
                        .into_response();
                    resp.headers_mut().insert(
                        HeaderName::from_static(HEADER_SERVER_CERT),
                        HeaderValue::from_str(&signed_resp.server_cert_b64).unwrap(),
                    );
                    resp.headers_mut().insert(
                        HeaderName::from_static(HEADER_SERVER_SIG),
                        HeaderValue::from_str(&signed_resp.server_sig_b64).unwrap(),
                    );
                    resp
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let ssh_port = listener.local_addr()?.port();
        let srv_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        kernel.store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: sup_id_hex.clone(),
            transport_mode: MeshTransportMode::Auto,
            ssh_target: Some("hk-ops".to_string()),
            ssh_port: None,
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;
        kernel.mesh_runtime.ssh_transport().register_direct_loopback_endpoint(
            &sup_id_hex,
            ssh_port,
            22,
            Some("0.4.18".to_string()),
        );

        // Register remote `@ops-hk` bot hosted on `sup_id_hex`
        kernel.store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-ops-hk".to_string()),
            name: "HK 运维官".to_string(),
            handle: "@ops-hk".to_string(),
            description: "Remote HK ops bot".to_string().into(),
            host_node_id: Some(sup_id_hex.clone()),
            host_node_name: Some("hk-ops-node".to_string()),
            engine: "AGY".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".to_string()),
            scope_summary: Some("ops".to_string()),
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;

        // Create parent `@chief` thread in global space
        let chief_thread = kernel.store.create_thread(CreateThreadRequest {
            id: Some("thr-chief-parent".to_string()),
            slug: "chief-main".to_string(),
            repo: "global-space".to_string(),
            title_source: Some("user".to_string()),
            thread_source: Some("bot".to_string()),
            delegated_agent_handle: Some("@chief".to_string()),
        })?;

        // 1. `@chief` delegates to `@ops-hk` (even with `isolation: worktree`) -> routes remotely over SSH, NO local worktree!
        let child_run = kernel
            .mcp_hub
            .delegate_child_task(crate::types::DelegateTaskRequest {
                parent_thread_id: chief_thread.id.clone(),
                role: Some("HK 运维官".to_string()),
                slug: Some("hk-check".to_string()),
                prompt: "检查线上 nginx 与磁盘状态".to_string(),
                engine: None,
                model: None,
                effort: None,
                isolation: Some("worktree".to_string()),
                mode: Some("wait".to_string()),
                agent_handle: Some("@ops-hk".to_string()),
                respect_agent_config: Some(true),
                wake_parent: Some(false),
                repo: None,
                allow_global_space: Some(true),
                todo_id: None,
                target_node: None,
                attachments: Vec::new(),
            })
            .await?;

        assert_eq!(child_run.delegated_status.as_deref(), Some("done"));
        assert!(
            child_run.stream.iter().any(|item| matches!(
                item,
                StreamItem::Assistant { text, .. } if text.contains("HK_REMOTE_OPS_OK")
            )),
            "child thread stream must contain remote HK_REMOTE_OPS_OK response"
        );
        assert!(
            child_run.worktree_path.is_none(),
            "remote Bot delegation must NOT create a local git worktree"
        );
        assert!(child_run.branch_name.is_none());
        assert_eq!(remote_prompt_hits.load(Ordering::SeqCst), 1);

        // 2. Firewalled repo MUST be blocked BEFORE hitting SSH!
        let fw_dir = tmp.path().join("secret-corp-repo");
        std::fs::create_dir_all(&fw_dir)?;
        let fw_repo = kernel.store.add_repo(
            "Secret Corp".to_string(),
            fw_dir.to_string_lossy().into_owned(),
        )?;
        kernel.store.set_repo_firewall(&fw_repo.id, true)?;
        let fw_parent = kernel.store.create_thread(CreateThreadRequest {
            id: Some("thr-fw-parent".to_string()),
            slug: "fw-main".to_string(),
            repo: fw_repo.id.clone(),
            title_source: Some("user".to_string()),
            thread_source: None,
            delegated_agent_handle: None,
        })?;

        let fw_err = kernel
            .mcp_hub
            .delegate_child_task(crate::types::DelegateTaskRequest {
                parent_thread_id: fw_parent.id.clone(),
                role: Some("HK 运维官".to_string()),
                slug: Some("fw-leak-attempt".to_string()),
                prompt: "summarize corp secrets".to_string(),
                engine: None,
                model: None,
                effort: None,
                isolation: Some("worktree".to_string()),
                mode: Some("wait".to_string()),
                agent_handle: Some("@ops-hk".to_string()),
                respect_agent_config: Some(true),
                wake_parent: Some(false),
                repo: None,
                allow_global_space: Some(false),
                todo_id: None,
                target_node: None,
                attachments: Vec::new(),
            })
            .await
            .expect_err("firewalled repo delegation to remote Bot must fail");
        assert!(
            fw_err.to_string().contains("FIREWALL_BLOCKED"),
            "expected FIREWALL_BLOCKED, got: {fw_err}"
        );
        assert_eq!(
            remote_prompt_hits.load(Ordering::SeqCst),
            1,
            "firewalled prompt must NEVER touch SSH transport"
        );

        srv_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn pure_ssh_desktop_enroll_exchange_issues_supernode_cert_without_udp() -> Result<()> {
        use crate::remote::ssh_transport::run_ssh_enroll_exchange;
        use keel_mesh::enroll::{
            EnrollRequest, EnrollResponse, SshEnrollChallenge, SshEnrollClientEnvelope,
            SshEnrollCompleteReport,
        };
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);
        let admin_node = runtime.ensure_live_mesh_node().await?;
        let ticket = admin_node
            .create_enroll_ticket(NodeRole::SuperNode, NodeRole::SuperNode.default_scopes(), 300)
            .unwrap();
        let ticket_uri = ticket.to_uri().unwrap();

        let (mut desktop_tx, server_rx) = tokio::io::duplex(64 * 1024);
        let (mut server_tx, desktop_rx) = tokio::io::duplex(64 * 1024);

        let kp_server = DeviceKeypair::generate();
        let kp_srv_id = kp_server.node_id();
        let expected_mesh_id = admin_node.mesh_id();

        let server_sim = tokio::spawn(async move {
            let mut reader = BufReader::new(server_rx);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let challenge: SshEnrollChallenge = serde_json::from_str(line.trim()).unwrap();
            let parsed = keel_mesh::EnrollTicketV2::from_uri(&challenge.ticket_uri).unwrap();
            let req = EnrollRequest::sign_new(
                parsed.token,
                kp_server.enc_pubkey(),
                challenge.host_name.unwrap_or_else(|| "srv".to_string()),
                NodePlatform::Linux,
                NodeRole::SuperNode.default_scopes(),
                &kp_server.signing_key(),
            );
            let env = SshEnrollClientEnvelope {
                node_id: kp_server.node_id().to_hex(),
                request: req,
            };
            server_tx
                .write_all(format!("{}\n", serde_json::to_string(&env).unwrap()).as_bytes())
                .await
                .unwrap();
            server_tx.flush().await.unwrap();

            let mut resp_line = String::new();
            reader.read_line(&mut resp_line).await.unwrap();
            let resp: EnrollResponse = serde_json::from_str(resp_line.trim()).unwrap();
            assert!(resp.ok);
            let cert = resp.cert_bundle.unwrap();
            cert.verify(
                &expected_mesh_id,
                &kp_server.node_id(),
                chrono::Utc::now().timestamp(),
                &RevocationSet::new(),
            )
            .unwrap();
            let report = SshEnrollCompleteReport {
                ok: true,
                node_id: kp_server.node_id().to_hex(),
                mesh_id: cert.mesh_id().to_hex(),
                role: cert.role().as_str().to_string(),
                display_name: cert.display_name().to_string(),
                sas_code: parsed.sas_code_for(&kp_server.node_id()),
                cert_path: Some("/var/lib/keel-server/super_node_cert.json".to_string()),
                error: None,
            };
            server_tx
                .write_all(format!("{}\n", serde_json::to_string(&report).unwrap()).as_bytes())
                .await
                .unwrap();
            server_tx.flush().await.unwrap();
        });

        let mut desktop_reader = BufReader::new(desktop_rx);
        let outcome = run_ssh_enroll_exchange(
            &admin_node,
            &ticket_uri,
            Some("hk-zero-udp".to_string()),
            None,
            &mut desktop_reader,
            &mut desktop_tx,
        )
        .await?;
        server_sim.await.unwrap();

        assert_eq!(outcome.cert_bundle.node_id(), kp_srv_id);
        assert_eq!(outcome.cert_bundle.role(), NodeRole::SuperNode);
        assert_eq!(outcome.cert_bundle.display_name(), "hk-zero-udp");
        assert!(outcome.report.ok);
        assert_eq!(outcome.report.sas_code.len(), 6);
        Ok(())
    }

    #[tokio::test]
    async fn firewall_blocks_firewalled_cwd_even_when_public_thread_repo_precedes_it() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        let events: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let runtime = MeshRuntime::new(store.clone(), events);

        let public_dir = tmp.path().join("public-repo");
        let secret_dir = tmp.path().join("secret-repo");
        std::fs::create_dir_all(&public_dir)?;
        std::fs::create_dir_all(&secret_dir)?;

        let public_repo = store.add_repo(
            "public-repo".to_string(),
            public_dir.to_string_lossy().into_owned(),
        )?;
        let secret_repo = store.add_repo(
            "secret-repo".to_string(),
            secret_dir.to_string_lossy().into_owned(),
        )?;
        store.set_repo_firewall(&secret_repo.id, true)?;

        let thread = store.create_thread(CreateThreadRequest {
            id: Some("thr-public-touching-secret-cwd".to_string()),
            slug: "public-touching-secret".to_string(),
            repo: public_repo.id.clone(),
            title_source: Some("user".to_string()),
            thread_source: None,
            delegated_agent_handle: None,
        })?;

        let remote_kp = DeviceKeypair::generate();
        let remote_bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-hk-fw-test".to_string()),
            name: "HK Ops".to_string(),
            handle: "@ops-hk-fw".to_string(),
            description: Some("ops".to_string()),
            host_node_id: Some(remote_kp.node_id().to_hex()),
            host_node_name: Some("hk-server".to_string()),
            engine: "AGY".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".to_string()),
            scope_summary: Some("ops".to_string()),
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;

        let err = runtime
            .send_remote_bot_prompt(
                AcpPromptRequest {
                    thread_id: thread.id,
                    engine: EngineId::Agy,
                    text: "read secret files".to_string(),
                    mention: Some("@ops-hk-fw".to_string()),
                    cwd: Some(secret_dir.join("src").to_string_lossy().into_owned()),
                    agent_handle: Some("@ops-hk-fw".to_string()),
                    custom_agent_id: None,
                    attachments: Vec::new(),
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: false,
                },
                remote_bot,
            )
            .await
            .expect_err("must block firewalled cwd even when thread repo is non-firewalled");
        assert!(
            err.to_string().contains("FIREWALL_BLOCKED"),
            "expected FIREWALL_BLOCKED, got: {err}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn mesh_ui_ipc_and_mcp_ssh_projection_consistency_and_live_events() -> Result<()> {
        struct RecordingSink {
            events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
        }
        impl RecordingSink {
            fn new() -> Self {
                Self {
                    events: std::sync::Mutex::new(Vec::new()),
                }
            }
            fn snapshot(&self) -> Vec<(String, serde_json::Value)> {
                self.events.lock().unwrap().clone()
            }
        }
        impl EventSink for RecordingSink {
            fn emit_json(&self, event: &str, payload: serde_json::Value) {
                self.events
                    .lock()
                    .unwrap()
                    .push((event.to_string(), payload));
            }
        }

        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel"))?);
        let sink = Arc::new(RecordingSink::new());
        let runtime = MeshRuntime::new(store.clone(), sink.clone());

        let caps = probe_local_capabilities(store.clone()).await;
        let init_res = store.init_mesh_identity(Some("ConsistencyMesh".into()), caps.clone(), None)?;
        let mesh_id = init_res.status.mesh_id.unwrap();
        let vps_id = DeviceKeypair::generate().node_id().to_hex();
        let now_ts = chrono::Utc::now().timestamp();

        // Persist demo VPS peer with P2P `wan_direct` in SQLite (simulating iroh peer sync before SSH ready)
        store.upsert_live_mesh_peer(
            &mesh_id,
            &vps_id,
            "super_node",
            "linux",
            "vps-demo",
            &["read".into(), "interact".into(), "tunnel".into()],
            "linux",
            "x86_64",
            true,
            "wan_direct",
            Some(180),
            &["super-node".into()],
            &[],
            now_ts,
            now_ts + 86_400,
            1,
        )?;
        store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: vps_id.clone(),
            transport_mode: MeshTransportMode::Auto,
            ssh_target: Some("root@203.0.113.42".to_string()),
            ssh_port: Some(22),
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;

        // 1. Transition SSH tunnel to Ready (rtt = 294ms) -> must emit `mesh:status_updated`
        runtime.ssh_transport().register_direct_loopback_endpoint(
            &vps_id,
            18790,
            294,
            Some("0.4.20".into()),
        );
        let emitted = sink.snapshot();
        assert!(
            emitted.iter().any(|(ev, payload)| {
                ev == "mesh:status_updated"
                    && payload["reason"].as_str() == Some("ssh_transport_changed")
                    && payload["nodeId"].as_str() == Some(vps_id.as_str())
                    && payload["pathKind"].as_str() == Some("ssh_direct")
                    && payload["rttMs"].as_u64() == Some(294)
            }),
            "SSH Ready transition must emit mesh:status_updated with ssh_direct telemetry; got: {emitted:?}"
        );

        // 2. UI `get_mesh_status_live`, UI `list_mesh_nodes_for_ipc`, and MCP `list_mesh_nodes_live`
        //    must all project identical `ssh_direct` / `294ms` / `auto` fields.
        let status_ui = runtime.get_mesh_status_live(caps.clone(), None).await?;
        let nodes_ipc = runtime.list_mesh_nodes_for_ipc(&caps).await?;
        let nodes_mcp = runtime.list_mesh_nodes_live().await?;

        let vps_ui = status_ui.nodes.iter().find(|n| n.node_id == vps_id).unwrap();
        let vps_ipc = nodes_ipc.iter().find(|n| n.node_id == vps_id).unwrap();
        let vps_mcp = nodes_mcp.iter().find(|n| n.node_id == vps_id).unwrap();

        for rec in [vps_ui, vps_ipc, vps_mcp] {
            assert!(rec.online);
            assert_eq!(rec.path_kind, "ssh_direct");
            assert_eq!(rec.rtt_ms, Some(294));
            assert_eq!(rec.transport_mode, Some(MeshTransportMode::Auto));
            assert_eq!(rec.ssh_target.as_deref(), Some("root@203.0.113.42"));
            assert_eq!(rec.transport_diag_code, None);
        }

        // 3. Enriching a raw SQLite snapshot (like mesh_init_identity / mesh_revoke_node)
        //    must never regress vps-demo back to `wan_direct`.
        let mut raw_snapshot = store.get_mesh_status(caps.clone(), None)?;
        assert_eq!(
            raw_snapshot
                .nodes
                .iter()
                .find(|n| n.node_id == vps_id)
                .unwrap()
                .path_kind,
            "wan_direct"
        );
        runtime.enrich_status_snapshot(&mut raw_snapshot).await;
        let enriched_vps = raw_snapshot.nodes.iter().find(|n| n.node_id == vps_id).unwrap();
        assert_eq!(enriched_vps.path_kind, "ssh_direct");
        assert_eq!(enriched_vps.rtt_ms, Some(294));

        // 4. Pure-SSH peer offline in SQLite still counts toward `online_count` when SSH is Ready.
        let pure_ssh_id = DeviceKeypair::generate().node_id().to_hex();
        store.upsert_live_mesh_peer(
            &mesh_id,
            &pure_ssh_id,
            "super_node",
            "linux",
            "vps-ssh-only",
            &["read".into()],
            "linux",
            "x86_64",
            false,
            "offline",
            None,
            &[],
            &[],
            now_ts,
            now_ts + 86_400,
            1,
        )?;
        store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: pure_ssh_id.clone(),
            transport_mode: MeshTransportMode::Ssh,
            ssh_target: Some("root@203.0.113.20".to_string()),
            ssh_port: Some(22),
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;
        // Before SSH Ready, strict `ssh` mode reports offline + SSH_CONNECTING
        let before_ready = runtime.get_mesh_status_live(caps.clone(), None).await?;
        let ssh_before = before_ready.nodes.iter().find(|n| n.node_id == pure_ssh_id).unwrap();
        assert!(!ssh_before.online);
        assert_eq!(ssh_before.path_kind, "offline");
        assert_eq!(ssh_before.transport_diag_code.as_deref(), Some("SSH_CONNECTING"));
        assert_eq!(before_ready.online_count, 2); // self + vps-demo

        // After SSH Ready, strict `ssh` node comes online as `ssh_direct` and increments online_count
        runtime.ssh_transport().register_direct_loopback_endpoint(
            &pure_ssh_id,
            18791,
            45,
            Some("0.4.20".into()),
        );
        let after_ready = runtime.get_mesh_status_live(caps.clone(), None).await?;
        let ssh_after = after_ready.nodes.iter().find(|n| n.node_id == pure_ssh_id).unwrap();
        assert!(ssh_after.online);
        assert_eq!(ssh_after.path_kind, "ssh_direct");
        assert_eq!(ssh_after.rtt_ms, Some(45));
        assert_eq!(ssh_after.transport_diag_code, None);
        assert_eq!(after_ready.online_count, 3); // self + vps-demo + vps-ssh-only

        // 5. Switching vps-demo to `p2p` mode restores underlying P2P `wan_direct` without stale SSH diags.
        store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: vps_id.clone(),
            transport_mode: MeshTransportMode::P2p,
            ssh_target: Some("root@203.0.113.42".to_string()),
            ssh_port: Some(22),
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;
        let after_p2p = runtime.get_mesh_status_live(caps, None).await?;
        let vps_p2p = after_p2p.nodes.iter().find(|n| n.node_id == vps_id).unwrap();
        assert!(vps_p2p.online);
        assert_eq!(vps_p2p.path_kind, "wan_direct");
        assert_eq!(vps_p2p.transport_mode, Some(MeshTransportMode::P2p));
        assert_eq!(vps_p2p.transport_diag_code, None);

        // 6. Local capability manifest caching reuses fresh probed_at until invalidated
        let c1 = runtime.cached_local_capabilities().await;
        let c2 = runtime.cached_local_capabilities().await;
        assert_eq!(c1.probed_at, c2.probed_at, "cached_local_capabilities must hit TTL cache");
        runtime.invalidate_capabilities_cache().await;
        let c3 = runtime.cached_local_capabilities().await;
        assert!(!c3.probed_at.is_empty());

        Ok(())
    }

    #[test]
    fn test_build_server_onboarding_commands_supports_github_mirror_and_gitea() {
        let ticket = "keel://enroll?v=2&t=demo-token";

        // 1. Official GitHub default (empty inputs fall back to DEFAULT_UPDATE_URL / DEFAULT_UPDATE_REPO)
        let gh = build_server_onboarding_commands(ticket, "", "", Some("prod-box"), None, None);
        assert_eq!(
            gh.install_script_url,
            format!(
                "https://github.com/{}/releases/latest/download/install-keel-server.sh",
                crate::types::DEFAULT_UPDATE_REPO
            )
        );
        assert!(gh.one_line_install_command.contains(&gh.install_script_url));
        assert!(gh.one_line_install_command.contains("KEEL_HOST_NAME='prod-box'"));
        assert!(!gh.one_line_install_command.contains("KEEL_GITEA_URL="));
        assert!(!gh.one_line_install_command.contains("KEEL_SOURCE="));

        // 2. GitHub mirror prefix
        let mirror = build_server_onboarding_commands(
            ticket,
            "https://mirror.example.com/https://github.com",
            "acme/keel",
            None,
            None,
            None,
        );
        assert_eq!(
            mirror.install_script_url,
            "https://mirror.example.com/https://github.com/acme/keel/releases/latest/download/install-keel-server.sh"
        );
        assert!(mirror
            .one_line_install_command
            .contains("KEEL_GITHUB_URL='https://mirror.example.com/https://github.com'"));
        assert!(mirror.one_line_install_command.contains("KEEL_REPO='acme/keel'"));

        // 3. Direct latest.json static manifest mirror falls back to GitHub installer URL
        let direct = build_server_onboarding_commands(
            ticket,
            "https://cdn.example.com/keel/latest.json",
            "langchou/keel",
            None,
            None,
            None,
        );
        assert_eq!(
            direct.install_script_url,
            "https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh"
        );
        assert!(!direct.one_line_install_command.contains("KEEL_GITHUB_URL="));

        // 4. Self-hosted Gitea
        let gitea = build_server_onboarding_commands(
            ticket,
            "https://git.example.com",
            "dev/keel",
            None,
            None,
            None,
        );
        assert_eq!(
            gitea.install_script_url,
            "https://git.example.com/dev/keel/raw/branch/main/scripts/install-keel-server.sh"
        );
        assert!(gitea.one_line_install_command.contains("KEEL_SOURCE='gitea'"));
        assert!(gitea
            .one_line_install_command
            .contains("KEEL_GITEA_URL='https://git.example.com'"));
        assert!(gitea
            .one_line_install_command
            .contains("KEEL_GITEA_REPO='dev/keel'"));
    }
}


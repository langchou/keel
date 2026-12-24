//! Persistent outbound reverse duplex bridge client from NAT-behind PC desktop workstations
//! to a self-hosted `keel-server` SuperNode (`POST /v1/mesh/workstation-bridge` on `:8790`
//! traversed over the existing `SshTransportClient` `-L` loopback tunnel).
//!
//! Protocol & lifecycle invariants (Spec v2 §§2.2, 2.5, 2.6):
//! - Mutual Ed25519 + `CertBundle` HTTP/1.1 `101 Switching Protocols` (`keel-workstation-bridge/1`)
//!   handshake, wrapped with `PrefixedTcpStream` for zero-byte-loss upgrade framing.
//! - 4-byte big-endian length-prefixed JSON duplex stream (<= 12 MiB per frame).
//! - 15s `Ping` heartbeat, 10s `Pong` timeout, 45s read-idle watchdog.
//! - Exponential backoff with jitter (`1s -> 2s -> 4s -> 8s -> 15s -> 30s` + `0..500ms`),
//!   instant reset when SSH tunnel transitions back to `Ready`, and `BRIDGE_UNSUPPORTED` pause on 404.
//! - Constant-time (`subtle::ConstantTimeEq`) single-use mobile pairing token redemption and
//!   `CertBundle::issue_by_admin(NodeRole::Mobile)` issuance (zero plaintext token stored).
//! - E2EE blind RPC dispatch (`MobileRpcDispatcher`) and whitelisted `SeqEventBus` (`since_seq`)
//!   replay + `ReplayGap` forwarding with cached zero-blocking-IO firewall redaction and
//!   pre-derived subscription symmetric keys.

use crate::remote::capability_probe::detect_hostname;
use crate::remote::event_bus::{ReplayOutcome, SeqEvent};
use crate::remote::mesh_runtime::MeshRuntime;
use crate::remote::mobile_contract::{
    compute_mobile_pair_sas, derive_e2ee_server_key_pair, open_e2ee_envelope_with_key,
    read_bridge_frame, seal_e2ee_envelope_with_key, sha256_bytes, verify_mobile_pair_csr,
    write_bridge_frame, BridgeDownlinkFrame, BridgeUplinkFrame, MobileEventInnerPayload,
    MobilePairRequestV2, MobilePairResponseV2, MobilePairTicketV2, MobileRpcError,
    MobileRpcInnerRequest, ERR_INTERNAL_ERROR, ERR_INVALID_PARAMS, ERR_NODE_REVOKED,
    ERR_PAIR_TOKEN_INVALID, ERR_SCOPE_FORBIDDEN, ERR_UNAUTHORIZED, MOBILE_PAIR_DEFAULT_TTL_SECS,
    MOBILE_PAIR_MAX_PENDING_TOKENS, MOBILE_PAIR_MAX_TTL_SECS, MOBILE_PAIR_TICKET_VERSION,
    WORKSTATION_BRIDGE_PATH, WORKSTATION_BRIDGE_SIGNING_BODY, WORKSTATION_BRIDGE_UPGRADE_PROTOCOL,
};
use crate::remote::mobile_rpc::{
    FirewallMobilePolicy, HostPathRedactor, MobileCallerContext, MobileRpcDispatcher,
};
use crate::remote::rpc::KernelServices;
use crate::remote::ssh_transport::{PrefixedTcpStream, SshAuthContext, SshTunnelState};
use crate::traits::StoreApi;
use crate::types::MeshEnrollTicketResult;
use anyhow::{anyhow, bail, Result};
use keel_mesh::cert::{CertBundle, CertConstraints, NodePlatform, MAX_DELEGATED_OVERHANG_SECS};
use keel_mesh::http_sig::{
    decode_cert_header, encode_cert_header, sign_http_request, verify_http_response,
    HEADER_MESH_CERT, HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS,
    HEADER_SERVER_CERT, HEADER_SERVER_SIG,
};
use keel_mesh::identity::{csprng_bytes, DeviceKeypair, FileKeyVault, KeyVault, MeshId, NodeId};
use keel_mesh::node::MeshNode;
use keel_mesh::revocation::RevocationSet;
use keel_mesh::scope::{MeshScope, NodeRole, ScopeSet};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, Mutex as AsyncMutex, Notify, RwLock as AsyncRwLock, Semaphore};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

pub const MOBILE_GATEWAY_URL_ENV: &str = "KEEL_MOBILE_GATEWAY_URL";
pub const BRIDGE_UNSUPPORTED_DIAG: &str = "BRIDGE_UNSUPPORTED";
const MAX_UPGRADE_HEADER_BYTES: usize = 16 * 1024;
const MAX_CONCURRENT_MOBILE_RPCS: usize = 32;
const MAX_CONCURRENT_PAIR_REQUESTS: usize = 8;
const MAX_CONCURRENT_SUBSCRIBE_AUTHS: usize = 16;
const MAX_MOBILE_EVENT_SUBSCRIPTIONS: usize = 64;
const MAX_CACHED_E2EE_PEERS: usize = 64;
const MAX_MISSING_ID_NEGATIVE_CACHE: usize = 256;
const UPLINK_CONTROL_CHANNEL_CAPACITY: usize = 256;
const UPLINK_EVENT_CHANNEL_CAPACITY: usize = 256;
const EVENT_REDACTION_CACHE_TTL: Duration = Duration::from_secs(3);
const STORE_THREADS_REFRESH_COOLDOWN: Duration = Duration::from_millis(500);
const BACKOFF_SCHEDULE_SECS: &[u64] = &[1, 2, 4, 8, 15, 30];

/// Whitelisted `SeqEventBus` event names permitted to cross the E2EE bridge to mobile clients (Spec §2.6.4).
/// `pty:*`, desktop media, and raw diagnostic events are strictly excluded.
pub const MOBILE_EVENT_WHITELIST: &[&str] = &[
    "acp:turn_started",
    "acp:session_update",
    "acp:turn_finished",
    "acp:steer_status",
    "acp:permission_request",
    "todo:updated",
    "todo:deleted",
    "qa:questions_created",
    "qa:questions_answered",
    "orchestration:child_update",
    "store:threads_updated",
    "store:agents_updated",
];

pub fn is_mobile_event_whitelisted(event_name: &str) -> bool {
    MOBILE_EVENT_WHITELIST.contains(&event_name)
}

/* ── Timing & Backoff Configuration ── */

#[derive(Debug, Clone, Copy)]
pub struct BridgeTimingConfig {
    pub ping_interval: Duration,
    pub pong_timeout: Duration,
    pub read_idle_timeout: Duration,
    pub poll_interval: Duration,
    pub revocation_poll_interval: Duration,
}

impl Default for BridgeTimingConfig {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(15),
            pong_timeout: Duration::from_secs(10),
            read_idle_timeout: Duration::from_secs(45),
            poll_interval: Duration::from_secs(2),
            revocation_poll_interval: Duration::from_secs(2),
        }
    }
}

/// Computes exponential backoff with 0..500ms random jitter (`1s -> 2s -> 4s -> 8s -> 15s -> 30s`).
pub fn compute_reconnect_backoff(attempt: usize) -> Duration {
    let idx = attempt.min(BACKOFF_SCHEDULE_SECS.len() - 1);
    let base_secs = BACKOFF_SCHEDULE_SECS[idx];
    let rand_bytes = csprng_bytes::<2>();
    let jitter_ms = (u16::from_be_bytes(rand_bytes) as u64) % 500;
    Duration::from_secs(base_secs) + Duration::from_millis(jitter_ms)
}

/* ── Pending One-Time Pair Token Pool (Zero Plaintext Storage) ── */

#[derive(Debug, Clone)]
pub struct PendingMobilePairToken {
    pub token_sha256: [u8; 32],
    pub scopes: ScopeSet,
    pub expires_at: i64,
    pub sas_code: String,
}

#[derive(Debug, Default)]
pub struct PendingMobilePairStore {
    entries: VecDeque<PendingMobilePairToken>,
}

impl PendingMobilePairStore {
    pub fn register(&mut self, entry: PendingMobilePairToken, now_secs: i64) {
        self.prune_expired(now_secs);
        self.entries
            .retain(|e| !bool::from(e.token_sha256.ct_eq(&entry.token_sha256)));
        while self.entries.len() >= MOBILE_PAIR_MAX_PENDING_TOKENS {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
    }

    pub fn active_tokens(&mut self, now_secs: i64) -> Vec<(String, i64)> {
        self.prune_expired(now_secs);
        self.entries
            .iter()
            .map(|e| (hex::encode(e.token_sha256), e.expires_at))
            .collect()
    }

    pub fn is_empty_after_prune(&mut self, now_secs: i64) -> bool {
        self.prune_expired(now_secs);
        self.entries.is_empty()
    }

    /// Redeems a matching one-time token using constant-time byte comparison (`subtle::ConstantTimeEq`),
    /// scanning all entries to avoid early-exit timing side channels and atomically removing it.
    pub fn redeem_constant_time(
        &mut self,
        candidate_sha256: &[u8; 32],
        now_secs: i64,
    ) -> Option<PendingMobilePairToken> {
        self.prune_expired(now_secs);
        let mut matched_idx: Option<usize> = None;
        for (idx, entry) in self.entries.iter().enumerate() {
            if bool::from(entry.token_sha256.ct_eq(candidate_sha256)) {
                matched_idx = Some(idx);
            }
        }
        matched_idx.and_then(|idx| self.entries.remove(idx))
    }

    fn prune_expired(&mut self, now_secs: i64) {
        self.entries.retain(|e| e.expires_at > now_secs);
    }
}

/* ── Cached Zero-Blocking-IO Event Redaction & Firewall Snapshot (P0-3 & P1-1) ── */

#[derive(Debug, Clone)]
struct EventRedactionSnapshot {
    redactor: Arc<HostPathRedactor>,
    firewalled_repos: HashSet<String>,
    /// Maps EVERY known `threads.id` -> `is_firewalled` so brand-new/unknown threads trigger refresh
    /// or fail closed under `MetadataOnly` instead of failing open (P0-3).
    thread_firewall: HashMap<String, bool>,
    /// Maps EVERY known `bot_todos.id` -> `is_firewalled` (considering both `repo_id` and `thread_id`)
    /// so `qa:questions_*` / `todo:*` events on `"global"` Bot threads never bypass firewall (P0-3).
    todo_firewall: HashMap<String, bool>,
    /// Bounded negative cache of IDs confirmed absent during the latest refresh so deleted IDs
    /// (e.g. `todo:deleted`) do not trigger repeated full-table scans (P1-1); `sanitize_*` still
    /// treats absent IDs as fail-closed under `MetadataOnly`.
    missing_thread_ids: HashSet<String>,
    missing_todo_ids: HashSet<String>,
    refreshed_at: Instant,
}

impl EventRedactionSnapshot {
    fn is_fresh(&self) -> bool {
        self.refreshed_at.elapsed() < EVENT_REDACTION_CACHE_TTL
    }

    fn covers_ids(&self, ids: &ExtractedEventIds<'_>) -> bool {
        ids.thread_ids
            .iter()
            .all(|tid| self.thread_firewall.contains_key(*tid) || self.missing_thread_ids.contains(*tid))
            && ids.todo_ids.iter().all(|todo_id| {
                self.todo_firewall.contains_key(*todo_id)
                    || self.missing_todo_ids.contains(*todo_id)
            })
    }
}

/* ── Bounded Derived E2EE Peer Symmetric Key Cache (P1-4 & P2-2) ── */

type E2eeCacheKey = (MeshId, NodeId, NodeId, [u8; 32]);
type CachedPeerKeyPair = (Arc<Zeroizing<[u8; 32]>>, Arc<Zeroizing<[u8; 32]>>);

#[derive(Default)]
struct E2eePeerKeyCache {
    map: HashMap<E2eeCacheKey, CachedPeerKeyPair>,
    order: VecDeque<E2eeCacheKey>,
}

impl E2eePeerKeyCache {
    fn get(&self, key: &E2eeCacheKey) -> Option<CachedPeerKeyPair> {
        self.map.get(key).cloned()
    }

    fn insert(&mut self, key: E2eeCacheKey, pair: CachedPeerKeyPair) {
        if !self.map.contains_key(&key) {
            self.order.push_back(key);
        }
        self.map.insert(key, pair);
        while self.map.len() > MAX_CACHED_E2EE_PEERS {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn evict_node(&mut self, peer_node_id: &NodeId) {
        self.map.retain(|(_, _, peer_id, _), _| peer_id != peer_node_id);
        self.order.retain(|(_, _, peer_id, _)| peer_id != peer_node_id);
    }
}

/* ── Live SuperNode Metadata & Global Weak Attachment Registry (P1-2) ── */

#[derive(Debug, Clone, Default)]
pub struct ConnectedSuperNodeMeta {
    pub super_node_id: String,
    pub super_node_name: String,
    pub super_node_x25519_pub: String,
    pub public_url: String,
    pub connected: bool,
}

/// Shared handle linking a `KernelServices` instance, its background `WorkstationBridgeClient`,
/// and `MeshRuntime::create_live_enroll_ticket` without modifying `MeshRuntime` struct layout.
pub struct WorkstationBridgeHandle {
    data_dir: PathBuf,
    dispatcher: Arc<MobileRpcDispatcher>,
    pending_tokens: StdMutex<PendingMobilePairStore>,
    super_node_meta: StdMutex<Option<ConnectedSuperNodeMeta>>,
    control_tx: StdMutex<Option<mpsc::Sender<BridgeUplinkFrame>>>,
    revoke_signal_tx: StdMutex<Option<mpsc::UnboundedSender<String>>>,
    redaction_cache: AsyncRwLock<Option<EventRedactionSnapshot>>,
    redaction_refresh_lock: AsyncMutex<()>,
    e2ee_key_cache: StdMutex<E2eePeerKeyCache>,
    revocation_ro_conn: Arc<StdMutex<Option<Connection>>>,
    wake: Arc<Notify>,
}

impl WorkstationBridgeHandle {
    fn new(data_dir: PathBuf, dispatcher: Arc<MobileRpcDispatcher>) -> Self {
        Self {
            data_dir,
            dispatcher,
            pending_tokens: StdMutex::new(PendingMobilePairStore::default()),
            super_node_meta: StdMutex::new(None),
            control_tx: StdMutex::new(None),
            revoke_signal_tx: StdMutex::new(None),
            redaction_cache: AsyncRwLock::new(None),
            redaction_refresh_lock: AsyncMutex::new(()),
            e2ee_key_cache: StdMutex::new(E2eePeerKeyCache::default()),
            revocation_ro_conn: Arc::new(StdMutex::new(None)),
            wake: Arc::new(Notify::new()),
        }
    }

    pub fn dispatcher(&self) -> &Arc<MobileRpcDispatcher> {
        &self.dispatcher
    }

    pub fn super_node_meta(&self) -> Option<ConnectedSuperNodeMeta> {
        self.super_node_meta
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }

    fn set_super_node_meta(&self, meta: Option<ConnectedSuperNodeMeta>) {
        if let Ok(mut g) = self.super_node_meta.lock() {
            *g = meta;
        }
    }

    fn set_control_sender(&self, tx: Option<mpsc::Sender<BridgeUplinkFrame>>) {
        if let Ok(mut g) = self.control_tx.lock() {
            *g = tx;
        }
    }

    fn set_revoke_signal_sender(&self, tx: Option<mpsc::UnboundedSender<String>>) {
        if let Ok(mut g) = self.revoke_signal_tx.lock() {
            *g = tx;
        }
    }

    /// Returns cached `(c2s_key, s2c_key)` for a mobile peer keyed by `(mesh_id, self_node_id,
    /// mobile_node_id, mobile_x25519_pub)`, running a single X25519 ECDH only on miss (P1-4 & P2-2).
    fn get_or_derive_e2ee_keys(
        &self,
        device_keys: &DeviceKeypair,
        mesh_id: &MeshId,
        mobile_node_id: &NodeId,
        mobile_x25519_pub: &[u8; 32],
    ) -> Result<CachedPeerKeyPair> {
        let self_node_id = device_keys.node_id();
        let cache_key = (*mesh_id, self_node_id, *mobile_node_id, *mobile_x25519_pub);
        if let Ok(guard) = self.e2ee_key_cache.lock() {
            if let Some(pair) = guard.get(&cache_key) {
                return Ok(pair);
            }
        }
        let my_x25519_secret = device_keys.x25519_secret();
        let (c2s, s2c) = derive_e2ee_server_key_pair(
            &my_x25519_secret,
            mobile_x25519_pub,
            mesh_id.as_bytes(),
            mobile_node_id.as_bytes(),
            self_node_id.as_bytes(),
        )?;
        let pair = (Arc::new(c2s), Arc::new(s2c));
        if let Ok(mut guard) = self.e2ee_key_cache.lock() {
            guard.insert(cache_key, pair.clone());
        }
        Ok(pair)
    }

    fn evict_e2ee_keys_for_hex(&self, mobile_node_id_hex: &str) {
        if let Ok(nid) = NodeId::from_hex(mobile_node_id_hex.trim()) {
            if let Ok(mut guard) = self.e2ee_key_cache.lock() {
                guard.evict_node(&nid);
            }
        }
    }

    pub fn register_pair_token(&self, entry: PendingMobilePairToken, now_secs: i64) {
        let frame = BridgeUplinkFrame::RegisterPairToken {
            token_sha256: hex::encode(entry.token_sha256),
            expires_at: entry.expires_at,
        };
        if let Ok(mut guard) = self.pending_tokens.lock() {
            guard.register(entry, now_secs);
        }
        let tx_opt = self.control_tx.lock().ok().and_then(|g| g.clone());
        if let Some(tx) = tx_opt {
            // Control channel is dedicated & prioritized (P1-3); fall back to async send if briefly full.
            if let Err(mpsc::error::TrySendError::Full(unsent)) = tx.try_send(frame) {
                let fut = async move {
                    let _ = tx.send(unsent).await;
                };
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(fut);
                } else {
                    #[cfg(feature = "desktop-gui")]
                    tauri::async_runtime::spawn(fut);
                    #[cfg(not(feature = "desktop-gui"))]
                    drop(fut);
                }
            }
        }
        self.wake.notify_one();
    }

    /// Immediately evicts cached E2EE keys, aborts all local event subscriptions for `mobile_node_id`,
    /// and transmits `BridgeUplinkFrame::RevokeMobileNode` to HK SuperNode for millisecond-level kickout.
    pub fn notify_mobile_revoked(&self, mobile_node_id: &str) {
        let clean = mobile_node_id.trim().to_ascii_lowercase();
        if clean.is_empty() {
            return;
        }
        self.evict_e2ee_keys_for_hex(&clean);
        if let Ok(sig_guard) = self.revoke_signal_tx.lock() {
            if let Some(sig_tx) = sig_guard.as_ref() {
                let _ = sig_tx.send(clean.clone());
                return;
            }
        }
        let tx_opt = self.control_tx.lock().ok().and_then(|g| g.clone());
        if let Some(tx) = tx_opt {
            let frame = BridgeUplinkFrame::RevokeMobileNode {
                mobile_node_id: clean,
            };
            if let Err(mpsc::error::TrySendError::Full(unsent)) = tx.try_send(frame) {
                let fut = async move {
                    let _ = tx.send(unsent).await;
                };
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(fut);
                } else {
                    #[cfg(feature = "desktop-gui")]
                    tauri::async_runtime::spawn(fut);
                    #[cfg(not(feature = "desktop-gui"))]
                    drop(fut);
                }
            }
        }
    }

    /// Returns a fresh `EventRedactionSnapshot` using single-flight coalescing (`redaction_refresh_lock`)
    /// and a bounded negative cache for deleted IDs so concurrent subscribers & high-frequency
    /// orchestration/delete events NEVER amplify full-table scans (P0-3 & P1-1).
    async fn get_or_refresh_redaction_snapshot_for_event(
        &self,
        kernel: &Arc<KernelServices>,
        ev: Option<&SeqEvent>,
    ) -> Option<EventRedactionSnapshot> {
        let is_store_threads_ev = ev.is_some_and(|e| e.event == "store:threads_updated");
        let snapshot_satisfies = |snap: &EventRedactionSnapshot| -> bool {
            if !snap.is_fresh() {
                return false;
            }
            if is_store_threads_ev && snap.refreshed_at.elapsed() >= STORE_THREADS_REFRESH_COOLDOWN
            {
                return false;
            }
            match ev {
                Some(e) => snap.covers_ids(&extract_event_ids(&e.payload)),
                None => true,
            }
        };

        // Fast path: O(1) read-lock check
        {
            let guard = self.redaction_cache.read().await;
            if let Some(ref snap) = *guard {
                if snapshot_satisfies(snap) {
                    return Some(snap.clone());
                }
            }
        }

        // Single-flight refresh lock + double-check so N concurrent subscribers perform only 1 SQLite scan
        let _refresh_guard = self.redaction_refresh_lock.lock().await;
        {
            let guard = self.redaction_cache.read().await;
            if let Some(ref snap) = *guard {
                if snapshot_satisfies(snap) {
                    return Some(snap.clone());
                }
            }
        }

        let requested_thread_ids: Vec<String> = ev
            .map(|e| {
                extract_event_ids(&e.payload)
                    .thread_ids
                    .into_iter()
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let requested_todo_ids: Vec<String> = ev
            .map(|e| {
                extract_event_ids(&e.payload)
                    .todo_ids
                    .into_iter()
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let store = kernel.store.clone();
        let data_dir = kernel.store.data_dir().clone();
        let refreshed = tokio::task::spawn_blocking(move || -> Result<EventRedactionSnapshot> {
            let repos = store.list_repos()?;
            let firewalled_repos: HashSet<String> = repos
                .iter()
                .filter(|r| r.firewall)
                .flat_map(|r| [r.id.clone(), r.name.clone()])
                .collect();

            let conn = open_readonly_db_with_busy_timeout(&data_dir)?;
            let mut thread_firewall: HashMap<String, bool> = HashMap::new();
            let mut extra_paths: Vec<String> = Vec::new();
            {
                let mut stmt = conn.prepare("SELECT id, repo, worktree_path FROM threads")?;
                let rows = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })?;
                for row in rows {
                    let (tid, repo_key, wt) = row?;
                    let is_fw = firewalled_repos.contains(repo_key.trim());
                    thread_firewall.insert(tid, is_fw);
                    if let Some(p) = wt.filter(|s| !s.trim().is_empty()) {
                        extra_paths.push(p);
                    }
                }
            }

            let mut todo_firewall: HashMap<String, bool> = HashMap::new();
            if let Ok(mut stmt) = conn.prepare("SELECT id, repo_id, thread_id FROM bot_todos") {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                }) {
                    for (todo_id, repo_id_opt, tid) in rows.flatten() {
                        let repo_fw = repo_id_opt
                            .as_deref()
                            .map(str::trim)
                            .is_some_and(|rk| firewalled_repos.contains(rk));
                        let thread_fw = thread_firewall.get(tid.trim()).copied().unwrap_or(false);
                        todo_firewall.insert(todo_id, repo_fw || thread_fw);
                    }
                }
            }

            let mut missing_thread_ids = HashSet::new();
            for tid in requested_thread_ids {
                if !thread_firewall.contains_key(&tid)
                    && missing_thread_ids.len() < MAX_MISSING_ID_NEGATIVE_CACHE
                {
                    missing_thread_ids.insert(tid);
                }
            }
            let mut missing_todo_ids = HashSet::new();
            for todo_id in requested_todo_ids {
                if !todo_firewall.contains_key(&todo_id)
                    && missing_todo_ids.len() < MAX_MISSING_ID_NEGATIVE_CACHE
                {
                    missing_todo_ids.insert(todo_id);
                }
            }

            let redactor = Arc::new(HostPathRedactor::from_store_and_extras(
                &data_dir,
                &repos,
                &extra_paths,
            ));
            Ok(EventRedactionSnapshot {
                redactor,
                firewalled_repos,
                thread_firewall,
                todo_firewall,
                missing_thread_ids,
                missing_todo_ids,
                refreshed_at: Instant::now(),
            })
        })
        .await
        .ok()
        .and_then(|r| r.ok());

        if let Some(snap) = refreshed {
            let mut guard = self.redaction_cache.write().await;
            *guard = Some(snap.clone());
            Some(snap)
        } else {
            None
        }
    }
}

fn dir_registry_key_nonblocking(dir: &Path) -> PathBuf {
    dir.to_path_buf()
}

fn bridge_registry() -> &'static StdMutex<HashMap<PathBuf, Weak<WorkstationBridgeHandle>>> {
    static REGISTRY: OnceLock<StdMutex<HashMap<PathBuf, Weak<WorkstationBridgeHandle>>>> =
        OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn pending_orphan_tokens_registry(
) -> &'static StdMutex<HashMap<PathBuf, PendingMobilePairStore>> {
    static ORPHANS: OnceLock<StdMutex<HashMap<PathBuf, PendingMobilePairStore>>> = OnceLock::new();
    ORPHANS.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub fn lookup_bridge_handle(data_dir: &Path) -> Option<Arc<WorkstationBridgeHandle>> {
    let key = dir_registry_key_nonblocking(data_dir);
    let mut guard = bridge_registry().lock().ok()?;
    // Prune dead weak references lazily so sync/ephemeral kernels never accumulate entries.
    guard.retain(|_, w| w.strong_count() > 0);
    guard.get(&key).and_then(Weak::upgrade)
}

/* ── SQLite Helper (Always sets `PRAGMA busy_timeout = 5000`) ── */

fn open_db_with_busy_timeout(data_dir: &Path) -> Result<Connection> {
    let conn = Connection::open(data_dir.join("keel.db"))?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
    Ok(conn)
}

fn open_readonly_db_with_busy_timeout(data_dir: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        data_dir.join("keel.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
    Ok(conn)
}

/* ── Mobile Pair Ticket Issuance (Delegated from `MeshRuntime::create_live_enroll_ticket`) ── */

fn sanitize_gateway_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(parsed.as_str().trim_end_matches('/').to_string())
}

fn is_loopback_gateway_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    matches!(
        parsed.host_str().map(|h| h.to_ascii_lowercase()).as_deref(),
        Some("localhost") | Some("127.0.0.1") | Some("::1") | Some("[::1]")
    )
}

/// Resolves `gatewayUrl` following the strict zero-hardcoding priority order from Spec §2.2.1 (P1-7):
/// 1. `KEEL_MOBILE_GATEWAY_URL` env override
/// 2. Active bridge `HelloAck.public_url` (when non-loopback)
/// 3. Desktop `AccountStore` persisted `public_url` / `server_url` (preferring non-loopback)
/// 4. Loopback `HelloAck.public_url` (local sandbox debug mode)
/// 5. Fallback `http://127.0.0.1:8791`
pub fn resolve_mobile_gateway_url(
    data_dir: &Path,
    bridge_public_url: Option<&str>,
) -> String {
    if let Ok(env_val) = std::env::var(MOBILE_GATEWAY_URL_ENV) {
        if let Some(url) = sanitize_gateway_url(&env_val) {
            return url;
        }
    }

    let bridge_url = bridge_public_url.and_then(sanitize_gateway_url);
    if let Some(ref url) = bridge_url {
        if !is_loopback_gateway_url(url) {
            return url.clone();
        }
    }

    let persisted = crate::account::load_persisted_session(data_dir);
    let account_candidates = [
        persisted
            .server_providers
            .as_ref()
            .and_then(|p| sanitize_gateway_url(&p.public_url)),
        sanitize_gateway_url(&persisted.server_url),
    ];
    // Prefer any non-loopback AccountStore URL over a loopback HelloAck URL (P1-7).
    for cand in account_candidates.iter().flatten() {
        if !is_loopback_gateway_url(cand) {
            return cand.clone();
        }
    }

    if let Some(url) = bridge_url {
        return url;
    }
    if let Some(url) = account_candidates.into_iter().flatten().next() {
        return url;
    }
    "http://127.0.0.1:8791".to_string()
}

fn clamp_mobile_scopes_strict(requested: ScopeSet, ticket_scopes: ScopeSet) -> Option<ScopeSet> {
    let allowed = ScopeSet::from_scopes(&[
        MeshScope::Read,
        MeshScope::Interact,
        MeshScope::Approve,
    ]);
    let intersected = requested.intersection(ticket_scopes).intersection(allowed);
    if intersected.is_empty() {
        None
    } else {
        Some(intersected)
    }
}

fn clamp_ticket_mobile_scopes(requested: ScopeSet) -> ScopeSet {
    let allowed = ScopeSet::from_scopes(&[
        MeshScope::Read,
        MeshScope::Interact,
        MeshScope::Approve,
    ]);
    let intersected = requested.intersection(allowed);
    if intersected.is_empty() {
        ScopeSet::from_scope(MeshScope::Read)
    } else {
        intersected
    }
}

fn lookup_super_node_from_store_blocking(data_dir: &Path) -> Option<(String, Option<String>)> {
    let conn = open_db_with_busy_timeout(data_dir).ok()?;
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT node_id, enc_pubkey FROM mesh_node_certs WHERE role = 'super_node' AND is_revoked = 0 ORDER BY last_seen_at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    row.and_then(|(nid, enc)| {
        if NodeId::from_hex(&nid).is_err() {
            return None;
        }
        // Reject legacy rows where `upsert_live_mesh_peer` copied Ed25519 `node_id` into `enc_pubkey` (P1-5).
        let clean_enc = enc.trim();
        let valid_x25519 = !clean_enc.eq_ignore_ascii_case(nid.trim())
            && hex::decode(clean_enc).map(|b| b.len()).unwrap_or(0) == 32;
        Some((nid, valid_x25519.then(|| clean_enc.to_string())))
    })
}

/// Issues a `keel://mobile-pair?v=2&t=...` ticket, registers only `SHA256(token)` in workstation
/// memory (and pushes `RegisterPairToken` over any active reverse bridge), and returns
/// `MeshEnrollTicketResult`.
pub async fn create_mobile_pair_ticket(
    mesh_runtime: &MeshRuntime,
    node: &Arc<MeshNode>,
    mesh_name: &str,
    requested_scopes: ScopeSet,
    ttl_secs: i64,
) -> Result<MeshEnrollTicketResult> {
    let self_bundle = node.self_bundle();
    if self_bundle.role() != NodeRole::Admin {
        bail!("NON_ADMIN_ENROLLER: 当前电脑已作为成员节点加入其他设备网络，请在主控电脑（管理员节点）上点击「添加设备」生成新的配对码");
    }

    let data_dir = mesh_runtime.store().data_dir().clone();
    let clamped_ttl = if ttl_secs <= 0 {
        MOBILE_PAIR_DEFAULT_TTL_SECS
    } else {
        ttl_secs.clamp(60, MOBILE_PAIR_MAX_TTL_SECS)
    };
    let effective_scopes = clamp_ticket_mobile_scopes(requested_scopes);
    NodeRole::Mobile
        .validate_scopes(effective_scopes)
        .map_err(|e| anyhow!("invalid mobile scopes: {e}"))?;

    let now_secs = chrono::Utc::now().timestamp();
    let expires_at = now_secs.saturating_add(clamped_ttl);
    let token_bytes = csprng_bytes::<32>();
    let token_sha256 = sha256_bytes(&token_bytes);
    let mesh_id = node.mesh_id();
    let workstation_node_id = node.node_id();
    let workstation_x25519_pub = hex::encode(self_bundle.enc_pubkey());

    let handle = lookup_bridge_handle(&data_dir);
    let live_meta = handle.as_ref().and_then(|h| h.super_node_meta());

    // Inspect live verified SuperNode peers first for an authentic X25519 `enc_pubkey` (P1-5).
    let live_peer_super_node: Option<(String, String)> = node
        .verified_peers()
        .into_iter()
        .find(|p| p.cert_bundle.role() == NodeRole::SuperNode)
        .map(|p| {
            (
                p.cert_bundle.node_id().to_hex(),
                hex::encode(p.cert_bundle.enc_pubkey()),
            )
        });

    let self_display = self_bundle.display_name().trim().to_string();
    let bridge_public_url = live_meta.as_ref().map(|m| m.public_url.clone());
    let data_dir_io = data_dir.clone();
    let need_store_supernode = live_meta
        .as_ref()
        .is_none_or(|m| m.super_node_id.is_empty() || m.super_node_x25519_pub.is_empty())
        && live_peer_super_node.is_none();

    // Offload all blocking fs/SQLite/hostname calls to `spawn_blocking` (P0-2).
    let (workstation_name, gateway_url, store_super_node) =
        tokio::task::spawn_blocking(move || {
            let ws_name = if self_display.is_empty() {
                detect_hostname()
            } else {
                self_display
            };
            let gw_url = resolve_mobile_gateway_url(&data_dir_io, bridge_public_url.as_deref());
            let sn = if need_store_supernode {
                lookup_super_node_from_store_blocking(&data_dir_io)
            } else {
                None
            };
            (ws_name, gw_url, sn)
        })
        .await
        .map_err(|e| anyhow!("resolve mobile ticket metadata failed: {e}"))?;

    let (super_node_id, super_node_x25519_pub) = if let Some(ref meta) = live_meta
        .as_ref()
        .filter(|m| !m.super_node_id.is_empty() && !m.super_node_x25519_pub.is_empty())
    {
        (
            meta.super_node_id.clone(),
            meta.super_node_x25519_pub.clone(),
        )
    } else if let Some(pair) = live_peer_super_node {
        pair
    } else if let Some((sn_id, Some(sn_enc))) = store_super_node {
        (sn_id, sn_enc)
    } else {
        (workstation_node_id.to_hex(), workstation_x25519_pub.clone())
    };

    let sas_code = compute_mobile_pair_sas(
        mesh_id.as_bytes(),
        workstation_node_id.as_bytes(),
        &token_sha256,
    );

    let scopes_list: Vec<String> = effective_scopes
        .to_names()
        .into_iter()
        .map(str::to_string)
        .collect();

    let ticket = MobilePairTicketV2 {
        v: MOBILE_PAIR_TICKET_VERSION,
        mesh_id: mesh_id.to_hex(),
        mesh_name: mesh_name.to_string(),
        gateway_url,
        super_node_id,
        super_node_x25519_pub,
        workstation_node_id: workstation_node_id.to_hex(),
        workstation_name,
        workstation_x25519_pub,
        token: hex::encode(token_bytes),
        scopes: scopes_list,
        expires_at,
    };

    let ticket_uri = ticket.to_uri()?;

    // Register ONLY the SHA-256 digest in memory (never plaintext token!)
    let pending = PendingMobilePairToken {
        token_sha256,
        scopes: effective_scopes,
        expires_at,
        sas_code: sas_code.clone(),
    };
    if let Some(h) = handle {
        h.register_pair_token(pending, now_secs);
    } else if let Ok(mut orphans) = pending_orphan_tokens_registry().lock() {
        orphans.retain(|_, store| !store.is_empty_after_prune(now_secs));
        orphans
            .entry(dir_registry_key_nonblocking(&data_dir))
            .or_default()
            .register(pending, now_secs);
    }

    let expires_at_rfc3339 = chrono::DateTime::<chrono::Utc>::from_timestamp(expires_at, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());

    Ok(MeshEnrollTicketResult {
        ticket_uri,
        sas_code,
        expires_at: expires_at_rfc3339,
        target_role: NodeRole::Mobile.as_str().to_string(),
    })
}

/* ── Bridge Client & HTTP/1.1 Upgrade Handshake ── */

#[derive(Debug)]
pub enum BridgeConnectError {
    Unsupported404,
    Transient(String),
    Rejected(String),
}

impl std::fmt::Display for BridgeConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported404 => write!(
                f,
                "{BRIDGE_UNSUPPORTED_DIAG}: 远端 keel-server 尚未支持 {WORKSTATION_BRIDGE_PATH}"
            ),
            Self::Transient(msg) => write!(f, "{msg}"),
            Self::Rejected(msg) => write!(f, "{msg}"),
        }
    }
}

/// Establishes an authenticated HTTP/1.1 `101 Switching Protocols` (`keel-workstation-bridge/1`)
/// connection to `127.0.0.1:<local_port>` and verifies `Upgrade`, `X-Keel-Server-Cert`,
/// and `X-Keel-Server-Sig`.
pub async fn connect_bridge_stream(
    local_port: u16,
    super_node_id: &NodeId,
    device_keys: &DeviceKeypair,
    auth: &SshAuthContext,
) -> std::result::Result<PrefixedTcpStream, BridgeConnectError> {
    let target_addr: SocketAddr = format!("127.0.0.1:{local_port}")
        .parse()
        .map_err(|e| BridgeConnectError::Transient(format!("invalid loopback addr: {e}")))?;

    let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(target_addr))
        .await
        .map_err(|_| BridgeConnectError::Transient("连接本地 SSH 转发端口超时".to_string()))?
        .map_err(|e| {
            BridgeConnectError::Transient(format!("连接本地 SSH 转发端口失败: {e}"))
        })?;
    let _ = stream.set_nodelay(true);

    let ts_ms = chrono::Utc::now().timestamp_millis();
    let hdrs = sign_http_request(
        device_keys,
        &auth.self_bundle,
        super_node_id,
        "POST",
        WORKSTATION_BRIDGE_PATH,
        WORKSTATION_BRIDGE_SIGNING_BODY,
        ts_ms,
    )
    .map_err(|e| BridgeConnectError::Rejected(format!("签名桥接握手失败: {e}")))?;

    let raw_req = format!(
        "POST {WORKSTATION_BRIDGE_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1:{local_port}\r\n\
         Connection: Upgrade\r\n\
         Upgrade: {WORKSTATION_BRIDGE_UPGRADE_PROTOCOL}\r\n\
         {HEADER_MESH_CERT}: {}\r\n\
         {HEADER_MESH_TARGET}: {}\r\n\
         {HEADER_MESH_TS}: {}\r\n\
         {HEADER_MESH_NONCE}: {}\r\n\
         {HEADER_MESH_SIG}: {}\r\n\
         Content-Length: 0\r\n\r\n",
        hdrs.cert_b64, hdrs.target_hex, hdrs.ts_ms, hdrs.nonce_hex, hdrs.sig_b64
    );

    stream
        .write_all(raw_req.as_bytes())
        .await
        .map_err(|e| BridgeConnectError::Transient(format!("发送桥接 Upgrade 请求失败: {e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| BridgeConnectError::Transient(format!("刷新桥接 Upgrade 请求失败: {e}")))?;

    let mut resp_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 2048];
    let header_end = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let n = stream.read(&mut tmp).await.map_err(|e| {
                BridgeConnectError::Transient(format!("读取桥接 Upgrade 响应失败: {e}"))
            })?;
            if n == 0 {
                return Err(BridgeConnectError::Transient(
                    "桥接 Upgrade 响应提前断开".to_string(),
                ));
            }
            if resp_buf.len().saturating_add(n) > MAX_UPGRADE_HEADER_BYTES {
                return Err(BridgeConnectError::Rejected(
                    "桥接 Upgrade 响应头超过 16 KiB".to_string(),
                ));
            }
            resp_buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = resp_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(pos + 4);
            }
        }
    })
    .await
    .map_err(|_| BridgeConnectError::Transient("等待桥接 Upgrade 握手超时".to_string()))??;

    let header_text = String::from_utf8_lossy(&resp_buf[..header_end]);
    let leftover = resp_buf[header_end..].to_vec();

    let mut lines = header_text.lines();
    let status_line = lines.next().unwrap_or_default();
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    if status_code == 404 {
        return Err(BridgeConnectError::Unsupported404);
    }
    if status_code != 101 {
        return Err(BridgeConnectError::Rejected(format!(
            "远端拒绝工作站桥接 Upgrade (HTTP {status_code})"
        )));
    }

    let mut upgrade_proto: Option<String> = None;
    let mut server_cert_b64: Option<String> = None;
    let mut server_sig_b64: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "upgrade" {
                upgrade_proto = Some(val);
            } else if key == HEADER_SERVER_CERT {
                server_cert_b64 = Some(val);
            } else if key == HEADER_SERVER_SIG {
                server_sig_b64 = Some(val);
            }
        }
    }

    if !upgrade_proto
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case(WORKSTATION_BRIDGE_UPGRADE_PROTOCOL))
    {
        return Err(BridgeConnectError::Rejected(format!(
            "101 响应 Upgrade 协议不匹配（期望 {WORKSTATION_BRIDGE_UPGRADE_PROTOCOL}）"
        )));
    }

    let cert_b64 = server_cert_b64.ok_or_else(|| {
        BridgeConnectError::Rejected("101 响应缺少 X-Keel-Server-Cert 头".to_string())
    })?;
    let sig_b64 = server_sig_b64.ok_or_else(|| {
        BridgeConnectError::Rejected("101 响应缺少 X-Keel-Server-Sig 头".to_string())
    })?;

    let now_secs = chrono::Utc::now().timestamp();
    verify_http_response(
        &cert_b64,
        &sig_b64,
        &auth.mesh_id,
        super_node_id,
        &auth.revocations,
        &hdrs.nonce,
        101,
        now_secs,
    )
    .map_err(|e| BridgeConnectError::Rejected(format!("桥接 101 服务端互验失败: {e}")))?;

    Ok(PrefixedTcpStream::new(leftover, stream))
}

/* ── WorkstationBridgeClient Orchestrator ── */

pub struct WorkstationBridgeClient;

impl WorkstationBridgeClient {
    /// Attaches a background reverse bridge manager to `kernel` (non-blocking, weak-referenced).
    /// Safe to call even from synchronous tests where no Tokio runtime is active: `BRIDGE_REGISTRY`
    /// holds only `Weak<WorkstationBridgeHandle>`, preventing permanent memory leaks (P1-2).
    pub fn spawn_attached(kernel: &Arc<KernelServices>) -> Arc<WorkstationBridgeHandle> {
        let data_dir = kernel.store.data_dir().clone();
        let key = dir_registry_key_nonblocking(&data_dir);
        let dispatcher = Arc::new(MobileRpcDispatcher::new(kernel));
        let handle = Arc::new(WorkstationBridgeHandle::new(data_dir, dispatcher));

        // Drain any mobile pair tokens registered before bridge attachment.
        if let Ok(mut orphans) = pending_orphan_tokens_registry().lock() {
            let now_secs = chrono::Utc::now().timestamp();
            orphans.retain(|_, s| !s.is_empty_after_prune(now_secs));
            if let Some(mut orphan_store) = orphans.remove(&key) {
                if let Ok(mut target) = handle.pending_tokens.lock() {
                    while let Some(tok) = orphan_store.entries.pop_front() {
                        target.register(tok, now_secs);
                    }
                }
            }
        }

        if let Ok(mut reg) = bridge_registry().lock() {
            reg.retain(|_, w| w.strong_count() > 0);
            reg.insert(key, Arc::downgrade(&handle));
        }

        let weak_kernel = Arc::downgrade(kernel);
        let handle_bg = handle.clone();
        let fut = async move {
            run_bridge_supervisor_loop(weak_kernel, handle_bg, BridgeTimingConfig::default()).await;
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(fut);
        } else {
            // Real Tauri desktop startup invokes `KernelServices::open_default` synchronously
            // before entering Tokio; fall back to `tauri::async_runtime::spawn` (P0-1).
            #[cfg(feature = "desktop-gui")]
            tauri::async_runtime::spawn(fut);
            #[cfg(not(feature = "desktop-gui"))]
            {
                drop(fut);
                tracing::debug!("WorkstationBridgeClient::spawn_attached skipped supervisor outside Tokio runtime in headless build");
            }
        }

        handle
    }
}

async fn load_workstation_device_keys_async(
    data_dir: PathBuf,
    expected_node_id: NodeId,
) -> Option<DeviceKeypair> {
    tokio::task::spawn_blocking(move || {
        let vault = FileKeyVault::new(data_dir.join("mesh-vault")).ok()?;
        let keys = vault.load_or_create_device_keys().ok()?;
        (keys.node_id() == expected_node_id).then_some(keys)
    })
    .await
    .ok()
    .flatten()
}

async fn resolve_bridge_auth_context(kernel: &Arc<KernelServices>) -> Option<SshAuthContext> {
    if let Some(ctx) = kernel.mesh_runtime.ssh_transport().current_auth_context() {
        return Some(ctx);
    }
    let node = kernel.mesh_runtime.live_mesh_node().await?;
    Some(SshAuthContext {
        mesh_id: node.mesh_id(),
        self_bundle: node.self_bundle(),
        revocations: node.revocations_snapshot(),
    })
}

async fn resolve_current_revocations(
    kernel: &Arc<KernelServices>,
    fallback: &RevocationSet,
) -> RevocationSet {
    if let Some(ctx) = kernel.mesh_runtime.ssh_transport().current_auth_context() {
        return ctx.revocations;
    }
    if let Some(node) = kernel.mesh_runtime.live_mesh_node().await {
        return node.revocations_snapshot();
    }
    fallback.clone()
}

async fn pick_ready_super_node_target(kernel: &Arc<KernelServices>) -> Option<(NodeId, u16)> {
    let statuses = kernel.mesh_runtime.ssh_transport().all_statuses().await;
    if statuses.is_empty() {
        return None;
    }
    let store = kernel.store.clone();
    let known_nodes = tokio::task::spawn_blocking(move || store.list_mesh_nodes(None).unwrap_or_default())
        .await
        .unwrap_or_default();

    let super_node_ids: HashSet<String> = known_nodes
        .iter()
        .filter(|n| n.role == "super_node" && !n.is_revoked)
        .map(|n| n.node_id.clone())
        .collect();
    let revoked_ids: HashSet<String> = known_nodes
        .iter()
        .filter(|n| n.is_revoked)
        .map(|n| n.node_id.clone())
        .collect();

    for (nid, snap) in &statuses {
        if snap.state == SshTunnelState::Ready
            && super_node_ids.contains(nid)
            && !revoked_ids.contains(nid)
        {
            if let (Ok(parsed), Some(port)) = (NodeId::from_hex(nid), snap.local_port) {
                return Some((parsed, port));
            }
        }
    }

    if super_node_ids.is_empty() {
        for (nid, snap) in &statuses {
            if snap.state == SshTunnelState::Ready && !revoked_ids.contains(nid) {
                if let (Ok(parsed), Some(port)) = (NodeId::from_hex(nid), snap.local_port) {
                    return Some((parsed, port));
                }
            }
        }
    }
    None
}

async fn run_bridge_supervisor_loop(
    weak_kernel: Weak<KernelServices>,
    handle: Arc<WorkstationBridgeHandle>,
    timing: BridgeTimingConfig,
) {
    let mut attempt: usize = 0;
    let mut unsupported_target: Option<(NodeId, u16)> = None;
    let mut last_ready_target: Option<(NodeId, u16)> = None;
    let mut cached_device_keys: Option<DeviceKeypair> = None;

    loop {
        let Some(kernel) = weak_kernel.upgrade() else {
            break;
        };

        let target = pick_ready_super_node_target(&kernel).await;
        if target != last_ready_target {
            if target.is_some() {
                // Tunnel transitioned to Ready or rebuilt on a new port: reset backoff immediately.
                attempt = 0;
                if unsupported_target != target {
                    unsupported_target = None;
                }
            } else {
                // Tunnel dropped: clear 404 pause so a subsequent rebuild on the same port retries (P1-6).
                unsupported_target = None;
            }
            last_ready_target = target;
        }

        let Some((super_node_id, local_port)) = target else {
            // Drop strong `Arc<KernelServices>` BEFORE sleeping so kernel drop is never blocked (P1-2).
            drop(kernel);
            tokio::select! {
                _ = tokio::time::sleep(timing.poll_interval) => {}
                _ = handle.wake.notified() => {}
            }
            continue;
        };

        if unsupported_target == Some((super_node_id, local_port)) {
            drop(kernel);
            tokio::select! {
                _ = tokio::time::sleep(timing.poll_interval) => {}
                _ = handle.wake.notified() => {}
            }
            continue;
        }

        let Some(auth) = resolve_bridge_auth_context(&kernel).await else {
            drop(kernel);
            tokio::select! {
                _ = tokio::time::sleep(timing.poll_interval) => {}
                _ = handle.wake.notified() => {}
            }
            continue;
        };

        let expected_node_id = kernel.mesh_runtime.device_node_id();
        let device_keys = match cached_device_keys.as_ref() {
            Some(k) if k.node_id() == expected_node_id => k.clone(),
            _ => {
                let loaded = load_workstation_device_keys_async(
                    kernel.store.data_dir().clone(),
                    expected_node_id,
                )
                .await;
                cached_device_keys = loaded.clone();
                match loaded {
                    Some(k) => k,
                    None => {
                        drop(kernel);
                        tokio::select! {
                            _ = tokio::time::sleep(timing.poll_interval) => {}
                            _ = handle.wake.notified() => {}
                        }
                        continue;
                    }
                }
            }
        };

        // Release strong `Arc<KernelServices>` before network I/O and session run (P1-2).
        drop(kernel);

        match connect_bridge_stream(local_port, &super_node_id, &device_keys, &auth).await {
            Ok(stream) => {
                attempt = 0;
                tracing::info!(
                    super_node = %super_node_id.short_id(),
                    local_port,
                    "Workstation reverse bridge connected"
                );
                let session_res = run_bridge_session(
                    stream,
                    weak_kernel.clone(),
                    &handle,
                    &device_keys,
                    &auth,
                    timing,
                )
                .await;
                handle.set_super_node_meta(None);
                handle.set_control_sender(None);
                handle.set_revoke_signal_sender(None);
                if let Err(err) = session_res {
                    tracing::debug!(
                        super_node = %super_node_id.short_id(),
                        "Workstation reverse bridge disconnected: {err}"
                    );
                }
            }
            Err(BridgeConnectError::Unsupported404) => {
                tracing::info!(
                    super_node = %super_node_id.short_id(),
                    diag = BRIDGE_UNSUPPORTED_DIAG,
                    "Remote keel-server returned 404 for workstation bridge; pausing until tunnel rebuild"
                );
                unsupported_target = Some((super_node_id, local_port));
                continue;
            }
            Err(err) => {
                tracing::debug!(
                    super_node = %super_node_id.short_id(),
                    attempt,
                    "Workstation reverse bridge handshake failed: {err}"
                );
            }
        }

        // Exponential backoff with jitter, polling in `poll_interval` slices so SSH tunnel recovery
        // resets backoff immediately instead of sleeping up to 30s (P1-6).
        let backoff = compute_reconnect_backoff(attempt);
        attempt = attempt.saturating_add(1);
        let deadline = Instant::now() + backoff;
        let mut saw_drop_during_backoff = false;
        while Instant::now() < deadline {
            if weak_kernel.strong_count() == 0 {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let slice = remaining.min(timing.poll_interval);
            tokio::select! {
                _ = tokio::time::sleep(slice) => {}
                _ = handle.wake.notified() => {}
            }
            let Some(k) = weak_kernel.upgrade() else {
                break;
            };
            let fresh = pick_ready_super_node_target(&k).await;
            drop(k);
            if fresh.is_none() {
                saw_drop_during_backoff = true;
                unsupported_target = None;
            } else if saw_drop_during_backoff || fresh != last_ready_target {
                // SSH tunnel recovered to Ready or switched local_port: zero backoff and retry now!
                attempt = 0;
                last_ready_target = fresh;
                break;
            }
        }
    }

    let key = dir_registry_key_nonblocking(&handle.data_dir);
    if let Ok(mut reg) = bridge_registry().lock() {
        if reg
            .get(&key)
            .and_then(Weak::upgrade)
            .is_some_and(|h| Arc::ptr_eq(&h, &handle))
        {
            reg.remove(&key);
        }
    }
}

/* ── Active Duplex Bridge Session Loop ── */

/// Lists revoked mobile node IDs (lowercased) reusing the handle's persistent read-only SQLite
/// connection to avoid periodic open/close overhead during 2s revocation polling (P2-1 & P2-3).
fn list_revoked_mobile_nodes_from_db_cached(
    ro_conn_slot: &StdMutex<Option<Connection>>,
    data_dir: &Path,
) -> Result<HashSet<String>> {
    let query_with_conn = |conn: &Connection| -> rusqlite::Result<HashSet<String>> {
        let mut stmt = conn.prepare(
            "SELECT node_id FROM mesh_node_certs WHERE role = 'mobile' AND is_revoked = 1",
        )?;
        let mut out = HashSet::new();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            out.insert(row?.trim().to_ascii_lowercase());
        }
        Ok(out)
    };

    let mut guard = match ro_conn_slot.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(ref conn) = *guard {
        if let Ok(set) = query_with_conn(conn) {
            return Ok(set);
        }
        *guard = None;
    }
    let fresh = open_readonly_db_with_busy_timeout(data_dir)?;
    let set = query_with_conn(&fresh)?;
    *guard = Some(fresh);
    Ok(set)
}

/// Fail-closed check for whether `node_id_hex` is revoked in SQLite, reusing a persistent
/// read-only connection (`SQLITE_OPEN_READ_ONLY` + `PRAGMA busy_timeout = 5000`) to avoid
/// per-RPC `Connection::open` overhead while remaining strictly real-time (P1-4).
fn is_node_revoked_in_db_cached(
    ro_conn_slot: &StdMutex<Option<Connection>>,
    data_dir: &Path,
    node_id_hex: &str,
) -> Result<bool> {
    let query_with_conn = |conn: &Connection| -> rusqlite::Result<bool> {
        let row = conn
            .query_row(
                "SELECT is_revoked FROM mesh_node_certs WHERE node_id = ?1",
                params![node_id_hex],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        Ok(row.is_some_and(|v| v != 0))
    };

    let mut guard = match ro_conn_slot.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(ref conn) = *guard {
        if let Ok(revoked) = query_with_conn(conn) {
            return Ok(revoked);
        }
        // Connection stale or interrupted: re-open once cleanly
        *guard = None;
    }
    let fresh = open_readonly_db_with_busy_timeout(data_dir)?;
    let revoked = query_with_conn(&fresh)?;
    *guard = Some(fresh);
    Ok(revoked)
}

fn current_platform_str() -> &'static str {
    match NodePlatform::current() {
        NodePlatform::MacOs => "macos",
        NodePlatform::Windows => "windows",
        NodePlatform::Linux => "linux",
        NodePlatform::Ios => "ios",
        NodePlatform::Android => "android",
        NodePlatform::Unknown => "unknown",
    }
}

fn parse_mobile_platform(raw: &str) -> NodePlatform {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ios" | "iphone" | "ipad" => NodePlatform::Ios,
        "android" => NodePlatform::Android,
        _ => NodePlatform::Ios,
    }
}

fn abort_subscriptions_for_mobile(
    subscriptions: &mut HashMap<String, (String, JoinHandle<()>)>,
    sub_order: &mut VecDeque<String>,
    active_sub_gen: &mut HashMap<String, u64>,
    mobile_node_id: &str,
) {
    let keys: Vec<String> = subscriptions
        .iter()
        .filter(|(_, (mid, _))| mid.eq_ignore_ascii_case(mobile_node_id))
        .map(|(k, _)| k.clone())
        .collect();
    for k in keys {
        if let Some((_, task)) = subscriptions.remove(&k) {
            task.abort();
        }
        sub_order.retain(|s| s != &k);
        active_sub_gen.remove(&k);
    }
}

/// Runs a single authenticated reverse bridge duplex session over any `AsyncRead + AsyncWrite`
/// stream until clean EOF, kernel drop, heartbeat timeout, read-idle timeout, or I/O error.
pub async fn run_bridge_session<S>(
    stream: S,
    weak_kernel: Weak<KernelServices>,
    handle: &Arc<WorkstationBridgeHandle>,
    device_keys: &DeviceKeypair,
    auth: &SshAuthContext,
    timing: BridgeTimingConfig,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    // Separate high-priority control channel from streaming event channel so event bursts
    // NEVER starve `Ping`, `RegisterPairToken`, `RevokeMobileNode`, or RPC responses (P1-3).
    let (control_tx, mut control_rx) =
        mpsc::channel::<BridgeUplinkFrame>(UPLINK_CONTROL_CHANNEL_CAPACITY);
    let (event_tx, mut event_rx) =
        mpsc::channel::<BridgeUplinkFrame>(UPLINK_EVENT_CHANNEL_CAPACITY);
    let (revoke_sig_tx, mut revoke_sig_rx) = mpsc::unbounded_channel::<String>();
    handle.set_control_sender(Some(control_tx.clone()));
    handle.set_revoke_signal_sender(Some(revoke_sig_tx));

    let self_node_id = device_keys.node_id();
    let self_display = auth.self_bundle.display_name().trim().to_string();
    let workstation_name = if self_display.is_empty() {
        tokio::task::spawn_blocking(detect_hostname)
            .await
            .unwrap_or_else(|_| "keel-workstation".to_string())
    } else {
        self_display
    };

    // 1. Send Hello frame immediately
    let hello = BridgeUplinkFrame::Hello {
        workstation_node_id: self_node_id.to_hex(),
        workstation_name: workstation_name.clone(),
        platform: current_platform_str().to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        x25519_pub: hex::encode(device_keys.enc_pubkey()),
    };
    write_bridge_frame(&mut writer, &hello).await?;

    // 2. Flush any pending unexpired pairing token hashes
    let now_secs = chrono::Utc::now().timestamp();
    let pending_to_flush = handle
        .pending_tokens
        .lock()
        .map(|mut store| store.active_tokens(now_secs))
        .unwrap_or_default();
    for (token_sha256, expires_at) in pending_to_flush {
        write_bridge_frame(
            &mut writer,
            &BridgeUplinkFrame::RegisterPairToken {
                token_sha256,
                expires_at,
            },
        )
        .await?;
    }

    // 3. Synchronize any mobile devices revoked while this bridge was offline (P1-3 & P2-1)
    let data_dir_init = handle.data_dir.clone();
    let ro_conn_init = handle.revocation_ro_conn.clone();
    let mut known_revoked_mobile = tokio::task::spawn_blocking(move || {
        list_revoked_mobile_nodes_from_db_cached(&ro_conn_init, &data_dir_init).unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    for revoked_id in &known_revoked_mobile {
        handle.evict_e2ee_keys_for_hex(revoked_id);
        write_bridge_frame(
            &mut writer,
            &BridgeUplinkFrame::RevokeMobileNode {
                mobile_node_id: revoked_id.clone(),
            },
        )
        .await?;
    }

    // Spawn dedicated sequential writer task with strict biased priority for control frames (P1-3)
    let writer_task = tokio::spawn(async move {
        let mut event_closed = false;
        loop {
            let next_frame = if event_closed {
                control_rx.recv().await
            } else {
                tokio::select! {
                    biased;
                    ctrl = control_rx.recv() => ctrl,
                    ev = event_rx.recv() => match ev {
                        Some(f) => Some(f),
                        None => {
                            event_closed = true;
                            continue;
                        }
                    },
                }
            };
            let Some(frame) = next_frame else {
                break;
            };
            if let Err(err) = write_bridge_frame(&mut writer, &frame).await {
                return Err(err);
            }
        }
        Ok::<(), anyhow::Error>(())
    });

    // Spawn dedicated frame reader task so `tokio::select!` never cancels `read_bridge_frame`
    // mid-frame (preventing TCP length-prefix / body stream desynchronization).
    let (downlink_tx, mut downlink_rx) =
        mpsc::channel::<Result<Option<BridgeDownlinkFrame>>>(64);
    let reader_task = tokio::spawn(async move {
        loop {
            let res = read_bridge_frame::<_, BridgeDownlinkFrame>(&mut reader).await;
            let stop = matches!(res, Ok(None) | Err(_));
            if downlink_tx.send(res).await.is_err() || stop {
                break;
            }
        }
    });

    let rpc_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_MOBILE_RPCS));
    let pair_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_PAIR_REQUESTS));
    let subscribe_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_SUBSCRIBE_AUTHS));
    let mut subscriptions: HashMap<String, (String, JoinHandle<()>)> = HashMap::new();
    let mut sub_order: VecDeque<String> = VecDeque::new();
    // Monotonic generation table guards against Subscribe->Unsubscribe cancel races and out-of-order
    // overlapping SubscribeEvents for the same `subscription_id` (P1-2).
    let mut active_sub_gen: HashMap<String, u64> = HashMap::new();
    let mut next_sub_gen: u64 = 1;

    // Offload SubscribeEvents verification & revocation DB polling off the main select loop (P1-9)
    let (sub_ready_tx, mut sub_ready_rx) =
        mpsc::channel::<(String, u64, CertBundle, u64)>(MAX_MOBILE_EVENT_SUBSCRIPTIONS);
    let (rev_poll_tx, mut rev_poll_rx) = mpsc::channel::<Option<HashSet<String>>>(2);
    let mut rev_poll_in_flight = false;

    let mut ping_ticker = tokio::time::interval(timing.ping_interval);
    ping_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping_ticker.tick().await;

    let mut revoke_ticker = tokio::time::interval(timing.revocation_poll_interval);
    revoke_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    revoke_ticker.tick().await;

    let mut watchdog_ticker = tokio::time::interval(
        timing
            .pong_timeout
            .min(Duration::from_secs(1))
            .max(Duration::from_millis(50)),
    );
    watchdog_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    watchdog_ticker.tick().await;

    let mut next_ping_nonce: u64 = 1;
    let mut pending_ping: Option<(u64, Instant)> = None;
    let mut last_rx_at = Instant::now();

    let session_result: Result<()> = loop {
        tokio::select! {
            maybe_read = downlink_rx.recv() => {
                let read_res = match maybe_read {
                    Some(res) => res,
                    None => Ok(None),
                };
                match read_res {
                    Ok(Some(frame)) => {
                        last_rx_at = Instant::now();
                        match frame {
                            BridgeDownlinkFrame::HelloAck {
                                super_node_id,
                                super_node_name,
                                super_node_x25519_pub,
                                public_url,
                                ..
                            } => {
                                handle.set_super_node_meta(Some(ConnectedSuperNodeMeta {
                                    super_node_id,
                                    super_node_name,
                                    super_node_x25519_pub,
                                    public_url,
                                    connected: true,
                                }));
                            }
                            BridgeDownlinkFrame::Pong { nonce, .. } => {
                                if pending_ping.is_some_and(|(n, _)| n == nonce) {
                                    pending_ping = None;
                                }
                            }
                            BridgeDownlinkFrame::PairRequest { request_id, payload } => {
                                let Some(kernel) = weak_kernel.upgrade() else {
                                    break Ok(());
                                };
                                let permit = match pair_semaphore.clone().try_acquire_owned() {
                                    Ok(p) => p,
                                    Err(_) => {
                                        let _ = control_tx.try_send(BridgeUplinkFrame::PairResponse {
                                            request_id,
                                            status: 429,
                                            body: json!({
                                                "ok": false,
                                                "error": {
                                                    "code": "RATE_LIMITED",
                                                    "message": "并发配对请求过多，请稍后重试"
                                                }
                                            }),
                                        });
                                        continue;
                                    }
                                };
                                let handle_c = handle.clone();
                                let keys_c = device_keys.clone();
                                let auth_c = auth.clone();
                                let tx_c = control_tx.clone();
                                let ws_name = workstation_name.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let (status, body) = handle_pair_request(
                                        &kernel,
                                        &handle_c,
                                        &keys_c,
                                        &auth_c,
                                        &ws_name,
                                        payload,
                                    )
                                    .await;
                                    let _ = tx_c
                                        .send(BridgeUplinkFrame::PairResponse {
                                            request_id,
                                            status,
                                            body,
                                        })
                                        .await;
                                });
                            }
                            BridgeDownlinkFrame::MobileRpcRequest {
                                request_id,
                                caller_cert_b64,
                                e2ee,
                            } => {
                                let Some(kernel) = weak_kernel.upgrade() else {
                                    break Ok(());
                                };
                                let permit = match rpc_semaphore.clone().try_acquire_owned() {
                                    Ok(p) => p,
                                    Err(_) => {
                                        let _ = control_tx.try_send(BridgeUplinkFrame::MobileRpcResponse {
                                            request_id,
                                            ok: false,
                                            e2ee: None,
                                            error: Some(MobileRpcError::new(
                                                ERR_INTERNAL_ERROR,
                                                "工作站并发移动 RPC 已满，请稍后重试",
                                            )),
                                        });
                                        continue;
                                    }
                                };
                                let handle_c = handle.clone();
                                let keys_c = device_keys.clone();
                                let auth_c = auth.clone();
                                let tx_c = control_tx.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let resp = handle_mobile_rpc_request(
                                        &kernel,
                                        &handle_c,
                                        &keys_c,
                                        &auth_c,
                                        request_id,
                                        &caller_cert_b64,
                                        &e2ee,
                                    )
                                    .await;
                                    let _ = tx_c.send(resp).await;
                                });
                            }
                            BridgeDownlinkFrame::SubscribeEvents {
                                subscription_id,
                                caller_cert_b64,
                                mobile_node_id,
                                since_seq,
                            } => {
                                let Some(kernel) = weak_kernel.upgrade() else {
                                    break Ok(());
                                };
                                if let Some((_, old_task)) = subscriptions.remove(&subscription_id) {
                                    old_task.abort();
                                    sub_order.retain(|s| s != &subscription_id);
                                }
                                let permit = match subscribe_semaphore.clone().try_acquire_owned() {
                                    Ok(p) => p,
                                    Err(_) => {
                                        active_sub_gen.remove(&subscription_id);
                                        tracing::warn!(
                                            subscription_id = %subscription_id,
                                            "Rejected SubscribeEvents: concurrent auth limit reached"
                                        );
                                        continue;
                                    }
                                };
                                let gen = next_sub_gen;
                                next_sub_gen = next_sub_gen.wrapping_add(1).max(1);
                                active_sub_gen.insert(subscription_id.clone(), gen);
                                if active_sub_gen.len() > MAX_MOBILE_EVENT_SUBSCRIPTIONS * 2 {
                                    active_sub_gen.retain(|id, g| {
                                        subscriptions.contains_key(id) || id == &subscription_id || *g == gen
                                    });
                                }

                                // Offload cert + DB revocation verification off the main select loop (P1-9 & P1-2)
                                let auth_c = auth.clone();
                                let handle_c = handle.clone();
                                let ready_tx = sub_ready_tx.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let live_revs =
                                        resolve_current_revocations(&kernel, &auth_c.revocations).await;
                                    match verify_mobile_caller_cert_async(
                                        &caller_cert_b64,
                                        &auth_c.mesh_id,
                                        &live_revs,
                                        &handle_c.revocation_ro_conn,
                                        kernel.store.data_dir().clone(),
                                        chrono::Utc::now().timestamp(),
                                    )
                                    .await
                                    {
                                        Ok(cert)
                                            if cert
                                                .node_id()
                                                .to_hex()
                                                .eq_ignore_ascii_case(mobile_node_id.trim())
                                                && cert.scopes().contains(MeshScope::Read) =>
                                        {
                                            let _ = ready_tx
                                                .send((subscription_id, gen, cert, since_seq))
                                                .await;
                                        }
                                        Ok(_) => {
                                            tracing::warn!(
                                                subscription_id = %subscription_id,
                                                "Rejected SubscribeEvents: node_id mismatch or missing Read scope"
                                            );
                                        }
                                        Err(err) => {
                                            tracing::warn!(
                                                subscription_id = %subscription_id,
                                                code = %err.code,
                                                "Rejected SubscribeEvents: {}",
                                                err.message
                                            );
                                        }
                                    }
                                });
                            }
                            BridgeDownlinkFrame::UnsubscribeEvents { subscription_id, .. } => {
                                active_sub_gen.remove(&subscription_id);
                                if let Some((_, task)) = subscriptions.remove(&subscription_id) {
                                    task.abort();
                                }
                                sub_order.retain(|s| s != &subscription_id);
                            }
                        }
                    }
                    Ok(None) => {
                        break Ok(());
                    }
                    Err(err) => {
                        break Err(err);
                    }
                }
            }
            Some((subscription_id, gen, cert, since_seq)) = sub_ready_rx.recv() => {
                // Drop stale/cancelled async auth results (Subscribe->Unsubscribe or superseded Subscribe, P1-2)
                if active_sub_gen.get(&subscription_id).copied() != Some(gen) {
                    continue;
                }
                let Some(kernel) = weak_kernel.upgrade() else {
                    break Ok(());
                };
                let mobile_id_hex = cert.node_id().to_hex().to_ascii_lowercase();
                if known_revoked_mobile.contains(&mobile_id_hex) {
                    active_sub_gen.remove(&subscription_id);
                    continue;
                }
                // Prune finished subscriptions and enforce bounded cap (P1-9)
                subscriptions.retain(|_, (_, h)| !h.is_finished());
                sub_order.retain(|id| subscriptions.contains_key(id));
                if let Some((_, old_task)) = subscriptions.remove(&subscription_id) {
                    old_task.abort();
                    sub_order.retain(|s| s != &subscription_id);
                }
                while subscriptions.len() >= MAX_MOBILE_EVENT_SUBSCRIPTIONS {
                    if let Some(oldest_id) = sub_order.pop_front() {
                        active_sub_gen.remove(&oldest_id);
                        if let Some((_, task)) = subscriptions.remove(&oldest_id) {
                            task.abort();
                        }
                    } else {
                        break;
                    }
                }
                match spawn_mobile_event_subscription(
                    weak_kernel.clone(),
                    kernel.event_bus.clone(),
                    handle.clone(),
                    device_keys.clone(),
                    auth.mesh_id,
                    cert,
                    subscription_id.clone(),
                    since_seq,
                    event_tx.clone(),
                ) {
                    Ok(sub_task) => {
                        sub_order.push_back(subscription_id.clone());
                        subscriptions.insert(subscription_id, (mobile_id_hex, sub_task));
                    }
                    Err(err) => {
                        active_sub_gen.remove(&subscription_id);
                        tracing::warn!(
                            subscription_id = %subscription_id,
                            "Rejected mobile event subscription: {err}"
                        );
                    }
                }
            }
            Some(raw_revoked_id) = revoke_sig_rx.recv() => {
                let revoked_id = raw_revoked_id.trim().to_ascii_lowercase();
                if revoked_id.is_empty() {
                    continue;
                }
                // Immediate millisecond-level local kickout + SuperNode revocation broadcast (P2-3)
                handle.evict_e2ee_keys_for_hex(&revoked_id);
                abort_subscriptions_for_mobile(
                    &mut subscriptions,
                    &mut sub_order,
                    &mut active_sub_gen,
                    &revoked_id,
                );
                let frame = BridgeUplinkFrame::RevokeMobileNode {
                    mobile_node_id: revoked_id.clone(),
                };
                match control_tx.try_send(frame) {
                    Ok(()) => {
                        known_revoked_mobile.insert(revoked_id);
                    }
                    Err(mpsc::error::TrySendError::Full(unsent)) => {
                        let tx_c = control_tx.clone();
                        tokio::spawn(async move {
                            let _ = tx_c.send(unsent).await;
                        });
                        known_revoked_mobile.insert(revoked_id);
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        break Err(anyhow!("bridge control channel closed during RevokeMobileNode"));
                    }
                }
            }
            _ = revoke_ticker.tick() => {
                // Non-blocking background revocation DB poll reusing persistent read-only conn (P1-9 & P2-1)
                if !rev_poll_in_flight {
                    rev_poll_in_flight = true;
                    let data_dir_poll = handle.data_dir.clone();
                    let ro_conn_poll = handle.revocation_ro_conn.clone();
                    let tx_poll = rev_poll_tx.clone();
                    tokio::spawn(async move {
                        let polled = tokio::task::spawn_blocking(move || {
                            list_revoked_mobile_nodes_from_db_cached(&ro_conn_poll, &data_dir_poll)
                        })
                        .await
                        .ok()
                        .and_then(|r| r.ok());
                        let _ = tx_poll.send(polled).await;
                    });
                }
            }
            Some(maybe_current_revoked) = rev_poll_rx.recv() => {
                rev_poll_in_flight = false;
                if let Some(current_revoked) = maybe_current_revoked {
                    let mut newly_sent: Vec<String> = Vec::new();
                    for revoked_id in current_revoked.difference(&known_revoked_mobile) {
                        handle.evict_e2ee_keys_for_hex(revoked_id);
                        abort_subscriptions_for_mobile(
                            &mut subscriptions,
                            &mut sub_order,
                            &mut active_sub_gen,
                            revoked_id,
                        );
                        if control_tx
                            .try_send(BridgeUplinkFrame::RevokeMobileNode {
                                mobile_node_id: revoked_id.clone(),
                            })
                            .is_ok()
                        {
                            newly_sent.push(revoked_id.clone());
                        }
                    }
                    // Only add successfully sent revocations to `known_revoked_mobile` so unsent ones retry next tick (P1-3)
                    known_revoked_mobile.retain(|id| current_revoked.contains(id));
                    for id in newly_sent {
                        known_revoked_mobile.insert(id);
                    }
                }
            }
            _ = ping_ticker.tick() => {
                if pending_ping.is_none() {
                    let nonce = next_ping_nonce;
                    next_ping_nonce = next_ping_nonce.wrapping_add(1).max(1);
                    pending_ping = Some((nonce, Instant::now()));
                    if control_tx
                        .try_send(BridgeUplinkFrame::Ping {
                            nonce,
                            client_time_ms: chrono::Utc::now().timestamp_millis(),
                        })
                        .is_err()
                    {
                        break Err(anyhow!("bridge control queue full or closed during Ping"));
                    }
                }
            }
            _ = watchdog_ticker.tick() => {
                if weak_kernel.strong_count() == 0 {
                    break Ok(());
                }
                if let Some((nonce, sent_at)) = pending_ping {
                    if sent_at.elapsed() >= timing.pong_timeout {
                        break Err(anyhow!(
                            "bridge heartbeat Pong timeout (nonce={nonce}, >{:?})",
                            timing.pong_timeout
                        ));
                    }
                }
                if last_rx_at.elapsed() >= timing.read_idle_timeout {
                    break Err(anyhow!(
                        "bridge read idle timeout (>{:?} without frames)",
                        timing.read_idle_timeout
                    ));
                }
                if writer_task.is_finished() {
                    break Err(anyhow!("bridge writer task terminated unexpectedly"));
                }
            }
        }
    };

    // Clean up all active subscriptions and I/O tasks on session exit
    for (_, (_, task)) in subscriptions.drain() {
        task.abort();
    }
    handle.set_super_node_meta(None);
    handle.set_control_sender(None);
    handle.set_revoke_signal_sender(None);
    drop(control_tx);
    drop(event_tx);
    reader_task.abort();
    writer_task.abort();
    session_result
}

/* ── Inbound Bridge Frame Handlers ── */

async fn verify_mobile_caller_cert_async(
    caller_cert_b64: &str,
    expected_mesh_id: &MeshId,
    revocations: &RevocationSet,
    ro_conn_slot: &Arc<StdMutex<Option<Connection>>>,
    data_dir: PathBuf,
    now_secs: i64,
) -> std::result::Result<CertBundle, MobileRpcError> {
    let cert = decode_cert_header(caller_cert_b64)
        .map_err(|e| MobileRpcError::new(ERR_UNAUTHORIZED, format!("无效的移动证书头: {e}")))?;
    let caller_id = cert.node_id();
    cert.verify(expected_mesh_id, &caller_id, now_secs, revocations)
        .map_err(|e| match e {
            keel_mesh::MeshError::CertExpired { .. } => {
                MobileRpcError::new("CERT_EXPIRED", "移动设备证书已过期，请重新配对")
            }
            keel_mesh::MeshError::NodeRevoked(_) => {
                MobileRpcError::new(ERR_NODE_REVOKED, "该移动设备已被吊销")
            }
            other => MobileRpcError::new(ERR_UNAUTHORIZED, format!("移动证书验签失败: {other}")),
        })?;
    if cert.role() != NodeRole::Mobile {
        return Err(MobileRpcError::new(
            ERR_UNAUTHORIZED,
            "桥接移动 RPC 仅接受 NodeRole::Mobile 证书",
        ));
    }

    // Fail-closed SQLite revocation check off-thread reusing persistent read-only connection (P1-4)
    let caller_hex = caller_id.to_hex();
    let conn_slot = ro_conn_slot.clone();
    let is_revoked = tokio::task::spawn_blocking(move || {
        is_node_revoked_in_db_cached(&conn_slot, &data_dir, &caller_hex)
    })
    .await
    .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("校验设备吊销状态失败: {e}")))?
    .map_err(|e| MobileRpcError::new(ERR_INTERNAL_ERROR, format!("读取设备吊销表失败: {e}")))?;
    if is_revoked {
        return Err(MobileRpcError::new(
            ERR_NODE_REVOKED,
            "该移动设备已在桌面端吊销",
        ));
    }
    Ok(cert)
}

async fn handle_pair_request(
    kernel: &Arc<KernelServices>,
    handle: &Arc<WorkstationBridgeHandle>,
    device_keys: &DeviceKeypair,
    auth: &SshAuthContext,
    workstation_name: &str,
    payload: Value,
) -> (u16, Value) {
    let req: MobilePairRequestV2 = match serde_json::from_value(payload) {
        Ok(r) => r,
        Err(e) => {
            return (
                400,
                json!({ "ok": false, "error": { "code": ERR_INVALID_PARAMS, "message": format!("配对请求格式错误: {e}") } }),
            );
        }
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    let now_secs = now_ms.div_euclid(1000);
    let self_node_id = device_keys.node_id();

    let verified = match verify_mobile_pair_csr(&req, &auth.mesh_id, &self_node_id, now_ms) {
        Ok(v) => v,
        Err((code, msg)) => {
            let status = if code == ERR_INVALID_PARAMS { 400 } else { 401 };
            return (
                status,
                json!({ "ok": false, "error": { "code": code, "message": msg } }),
            );
        }
    };

    // Pre-checks BEFORE consuming the one-time token (P1-5):
    // 1. Verify workstation holds Admin authority capable of issuing Depth-1 leaf certs.
    if auth.self_bundle.role() != NodeRole::Admin
        || !auth.self_bundle.scopes().contains(MeshScope::MeshAdmin)
    {
        return (
            403,
            json!({
                "ok": false,
                "error": { "code": ERR_UNAUTHORIZED, "message": "当前工作站非管理员节点，无权签发移动设备证书" }
            }),
        );
    }

    // 2. Reject revoked mobileNodeId BEFORE burning the one-time token (fail-closed on DB error).
    let live_revs = resolve_current_revocations(kernel, &auth.revocations).await;
    if live_revs.is_node_revoked(&verified.mobile_node_id) {
        return (
            403,
            json!({
                "ok": false,
                "error": { "code": ERR_NODE_REVOKED, "message": "该移动设备已被吊销，请重置设备密钥后重新配对" }
            }),
        );
    }
    let data_dir_rev = kernel.store.data_dir().clone();
    let mobile_hex_rev = verified.mobile_node_id.to_hex();
    let ro_conn_rev = handle.revocation_ro_conn.clone();
    let db_revoked = tokio::task::spawn_blocking(move || {
        is_node_revoked_in_db_cached(&ro_conn_rev, &data_dir_rev, &mobile_hex_rev)
    })
    .await;
    match db_revoked {
        Ok(Ok(true)) => {
            return (
                403,
                json!({
                    "ok": false,
                    "error": { "code": ERR_NODE_REVOKED, "message": "该移动设备已在桌面端吊销，禁止重复配对" }
                }),
            );
        }
        Ok(Ok(false)) => {}
        _ => {
            return (
                500,
                json!({
                    "ok": false,
                    "error": { "code": ERR_INTERNAL_ERROR, "message": "无法校验设备吊销状态，已拒绝配对" }
                }),
            );
        }
    }

    // Constant-time single-use token redemption
    let redeemed = handle
        .pending_tokens
        .lock()
        .ok()
        .and_then(|mut store| store.redeem_constant_time(&verified.token_sha256, now_secs));
    let Some(token_record) = redeemed else {
        return (
            401,
            json!({
                "ok": false,
                "error": {
                    "code": ERR_PAIR_TOKEN_INVALID,
                    "message": "一次性配对口令无效、已过期或已核销，请在桌面端重新生成配对二维码"
                }
            }),
        );
    };

    // Intersect requested scopes with ticket scopes and `{Read, Interact, Approve}` ceiling
    let requested_set = if req.requested_scopes.is_empty() {
        token_record.scopes
    } else {
        let mut s = ScopeSet::EMPTY;
        for name in &req.requested_scopes {
            if let Some(parsed) = MeshScope::from_v1_or_v2_str(name) {
                s = s.union(parsed);
            }
        }
        s
    };
    let Some(granted_scopes) = clamp_mobile_scopes_strict(requested_set, token_record.scopes) else {
        return (
            403,
            json!({
                "ok": false,
                "error": { "code": ERR_SCOPE_FORBIDDEN, "message": "请求的权限与配对票据无合法交集" }
            }),
        );
    };
    if let Err(e) = NodeRole::Mobile.validate_scopes(granted_scopes) {
        return (
            403,
            json!({
                "ok": false,
                "error": { "code": ERR_SCOPE_FORBIDDEN, "message": format!("权限校验失败: {e}") }
            }),
        );
    }

    // Clamp 90d TTL safely within admin cert overhang limit
    let admin_max_exp = auth
        .self_bundle
        .leaf
        .payload
        .expires_at
        .saturating_add(MAX_DELEGATED_OVERHANG_SECS);
    let desired_ttl = NodeRole::Mobile.default_cert_ttl_secs();
    let max_ttl = admin_max_exp.saturating_sub(now_secs).max(60);
    let effective_ttl = desired_ttl.min(max_ttl);
    let epoch = auth.self_bundle.leaf.payload.epoch.max(1);
    let platform = parse_mobile_platform(&req.platform);

    let issued_cert = match CertBundle::issue_by_admin(
        &auth.self_bundle,
        &device_keys.signing_key(),
        verified.mobile_node_id,
        verified.mobile_x25519_pub,
        NodeRole::Mobile,
        platform,
        verified.device_name.clone(),
        granted_scopes,
        now_secs,
        effective_ttl,
        epoch,
        CertConstraints::default(),
    ) {
        Ok(c) => c,
        Err(e) => {
            return (
                403,
                json!({
                    "ok": false,
                    "error": { "code": ERR_UNAUTHORIZED, "message": format!("签发移动设备证书失败: {e}") }
                }),
            );
        }
    };

    let cert_bundle_b64 = match encode_cert_header(&issued_cert) {
        Ok(b) => b,
        Err(e) => {
            return (
                500,
                json!({
                    "ok": false,
                    "error": { "code": ERR_INTERNAL_ERROR, "message": format!("编码移动设备证书失败: {e}") }
                }),
            );
        }
    };

    // Persist newly paired mobile device in SQLite `mesh_node_certs` and fetch `mesh_name` in one
    // lightweight `spawn_blocking` block (no `probe_local_capabilities_sync`, proper error handling).
    let mesh_id_hex = auth.mesh_id.to_hex();
    let mobile_node_id_hex = verified.mobile_node_id.to_hex();
    let mobile_x25519_hex = hex::encode(verified.mobile_x25519_pub);
    let granted_names: Vec<String> = granted_scopes
        .to_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let platform_str = match platform {
        NodePlatform::Ios => "ios",
        NodePlatform::Android => "android",
        _ => "ios",
    };
    let store = kernel.store.clone();
    let data_dir = kernel.store.data_dir().clone();
    let cert_blob_b64 = cert_bundle_b64.clone();
    let issuer_hex = self_node_id.to_hex();
    let dev_name_c = verified.device_name.clone();
    let mesh_id_c = mesh_id_hex.clone();
    let mobile_id_c = mobile_node_id_hex.clone();
    let granted_c = granted_names.clone();
    let issued_at = issued_cert.leaf.payload.issued_at;
    let expires_at = issued_cert.leaf.payload.expires_at;

    let persist_res = tokio::task::spawn_blocking(move || -> Result<String> {
        store.upsert_live_mesh_peer(
            &mesh_id_c,
            &mobile_id_c,
            NodeRole::Mobile.as_str(),
            platform_str,
            &dev_name_c,
            &granted_c,
            platform_str,
            "arm64",
            true,
            "wan_direct",
            None,
            &[],
            &[],
            issued_at,
            expires_at,
            epoch,
        )?;
        let conn = open_db_with_busy_timeout(&data_dir)?;
        let updated_rows = conn.execute(
            "UPDATE mesh_node_certs SET enc_pubkey = ?1, issuer_node_id = ?2, cert_bundle_blob = ?3 WHERE node_id = ?4 AND is_revoked = 0",
            params![mobile_x25519_hex, issuer_hex, cert_blob_b64.as_bytes(), mobile_id_c],
        )?;
        if updated_rows == 0 {
            bail!("NODE_REVOKED_CONCURRENT");
        }
        let mesh_name = conn
            .query_row("SELECT mesh_name FROM mesh_identity WHERE id = 1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Keel Mesh".to_string());
        Ok(mesh_name)
    })
    .await;

    let mesh_name = match persist_res {
        Ok(Ok(name)) => name,
        Ok(Err(err)) if err.to_string().contains("NODE_REVOKED_CONCURRENT") => {
            return (
                403,
                json!({
                    "ok": false,
                    "error": { "code": ERR_NODE_REVOKED, "message": "该移动设备在配对期间已被吊销" }
                }),
            );
        }
        Ok(Err(err)) => {
            return (
                500,
                json!({
                    "ok": false,
                    "error": { "code": ERR_INTERNAL_ERROR, "message": format!("落库移动设备证书失败: {err}") }
                }),
            );
        }
        Err(err) => {
            return (
                500,
                json!({
                    "ok": false,
                    "error": { "code": ERR_INTERNAL_ERROR, "message": format!("落库任务异常: {err}") }
                }),
            );
        }
    };

    let meta = handle.super_node_meta();
    let (super_node_id, super_node_name, super_node_x25519_pub) = match meta {
        Some(m) if !m.super_node_id.is_empty() => (
            m.super_node_id,
            if m.super_node_name.is_empty() {
                "keel-supernode".to_string()
            } else {
                m.super_node_name
            },
            m.super_node_x25519_pub,
        ),
        _ => (
            self_node_id.to_hex(),
            workstation_name.to_string(),
            hex::encode(device_keys.enc_pubkey()),
        ),
    };

    let resp = MobilePairResponseV2 {
        ok: true,
        mesh_id: mesh_id_hex,
        mesh_name,
        mobile_node_id: mobile_node_id_hex,
        cert_bundle_b64,
        granted_scopes: granted_names,
        expires_at,
        sas_code: token_record.sas_code,
        super_node_id,
        super_node_name,
        super_node_x25519_pub,
        workstation_node_id: self_node_id.to_hex(),
        workstation_name: workstation_name.to_string(),
        workstation_x25519_pub: hex::encode(device_keys.enc_pubkey()),
    };

    (
        200,
        serde_json::to_value(resp).unwrap_or_else(|_| json!({ "ok": true })),
    )
}

async fn handle_mobile_rpc_request(
    kernel: &Arc<KernelServices>,
    handle: &Arc<WorkstationBridgeHandle>,
    device_keys: &DeviceKeypair,
    auth: &SshAuthContext,
    request_id: String,
    caller_cert_b64: &str,
    e2ee: &crate::remote::mobile_contract::MobileE2eeEnvelope,
) -> BridgeUplinkFrame {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let now_secs = now_ms.div_euclid(1000);
    let self_node_id = device_keys.node_id();
    let live_revs = resolve_current_revocations(kernel, &auth.revocations).await;

    let caller_cert = match verify_mobile_caller_cert_async(
        caller_cert_b64,
        &auth.mesh_id,
        &live_revs,
        &handle.revocation_ro_conn,
        kernel.store.data_dir().clone(),
        now_secs,
    )
    .await
    {
        Ok(c) => c,
        Err(err) => {
            return BridgeUplinkFrame::MobileRpcResponse {
                request_id,
                ok: false,
                e2ee: None,
                error: Some(err),
            };
        }
    };

    let caller_node_id = caller_cert.node_id();
    let caller_x25519_pub = caller_cert.enc_pubkey();
    let (c2s_key, s2c_key) = match handle.get_or_derive_e2ee_keys(
        device_keys,
        &auth.mesh_id,
        &caller_node_id,
        &caller_x25519_pub,
    ) {
        Ok(pair) => pair,
        Err(err) => {
            return BridgeUplinkFrame::MobileRpcResponse {
                request_id,
                ok: false,
                e2ee: None,
                error: Some(MobileRpcError::new(
                    ERR_UNAUTHORIZED,
                    format!("E2EE 密钥派生失败: {err}"),
                )),
            };
        }
    };

    let plaintext = match open_e2ee_envelope_with_key(
        e2ee,
        &c2s_key,
        &auth.mesh_id,
        &caller_node_id,
        &self_node_id,
        now_ms,
    ) {
        Ok(pt) => pt,
        Err((code, msg)) => {
            return BridgeUplinkFrame::MobileRpcResponse {
                request_id,
                ok: false,
                e2ee: None,
                error: Some(MobileRpcError::new(code, msg)),
            };
        }
    };

    let inner_req: MobileRpcInnerRequest = match serde_json::from_slice(&plaintext) {
        Ok(r) => r,
        Err(e) => {
            return BridgeUplinkFrame::MobileRpcResponse {
                request_id,
                ok: false,
                e2ee: None,
                error: Some(MobileRpcError::new(
                    ERR_INVALID_PARAMS,
                    format!("内层 RPC JSON 格式错误: {e}"),
                )),
            };
        }
    };

    let caller_ctx = MobileCallerContext::from_cert(&caller_cert);
    let inner_resp = handle.dispatcher().dispatch(&caller_ctx, inner_req).await;

    let resp_bytes = match serde_json::to_vec(&inner_resp) {
        Ok(b) => b,
        Err(e) => {
            return BridgeUplinkFrame::MobileRpcResponse {
                request_id,
                ok: false,
                e2ee: None,
                error: Some(MobileRpcError::new(
                    ERR_INTERNAL_ERROR,
                    format!("序列化内层 RPC 响应失败: {e}"),
                )),
            };
        }
    };

    let resp_ts_ms = chrono::Utc::now().timestamp_millis();
    match seal_e2ee_envelope_with_key(
        &s2c_key,
        &auth.mesh_id,
        &self_node_id,
        &caller_node_id,
        resp_ts_ms,
        &resp_bytes,
    ) {
        Ok(env) => BridgeUplinkFrame::MobileRpcResponse {
            request_id,
            ok: true,
            e2ee: Some(env),
            error: None,
        },
        Err(e) => BridgeUplinkFrame::MobileRpcResponse {
            request_id,
            ok: false,
            e2ee: None,
            error: Some(MobileRpcError::new(
                ERR_INTERNAL_ERROR,
                format!("加密内层 RPC 响应失败: {e}"),
            )),
        },
    }
}

/* ── Whitelisted `SeqEventBus` E2EE Subscription Forwarder (P0-3 & P1-4) ── */

struct ExtractedEventIds<'a> {
    primary_thread_id: Option<&'a str>,
    thread_ids: Vec<&'a str>,
    repo_ids: Vec<&'a str>,
    todo_ids: Vec<&'a str>,
}

fn push_unique_str<'a>(vec: &mut Vec<&'a str>, val: Option<&'a str>) {
    if let Some(s) = val.map(str::trim).filter(|s| !s.is_empty()) {
        if !vec.contains(&s) {
            vec.push(s);
        }
    }
}

fn extract_event_ids(payload: &Value) -> ExtractedEventIds<'_> {
    let mut thread_ids = Vec::new();
    for cand in [
        payload.get("threadId"),
        payload.get("thread_id"),
        payload.get("parentThreadId"),
        payload.get("thread").and_then(|t| t.get("id")),
        payload.get("childThread").and_then(|c| c.get("id")),
        payload.get("childThread").and_then(|c| c.get("parentThreadId")),
        payload.get("todo").and_then(|t| t.get("threadId")),
        payload.get("todo").and_then(|t| t.get("thread_id")),
        payload.get("questionSet").and_then(|q| q.get("threadId")),
        payload.get("questionSet").and_then(|q| q.get("thread_id")),
    ] {
        push_unique_str(&mut thread_ids, cand.and_then(Value::as_str));
    }

    let mut repo_ids = Vec::new();
    for cand in [
        payload.get("repoId"),
        payload.get("repo_id"),
        payload.get("repo"),
        payload.get("thread").and_then(|t| t.get("repo")),
        payload.get("childThread").and_then(|c| c.get("repo")),
        payload.get("todo").and_then(|t| t.get("repoId")),
        payload.get("todo").and_then(|t| t.get("repo_id")),
    ] {
        push_unique_str(&mut repo_ids, cand.and_then(Value::as_str));
    }

    // Extract nested `threads[*]` array (or top-level array) IDs/repos for `store:threads_updated` (P1-3)
    if let Some(arr) = payload
        .get("threads")
        .and_then(Value::as_array)
        .or_else(|| payload.as_array())
    {
        for item in arr {
            push_unique_str(&mut thread_ids, item.get("id").and_then(Value::as_str));
            push_unique_str(&mut repo_ids, item.get("repo").and_then(Value::as_str));
        }
    }

    let mut todo_ids = Vec::new();
    for cand in [
        payload.get("todoId"),
        payload.get("todo_id"),
        payload.get("todo").and_then(|t| t.get("id")),
        payload.get("questionSet").and_then(|q| q.get("todoId")),
        payload.get("questionSet").and_then(|q| q.get("todo_id")),
        payload.get("childThread").and_then(|c| c.get("linkedTodoId")),
    ] {
        push_unique_str(&mut todo_ids, cand.and_then(Value::as_str));
    }

    let primary_thread_id = thread_ids.first().copied();
    ExtractedEventIds {
        primary_thread_id,
        thread_ids,
        repo_ids,
        todo_ids,
    }
}

/// Projects `orchestration:child_update` strictly to lightweight mobile-safe metadata,
/// physically stripping `files` (Git diff source code), `ptyLogs`, `stream`, `testsLog`,
/// `artifacts`, `workers`, `notes`, and `worktreePath` (P0-3).
fn project_mobile_child_update(raw: &Value, redactor: &HostPathRedactor) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(pid) = raw.get("parentThreadId").and_then(Value::as_str) {
        out.insert("parentThreadId".to_string(), json!(pid));
    }
    if let Some(kind) = raw.get("kind").and_then(Value::as_str) {
        out.insert("kind".to_string(), json!(kind));
    }
    if let Some(card) = raw.get("card") {
        let mut clean_card = card.clone();
        redactor.scrub_json_value(&mut clean_card);
        out.insert("card".to_string(), clean_card);
    }
    if let Some(child) = raw.get("childThread").and_then(Value::as_object) {
        let mut proj = serde_json::Map::new();
        for key in [
            "id",
            "parentThreadId",
            "slug",
            "repo",
            "projectState",
            "branchName",
            "delegatedRole",
            "delegatedStatus",
            "delegatedEngine",
            "delegatedAgentHandle",
            "linkedTodoId",
            "pendingQuestion",
            "updatedAt",
        ] {
            if let Some(v) = child.get(key) {
                let mut clean_v = v.clone();
                redactor.scrub_json_value(&mut clean_v);
                proj.insert(key.to_string(), clean_v);
            }
        }
        out.insert("childThread".to_string(), Value::Object(proj));
    }
    Value::Object(out)
}

/// Projects `store:agents_updated` strictly to lightweight roster metadata (`id`, `handle`, `name`,
/// `engine`, `role`), stripping `instructions` and `memoryItems`/`memory_items` so firewalled
/// project memories NEVER leak over the mobile event stream (P0-3).
fn project_mobile_agents_updated(raw: &Value, redactor: &HostPathRedactor) -> Value {
    let project_agent = |agent: &serde_json::Map<String, Value>| -> Value {
        let mut proj = serde_json::Map::new();
        for key in ["id", "handle", "name", "engine", "role"] {
            if let Some(v) = agent.get(key) {
                let mut clean_v = v.clone();
                if matches!(key, "name" | "role") {
                    redactor.scrub_json_value(&mut clean_v);
                }
                proj.insert(key.to_string(), clean_v);
            }
        }
        Value::Object(proj)
    };

    if let Some(arr) = raw.as_array() {
        let projected: Vec<Value> = arr
            .iter()
            .filter_map(Value::as_object)
            .map(project_agent)
            .collect();
        return json!({ "agents": projected });
    }
    if let Some(obj) = raw.as_object() {
        let mut out = serde_json::Map::new();
        if let Some(arr) = obj.get("agents").and_then(Value::as_array) {
            let projected: Vec<Value> = arr
                .iter()
                .filter_map(Value::as_object)
                .map(project_agent)
                .collect();
            out.insert("agents".to_string(), Value::Array(projected));
        } else if let Some(agent_obj) = obj.get("agent").and_then(Value::as_object) {
            out.insert("agent".to_string(), project_agent(agent_obj));
        }
        if let Some(id) = obj.get("id").and_then(Value::as_str) {
            out.insert("id".to_string(), json!(id));
        }
        if let Some(action) = obj.get("action").and_then(Value::as_str) {
            out.insert("action".to_string(), json!(action));
        }
        return Value::Object(out);
    }
    json!({})
}

/// Projects `store:threads_updated` strictly to lightweight change-signal metadata,
/// physically stripping `files` (Git diff source), `stream`, `ptyLogs`, `worktreePath`,
/// `testsLog`, `artifacts`, `workers`, and `notes`, and collapsing any firewalled item under
/// `FirewallMobilePolicy::MetadataOnly` (P1-3).
fn project_mobile_threads_updated(
    raw: &Value,
    snap: Option<&EventRedactionSnapshot>,
    redactor: &HostPathRedactor,
    policy: FirewallMobilePolicy,
) -> Value {
    let is_thread_obj_firewalled = |obj: &serde_json::Map<String, Value>| -> bool {
        let tid = obj.get("id").and_then(Value::as_str).map(str::trim);
        let repo = obj.get("repo").and_then(Value::as_str).map(str::trim);
        match snap {
            Some(s) => {
                let repo_fw = repo.is_some_and(|r| !r.is_empty() && s.firewalled_repos.contains(r));
                let tid_fw = tid.is_some_and(|t| match s.thread_firewall.get(t) {
                    Some(&fw) => fw,
                    None => policy == FirewallMobilePolicy::MetadataOnly,
                });
                repo_fw || tid_fw
            }
            None => true,
        }
    };

    let project_single_thread = |obj: &serde_json::Map<String, Value>| -> Value {
        let tid = obj.get("id").and_then(Value::as_str);
        if policy == FirewallMobilePolicy::MetadataOnly && is_thread_obj_firewalled(obj) {
            return json!({
                "id": tid,
                "firewallRedacted": true,
                "kind": "status_summary",
            });
        }
        let mut proj = serde_json::Map::new();
        for key in ["id", "slug", "repo", "projectState", "branchName", "updatedAt"] {
            if let Some(v) = obj.get(key) {
                let mut clean_v = v.clone();
                if matches!(key, "slug" | "branchName") {
                    redactor.scrub_json_value(&mut clean_v);
                }
                proj.insert(key.to_string(), clean_v);
            }
        }
        Value::Object(proj)
    };

    if let Some(arr) = raw.as_array() {
        let projected: Vec<Value> = arr
            .iter()
            .filter_map(Value::as_object)
            .map(project_single_thread)
            .collect();
        return json!({ "threads": projected });
    }
    if let Some(obj) = raw.as_object() {
        let mut out = serde_json::Map::new();
        if let Some(tid) = obj
            .get("threadId")
            .or_else(|| obj.get("thread_id"))
            .and_then(Value::as_str)
        {
            let is_fw = match snap {
                Some(s) => match s.thread_firewall.get(tid.trim()) {
                    Some(&fw) => fw,
                    None => policy == FirewallMobilePolicy::MetadataOnly,
                },
                None => true,
            };
            out.insert("threadId".to_string(), json!(tid));
            if policy == FirewallMobilePolicy::MetadataOnly && is_fw {
                out.insert("firewallRedacted".to_string(), json!(true));
                out.insert("kind".to_string(), json!("status_summary"));
            }
        }
        if let Some(action) = obj.get("action").and_then(Value::as_str) {
            out.insert("action".to_string(), json!(action));
        }
        if let Some(thread_obj) = obj.get("thread").and_then(Value::as_object) {
            out.insert("thread".to_string(), project_single_thread(thread_obj));
        }
        if let Some(arr) = obj.get("threads").and_then(Value::as_array) {
            let projected: Vec<Value> = arr
                .iter()
                .filter_map(Value::as_object)
                .map(project_single_thread)
                .collect();
            out.insert("threads".to_string(), Value::Array(projected));
        }
        return Value::Object(out);
    }
    json!({})
}

/// Sanitizes a whitelisted `SeqEvent` using ONLY the in-memory `EventRedactionSnapshot`
/// (zero SQLite calls, zero `std::fs` syscalls on the streaming hot path!).
/// Fails CLOSED under `FirewallMobilePolicy::MetadataOnly` when `snap` is `None` or when any
/// referenced `threadId` / `todoId` is absent from `snap` (P0-3).
fn sanitize_mobile_event_with_snapshot(
    ev: &SeqEvent,
    snap: Option<&EventRedactionSnapshot>,
    policy: FirewallMobilePolicy,
) -> Option<Value> {
    if !is_mobile_event_whitelisted(&ev.event) {
        return None;
    }

    let fallback_redactor;
    let redactor: &HostPathRedactor = match snap {
        Some(s) => s.redactor.as_ref(),
        None => {
            fallback_redactor = HostPathRedactor::default();
            &fallback_redactor
        }
    };

    // Always project `store:agents_updated` & `store:threads_updated` to minimal safe fields (P0-3 & P1-3).
    if ev.event == "store:agents_updated" {
        return Some(project_mobile_agents_updated(&ev.payload, redactor));
    }
    if ev.event == "store:threads_updated" {
        return Some(project_mobile_threads_updated(
            &ev.payload,
            snap,
            redactor,
            policy,
        ));
    }

    let ids = extract_event_ids(&ev.payload);

    // Determine firewall status across threads, repos, AND linked todos (covers Bot `"global"` threads, P0-3).
    let is_firewalled = match snap {
        Some(s) => {
            let repo_fw = ids
                .repo_ids
                .iter()
                .any(|r| s.firewalled_repos.contains(*r));
            let thread_fw = ids.thread_ids.iter().any(|t| match s.thread_firewall.get(*t) {
                Some(&fw) => fw,
                None => policy == FirewallMobilePolicy::MetadataOnly, // Fail CLOSED for unknown thread ID
            });
            let todo_fw = ids.todo_ids.iter().any(|id| match s.todo_firewall.get(*id) {
                Some(&fw) => fw,
                None => policy == FirewallMobilePolicy::MetadataOnly, // Fail CLOSED for unknown todo ID
            });
            repo_fw || thread_fw || todo_fw
        }
        None => true, // Fail CLOSED if snapshot unavailable
    };

    if policy == FirewallMobilePolicy::MetadataOnly && is_firewalled {
        return Some(json!({
            "threadId": ids.primary_thread_id,
            "firewallRedacted": true,
            "kind": "status_summary",
        }));
    }

    if ev.event == "orchestration:child_update" {
        return Some(project_mobile_child_update(&ev.payload, redactor));
    }

    let mut payload = ev.payload.clone();
    redactor.scrub_json_value(&mut payload);
    Some(payload)
}

#[allow(clippy::too_many_arguments)]
fn spawn_mobile_event_subscription(
    weak_kernel: Weak<KernelServices>,
    event_bus: Arc<crate::remote::event_bus::SeqEventBus>,
    handle: Arc<WorkstationBridgeHandle>,
    device_keys: DeviceKeypair,
    mesh_id: MeshId,
    caller_cert: CertBundle,
    subscription_id: String,
    since_seq: u64,
    event_tx: mpsc::Sender<BridgeUplinkFrame>,
) -> Result<JoinHandle<()>> {
    let self_node_id = device_keys.node_id();
    let mobile_node_id = caller_cert.node_id();
    let mobile_node_id_hex = mobile_node_id.to_hex();
    let mobile_x25519_pub = caller_cert.enc_pubkey();

    // Reuse cached peer `s2c` symmetric key (zero redundant X25519 scalar mults, P1-4)
    let (_, derived_key) = handle.get_or_derive_e2ee_keys(
        &device_keys,
        &mesh_id,
        &mobile_node_id,
        &mobile_x25519_pub,
    )?;

    let (replay, mut rx) = event_bus.subscribe_from(since_seq);

    Ok(tokio::spawn(async move {
        let mut last_sent_seq = since_seq;

        let encrypt_frame = |seq: u64, inner: &MobileEventInnerPayload| -> Option<BridgeUplinkFrame> {
            let bytes = serde_json::to_vec(inner).ok()?;
            let ts_ms = chrono::Utc::now().timestamp_millis();
            let env = seal_e2ee_envelope_with_key(
                &derived_key,
                &mesh_id,
                &self_node_id,
                &mobile_node_id,
                ts_ms,
                &bytes,
            )
            .ok()?;
            Some(BridgeUplinkFrame::MobileEvent {
                subscription_id: subscription_id.clone(),
                mobile_node_id: mobile_node_id_hex.clone(),
                seq,
                e2ee: env,
            })
        };

        // 1. Drain catch-up replay or emit ReplayGap
        match replay {
            ReplayOutcome::Gap {
                oldest_available_seq,
                latest_seq,
            } => {
                let inner = MobileEventInnerPayload::ReplayGap {
                    oldest_available_seq,
                    latest_seq,
                };
                if let Some(frame) = encrypt_frame(latest_seq, &inner) {
                    if event_tx.send(frame).await.is_err() {
                        return;
                    }
                }
                last_sent_seq = latest_seq;
            }
            ReplayOutcome::Events(events) => {
                let policy = handle.dispatcher().firewall_policy();
                let mut snap = match weak_kernel.upgrade() {
                    Some(k) => handle.get_or_refresh_redaction_snapshot_for_event(&k, None).await,
                    None => return,
                };
                for ev in events {
                    if ev.seq <= last_sent_seq {
                        continue;
                    }
                    last_sent_seq = ev.seq;
                    if !is_mobile_event_whitelisted(&ev.event) {
                        continue;
                    }
                    let ids = extract_event_ids(&ev.payload);
                    if snap.as_ref().is_none_or(|s| !s.covers_ids(&ids)) {
                        let Some(k) = weak_kernel.upgrade() else {
                            return;
                        };
                        snap = handle
                            .get_or_refresh_redaction_snapshot_for_event(&k, Some(&ev))
                            .await;
                    }
                    let Some(sanitized) =
                        sanitize_mobile_event_with_snapshot(&ev, snap.as_ref(), policy)
                    else {
                        continue;
                    };
                    let inner = MobileEventInnerPayload::Event {
                        seq: ev.seq,
                        timestamp: ev.timestamp,
                        event: ev.event,
                        payload: sanitized,
                    };
                    if let Some(frame) = encrypt_frame(ev.seq, &inner) {
                        if event_tx.send(frame).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }

        // 2. Stream live events with deduplication, cached redaction & lag recovery
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if ev.seq <= last_sent_seq {
                        continue;
                    }
                    last_sent_seq = ev.seq;
                    if !is_mobile_event_whitelisted(&ev.event) {
                        continue;
                    }
                    let Some(kernel) = weak_kernel.upgrade() else {
                        break;
                    };
                    let snap = handle
                        .get_or_refresh_redaction_snapshot_for_event(&kernel, Some(&ev))
                        .await;
                    drop(kernel);

                    let policy = handle.dispatcher().firewall_policy();
                    let Some(sanitized) =
                        sanitize_mobile_event_with_snapshot(&ev, snap.as_ref(), policy)
                    else {
                        continue;
                    };
                    let inner = MobileEventInnerPayload::Event {
                        seq: ev.seq,
                        timestamp: ev.timestamp,
                        event: ev.event,
                        payload: sanitized,
                    };
                    if let Some(frame) = encrypt_frame(ev.seq, &inner) {
                        if event_tx.send(frame).await.is_err() {
                            break;
                        }
                    }
                }
                Err(RecvError::Lagged(skipped)) => {
                    let latest = event_bus.latest_seq();
                    let oldest_available = last_sent_seq
                        .saturating_add(skipped)
                        .saturating_add(1)
                        .min(latest.max(1));
                    let inner = MobileEventInnerPayload::ReplayGap {
                        oldest_available_seq: oldest_available,
                        latest_seq: latest,
                    };
                    last_sent_seq = latest;
                    if let Some(frame) = encrypt_frame(latest, &inner) {
                        if event_tx.send(frame).await.is_err() {
                            break;
                        }
                    }
                }
                Err(RecvError::Closed) => break,
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::LogRingBuffer;
    use crate::remote::mobile_contract::{
        open_e2ee_envelope, seal_e2ee_envelope, sign_mobile_pair_csr, E2eeDirection,
        MobileRpcInnerResponse, MOBILE_PAIR_URI_PREFIX,
    };
    use crate::types::CreateThreadRequest;
    use keel_mesh::http_sig::{
        sign_http_response, verify_http_request, HttpNonceReplayCache, RawHttpAuthHeaders,
    };
    use keel_mesh::identity::MeshRootKey;
    use tokio::net::TcpListener;

    fn make_bridge_test_fixture() -> (
        tempfile::TempDir,
        Arc<KernelServices>,
        Arc<WorkstationBridgeHandle>,
        MeshRootKey,
        DeviceKeypair,
        CertBundle,
        DeviceKeypair,
        CertBundle,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let logs = Arc::new(LogRingBuffer::default_capacity());
        let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();
        let handle = WorkstationBridgeClient::spawn_attached(&kernel);

        let (root, _) = MeshRootKey::generate("").unwrap();
        let now = chrono::Utc::now().timestamp();

        let pc_keys = DeviceKeypair::generate();
        let pc_cert = CertBundle::issue_by_root(
            &root,
            pc_keys.node_id(),
            pc_keys.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "Workstation-Mac",
            NodeRole::Admin.default_scopes(),
            now,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        let sn_keys = DeviceKeypair::generate();
        let sn_cert = CertBundle::issue_by_root(
            &root,
            sn_keys.node_id(),
            sn_keys.enc_pubkey(),
            NodeRole::SuperNode,
            NodePlatform::Linux,
            "hk-supernode",
            NodeRole::SuperNode.default_scopes(),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        (dir, kernel, handle, root, pc_keys, pc_cert, sn_keys, sn_cert)
    }

    #[test]
    fn pending_pair_token_store_redeems_once_and_expires() {
        let mut store = PendingMobilePairStore::default();
        let now = 1_765_955_000i64;
        let tok_hash = sha256_bytes(&[0x42u8; 32]);
        store.register(
            PendingMobilePairToken {
                token_sha256: tok_hash,
                scopes: ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact]),
                expires_at: now + 300,
                sas_code: "123456".to_string(),
            },
            now,
        );

        assert!(store.redeem_constant_time(&[0x99u8; 32], now + 1).is_none());
        let redeemed = store
            .redeem_constant_time(&tok_hash, now + 1)
            .expect("first redeem must succeed");
        assert_eq!(redeemed.sas_code, "123456");
        assert!(store.redeem_constant_time(&tok_hash, now + 2).is_none());

        store.register(
            PendingMobilePairToken {
                token_sha256: tok_hash,
                scopes: ScopeSet::from_scope(MeshScope::Read),
                expires_at: now + 10,
                sas_code: "654321".to_string(),
            },
            now,
        );
        assert!(store.redeem_constant_time(&tok_hash, now + 11).is_none());
    }

    #[test]
    fn gateway_url_resolution_prefers_non_loopback_account_url_over_loopback_ack() {
        let dir = tempfile::tempdir().unwrap();
        let mut persisted = crate::account::load_persisted_session(dir.path());
        persisted.server_url = "https://gateway.example.com".to_string();
        crate::account::save_persisted_session(dir.path(), &persisted).unwrap();

        // Loopback HelloAck must NOT shadow non-loopback AccountStore URL (P1-7)
        let resolved =
            resolve_mobile_gateway_url(dir.path(), Some("http://127.0.0.1:8791"));
        assert_eq!(resolved, "https://gateway.example.com");

        // Non-loopback HelloAck takes priority over AccountStore URL
        let resolved_live =
            resolve_mobile_gateway_url(dir.path(), Some("https://live.example.com"));
        assert_eq!(resolved_live, "https://live.example.com");
    }

    #[test]
    fn child_update_strips_source_diffs_pty_logs_and_enforces_metadata_only() {
        let redactor = Arc::new(HostPathRedactor::default());
        let mut thread_fw = HashMap::new();
        thread_fw.insert("thread-public".to_string(), false);
        thread_fw.insert("child-1".to_string(), false);
        thread_fw.insert("thread-fw".to_string(), true);
        thread_fw.insert("bot-thread-chief".to_string(), false);
        let mut todo_fw = HashMap::new();
        todo_fw.insert("todo-fw-1".to_string(), true);
        let snap = EventRedactionSnapshot {
            redactor,
            firewalled_repos: HashSet::new(),
            thread_firewall: thread_fw,
            todo_firewall: todo_fw,
            missing_thread_ids: HashSet::new(),
            missing_todo_ids: HashSet::new(),
            refreshed_at: Instant::now(),
        };

        let raw_child_ev = SeqEvent {
            seq: 10,
            timestamp: "2026-12-17T07:00:00Z".into(),
            event: "orchestration:child_update".into(),
            payload: json!({
                "parentThreadId": "thread-public",
                "childThread": {
                    "id": "child-1",
                    "slug": "Fix /Users/dev/secret/lib.rs",
                    "delegatedRole": "Worker",
                    "delegatedStatus": "running",
                    "worktreePath": "/Users/dev/secret/.worktrees/w1",
                    "files": [{ "path": "secret.rs", "diff": "SECRET_SOURCE_CODE_DIFF" }],
                    "ptyLogs": { "main": ["export SECRET_TOKEN=xyz"] },
                    "stream": [{ "type": "user", "text": "RAW_STREAM_SECRET" }]
                }
            }),
        };

        let clean = sanitize_mobile_event_with_snapshot(
            &raw_child_ev,
            Some(&snap),
            FirewallMobilePolicy::E2eeCommand,
        )
        .expect("child_update should forward lightweight projection");
        let serialized = serde_json::to_string(&clean).unwrap();
        assert!(!serialized.contains("SECRET_SOURCE_CODE_DIFF"), "{serialized}");
        assert!(!serialized.contains("SECRET_TOKEN"), "{serialized}");
        assert!(!serialized.contains("RAW_STREAM_SECRET"), "{serialized}");
        assert!(!serialized.contains("/Users/dev/secret"), "{serialized}");
        assert_eq!(clean["childThread"]["id"], "child-1");
        assert_eq!(clean["childThread"]["delegatedStatus"], "running");

        // Under `metadata_only`, firewalled `todo:updated` MUST be redacted to status summary (P0-3)
        let fw_todo_ev = SeqEvent {
            seq: 11,
            timestamp: "2026-12-17T07:00:01Z".into(),
            event: "todo:updated".into(),
            payload: json!({
                "todo": {
                    "threadId": "thread-fw",
                    "title": "CONFIDENTIAL_FW_TODO"
                }
            }),
        };
        let redacted = sanitize_mobile_event_with_snapshot(
            &fw_todo_ev,
            Some(&snap),
            FirewallMobilePolicy::MetadataOnly,
        )
        .expect("metadata_only emits redacted status summary");
        assert_eq!(redacted["firewallRedacted"], true);
        assert!(!serde_json::to_string(&redacted)
            .unwrap()
            .contains("CONFIDENTIAL_FW_TODO"));

        // P0-3 (1): Bot `"global"` thread carrying `qa:questions_created` linked to a firewalled todo MUST redact
        let bot_qa_ev = SeqEvent {
            seq: 12,
            timestamp: "2026-12-17T07:00:02Z".into(),
            event: "qa:questions_created".into(),
            payload: json!({
                "threadId": "bot-thread-chief",
                "questionSet": {
                    "id": "qset-fw-9",
                    "threadId": "bot-thread-chief",
                    "todoId": "todo-fw-1",
                    "title": "SECRET_BOARD_APPROVAL",
                    "questions": [{ "id": "q1", "question": "TOP_SECRET_STEM" }]
                }
            }),
        };
        let qa_redacted = sanitize_mobile_event_with_snapshot(
            &bot_qa_ev,
            Some(&snap),
            FirewallMobilePolicy::MetadataOnly,
        )
        .expect("firewalled todo qa on global bot thread must redact");
        assert_eq!(qa_redacted["firewallRedacted"], true);
        let qa_str = serde_json::to_string(&qa_redacted).unwrap();
        assert!(!qa_str.contains("SECRET_BOARD_APPROVAL"));
        assert!(!qa_str.contains("TOP_SECRET_STEM"));

        // P0-3 (2): Brand-new unknown thread ID under MetadataOnly MUST fail closed
        let unknown_ev = SeqEvent {
            seq: 13,
            timestamp: "2026-12-17T07:00:03Z".into(),
            event: "acp:session_update".into(),
            payload: json!({
                "threadId": "brand-new-unknown-thread",
                "text": "UNSEEN_SECRET_DELTA"
            }),
        };
        let unknown_redacted = sanitize_mobile_event_with_snapshot(
            &unknown_ev,
            Some(&snap),
            FirewallMobilePolicy::MetadataOnly,
        )
        .unwrap();
        assert_eq!(unknown_redacted["firewallRedacted"], true);
        assert!(!serde_json::to_string(&unknown_redacted)
            .unwrap()
            .contains("UNSEEN_SECRET_DELTA"));

        // P0-3 (3): `store:agents_updated` strips `instructions` & `memoryItems` (firewalled memories)
        let agents_ev = SeqEvent {
            seq: 14,
            timestamp: "2026-12-17T07:00:04Z".into(),
            event: "store:agents_updated".into(),
            payload: json!({
                "agents": [{
                    "id": "bot-chief",
                    "handle": "@chief",
                    "name": "研发主管",
                    "engine": "AGY",
                    "role": "Coordinator",
                    "instructions": "PRIVATE_SYSTEM_PROMPT_SECRET",
                    "memoryItems": [{ "sourceRepo": "repo-corp", "text": "CONFIDENTIAL_CORP_MEMORY" }]
                }]
            }),
        };
        let agents_clean = sanitize_mobile_event_with_snapshot(
            &agents_ev,
            Some(&snap),
            FirewallMobilePolicy::MetadataOnly,
        )
        .unwrap();
        let agents_str = serde_json::to_string(&agents_clean).unwrap();
        assert!(agents_str.contains("@chief"));
        assert!(!agents_str.contains("PRIVATE_SYSTEM_PROMPT_SECRET"));
        assert!(!agents_str.contains("CONFIDENTIAL_CORP_MEMORY"));

        // P1-3: `store:threads_updated` with nested `thread` and `threads[*]` strips diffs/stream/worktreePath
        // and collapses firewalled threads under `MetadataOnly`
        let threads_ev = SeqEvent {
            seq: 15,
            timestamp: "2026-12-17T07:00:05Z".into(),
            event: "store:threads_updated".into(),
            payload: json!({
                "threads": [
                    {
                        "id": "thread-public",
                        "slug": "Public work in /Users/dev/secret/app.rs",
                        "repo": "global",
                        "projectState": "idle",
                        "worktreePath": "/Users/dev/secret/.wt",
                        "files": [{ "path": "a.rs", "diff": "PUBLIC_GIT_DIFF_MUST_STRIP" }],
                        "stream": [{ "type": "user", "text": "RAW_STREAM_MUST_STRIP" }]
                    },
                    {
                        "id": "thread-fw",
                        "slug": "CONFIDENTIAL_FW_SLUG",
                        "repo": "repo-corp",
                        "projectState": "running",
                        "files": [{ "path": "corp.rs", "diff": "CORP_SECRET_DIFF" }]
                    }
                ]
            }),
        };
        let threads_clean = sanitize_mobile_event_with_snapshot(
            &threads_ev,
            Some(&snap),
            FirewallMobilePolicy::MetadataOnly,
        )
        .unwrap();
        let threads_str = serde_json::to_string(&threads_clean).unwrap();
        assert!(!threads_str.contains("PUBLIC_GIT_DIFF_MUST_STRIP"));
        assert!(!threads_str.contains("RAW_STREAM_MUST_STRIP"));
        assert!(!threads_str.contains("CORP_SECRET_DIFF"));
        assert!(!threads_str.contains("CONFIDENTIAL_FW_SLUG"));
        assert!(!threads_str.contains("/Users/dev/secret"));
        let arr = threads_clean["threads"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["id"], "thread-public");
        assert_eq!(arr[1]["id"], "thread-fw");
        assert_eq!(arr[1]["firewallRedacted"], true);
    }

    #[tokio::test]
    async fn bridge_http_upgrade_101_mutual_auth_and_404_downgrade() {
        let (_dir, _kernel, _handle, root, pc_keys, pc_cert, sn_keys, sn_cert) =
            make_bridge_test_fixture();
        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert.clone(),
            revocations: RevocationSet::new(),
        };

        // 1. Mock 404 server (legacy keel-server) -> Unsupported404
        let listener_404 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_404 = listener_404.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener_404.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await;
        });
        let err_404 = connect_bridge_stream(port_404, &sn_keys.node_id(), &pc_keys, &auth)
            .await
            .err()
            .expect("404 must error");
        assert!(matches!(err_404, BridgeConnectError::Unsupported404));

        // 2. Mock 101 mutual-auth Upgrade server
        let listener_101 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_101 = listener_101.local_addr().unwrap().port();
        let mesh_id = root.mesh_id();
        let sn_keys_srv = sn_keys.clone();
        let sn_cert_srv = sn_cert.clone();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener_101.accept().await.unwrap();
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 2048];
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                req_buf.extend_from_slice(&tmp[..n]);
                if req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&req_buf);
            let mut hdrs = HashMap::new();
            for line in text.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':') {
                    hdrs.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                }
            }
            let raw = RawHttpAuthHeaders {
                cert_b64: hdrs.get(HEADER_MESH_CERT).unwrap(),
                target_hex: hdrs.get(HEADER_MESH_TARGET).unwrap(),
                ts_ms_str: hdrs.get(HEADER_MESH_TS).unwrap(),
                nonce_hex: hdrs.get(HEADER_MESH_NONCE).unwrap(),
                sig_b64: hdrs.get(HEADER_MESH_SIG).unwrap(),
            };
            let verified = verify_http_request(
                raw,
                &mesh_id,
                &sn_keys_srv.node_id(),
                &RevocationSet::new(),
                &HttpNonceReplayCache::default(),
                "POST",
                WORKSTATION_BRIDGE_PATH,
                WORKSTATION_BRIDGE_SIGNING_BODY,
                chrono::Utc::now().timestamp_millis(),
            )
            .expect("workstation bridge upgrade request must verify");
            let resp_hdrs =
                sign_http_response(&sn_keys_srv, &sn_cert_srv, &verified.nonce, 101).unwrap();
            let raw_resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Connection: Upgrade\r\n\
                 Upgrade: {WORKSTATION_BRIDGE_UPGRADE_PROTOCOL}\r\n\
                 {HEADER_SERVER_CERT}: {}\r\n\
                 {HEADER_SERVER_SIG}: {}\r\n\r\n",
                resp_hdrs.server_cert_b64, resp_hdrs.server_sig_b64
            );
            sock.write_all(raw_resp.as_bytes()).await.unwrap();
            write_bridge_frame(
                &mut sock,
                &BridgeDownlinkFrame::HelloAck {
                    super_node_id: sn_keys_srv.node_id().to_hex(),
                    super_node_name: "hk-supernode".into(),
                    super_node_x25519_pub: hex::encode(sn_keys_srv.enc_pubkey()),
                    public_url: "https://keel.example.com".into(),
                    server_time_ms: chrono::Utc::now().timestamp_millis(),
                },
            )
            .await
            .unwrap();
        });

        let mut prefixed = connect_bridge_stream(port_101, &sn_keys.node_id(), &pc_keys, &auth)
            .await
            .expect("101 mutual upgrade must succeed");
        let first_frame: Option<BridgeDownlinkFrame> =
            read_bridge_frame(&mut prefixed).await.unwrap();
        assert!(matches!(
            first_frame,
            Some(BridgeDownlinkFrame::HelloAck { ref public_url, .. }) if public_url == "https://keel.example.com"
        ));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn bridge_duplex_e2e_pair_rpc_event_replay_and_instant_revocation_kickout() {
        let (_dir, kernel, handle, root, pc_keys, pc_cert, sn_keys, _sn_cert) =
            make_bridge_test_fixture();
        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert.clone(),
            revocations: RevocationSet::new(),
        };

        let (pc_stream, mut hk_stream) = tokio::io::duplex(256 * 1024);
        let timing = BridgeTimingConfig {
            ping_interval: Duration::from_millis(400),
            pong_timeout: Duration::from_secs(2),
            read_idle_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(100),
            revocation_poll_interval: Duration::from_millis(200),
        };

        let weak_kernel = Arc::downgrade(&kernel);
        let handle_bg = handle.clone();
        let pc_keys_bg = pc_keys.clone();
        let auth_bg = auth.clone();
        let session_task = tokio::spawn(async move {
            let _ = run_bridge_session(
                pc_stream,
                weak_kernel,
                &handle_bg,
                &pc_keys_bg,
                &auth_bg,
                timing,
            )
            .await;
        });

        let hello: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream)
            .await
            .unwrap()
            .expect("Hello frame");
        assert!(matches!(
            hello,
            BridgeUplinkFrame::Hello { ref workstation_node_id, .. }
                if workstation_node_id == &pc_keys.node_id().to_hex()
        ));

        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::HelloAck {
                super_node_id: sn_keys.node_id().to_hex(),
                super_node_name: "hk-supernode".into(),
                super_node_x25519_pub: hex::encode(sn_keys.enc_pubkey()),
                public_url: "https://keel.example.com".into(),
                server_time_ms: chrono::Utc::now().timestamp_millis(),
            },
        )
        .await
        .unwrap();

        let token_bytes = csprng_bytes::<32>();
        let token_sha256 = sha256_bytes(&token_bytes);
        let now_secs = chrono::Utc::now().timestamp();
        handle.register_pair_token(
            PendingMobilePairToken {
                token_sha256,
                scopes: ScopeSet::from_scopes(&[
                    MeshScope::Read,
                    MeshScope::Interact,
                    MeshScope::Approve,
                ]),
                expires_at: now_secs + 300,
                sas_code: compute_mobile_pair_sas(
                    root.mesh_id().as_bytes(),
                    pc_keys.node_id().as_bytes(),
                    &token_sha256,
                ),
            },
            now_secs,
        );

        let mut got_register = false;
        for _ in 0..5 {
            let frame: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
            match frame {
                BridgeUplinkFrame::RegisterPairToken {
                    token_sha256: h, ..
                } => {
                    assert_eq!(h, hex::encode(token_sha256));
                    got_register = true;
                    break;
                }
                BridgeUplinkFrame::Ping { nonce, .. } => {
                    write_bridge_frame(
                        &mut hk_stream,
                        &BridgeDownlinkFrame::Pong {
                            nonce,
                            server_time_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    )
                    .await
                    .unwrap();
                }
                _ => {}
            }
        }
        assert!(got_register, "expected RegisterPairToken uplink frame");

        // Pair iPhone
        let iphone_keys = DeviceKeypair::generate();
        let ts_ms = chrono::Utc::now().timestamp_millis();
        let csr_sig = sign_mobile_pair_csr(
            &iphone_keys.signing_key(),
            root.mesh_id().as_bytes(),
            pc_keys.node_id().as_bytes(),
            &token_sha256,
            &iphone_keys.enc_pubkey(),
            ts_ms,
            "iPhone 16 Pro",
        );
        let pair_req = MobilePairRequestV2 {
            v: 2,
            mesh_id: root.mesh_id().to_hex(),
            target_node_id: pc_keys.node_id().to_hex(),
            token: hex::encode(token_bytes),
            mobile_node_id: iphone_keys.node_id().to_hex(),
            mobile_x25519_pub: hex::encode(iphone_keys.enc_pubkey()),
            device_name: "iPhone 16 Pro".into(),
            platform: "ios".into(),
            requested_scopes: vec![
                "read".into(),
                "interact".into(),
                "approve".into(),
                "exec".into(),
            ],
            ts_ms,
            csr_sig,
        };
        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::PairRequest {
                request_id: "pair-1".into(),
                payload: serde_json::to_value(&pair_req).unwrap(),
            },
        )
        .await
        .unwrap();

        let pair_resp_body = loop {
            let frame: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
            match frame {
                BridgeUplinkFrame::PairResponse {
                    request_id,
                    status,
                    body,
                } => {
                    assert_eq!(request_id, "pair-1");
                    assert_eq!(status, 200, "pair failed: {body}");
                    break body;
                }
                BridgeUplinkFrame::Ping { nonce, .. } => {
                    write_bridge_frame(
                        &mut hk_stream,
                        &BridgeDownlinkFrame::Pong {
                            nonce,
                            server_time_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    )
                    .await
                    .unwrap();
                }
                _ => {}
            }
        };
        let pair_resp: MobilePairResponseV2 = serde_json::from_value(pair_resp_body).unwrap();
        assert!(pair_resp.ok);
        assert!(!pair_resp.granted_scopes.contains(&"exec".to_string()));
        let issued_cert = decode_cert_header(&pair_resp.cert_bundle_b64).unwrap();
        assert_eq!(issued_cert.role(), NodeRole::Mobile);

        // E2EE `mesh_status` RPC
        let inner_req = MobileRpcInnerRequest {
            id: "rpc-mesh-1".into(),
            method: "mesh_status".into(),
            params: json!({}),
        };
        let req_env = seal_e2ee_envelope(
            &iphone_keys.x25519_secret(),
            &pc_keys.enc_pubkey(),
            E2eeDirection::ClientToServer,
            &root.mesh_id(),
            &iphone_keys.node_id(),
            &pc_keys.node_id(),
            chrono::Utc::now().timestamp_millis(),
            &serde_json::to_vec(&inner_req).unwrap(),
        )
        .unwrap();
        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::MobileRpcRequest {
                request_id: "rpc-mesh-1".into(),
                caller_cert_b64: pair_resp.cert_bundle_b64.clone(),
                e2ee: req_env,
            },
        )
        .await
        .unwrap();

        let resp_env = loop {
            let frame: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
            match frame {
                BridgeUplinkFrame::MobileRpcResponse {
                    request_id,
                    ok,
                    e2ee,
                    error,
                } => {
                    assert_eq!(request_id, "rpc-mesh-1");
                    assert!(ok, "rpc error: {error:?}");
                    break e2ee.expect("e2ee envelope");
                }
                BridgeUplinkFrame::Ping { nonce, .. } => {
                    write_bridge_frame(
                        &mut hk_stream,
                        &BridgeDownlinkFrame::Pong {
                            nonce,
                            server_time_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    )
                    .await
                    .unwrap();
                }
                _ => {}
            }
        };
        let plain_resp = open_e2ee_envelope(
            &resp_env,
            &iphone_keys.x25519_secret(),
            &pc_keys.enc_pubkey(),
            E2eeDirection::ServerToClient,
            &root.mesh_id(),
            &pc_keys.node_id(),
            &iphone_keys.node_id(),
            chrono::Utc::now().timestamp_millis(),
        )
        .unwrap();
        let parsed_resp: MobileRpcInnerResponse = serde_json::from_slice(&plain_resp).unwrap();
        assert!(parsed_resp.ok);

        // Event whitelist + host path scrubbing
        let _ = kernel.store.create_thread(CreateThreadRequest {
            id: Some("t-ev-1".into()),
            slug: "Event thread".into(),
            repo: "global".into(),
            title_source: None,
            thread_source: None,
            delegated_agent_handle: None,
        });
        kernel
            .event_bus
            .publish("pty:output", json!({ "data": "SECRET_PTY_LINE" }));
        kernel.event_bus.publish(
            "todo:updated",
            json!({
                "todo": { "seq": 7, "threadId": "t-ev-1", "title": "Update /Users/alice/secret/file.rs" }
            }),
        );

        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::SubscribeEvents {
                subscription_id: "sub-1".into(),
                caller_cert_b64: pair_resp.cert_bundle_b64.clone(),
                mobile_node_id: iphone_keys.node_id().to_hex(),
                since_seq: 0,
            },
        )
        .await
        .unwrap();

        let event_env = loop {
            let frame: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
            match frame {
                BridgeUplinkFrame::MobileEvent {
                    subscription_id,
                    e2ee,
                    ..
                } => {
                    assert_eq!(subscription_id, "sub-1");
                    break e2ee;
                }
                BridgeUplinkFrame::Ping { nonce, .. } => {
                    write_bridge_frame(
                        &mut hk_stream,
                        &BridgeDownlinkFrame::Pong {
                            nonce,
                            server_time_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    )
                    .await
                    .unwrap();
                }
                _ => {}
            }
        };
        let ev_plain = open_e2ee_envelope(
            &event_env,
            &iphone_keys.x25519_secret(),
            &pc_keys.enc_pubkey(),
            E2eeDirection::ServerToClient,
            &root.mesh_id(),
            &pc_keys.node_id(),
            &iphone_keys.node_id(),
            chrono::Utc::now().timestamp_millis(),
        )
        .unwrap();
        let inner_ev: MobileEventInnerPayload = serde_json::from_slice(&ev_plain).unwrap();
        match inner_ev {
            MobileEventInnerPayload::Event { event, payload, .. } => {
                assert_eq!(event, "todo:updated");
                let text = serde_json::to_string(&payload).unwrap();
                assert!(!text.contains("/Users/alice/secret"), "host path leaked: {text}");
                assert!(!text.contains("SECRET_PTY_LINE"));
            }
            other => panic!("expected whitelisted event, got {other:?}"),
        }

        // Instant revocation kickout via `notify_mobile_revoked` (P1-10)
        handle.notify_mobile_revoked(&iphone_keys.node_id().to_hex());
        let revoked_frame = loop {
            let frame: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
            match frame {
                BridgeUplinkFrame::RevokeMobileNode { mobile_node_id } => break mobile_node_id,
                BridgeUplinkFrame::Ping { nonce, .. } => {
                    write_bridge_frame(
                        &mut hk_stream,
                        &BridgeDownlinkFrame::Pong {
                            nonce,
                            server_time_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    )
                    .await
                    .unwrap();
                }
                _ => {}
            }
        };
        assert_eq!(revoked_frame, iphone_keys.node_id().to_hex());

        drop(hk_stream);
        let _ = tokio::time::timeout(Duration::from_secs(2), session_task).await;
    }

    #[tokio::test]
    async fn bridge_session_closes_on_pong_timeout() {
        let (_dir, kernel, handle, root, pc_keys, pc_cert, _sn_keys, _sn_cert) =
            make_bridge_test_fixture();
        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert,
            revocations: RevocationSet::new(),
        };
        let (pc_stream, mut hk_stream) = tokio::io::duplex(16 * 1024);
        let timing = BridgeTimingConfig {
            ping_interval: Duration::from_millis(80),
            pong_timeout: Duration::from_millis(120),
            read_idle_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(50),
            revocation_poll_interval: Duration::from_secs(5),
        };

        let weak_kernel = Arc::downgrade(&kernel);
        let task = tokio::spawn(async move {
            run_bridge_session(pc_stream, weak_kernel, &handle, &pc_keys, &auth, timing).await
        });

        let _hello: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
        let ping: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
        assert!(matches!(ping, BridgeUplinkFrame::Ping { .. }));

        let res = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("session must exit after Pong timeout")
            .unwrap();
        assert!(res.is_err(), "expected Pong timeout error");
        assert!(res.unwrap_err().to_string().contains("Pong timeout"));
        drop(kernel);
    }

    #[tokio::test]
    async fn bridge_emits_replay_gap_when_since_seq_evicted_from_ring_buffer() {
        let (_dir, kernel, handle, root, pc_keys, pc_cert, _sn_keys, _sn_cert) =
            make_bridge_test_fixture();
        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert.clone(),
            revocations: RevocationSet::new(),
        };

        let iphone_keys = DeviceKeypair::generate();
        let now_secs = chrono::Utc::now().timestamp();
        let mobile_cert = CertBundle::issue_by_admin(
            &pc_cert,
            &pc_keys.signing_key(),
            iphone_keys.node_id(),
            iphone_keys.enc_pubkey(),
            NodeRole::Mobile,
            NodePlatform::Ios,
            "iPhone",
            ScopeSet::from_scope(MeshScope::Read),
            now_secs,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();
        let cert_b64 = encode_cert_header(&mobile_cert).unwrap();

        let overflow_count =
            (crate::remote::event_bus::DEFAULT_EVENT_HISTORY_CAPACITY as u64) + 52;
        for i in 0..overflow_count {
            kernel
                .event_bus
                .publish("store:threads_updated", json!({ "idx": i }));
        }

        let (pc_stream, mut hk_stream) = tokio::io::duplex(64 * 1024);
        let timing = BridgeTimingConfig::default();
        let pc_keys_bg = pc_keys.clone();
        let weak_kernel = Arc::downgrade(&kernel);
        let session = tokio::spawn(async move {
            let _ =
                run_bridge_session(pc_stream, weak_kernel, &handle, &pc_keys_bg, &auth, timing)
                    .await;
        });

        let _hello: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::SubscribeEvents {
                subscription_id: "sub-gap".into(),
                caller_cert_b64: cert_b64,
                mobile_node_id: iphone_keys.node_id().to_hex(),
                since_seq: 1,
            },
        )
        .await
        .unwrap();

        let gap_env = match read_bridge_frame::<_, BridgeUplinkFrame>(&mut hk_stream)
            .await
            .unwrap()
            .unwrap()
        {
            BridgeUplinkFrame::MobileEvent { e2ee, .. } => e2ee,
            other => panic!("expected MobileEvent ReplayGap, got {other:?}"),
        };
        let plain = open_e2ee_envelope(
            &gap_env,
            &iphone_keys.x25519_secret(),
            &pc_keys.enc_pubkey(),
            E2eeDirection::ServerToClient,
            &root.mesh_id(),
            &pc_keys.node_id(),
            &iphone_keys.node_id(),
            chrono::Utc::now().timestamp_millis(),
        )
        .unwrap();
        let payload: MobileEventInnerPayload = serde_json::from_slice(&plain).unwrap();
        match payload {
            MobileEventInnerPayload::ReplayGap {
                oldest_available_seq,
                latest_seq,
            } => {
                assert!(oldest_available_seq > 1);
                assert_eq!(latest_seq, overflow_count);
            }
            other => panic!("expected ReplayGap, got {other:?}"),
        }

        drop(hk_stream);
        let _ = tokio::time::timeout(Duration::from_secs(2), session).await;
    }

    #[tokio::test]
    async fn mesh_runtime_mobile_enroll_ticket_delegates_to_mobile_pair_v2() {
        let (_dir, kernel, _handle, _root, _pc_keys, _pc_cert, _sn_keys, _sn_cert) =
            make_bridge_test_fixture();
        let res = kernel
            .mesh_runtime
            .create_live_enroll_ticket("mobile", None, 300)
            .await
            .expect("mobile ticket creation must succeed");
        assert_eq!(res.target_role, "mobile");
        assert!(
            res.ticket_uri.starts_with(MOBILE_PAIR_URI_PREFIX),
            "expected keel://mobile-pair?v=2&t=..., got {}",
            res.ticket_uri
        );
        let decoded = MobilePairTicketV2::from_uri(&res.ticket_uri).unwrap();
        assert_eq!(decoded.v, 2);
        assert_eq!(decoded.sas_code().unwrap(), res.sas_code);
        assert!(!decoded.scopes.contains(&"exec".to_string()));
        assert!(!decoded.scopes.contains(&"mesh_admin".to_string()));
    }

    #[tokio::test]
    async fn pair_request_rejects_revoked_node_without_burning_token_and_sanitizes_child_update() {
        let (_dir, kernel, handle, root, pc_keys, pc_cert, _sn_keys, _sn_cert) =
            make_bridge_test_fixture();

        // 1. Revoked mobile node MUST be rejected 403 NODE_REVOKED WITHOUT consuming the one-time token
        let token_bytes = csprng_bytes::<32>();
        let token_sha256 = sha256_bytes(&token_bytes);
        let now_secs = chrono::Utc::now().timestamp();
        handle.register_pair_token(
            PendingMobilePairToken {
                token_sha256,
                scopes: ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact]),
                expires_at: now_secs + 300,
                sas_code: compute_mobile_pair_sas(
                    root.mesh_id().as_bytes(),
                    pc_keys.node_id().as_bytes(),
                    &token_sha256,
                ),
            },
            now_secs,
        );

        let revoked_iphone = DeviceKeypair::generate();
        let good_iphone = DeviceKeypair::generate();
        let rev_bundle = keel_mesh::revocation::RevocationBundle::issue_by_root(
            &root,
            2,
            revoked_iphone.node_id(),
            now_secs + 3600,
            now_secs,
            keel_mesh::revocation::RevocationReason::LostOrStolen,
            false,
        )
        .unwrap();
        let mut revocations = RevocationSet::new();
        revocations
            .merge_bundles([rev_bundle], &root.mesh_id(), now_secs)
            .unwrap();
        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert.clone(),
            revocations,
        };

        let ts_ms = chrono::Utc::now().timestamp_millis();
        let make_pair_payload = |keys: &DeviceKeypair, name: &str| {
            let csr_sig = sign_mobile_pair_csr(
                &keys.signing_key(),
                root.mesh_id().as_bytes(),
                pc_keys.node_id().as_bytes(),
                &token_sha256,
                &keys.enc_pubkey(),
                ts_ms,
                name,
            );
            serde_json::to_value(MobilePairRequestV2 {
                v: 2,
                mesh_id: root.mesh_id().to_hex(),
                target_node_id: pc_keys.node_id().to_hex(),
                token: hex::encode(token_bytes),
                mobile_node_id: keys.node_id().to_hex(),
                mobile_x25519_pub: hex::encode(keys.enc_pubkey()),
                device_name: name.into(),
                platform: "ios".into(),
                requested_scopes: vec!["read".into(), "interact".into()],
                ts_ms,
                csr_sig,
            })
            .unwrap()
        };

        let (rev_status, rev_body) = handle_pair_request(
            &kernel,
            &handle,
            &pc_keys,
            &auth,
            "Workstation-Mac",
            make_pair_payload(&revoked_iphone, "Revoked iPhone"),
        )
        .await;
        assert_eq!(rev_status, 403, "revoked node must be rejected: {rev_body}");
        assert_eq!(rev_body["error"]["code"], ERR_NODE_REVOKED);

        // Legitimate device MUST still succeed with the same token (proving token was NOT burned)
        let (ok_status, ok_body) = handle_pair_request(
            &kernel,
            &handle,
            &pc_keys,
            &auth,
            "Workstation-Mac",
            make_pair_payload(&good_iphone, "Fresh iPhone"),
        )
        .await;
        assert_eq!(
            ok_status, 200,
            "legitimate device must still redeem unburned token: {ok_body}"
        );

        // 2. `orchestration:child_update` strips source diffs/PTY/worktreePath & respects MetadataOnly firewall
        let mut snap = EventRedactionSnapshot {
            redactor: Arc::new(HostPathRedactor::default()),
            firewalled_repos: HashSet::from(["repo-corp".to_string()]),
            thread_firewall: HashMap::from([
                ("parent-oss".to_string(), false),
                ("child-oss-1".to_string(), false),
                ("parent-fw".to_string(), true),
                ("child-fw-1".to_string(), true),
            ]),
            todo_firewall: HashMap::new(),
            missing_thread_ids: HashSet::new(),
            missing_todo_ids: HashSet::new(),
            refreshed_at: Instant::now(),
        };
        let child_ev = SeqEvent {
            seq: 10,
            timestamp: "2026-12-17T08:00:00Z".to_string(),
            event: "orchestration:child_update".to_string(),
            payload: json!({
                "parentThreadId": "parent-oss",
                "kind": "updated",
                "childThread": {
                    "id": "child-oss-1",
                    "slug": "Worker A",
                    "repo": "repo-oss",
                    "worktreePath": "/Users/alice/code/secret-wt",
                    "files": [{ "path": "src/lib.rs", "diff": "SECRET_SOURCE_CODE_DIFF" }],
                    "ptyLogs": ["SECRET_PTY_OUTPUT"],
                    "stream": [{ "text": "SECRET_STREAM" }],
                    "delegatedStatus": "running"
                }
            }),
        };
        let proj = sanitize_mobile_event_with_snapshot(
            &child_ev,
            Some(&snap),
            FirewallMobilePolicy::E2eeCommand,
        )
        .expect("whitelisted child_update must produce projected payload");
        let proj_str = serde_json::to_string(&proj).unwrap();
        assert!(!proj_str.contains("SECRET_SOURCE_CODE_DIFF"));
        assert!(!proj_str.contains("SECRET_PTY_OUTPUT"));
        assert!(!proj_str.contains("SECRET_STREAM"));
        assert!(!proj_str.contains("worktreePath"));
        assert_eq!(proj["childThread"]["delegatedStatus"], "running");

        // Firewalled child under MetadataOnly collapses to redacted summary
        let fw_ev = SeqEvent {
            seq: 11,
            timestamp: "2026-12-17T08:00:01Z".to_string(),
            event: "orchestration:child_update".to_string(),
            payload: json!({
                "parentThreadId": "parent-fw",
                "childThread": { "id": "child-fw-1", "repo": "repo-corp", "slug": "Secret Corp" }
            }),
        };
        let fw_redacted = sanitize_mobile_event_with_snapshot(
            &fw_ev,
            Some(&snap),
            FirewallMobilePolicy::MetadataOnly,
        )
        .unwrap();
        assert_eq!(fw_redacted["firewallRedacted"], true);
        assert!(fw_redacted.get("childThread").is_none());

        // Missing snapshot under MetadataOnly MUST fail closed
        snap.thread_firewall.clear();
        let fail_closed = sanitize_mobile_event_with_snapshot(
            &child_ev,
            None,
            FirewallMobilePolicy::MetadataOnly,
        )
        .unwrap();
        assert_eq!(fail_closed["firewallRedacted"], true);
    }

    /// P0-1: Real Tauri desktop bootstrap invokes `KernelServices::open_in_dir` synchronously outside
    /// any Tokio runtime. `WorkstationBridgeClient::spawn_attached` must fall back to
    /// `tauri::async_runtime::spawn` so `lookup_bridge_handle` stays alive while `kernel` is held
    /// and cleans up cleanly once `kernel` is dropped.
    #[test]
    fn sync_desktop_bootstrap_keeps_bridge_handle_alive_and_cleans_up_on_drop() {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test must run outside any Tokio runtime to simulate `lib.rs` desktop startup"
        );
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let logs = Arc::new(LogRingBuffer::default_capacity());
        let kernel = KernelServices::open_in_dir(data_dir.clone(), logs, None).unwrap();

        let attached = lookup_bridge_handle(&data_dir);
        assert!(
            attached.is_some(),
            "bridge handle must remain alive via tauri::async_runtime supervisor while kernel is live"
        );
        drop(attached);
        drop(kernel);

        // Wait briefly for supervisor weak-upgrade loop to observe drop and unregister
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if lookup_bridge_handle(&data_dir).is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            lookup_bridge_handle(&data_dir).is_none(),
            "bridge handle must be released once kernel is dropped"
        );
    }

    /// P1-3: Mobile devices revoked while bridge is offline are immediately synced as
    /// `RevokeMobileNode` frames upon reconnect right after `Hello`.
    #[tokio::test]
    async fn offline_revoked_mobile_node_is_flushed_immediately_on_bridge_reconnect() {
        let (dir, kernel, handle, root, pc_keys, pc_cert, _sn_keys, _sn_cert) =
            make_bridge_test_fixture();
        let revoked_mobile = DeviceKeypair::generate();
        let revoked_hex = revoked_mobile.node_id().to_hex();
        let now_secs = chrono::Utc::now().timestamp();

        kernel
            .store
            .upsert_live_mesh_peer(
                &root.mesh_id().to_hex(),
                &revoked_hex,
                "mobile",
                "ios",
                "Stolen iPhone",
                &["read".to_string()],
                "ios",
                "arm64",
                false,
                "wan_direct",
                None,
                &[],
                &[],
                now_secs - 100,
                now_secs + 86_400,
                1,
            )
            .unwrap();
        {
            let conn = open_db_with_busy_timeout(dir.path()).unwrap();
            conn.execute(
                "UPDATE mesh_node_certs SET is_revoked = 1 WHERE node_id = ?1",
                params![revoked_hex],
            )
            .unwrap();
        }

        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert,
            revocations: RevocationSet::new(),
        };
        let (pc_stream, mut hk_stream) = tokio::io::duplex(32 * 1024);
        let weak_kernel = Arc::downgrade(&kernel);
        let handle_bg = handle.clone();
        let pc_keys_bg = pc_keys.clone();
        let session = tokio::spawn(async move {
            let _ = run_bridge_session(
                pc_stream,
                weak_kernel,
                &handle_bg,
                &pc_keys_bg,
                &auth,
                BridgeTimingConfig::default(),
            )
            .await;
        });

        let hello: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
        assert!(matches!(hello, BridgeUplinkFrame::Hello { .. }));

        let revoke_frame: BridgeUplinkFrame =
            read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();
        assert!(matches!(
            revoke_frame,
            BridgeUplinkFrame::RevokeMobileNode { ref mobile_node_id }
                if mobile_node_id == &revoked_hex
        ));

        drop(hk_stream);
        let _ = tokio::time::timeout(Duration::from_secs(2), session).await;
    }

    /// P1-2 & P1-1: Immediate Subscribe -> Unsubscribe cancel race must NEVER spawn a zombie
    /// streaming task, and deleted/missing todo IDs populate negative cache while staying fail-closed.
    #[tokio::test]
    async fn subscribe_unsubscribe_cancel_race_prevents_zombie_and_deleted_id_negative_caches() {
        let (_dir, kernel, handle, root, pc_keys, pc_cert, _sn_keys, _sn_cert) =
            make_bridge_test_fixture();

        // P1-1: Deleted/nonexistent todoId gets negative-cached after single refresh while still failing closed
        let deleted_ev = SeqEvent {
            seq: 1,
            timestamp: "2026-12-17T08:00:00Z".into(),
            event: "todo:deleted".into(),
            payload: json!({ "todoId": "todo-already-deleted-999" }),
        };
        let snap1 = handle
            .get_or_refresh_redaction_snapshot_for_event(&kernel, Some(&deleted_ev))
            .await
            .expect("snapshot must refresh");
        assert!(snap1.missing_todo_ids.contains("todo-already-deleted-999"));
        assert!(snap1.covers_ids(&extract_event_ids(&deleted_ev.payload)));
        let snap2 = handle
            .get_or_refresh_redaction_snapshot_for_event(&kernel, Some(&deleted_ev))
            .await
            .expect("second lookup must hit cache without re-scanning");
        assert_eq!(snap1.refreshed_at, snap2.refreshed_at);
        let sanitized = sanitize_mobile_event_with_snapshot(
            &deleted_ev,
            Some(&snap2),
            FirewallMobilePolicy::MetadataOnly,
        )
        .unwrap();
        assert_eq!(sanitized["firewallRedacted"], true);

        // P1-2: Back-to-back SubscribeEvents + UnsubscribeEvents cancels pending async auth
        let iphone_keys = DeviceKeypair::generate();
        let now_secs = chrono::Utc::now().timestamp();
        let mobile_cert = CertBundle::issue_by_admin(
            &pc_cert,
            &pc_keys.signing_key(),
            iphone_keys.node_id(),
            iphone_keys.enc_pubkey(),
            NodeRole::Mobile,
            NodePlatform::Ios,
            "iPhone",
            ScopeSet::from_scope(MeshScope::Read),
            now_secs,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();
        let cert_b64 = encode_cert_header(&mobile_cert).unwrap();

        let auth = SshAuthContext {
            mesh_id: root.mesh_id(),
            self_bundle: pc_cert,
            revocations: RevocationSet::new(),
        };
        let (pc_stream, mut hk_stream) = tokio::io::duplex(64 * 1024);
        let weak_kernel = Arc::downgrade(&kernel);
        let handle_bg = handle.clone();
        let pc_keys_bg = pc_keys.clone();
        let session = tokio::spawn(async move {
            let _ = run_bridge_session(
                pc_stream,
                weak_kernel,
                &handle_bg,
                &pc_keys_bg,
                &auth,
                BridgeTimingConfig::default(),
            )
            .await;
        });

        let _hello: BridgeUplinkFrame = read_bridge_frame(&mut hk_stream).await.unwrap().unwrap();

        // Send SubscribeEvents immediately followed by UnsubscribeEvents BEFORE auth completes
        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::SubscribeEvents {
                subscription_id: "sub-cancelled".into(),
                caller_cert_b64: cert_b64,
                mobile_node_id: iphone_keys.node_id().to_hex(),
                since_seq: 0,
            },
        )
        .await
        .unwrap();
        write_bridge_frame(
            &mut hk_stream,
            &BridgeDownlinkFrame::UnsubscribeEvents {
                subscription_id: "sub-cancelled".into(),
                mobile_node_id: iphone_keys.node_id().to_hex(),
            },
        )
        .await
        .unwrap();

        // Give async auth task time to complete & be discarded, then emit an event
        tokio::time::sleep(Duration::from_millis(120)).await;
        kernel
            .event_bus
            .publish("todo:updated", json!({ "todoId": "t-after-unsub" }));

        let unexpected = tokio::time::timeout(
            Duration::from_millis(200),
            read_bridge_frame::<_, BridgeUplinkFrame>(&mut hk_stream),
        )
        .await;
        assert!(
            unexpected.is_err(),
            "cancelled subscription must NOT leak MobileEvent frames, got {unexpected:?}"
        );

        drop(hk_stream);
        let _ = tokio::time::timeout(Duration::from_secs(2), session).await;
    }
}

//! Public mobile HTTPS/WSS gateway (`/api/mobile/v1/*`) hosted on `:8791`.
//!
//! Security & architecture guarantees:
//! - Outer authentication reuses `keel-mesh` `CertBundle` + `Ed25519-SHA256` request signing
//!   (with `blake3` fallback compatibility) + `±60s` clock skew guard + `HttpNonceReplayCache`
//!   (strictly verified BEFORE recording nonces so unauthenticated traffic never pollutes cache).
//! - Hard `NodeRole::Mobile` privilege ceiling: rejects non-Mobile certificates and any certificate
//!   carrying `Exec`, `MeshAdmin`, or `DesktopControl`.
//! - Inner E2EE (`X25519 + ANSI X9.63 SHA-256 KDF + ChaCha20-Poly1305`):
//!   - Traffic routed to a desktop workstation (`routeNodeId != superNodeId`) is blindly relayed
//!     over [`WorkstationBridgeHub`] with ZERO plaintext inspection or SQLite persistence.
//!   - Traffic routed to the SuperNode itself (`routeNodeId == superNodeId`) is decrypted locally
//!     to serve 7x24 hosted bots (e.g. `@ops-hk`) even while the workstation is offline, enforcing
//!     the exact same Default-Deny 16-branch mobile RPC whitelist.

use crate::acp_runtime::{AcpEngineId, RemoteAcpPromptRequest};
use crate::hub_store::SharedBotSpec;
use crate::super_node::SuperNodeRuntime;
use crate::workstation_bridge_hub::{
    BridgeForwardError, MobileE2eeEnvelope, MobileErrorBody, MobileKickReason,
    MobileWsDownlinkFrame, WorkstationBridgeHub,
};
use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, OriginalUri, State};
use axum::http::{Extensions, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use chrono::Utc;
use ed25519_dalek::{Signature, Signer};
use futures_util::{SinkExt, StreamExt};
use keel_mesh::cert::CertBundle;
use keel_mesh::error::MeshError;
use keel_mesh::http_sig::{
    compute_http_request_digest, decode_cert_header, HttpNonceReplayCache, HEADER_MESH_CERT,
    HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS, HEADER_SERVER_SIG,
    HTTP_SIG_MAX_CLOCK_SKEW_MS, MAX_SIG_HEADER_B64_BYTES,
};
use keel_mesh::identity::{csprng_bytes, DeviceKeypair, MeshId, NodeId};
use keel_mesh::rpc::{ExecOutputChannel, RpcStreamSender};
use keel_mesh::scope::{MeshScope, NodeRole};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::MissedTickBehavior;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

/// Hard request body cap for authenticated `/api/mobile/v1/*` routes (`8 MiB`, independent of `:8791`'s 2 MiB limit).
pub const MAX_MOBILE_HTTP_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Tight request body cap for unauthenticated `POST /api/mobile/v1/pair` (`16 KiB`).
pub const MAX_MOBILE_PAIR_BODY_BYTES: usize = 16 * 1024;

/// Optional header negotiating SHA-256 request digest (defaults to `blake3` when omitted).
pub const HEADER_MESH_HASH: &str = "x-keel-mesh-hash";

/// Server identity header attached to authenticated mobile gateway responses.
pub const HEADER_SERVER_NODE: &str = "x-keel-server-node";

/// Request digest domain separator for `x-keel-mesh-hash: sha256` (28 bytes, Spec §2.3.2).
pub const MOBILE_HTTP_SIG_REQ_SHA256_DOMAIN: &[u8] = b"keel-mesh-http-req-sha256-v1";

/// Response digest domain separator for mobile gateway responses (29 bytes, Spec §2.3.2).
pub const MOBILE_HTTP_SIG_RESP_SHA256_DOMAIN: &[u8] = b"keel-mesh-http-resp-sha256-v1";

/// Pairing CSR domain separator (24 bytes, Spec §2.2.3).
pub const MOBILE_PAIR_CSR_V2_DOMAIN: &[u8] = b"keel-mobile-pair-csr-v2\0";

/// 6-digit SAS derivation domain separator (Spec §2.2.1).
pub const MOBILE_SAS_V2_DOMAIN: &[u8] = b"keel-mobile-sas-v2\0";

/// Direction-bound E2EE X9.63 shared_info prefix (20 bytes, Spec §2.4).
pub const MOBILE_E2EE_V2_PREFIX: &[u8] = b"keel-mobile-e2ee-v2:";
pub const MOBILE_E2EE_DIR_C2S: &[u8; 3] = b"c2s";
pub const MOBILE_E2EE_DIR_S2C: &[u8; 3] = b"s2c";

/// Allowed clock skew on inner `MobileE2eeEnvelope.tsMs` (`±120s`, Spec §2.4).
pub const MOBILE_E2EE_MAX_CLOCK_SKEW_MS: i64 = 120_000;

/// Per-source-IP pairing rate limit (`10 req / 60s`, Spec §2.2.3).
pub const PAIR_RATE_LIMIT_MAX_REQUESTS: usize = 10;
pub const PAIR_RATE_LIMIT_WINDOW_MS: i64 = 60_000;
const PAIR_RATE_LIMIT_MAX_BUCKETS: usize = 4096;

/// Default WebSocket keepalive interval (`20s`, Spec §2.6).
pub const DEFAULT_WS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(20);

/// Bounded per-frame write timeout on mobile WebSockets (prevents stalled TCP buffers from blocking kicks).
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Short timeout when emitting a close frame during forced kick teardown.
const WS_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// Single shared background revocation watcher interval across all active mobile WebSockets.
const SHARED_REVOCATION_WATCH_INTERVAL: Duration = Duration::from_millis(250);

/// Ring buffer capacity for SuperNode local bot mobile event replay (`2048`, matching desktop `SeqEventBus`).
pub const SUPERNODE_EVENT_RING_CAPACITY: usize = 2048;

const MAX_SUPERNODE_THREAD_ITEMS: usize = 200;
const MAX_SUPERNODE_TRACKED_THREADS: usize = 128;
const MAX_IDEMPOTENCY_ENTRIES: usize = 512;
const MAX_LIVE_TURN_TEXT_BYTES: usize = 1024 * 1024;
const MAX_LIVE_TURN_RECENT_TOOLS: usize = 32;

// ============================================================================
// Cryptographic Primitives (Byte-for-byte aligned with Spec §2.2 - §2.4)
// ============================================================================

/// Computes the 32-byte SHA-256 request digest signed by iOS `CryptoKit` (Spec §2.3.2).
pub fn compute_mobile_http_request_digest_sha256(
    mesh_id: &MeshId,
    super_node_id: &NodeId,
    ts_ms: i64,
    nonce: &[u8; 16],
    method_ascii_upper: &str,
    path_and_query: &str,
    body: &[u8],
) -> [u8; 32] {
    let body_sha256 = Sha256::digest(body);
    let mut hasher = Sha256::new();
    hasher.update(MOBILE_HTTP_SIG_REQ_SHA256_DOMAIN);
    hasher.update(mesh_id.as_bytes());
    hasher.update(super_node_id.as_bytes());
    hasher.update(ts_ms.to_be_bytes());
    hasher.update(nonce);
    hasher.update(method_ascii_upper.as_bytes());
    hasher.update(b"\n");
    hasher.update(path_and_query.as_bytes());
    hasher.update(b"\n");
    hasher.update(body_sha256);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Computes the 32-byte SHA-256 response digest signed by SuperNode (Spec §2.3.2).
pub fn compute_mobile_http_response_digest_sha256(
    mesh_id: &MeshId,
    super_node_id: &NodeId,
    nonce: &[u8; 16],
    http_status: u16,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(MOBILE_HTTP_SIG_RESP_SHA256_DOMAIN);
    hasher.update(mesh_id.as_bytes());
    hasher.update(super_node_id.as_bytes());
    hasher.update(nonce);
    hasher.update(http_status.to_be_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Builds the exact pairing CSR signing message bytes (Spec §2.2.3).
pub fn compute_mobile_pair_csr_message(
    mesh_id: &MeshId,
    target_node_id: &NodeId,
    token_sha256: &[u8; 32],
    mobile_x25519_pub: &[u8; 32],
    ts_ms: i64,
    device_name: &str,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        MOBILE_PAIR_CSR_V2_DOMAIN.len() + 32 + 32 + 32 + 32 + 8 + device_name.len(),
    );
    out.extend_from_slice(MOBILE_PAIR_CSR_V2_DOMAIN);
    out.extend_from_slice(mesh_id.as_bytes());
    out.extend_from_slice(target_node_id.as_bytes());
    out.extend_from_slice(token_sha256);
    out.extend_from_slice(mobile_x25519_pub);
    out.extend_from_slice(&ts_ms.to_be_bytes());
    out.extend_from_slice(device_name.as_bytes());
    out
}

/// Computes the deterministic 6-digit SAS verification code (Spec §2.2.1).
pub fn compute_mobile_sas_code(
    mesh_id: &MeshId,
    workstation_node_id: &NodeId,
    token_sha256: &[u8; 32],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(MOBILE_SAS_V2_DOMAIN);
    hasher.update(mesh_id.as_bytes());
    hasher.update(workstation_node_id.as_bytes());
    hasher.update(token_sha256);
    let digest = hasher.finalize();
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{num:06}")
}

/// Derives the 32-byte ChaCha20-Poly1305 session key via `X25519 + ANSI X9.63 SHA-256 KDF` (Spec §2.4).
pub fn derive_mobile_e2ee_key(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir_ascii: &[u8; 3],
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
) -> Result<Zeroizing<[u8; 32]>, String> {
    let peer_pub = X25519PublicKey::from(*peer_x25519_pub);
    let shared = my_x25519_secret.diffie_hellman(&peer_pub);
    let shared_bytes = Zeroizing::new(*shared.as_bytes());
    if !shared.was_contributory() || bool::from(shared_bytes.ct_eq(&[0u8; 32])) {
        return Err("rejected low-order / non-contributory X25519 public key".to_string());
    }

    let mut shared_info = [0u8; 120];
    shared_info[0..20].copy_from_slice(MOBILE_E2EE_V2_PREFIX);
    shared_info[20..23].copy_from_slice(dir_ascii);
    shared_info[23] = b':';
    shared_info[24..56].copy_from_slice(mesh_id.as_bytes());
    shared_info[56..88].copy_from_slice(sender_node_id.as_bytes());
    shared_info[88..120].copy_from_slice(recipient_node_id.as_bytes());

    let mut hasher = Sha256::new();
    hasher.update(&*shared_bytes);
    hasher.update(1u32.to_be_bytes());
    hasher.update(shared_info);
    let digest = hasher.finalize();

    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&digest);
    Ok(key)
}

/// Seals a plaintext payload using a pre-derived `ChaCha20Poly1305` cipher (avoids repeated ECDH on streams).
fn seal_mobile_e2ee_with_cipher(
    cipher: &ChaCha20Poly1305,
    mesh_id_hex: &str,
    sender_hex: &str,
    recipient_hex: &str,
    ts_ms: i64,
    nonce_bytes: [u8; 12],
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope, String> {
    let aad = format!("v2:{mesh_id_hex}:{sender_hex}:{recipient_hex}:{ts_ms}");
    let ciphertext_and_tag = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "ChaCha20-Poly1305 encryption failed".to_string())?;

    Ok(MobileE2eeEnvelope {
        v: 2,
        sender_node_id: sender_hex.to_string(),
        recipient_node_id: recipient_hex.to_string(),
        ts_ms,
        nonce: hex::encode(nonce_bytes),
        ciphertext_b64: URL_SAFE_NO_PAD.encode(ciphertext_and_tag),
    })
}

/// Seals a plaintext payload into a [`MobileE2eeEnvelope`] using a fresh CSPRNG 12-byte nonce.
#[allow(clippy::too_many_arguments)]
pub fn seal_mobile_e2ee_envelope(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir_ascii: &[u8; 3],
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope, String> {
    let nonce = csprng_bytes::<12>();
    seal_mobile_e2ee_envelope_with_nonce(
        my_x25519_secret,
        peer_x25519_pub,
        dir_ascii,
        mesh_id,
        sender_node_id,
        recipient_node_id,
        ts_ms,
        nonce,
        plaintext,
    )
}

/// Deterministic E2EE sealing helper allowing explicit 12-byte nonce injection for test vectors.
#[allow(clippy::too_many_arguments)]
pub fn seal_mobile_e2ee_envelope_with_nonce(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir_ascii: &[u8; 3],
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
    nonce_bytes: [u8; 12],
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope, String> {
    let key = derive_mobile_e2ee_key(
        my_x25519_secret,
        peer_x25519_pub,
        dir_ascii,
        mesh_id,
        sender_node_id,
        recipient_node_id,
    )?;
    let cipher = ChaCha20Poly1305::new_from_slice(&*key)
        .map_err(|_| "invalid ChaCha20-Poly1305 key length".to_string())?;
    seal_mobile_e2ee_with_cipher(
        &cipher,
        &mesh_id.to_hex(),
        &sender_node_id.to_hex(),
        &recipient_node_id.to_hex(),
        ts_ms,
        nonce_bytes,
        plaintext,
    )
}

/// Opens and authenticates an inbound [`MobileE2eeEnvelope`] (Spec §2.4).
#[allow(clippy::too_many_arguments)]
pub fn open_mobile_e2ee_envelope(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir_ascii: &[u8; 3],
    mesh_id: &MeshId,
    expected_sender: &NodeId,
    expected_recipient: &NodeId,
    now_ms: i64,
    envelope: &MobileE2eeEnvelope,
) -> Result<Vec<u8>, String> {
    if envelope.v != 2 {
        return Err(format!("unsupported E2EE envelope version {}", envelope.v));
    }
    if now_ms.saturating_sub(envelope.ts_ms).abs() > MOBILE_E2EE_MAX_CLOCK_SKEW_MS {
        return Err("E2EE envelope timestamp outside allowed ±120s window".to_string());
    }
    let sender_hex = expected_sender.to_hex();
    let recipient_hex = expected_recipient.to_hex();
    if !envelope.sender_node_id.trim().eq_ignore_ascii_case(&sender_hex) {
        return Err("E2EE senderNodeId mismatch".to_string());
    }
    if !envelope
        .recipient_node_id
        .trim()
        .eq_ignore_ascii_case(&recipient_hex)
    {
        return Err("E2EE recipientNodeId mismatch".to_string());
    }
    let nonce_vec =
        hex::decode(envelope.nonce.trim()).map_err(|_| "invalid E2EE nonce hex".to_string())?;
    let nonce_bytes: [u8; 12] = nonce_vec
        .try_into()
        .map_err(|_| "E2EE nonce must be 12 bytes (24 hex chars)".to_string())?;
    let ciphertext_and_tag = URL_SAFE_NO_PAD
        .decode(envelope.ciphertext_b64.trim())
        .map_err(|_| "invalid E2EE ciphertextB64".to_string())?;
    if ciphertext_and_tag.len() < 16 {
        return Err("E2EE ciphertext shorter than 16-byte Poly1305 tag".to_string());
    }

    let key = derive_mobile_e2ee_key(
        my_x25519_secret,
        peer_x25519_pub,
        dir_ascii,
        mesh_id,
        expected_sender,
        expected_recipient,
    )?;
    let cipher = ChaCha20Poly1305::new_from_slice(&*key)
        .map_err(|_| "invalid ChaCha20-Poly1305 key length".to_string())?;
    let aad = format!(
        "v2:{}:{}:{}:{}",
        mesh_id.to_hex(),
        sender_hex,
        recipient_hex,
        envelope.ts_ms
    );
    cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ciphertext_and_tag,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "E2EE ChaCha20-Poly1305 authentication failed".to_string())
}

// ============================================================================
// Inner RPC, Event & Typed HTTP Response DTOs (Spec §2.6, §3.2, §3.3)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileRpcInnerRequest {
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileRpcInnerResponse {
    pub id: String,
    pub ok: bool,
    pub latest_seq: u64,
    pub result: Value,
    pub error: Option<MobileErrorBody>,
}

/// Strongly-typed HTTP response for `POST /api/mobile/v1/rpc` (avoids intermediate `serde_json::Value` copy).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MobileRpcHttpResponse {
    ok: bool,
    route_node_id: String,
    e2ee: Option<MobileE2eeEnvelope>,
    error: Option<MobileErrorBody>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MobileEventInnerPayload {
    #[serde(rename_all = "camelCase")]
    Event {
        seq: u64,
        timestamp: String,
        event: String,
        payload: Value,
    },
    #[serde(rename_all = "camelCase")]
    ReplayGap {
        oldest_available_seq: u64,
        latest_seq: u64,
    },
}

/// Matches `src-tauri/src/types.rs:3325` (`AcpLiveTurnToolEvent`) field-for-field.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileAcpLiveTurnToolEvent {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub text: String,
    pub time: String,
}

/// Matches `src-tauri/src/types.rs:3336` (`AcpLiveTurnSnapshot`) field-for-field (Spec §3.3.4).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct MobileAcpLiveTurnSnapshot {
    thread_id: String,
    session_id: String,
    engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    started_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttft_ms: Option<u64>,
    phase: String,
    text: String,
    thought: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_tool_name: Option<String>,
    total_tool_calls: usize,
    recent_tool_events: Vec<MobileAcpLiveTurnToolEvent>,
    plan_entries: Vec<Value>,
}

/// Exact 16-branch Default-Deny mobile RPC whitelist and required `MeshScope` (Spec §3.3).
pub fn required_mobile_rpc_scope(method: &str) -> Option<MeshScope> {
    match method {
        "list_workspace_threads"
        | "list_bots"
        | "load_thread_stream"
        | "get_live_turn_snapshot"
        | "list_bot_todos"
        | "get_bot_todo"
        | "list_subagents"
        | "mesh_status" => Some(MeshScope::Read),

        "create_workspace_thread"
        | "upload_attachment"
        | "enqueue_thread_prompt"
        | "cancel_thread_turn"
        | "create_bot_todo"
        | "steer_subagent"
        | "cancel_subagent" => Some(MeshScope::Interact),

        "submit_todo_decision" => Some(MeshScope::Approve),

        _ => None,
    }
}

// ============================================================================
// Per-IP Sliding Window Rate Limiter (`POST /api/mobile/v1/pair`)
// ============================================================================

struct IpRateLimiter {
    max_requests: usize,
    window_ms: i64,
    buckets: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl IpRateLimiter {
    fn new(max_requests: usize, window_ms: i64) -> Self {
        Self {
            max_requests: max_requests.max(1),
            window_ms: window_ms.max(1_000),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn check_and_record(&self, key: &str, now_ms: i64) -> bool {
        let Ok(mut map) = self.buckets.lock() else {
            return false;
        };
        let cutoff = now_ms.saturating_sub(self.window_ms);

        if map.len() >= PAIR_RATE_LIMIT_MAX_BUCKETS && !map.contains_key(key) {
            map.retain(|_, q| {
                while q.front().is_some_and(|&ts| ts <= cutoff) {
                    q.pop_front();
                }
                !q.is_empty()
            });
            if map.len() >= PAIR_RATE_LIMIT_MAX_BUCKETS {
                if let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied().unwrap_or(0))
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest_key);
                }
            }
        }

        let entry = map.entry(key.to_string()).or_default();
        while entry.front().is_some_and(|&ts| ts <= cutoff) {
            entry.pop_front();
        }
        if entry.len() >= self.max_requests {
            return false;
        }
        entry.push_back(now_ms);
        true
    }
}

// ============================================================================
// SuperNode Local Hosted Bot Event Bus & Thread History (for offline PC direct path)
// ============================================================================

#[derive(Debug, Clone)]
pub struct SuperNodeSeqEvent {
    pub seq: u64,
    pub timestamp: String,
    pub event: String,
    pub payload: Value,
}

pub enum SuperNodeReplayPlan {
    ReplayGap {
        oldest_available_seq: u64,
        latest_seq: u64,
        live_rx: broadcast::Receiver<SuperNodeSeqEvent>,
    },
    Events {
        events: Vec<SuperNodeSeqEvent>,
        live_rx: broadcast::Receiver<SuperNodeSeqEvent>,
    },
}

/// Bounded 2048-entry event ring buffer + strictly-ordered broadcast channel for SuperNode hosted bots.
pub struct SuperNodeMobileEventBus {
    capacity: usize,
    next_seq: AtomicU64,
    ring: RwLock<VecDeque<SuperNodeSeqEvent>>,
    tx: broadcast::Sender<SuperNodeSeqEvent>,
}

impl Default for SuperNodeMobileEventBus {
    fn default() -> Self {
        Self::new(SUPERNODE_EVENT_RING_CAPACITY)
    }
}

impl SuperNodeMobileEventBus {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(8);
        let (tx, _) = broadcast::channel(cap.min(512));
        Self {
            capacity: cap,
            next_seq: AtomicU64::new(0),
            ring: RwLock::new(VecDeque::with_capacity(cap.min(256))),
            tx,
        }
    }

    pub fn latest_seq(&self) -> u64 {
        self.next_seq.load(Ordering::Acquire)
    }

    pub fn oldest_available_seq(&self) -> u64 {
        self.ring
            .read()
            .ok()
            .and_then(|g| g.front().map(|e| e.seq))
            .unwrap_or(0)
    }

    /// Publishes an event under the ring write lock so broadcast order strictly matches monotonic `seq`.
    pub fn publish(&self, event: impl Into<String>, payload: Value) -> u64 {
        let timestamp = Utc::now().to_rfc3339();
        let event_name = event.into();
        let Ok(mut guard) = self.ring.write() else {
            return self.latest_seq();
        };
        let seq = self.next_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let item = SuperNodeSeqEvent {
            seq,
            timestamp,
            event: event_name,
            payload,
        };
        if guard.len() >= self.capacity {
            guard.pop_front();
        }
        guard.push_back(item.clone());
        // `broadcast::Sender::send` is non-blocking O(1) memory push; keeping it inside the write
        // lock prevents out-of-order seq delivery under concurrent publishers.
        let _ = self.tx.send(item);
        seq
    }

    pub fn subscribe_from(&self, since_seq: u64) -> SuperNodeReplayPlan {
        let guard = match self.ring.read() {
            Ok(g) => g,
            Err(_) => {
                return SuperNodeReplayPlan::Events {
                    events: Vec::new(),
                    live_rx: self.tx.subscribe(),
                };
            }
        };
        // Subscribe BEFORE releasing read lock so zero events fall between snapshot and live stream.
        let live_rx = self.tx.subscribe();
        let latest_seq = self.next_seq.load(Ordering::Acquire);
        let oldest_available = guard.front().map(|e| e.seq).unwrap_or(0);

        // Emit ReplayGap when:
        // 1. Client persisted `since_seq` exceeds `latest_seq` (e.g. SuperNode restarted and seq reset), OR
        // 2. Ring buffer has overflowed (`oldest_available > 1`) and `since_seq + 1 < oldest_available`.
        if since_seq > latest_seq
            || (oldest_available > 1 && since_seq.saturating_add(1) < oldest_available)
        {
            return SuperNodeReplayPlan::ReplayGap {
                oldest_available_seq: oldest_available,
                latest_seq,
                live_rx,
            };
        }

        let events = guard
            .iter()
            .filter(|e| e.seq > since_seq)
            .cloned()
            .collect();
        SuperNodeReplayPlan::Events { events, live_rx }
    }
}

#[derive(Debug, Clone)]
struct StoredLocalStreamItem {
    seq: u64,
    item: Value,
}

#[derive(Debug, Clone)]
struct LocalLiveTurnState {
    turn_id: String,
    thread_id: String,
    engine: String,
    author: String,
    started_at_ms: i64,
    ttft_ms: Option<u64>,
    phase: String,
    text: String,
    thought: String,
    active_tool_name: Option<String>,
    total_tool_calls: usize,
    recent_tool_events: VecDeque<MobileAcpLiveTurnToolEvent>,
}

impl LocalLiveTurnState {
    fn to_snapshot(&self) -> MobileAcpLiveTurnSnapshot {
        MobileAcpLiveTurnSnapshot {
            thread_id: self.thread_id.clone(),
            session_id: self.turn_id.clone(),
            engine: self.engine.clone(),
            author: Some(self.author.clone()),
            started_at_ms: self.started_at_ms,
            ttft_ms: self.ttft_ms,
            phase: self.phase.clone(),
            text: self.text.clone(),
            thought: self.thought.clone(),
            focus_text: None,
            active_tool_name: self.active_tool_name.clone(),
            total_tool_calls: self.total_tool_calls,
            recent_tool_events: self.recent_tool_events.iter().cloned().collect(),
            plan_entries: Vec::new(),
        }
    }
}

#[derive(Default)]
struct SuperNodeLocalChatState {
    next_item_seq: u64,
    threads: HashMap<String, VecDeque<StoredLocalStreamItem>>,
    live_turns: HashMap<String, LocalLiveTurnState>,
    idempotency_order: VecDeque<String>,
    idempotency_results: HashMap<String, Value>,
}

// ============================================================================
// MobileGatewayState & Router Construction
// ============================================================================

/// Shared state mounted on `:8791` under `/api/mobile/v1/*`.
pub struct MobileGatewayState {
    pub runtime: Arc<SuperNodeRuntime>,
    pub device_keys: DeviceKeypair,
    pub bridge_hub: Arc<WorkstationBridgeHub>,
    pub public_url: String,
    pub started_at: Instant,
    pub replay_cache: Arc<HttpNonceReplayCache>,
    pub event_bus: Arc<SuperNodeMobileEventBus>,
    pair_rate_limiter: IpRateLimiter,
    local_chat: Mutex<SuperNodeLocalChatState>,
    ws_keepalive_interval: Duration,
    revocation_watcher_started: AtomicBool,
}

impl std::fmt::Debug for MobileGatewayState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobileGatewayState")
            .field("public_url", &self.public_url)
            .field("node_id", &self.device_keys.node_id().short_id())
            .finish()
    }
}

impl MobileGatewayState {
    pub fn new(
        runtime: Arc<SuperNodeRuntime>,
        device_keys: DeviceKeypair,
        bridge_hub: Arc<WorkstationBridgeHub>,
        public_url: impl Into<String>,
    ) -> Self {
        Self {
            runtime,
            device_keys,
            bridge_hub,
            public_url: public_url.into().trim_end_matches('/').to_string(),
            started_at: Instant::now(),
            replay_cache: Arc::new(HttpNonceReplayCache::default()),
            event_bus: Arc::new(SuperNodeMobileEventBus::default()),
            pair_rate_limiter: IpRateLimiter::new(
                PAIR_RATE_LIMIT_MAX_REQUESTS,
                PAIR_RATE_LIMIT_WINDOW_MS,
            ),
            local_chat: Mutex::new(SuperNodeLocalChatState::default()),
            ws_keepalive_interval: DEFAULT_WS_KEEPALIVE_INTERVAL,
            revocation_watcher_started: AtomicBool::new(false),
        }
    }

    pub fn with_ws_keepalive_interval(mut self, interval: Duration) -> Self {
        self.ws_keepalive_interval = interval.max(Duration::from_millis(50));
        self
    }

    pub fn with_event_bus(mut self, event_bus: Arc<SuperNodeMobileEventBus>) -> Self {
        self.event_bus = event_bus;
        self
    }

    pub fn mesh_id(&self) -> MeshId {
        self.runtime.mesh_node().mesh_id()
    }

    pub fn super_node_id(&self) -> NodeId {
        self.runtime.mesh_node().node_id()
    }

    /// Spawns a single shared background revocation watcher (at most one per gateway instance)
    /// that polls `RevocationSet` at most once every 250ms ONLY when mobile WebSockets are active.
    fn ensure_revocation_watcher_started(&self) {
        if self
            .revocation_watcher_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let weak_runtime = Arc::downgrade(&self.runtime);
        let weak_hub = Arc::downgrade(&self.bridge_hub);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SHARED_REVOCATION_WATCH_INTERVAL);
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tick.tick().await;
                let (Some(runtime), Some(hub)) = (weak_runtime.upgrade(), weak_hub.upgrade())
                else {
                    break;
                };
                if !hub.has_active_mobile_subs() {
                    continue;
                }
                let revocations = runtime.mesh_node().revocations_snapshot();
                let _ = hub.kick_revoked_subscribers(&revocations);
            }
        });
    }

    fn sign_response_headers(&self, nonce: &[u8; 16], status: StatusCode) -> (String, String) {
        let super_node_id = self.super_node_id();
        let digest = compute_mobile_http_response_digest_sha256(
            &self.mesh_id(),
            &super_node_id,
            nonce,
            status.as_u16(),
        );
        let sig = self.device_keys.signing_key().sign(&digest);
        (
            super_node_id.to_hex(),
            URL_SAFE_NO_PAD.encode(sig.to_bytes()),
        )
    }

    fn attach_signed_headers(&self, resp: &mut Response, nonce: &[u8; 16], status: StatusCode) {
        let (node_hex, sig_b64) = self.sign_response_headers(nonce, status);
        if let (Ok(node_val), Ok(sig_val)) = (
            HeaderValue::from_str(&node_hex),
            HeaderValue::from_str(&sig_b64),
        ) {
            resp.headers_mut()
                .insert(HeaderName::from_static(HEADER_SERVER_NODE), node_val);
            resp.headers_mut()
                .insert(HeaderName::from_static(HEADER_SERVER_SIG), sig_val);
        }
    }

    fn typed_json_response<T: Serialize>(
        &self,
        status: StatusCode,
        payload: &T,
        nonce: Option<&[u8; 16]>,
    ) -> Response {
        let mut resp = (status, Json(payload)).into_response();
        if let Some(n) = nonce {
            self.attach_signed_headers(&mut resp, n, status);
        }
        resp
    }

    fn json_response(
        &self,
        status: StatusCode,
        payload: Value,
        nonce: Option<&[u8; 16]>,
    ) -> Response {
        self.typed_json_response(status, &payload, nonce)
    }

    fn error_response(
        &self,
        status: StatusCode,
        code: &str,
        message: impl Into<String>,
        nonce: Option<&[u8; 16]>,
    ) -> Response {
        let msg = message.into();
        self.json_response(
            status,
            json!({
                "ok": false,
                "error": {
                    "code": code,
                    "message": msg,
                }
            }),
            nonce,
        )
    }

    fn offline_response(&self, last_seen_ms: Option<i64>, nonce: Option<&[u8; 16]>) -> Response {
        let mut err_obj = json!({
            "code": "WORKSTATION_OFFLINE",
            "message": "目标桌面工作站当前离线",
        });
        if let Some(ms) = last_seen_ms {
            err_obj["lastSeenMs"] = json!(ms);
        }
        let mut body = json!({
            "ok": false,
            "error": err_obj,
        });
        if let Some(ms) = last_seen_ms {
            body["lastSeenMs"] = json!(ms);
        }
        self.json_response(StatusCode::SERVICE_UNAVAILABLE, body, nonce)
    }
}

/// Builds the `/api/mobile/v1` sub-router:
/// - `POST /pair`: tight `16 KiB` body limit (unauthenticated edge endpoint)
/// - `/mesh-status`, `/rpc`, `/events`: independent `8 MiB` body limit
pub fn build_mobile_gateway_router(state: Arc<MobileGatewayState>) -> Router {
    let pair_route = Router::new()
        .route("/pair", post(handle_mobile_pair))
        .layer(DefaultBodyLimit::max(MAX_MOBILE_PAIR_BODY_BYTES));

    let authed_routes = Router::new()
        .route("/mesh-status", get(handle_mobile_mesh_status))
        .route("/rpc", post(handle_mobile_rpc))
        .route("/events", get(handle_mobile_events))
        .layer(DefaultBodyLimit::max(MAX_MOBILE_HTTP_BODY_BYTES));

    Router::new()
        .merge(pair_route)
        .merge(authed_routes)
        .with_state(state)
}

// ============================================================================
// Outer Mobile Auth Verification (`CertBundle` + `Ed25519-SHA256` + Replay Guard)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestHashAlg {
    Sha256,
    Blake3,
}

struct VerifiedMobileCaller {
    caller_cert: CertBundle,
    caller_cert_b64: String,
    nonce: [u8; 16],
}

struct MobileAuthError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn decode_ed25519_sig_b64(raw_b64: &str) -> Result<Signature, &'static str> {
    let trimmed = raw_b64.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SIG_HEADER_B64_BYTES {
        return Err("missing or oversized signature header");
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(trimmed)
        .map_err(|_| "invalid base64url signature")?;
    let arr: [u8; 64] = bytes
        .try_into()
        .map_err(|_| "Ed25519 signature must be 64 bytes")?;
    Ok(Signature::from_bytes(&arr))
}

fn enforce_mobile_role_and_ceiling(cert: &CertBundle) -> Result<(), MobileAuthError> {
    if cert.role() != NodeRole::Mobile {
        return Err(MobileAuthError {
            status: StatusCode::FORBIDDEN,
            code: "SCOPE_FORBIDDEN",
            message: format!(
                "mobile gateway requires NodeRole::Mobile certificate, got '{}'",
                cert.role()
            ),
        });
    }
    let scopes = cert.scopes();
    if let Err(err) = NodeRole::Mobile.validate_scopes(scopes) {
        return Err(MobileAuthError {
            status: StatusCode::FORBIDDEN,
            code: "SCOPE_FORBIDDEN",
            message: err.to_string(),
        });
    }
    for forbidden in [
        MeshScope::Exec,
        MeshScope::MeshAdmin,
        MeshScope::DesktopControl,
    ] {
        if scopes.contains(forbidden) {
            return Err(MobileAuthError {
                status: StatusCode::FORBIDDEN,
                code: "SCOPE_FORBIDDEN",
                message: format!(
                    "mobile certificate illegally carries forbidden scope '{forbidden}'"
                ),
            });
        }
    }
    Ok(())
}

/// Verifies `X-Keel-Mesh-*` headers on `/api/mobile/v1/*`.
///
/// Security order invariants:
/// 1. `caller_cert.verify(...)` validates the CA signature chain BEFORE exposing revocation status
///    (prevents unauthenticated forged-cert revocation oracle).
/// 2. Ed25519 request signature verification MUST pass BEFORE touching `replay_cache`
///    (prevents unauthenticated/tampered traffic from polluting the replay cache).
fn verify_mobile_http_auth(
    state: &MobileGatewayState,
    headers: &HeaderMap,
    method: &Method,
    path_and_query: &str,
    body: &[u8],
    required_scope: Option<MeshScope>,
    now_ms: i64,
) -> Result<VerifiedMobileCaller, MobileAuthError> {
    let cert_b64 = header_str(headers, HEADER_MESH_CERT)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "missing x-keel-mesh-cert header".to_string(),
        })?;
    let target_hex = header_str(headers, HEADER_MESH_TARGET)
        .map(str::trim)
        .ok_or_else(|| MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "missing x-keel-mesh-target header".to_string(),
        })?;
    let ts_str = header_str(headers, HEADER_MESH_TS)
        .map(str::trim)
        .ok_or_else(|| MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "missing x-keel-mesh-ts header".to_string(),
        })?;
    let nonce_hex = header_str(headers, HEADER_MESH_NONCE)
        .map(str::trim)
        .ok_or_else(|| MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "missing x-keel-mesh-nonce header".to_string(),
        })?;
    let sig_b64 = header_str(headers, HEADER_MESH_SIG)
        .map(str::trim)
        .ok_or_else(|| MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "missing x-keel-mesh-sig header".to_string(),
        })?;

    let hash_alg = match header_str(headers, HEADER_MESH_HASH).map(str::trim) {
        Some(raw) if raw.eq_ignore_ascii_case("sha256") => RequestHashAlg::Sha256,
        None | Some("") => RequestHashAlg::Blake3,
        Some(raw) if raw.eq_ignore_ascii_case("blake3") => RequestHashAlg::Blake3,
        Some(other) => {
            return Err(MobileAuthError {
                status: StatusCode::UNAUTHORIZED,
                code: "UNAUTHORIZED",
                message: format!("unsupported x-keel-mesh-hash algorithm '{other}'"),
            });
        }
    };

    let expected_mesh_id = state.mesh_id();
    let expected_super_node_id = state.super_node_id();

    let target_node_id = NodeId::from_hex(target_hex).map_err(|_| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: "invalid x-keel-mesh-target node id".to_string(),
    })?;
    if target_node_id != expected_super_node_id {
        return Err(MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "UNAUTHORIZED",
            message: "x-keel-mesh-target does not match this SuperNode".to_string(),
        });
    }

    let ts_ms: i64 = ts_str.parse().map_err(|_| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: "invalid x-keel-mesh-ts timestamp".to_string(),
    })?;
    if now_ms.saturating_sub(ts_ms).abs() > HTTP_SIG_MAX_CLOCK_SKEW_MS {
        return Err(MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "CLOCK_SKEW_EXCEEDED",
            message: format!(
                "timestamp skew exceeded ±{}ms window",
                HTTP_SIG_MAX_CLOCK_SKEW_MS
            ),
        });
    }

    let nonce_bytes = hex::decode(nonce_hex).map_err(|_| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: "invalid x-keel-mesh-nonce hex".to_string(),
    })?;
    let nonce: [u8; 16] = nonce_bytes.try_into().map_err(|_| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: "x-keel-mesh-nonce must be 16 bytes (32 hex chars)".to_string(),
    })?;

    let caller_cert = decode_cert_header(cert_b64).map_err(|err| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: err.to_string(),
    })?;
    let caller_node_id = caller_cert.node_id();
    let now_secs = now_ms.div_euclid(1000);
    let revocations = state.runtime.mesh_node().revocations_snapshot();

    // Verify CA signature chain + expiry + direct & cascade revocations FIRST (no unauth oracle).
    if let Err(err) = caller_cert.verify(&expected_mesh_id, &caller_node_id, now_secs, &revocations)
    {
        return Err(match err {
            MeshError::NodeRevoked(_) => {
                state.bridge_hub.kick_mobile_connections(&caller_node_id);
                MobileAuthError {
                    status: StatusCode::FORBIDDEN,
                    code: "NODE_REVOKED",
                    message: err.to_string(),
                }
            }
            MeshError::CertExpired { .. } => MobileAuthError {
                status: StatusCode::UNAUTHORIZED,
                code: "CERT_EXPIRED",
                message: err.to_string(),
            },
            MeshError::RolePrivilegeCeiling { .. } | MeshError::ScopeForbidden(_) => {
                MobileAuthError {
                    status: StatusCode::FORBIDDEN,
                    code: "SCOPE_FORBIDDEN",
                    message: err.to_string(),
                }
            }
            other => MobileAuthError {
                status: StatusCode::UNAUTHORIZED,
                code: "UNAUTHORIZED",
                message: other.to_string(),
            },
        });
    }

    // Check workstation-pushed real-time revocation set AFTER certificate authenticity is proven.
    if state.bridge_hub.is_mobile_node_revoked(&caller_node_id) {
        state.bridge_hub.kick_mobile_connections(&caller_node_id);
        return Err(MobileAuthError {
            status: StatusCode::FORBIDDEN,
            code: "NODE_REVOKED",
            message: "mobile device certificate has been revoked".to_string(),
        });
    }

    // Hard NodeRole::Mobile role & privilege ceiling check.
    enforce_mobile_role_and_ceiling(&caller_cert)?;

    if let Some(scope) = required_scope {
        if !caller_cert.scopes().contains(scope) {
            return Err(MobileAuthError {
                status: StatusCode::FORBIDDEN,
                code: "SCOPE_FORBIDDEN",
                message: format!("mobile certificate lacks required scope '{scope}'"),
            });
        }
    } else {
        let scopes = caller_cert.scopes();
        if !(scopes.contains(MeshScope::Read)
            || scopes.contains(MeshScope::Interact)
            || scopes.contains(MeshScope::Approve))
        {
            return Err(MobileAuthError {
                status: StatusCode::FORBIDDEN,
                code: "SCOPE_FORBIDDEN",
                message: "mobile certificate holds no permitted mobile scopes".to_string(),
            });
        }
    }

    let sig = decode_ed25519_sig_b64(sig_b64).map_err(|msg| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: msg.to_string(),
    })?;

    let method_upper = method.as_str().to_ascii_uppercase();
    let digest = match hash_alg {
        RequestHashAlg::Sha256 => compute_mobile_http_request_digest_sha256(
            &expected_mesh_id,
            &expected_super_node_id,
            ts_ms,
            &nonce,
            &method_upper,
            path_and_query,
            body,
        ),
        RequestHashAlg::Blake3 => compute_http_request_digest(
            &expected_mesh_id,
            &expected_super_node_id,
            ts_ms,
            &nonce,
            &method_upper,
            path_and_query,
            body,
        ),
    };

    let vk = caller_node_id.verifying_key().map_err(|_| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: "invalid caller Ed25519 public key".to_string(),
    })?;
    vk.verify_strict(&digest, &sig).map_err(|_| MobileAuthError {
        status: StatusCode::UNAUTHORIZED,
        code: "UNAUTHORIZED",
        message: "invalid x-keel-mesh-sig Ed25519 signature".to_string(),
    })?;

    // Only insert into HttpNonceReplayCache AFTER cryptographic signature verification succeeds!
    if state.replay_cache.check_and_record(nonce, now_ms).is_err() {
        return Err(MobileAuthError {
            status: StatusCode::UNAUTHORIZED,
            code: "REPLAY_DETECTED",
            message: "replayed x-keel-mesh-nonce rejected".to_string(),
        });
    }

    Ok(VerifiedMobileCaller {
        caller_cert,
        caller_cert_b64: cert_b64.to_string(),
        nonce,
    })
}

// ============================================================================
// Route 1: POST /api/mobile/v1/pair
// ============================================================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobilePairRequestPayload {
    v: u8,
    mesh_id: String,
    target_node_id: String,
    token: String,
    mobile_node_id: String,
    mobile_x25519_pub: String,
    device_name: String,
    #[serde(default)]
    #[allow(dead_code)]
    platform: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    requested_scopes: Vec<String>,
    ts_ms: i64,
    csr_sig: String,
}

/// Extracts client IP for per-IP rate limiting without falling prey to spoofed proxy headers:
/// - Only trusts proxy headers when `ConnectInfo<SocketAddr>` is present AND loopback (behind Caddy/Nginx).
/// - Prefers the RIGHTMOST valid `IpAddr` in `X-Forwarded-For` (appended by the trusted local reverse proxy)
///   rather than the spoofable leftmost client entry or passthrough `X-Real-IP`.
fn extract_client_ip_key(
    connect_info: Option<&ConnectInfo<SocketAddr>>,
    headers: &HeaderMap,
) -> String {
    let Some(ci) = connect_info else {
        return "direct-unknown".to_string();
    };
    let peer_ip = ci.0.ip();
    if peer_ip.is_loopback() {
        for xff_val in headers.get_all("x-forwarded-for").iter().rev() {
            if let Ok(xff) = xff_val.to_str() {
                if let Some(ip) = xff
                    .rsplit(',')
                    .find_map(|part| part.trim().parse::<IpAddr>().ok())
                {
                    return ip.to_string();
                }
            }
        }
        if let Some(real_ip) = header_str(headers, "x-real-ip")
            .and_then(|raw| raw.trim().parse::<IpAddr>().ok())
        {
            return real_ip.to_string();
        }
    }
    peer_ip.to_string()
}

async fn handle_mobile_pair(
    State(state): State<Arc<MobileGatewayState>>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now_ms = Utc::now().timestamp_millis();
    let now_secs = now_ms.div_euclid(1000);
    let connect_info = extensions.get::<ConnectInfo<SocketAddr>>();
    let ip_key = extract_client_ip_key(connect_info, &headers);

    if !state.pair_rate_limiter.check_and_record(&ip_key, now_ms) {
        return state.error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "配对请求过于频繁，请 60 秒后再试",
            None,
        );
    }

    let raw_json: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            return state.error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMS",
                format!("invalid JSON body: {err}"),
                None,
            );
        }
    };

    let req: MobilePairRequestPayload = match serde_json::from_value(raw_json.clone()) {
        Ok(r) => r,
        Err(err) => {
            return state.error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMS",
                format!("invalid pairing payload: {err}"),
                None,
            );
        }
    };

    if req.v != 2 {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            format!("unsupported pairing version {}", req.v),
            None,
        );
    }

    if now_ms.saturating_sub(req.ts_ms).abs() > HTTP_SIG_MAX_CLOCK_SKEW_MS {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "CLOCK_SKEW_EXCEEDED",
            "配对请求时间戳超出 ±60s 允许窗口",
            None,
        );
    }

    // Validate raw device_name length so CSR signing bytes strictly satisfy 1..=64 UTF-8 bytes.
    if req.device_name.trim().is_empty()
        || req.device_name.len() > 64
        || req.device_name.chars().any(|c| c.is_control())
    {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "deviceName must be 1..=64 printable UTF-8 bytes",
            None,
        );
    }

    let Ok(mesh_id) = MeshId::from_hex(&req.mesh_id) else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid meshId",
            None,
        );
    };
    if mesh_id != state.mesh_id() {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "PAIR_TOKEN_INVALID",
            "meshId does not match this SuperNode",
            None,
        );
    }

    let Ok(target_node_id) = NodeId::from_hex(&req.target_node_id) else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid targetNodeId",
            None,
        );
    };
    let Ok(mobile_node_id) = NodeId::from_hex(&req.mobile_node_id) else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid mobileNodeId",
            None,
        );
    };
    let Ok(mobile_x25519_vec) = hex::decode(req.mobile_x25519_pub.trim()) else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid mobileX25519Pub hex",
            None,
        );
    };
    let Ok(mobile_x25519_pub): Result<[u8; 32], _> = mobile_x25519_vec.try_into() else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "mobileX25519Pub must be 32 bytes",
            None,
        );
    };
    let Ok(token_vec) = hex::decode(req.token.trim()) else {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "PAIR_TOKEN_INVALID",
            "invalid pairing token format",
            None,
        );
    };
    let Ok(token_bytes): Result<[u8; 32], _> = token_vec.try_into() else {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "PAIR_TOKEN_INVALID",
            "pairing token must be 32 bytes",
            None,
        );
    };

    let token_digest = Sha256::digest(token_bytes);
    let mut token_sha256 = [0u8; 32];
    token_sha256.copy_from_slice(&token_digest);

    // Edge gate: reject unregistered or expired token_sha256 BEFORE touching the workstation bridge!
    if !state
        .bridge_hub
        .validate_registered_pair_token(&token_sha256, &target_node_id, now_secs)
    {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "PAIR_TOKEN_INVALID",
            "配对口令无效、已过期或未预注册",
            None,
        );
    }

    // Defense-in-depth edge CSR proof-of-possession signature verification.
    let Ok(csr_sig) = decode_ed25519_sig_b64(&req.csr_sig) else {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "invalid csrSig encoding",
            None,
        );
    };
    let Ok(vk) = mobile_node_id.verifying_key() else {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "invalid mobileNodeId public key",
            None,
        );
    };
    let csr_msg = compute_mobile_pair_csr_message(
        &mesh_id,
        &target_node_id,
        &token_sha256,
        &mobile_x25519_pub,
        req.ts_ms,
        &req.device_name,
    );
    if vk.verify_strict(&csr_msg, &csr_sig).is_err() {
        return state.error_response(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "配对 CSR Ed25519 持有证明验签失败",
            None,
        );
    }

    match state
        .bridge_hub
        .forward_pair_request(&target_node_id, raw_json)
        .await
    {
        Ok((status_u16, resp_body)) => {
            if status_u16 == StatusCode::OK.as_u16() {
                state.bridge_hub.consume_pair_token(&token_sha256);
            }
            let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::BAD_GATEWAY);
            (status, Json(resp_body)).into_response()
        }
        Err(BridgeForwardError::WorkstationOffline { last_seen_ms }) => {
            state.offline_response(last_seen_ms, None)
        }
        Err(BridgeForwardError::Timeout) => state.error_response(
            StatusCode::GATEWAY_TIMEOUT,
            "INTERNAL_ERROR",
            "等待工作站核销配对请求超时",
            None,
        ),
        Err(BridgeForwardError::QueueFull | BridgeForwardError::BridgeClosed) => state
            .error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "WORKSTATION_OFFLINE",
                "工作站反向桥接繁忙或已断开",
                None,
            ),
    }
}

// ============================================================================
// Route 2: GET /api/mobile/v1/mesh-status
// ============================================================================

async fn handle_mobile_mesh_status(
    State(state): State<Arc<MobileGatewayState>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Response {
    let now_ms = Utc::now().timestamp_millis();
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(uri.path());

    let verified = match verify_mobile_http_auth(
        &state,
        &headers,
        &Method::GET,
        path_and_query,
        b"",
        Some(MeshScope::Read),
        now_ms,
    ) {
        Ok(v) => v,
        Err(err) => {
            return state.error_response(err.status, err.code, err.message, None);
        }
    };

    let store = state.runtime.store().clone();
    let bots = tokio::task::spawn_blocking(move || store.list_bots())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();

    let hosted_bots: Vec<Value> = bots
        .into_iter()
        .map(|bot| {
            json!({
                "id": bot.id,
                "handle": normalize_bot_handle(&bot.handle),
                "name": bot.name,
                "engine": bot.engine,
                "status": bot.status,
            })
        })
        .collect();

    let workstations = state.bridge_hub.list_workstations();

    state.json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "meshId": state.mesh_id().to_hex(),
            "serverTimeMs": now_ms,
            "superNode": {
                "nodeId": state.super_node_id().to_hex(),
                "displayName": state.runtime.host_name(),
                "version": env!("CARGO_PKG_VERSION"),
                "online": true,
                "uptimeSecs": state.started_at.elapsed().as_secs(),
                "hostedBots": hosted_bots,
            },
            "workstations": workstations,
        }),
        Some(&verified.nonce),
    )
}

fn normalize_bot_handle(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "@bot".to_string()
    } else if trimmed.starts_with('@') {
        trimmed.to_string()
    } else {
        format!("@{trimmed}")
    }
}

// ============================================================================
// Route 3: POST /api/mobile/v1/rpc
// ============================================================================

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MobileRpcHttpRequest {
    Routed {
        #[serde(rename = "routeNodeId")]
        route_node_id: String,
        e2ee: MobileE2eeEnvelope,
        #[serde(default, rename = "timeoutMs")]
        timeout_ms: Option<u32>,
    },
    DirectEnvelope(MobileE2eeEnvelope),
}

async fn handle_mobile_rpc(
    State(state): State<Arc<MobileGatewayState>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now_ms = Utc::now().timestamp_millis();
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(uri.path());

    let verified = match verify_mobile_http_auth(
        &state,
        &headers,
        &Method::POST,
        path_and_query,
        &body,
        None,
        now_ms,
    ) {
        Ok(v) => v,
        Err(err) => {
            return state.error_response(err.status, err.code, err.message, None);
        }
    };
    let nonce = verified.nonce;

    let parsed: MobileRpcHttpRequest = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(err) => {
            return state.error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMS",
                format!("invalid mobile RPC envelope body: {err}"),
                Some(&nonce),
            );
        }
    };

    let (route_node_hex, e2ee, timeout_ms) = match parsed {
        MobileRpcHttpRequest::Routed {
            route_node_id,
            e2ee,
            timeout_ms,
        } => (route_node_id, e2ee, timeout_ms),
        MobileRpcHttpRequest::DirectEnvelope(e2ee) => {
            let route = e2ee.recipient_node_id.clone();
            (route, e2ee, None)
        }
    };

    let Ok(route_node_id) = NodeId::from_hex(route_node_hex.trim()) else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid routeNodeId",
            Some(&nonce),
        );
    };

    // Structural E2EE envelope validation before routing (zero decryption, zero extra allocs).
    let caller_hex = verified.caller_cert.node_id().to_hex();
    let route_hex_canon = route_node_id.to_hex();
    let trimmed_nonce = e2ee.nonce.trim();
    if e2ee.v != 2
        || !e2ee.sender_node_id.trim().eq_ignore_ascii_case(&caller_hex)
        || !e2ee
            .recipient_node_id
            .trim()
            .eq_ignore_ascii_case(&route_hex_canon)
        || now_ms.saturating_sub(e2ee.ts_ms).abs() > MOBILE_E2EE_MAX_CLOCK_SKEW_MS
        || trimmed_nonce.len() != 24
        || !trimmed_nonce.bytes().all(|b| b.is_ascii_hexdigit())
        || e2ee.ciphertext_b64.trim().is_empty()
    {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid or mismatched MobileE2eeEnvelope header fields",
            Some(&nonce),
        );
    }

    // Branch A: Local SuperNode hosted bots (works 100% even when workstation is offline).
    if route_node_id == state.super_node_id() {
        return handle_supernode_local_mobile_rpc(&state, &verified, &e2ee, now_ms).await;
    }

    // Branch B: Zero-plaintext blind relay over reverse workstation bridge.
    let timeout_override = timeout_ms.map(|ms| Duration::from_millis(u64::from(ms)));
    match state
        .bridge_hub
        .forward_mobile_rpc(
            &route_node_id,
            verified.caller_cert_b64,
            e2ee,
            timeout_override,
        )
        .await
    {
        Ok(outcome) => {
            let status = if outcome.ok {
                StatusCode::OK
            } else {
                match outcome.error.as_ref().map(|e| e.code.as_str()) {
                    Some("NODE_REVOKED" | "SCOPE_FORBIDDEN") => StatusCode::FORBIDDEN,
                    Some("WORKSTATION_OFFLINE") => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::OK,
                }
            };
            let payload = MobileRpcHttpResponse {
                ok: outcome.ok,
                route_node_id: route_hex_canon,
                e2ee: outcome.e2ee,
                error: outcome.error,
            };
            state.typed_json_response(status, &payload, Some(&nonce))
        }
        Err(BridgeForwardError::WorkstationOffline { last_seen_ms }) => {
            state.offline_response(last_seen_ms, Some(&nonce))
        }
        Err(BridgeForwardError::Timeout) => state.error_response(
            StatusCode::GATEWAY_TIMEOUT,
            "INTERNAL_ERROR",
            "桌面工作站响应超时",
            Some(&nonce),
        ),
        Err(BridgeForwardError::QueueFull | BridgeForwardError::BridgeClosed) => {
            let last_seen = state.bridge_hub.workstation_last_seen_ms(&route_node_id);
            state.offline_response(last_seen, Some(&nonce))
        }
    }
}

// ============================================================================
// SuperNode Local Hosted Bot Direct E2EE RPC Handler (`routeNodeId == superNodeId`)
// ============================================================================

async fn handle_supernode_local_mobile_rpc(
    state: &Arc<MobileGatewayState>,
    verified: &VerifiedMobileCaller,
    e2ee: &MobileE2eeEnvelope,
    now_ms: i64,
) -> Response {
    let nonce = verified.nonce;
    let mesh_id = state.mesh_id();
    let super_node_id = state.super_node_id();
    let caller_node_id = verified.caller_cert.node_id();
    let caller_x25519_pub = verified.caller_cert.leaf.payload.enc_pubkey;
    let my_x25519_secret = state.device_keys.x25519_secret();

    let plaintext = match open_mobile_e2ee_envelope(
        &my_x25519_secret,
        &caller_x25519_pub,
        MOBILE_E2EE_DIR_C2S,
        &mesh_id,
        &caller_node_id,
        &super_node_id,
        now_ms,
        e2ee,
    ) {
        Ok(pt) => pt,
        Err(err) => {
            return state.error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMS",
                format!("E2EE decryption failed: {err}"),
                Some(&nonce),
            );
        }
    };

    let inner_req: MobileRpcInnerRequest = match serde_json::from_slice(&plaintext) {
        Ok(r) => r,
        Err(err) => {
            return state.error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_PARAMS",
                format!("invalid inner RPC request JSON: {err}"),
                Some(&nonce),
            );
        }
    };

    let inner_resp = dispatch_supernode_mobile_rpc(state, &verified.caller_cert, inner_req).await;
    let resp_bytes = match serde_json::to_vec(&inner_resp) {
        Ok(b) => b,
        Err(err) => {
            return state.error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                format!("failed to serialize inner RPC response: {err}"),
                Some(&nonce),
            );
        }
    };

    let resp_ts_ms = Utc::now().timestamp_millis();
    let sealed_resp = match seal_mobile_e2ee_envelope(
        &my_x25519_secret,
        &caller_x25519_pub,
        MOBILE_E2EE_DIR_S2C,
        &mesh_id,
        &super_node_id,
        &caller_node_id,
        resp_ts_ms,
        &resp_bytes,
    ) {
        Ok(env) => env,
        Err(err) => {
            return state.error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                format!("failed to seal E2EE RPC response: {err}"),
                Some(&nonce),
            );
        }
    };

    let payload = MobileRpcHttpResponse {
        ok: true,
        route_node_id: super_node_id.to_hex(),
        e2ee: Some(sealed_resp),
        error: None,
    };
    state.typed_json_response(StatusCode::OK, &payload, Some(&nonce))
}

fn inner_ok(id: String, latest_seq: u64, result: Value) -> MobileRpcInnerResponse {
    MobileRpcInnerResponse {
        id,
        ok: true,
        latest_seq,
        result,
        error: None,
    }
}

fn inner_err(
    id: String,
    latest_seq: u64,
    code: &str,
    message: impl Into<String>,
) -> MobileRpcInnerResponse {
    MobileRpcInnerResponse {
        id,
        ok: false,
        latest_seq,
        result: Value::Null,
        error: Some(MobileErrorBody {
            code: code.to_string(),
            message: message.into(),
        }),
    }
}

fn canonical_bot_thread_id(bot: &SharedBotSpec) -> String {
    bot.thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("bot-direct:{}", bot.id))
}

fn find_hosted_bot<'a>(
    bots: &'a [SharedBotSpec],
    thread_id: Option<&str>,
    agent_handle: Option<&str>,
) -> Option<&'a SharedBotSpec> {
    if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(bot) = bots.iter().find(|b| {
            canonical_bot_thread_id(b) == tid
                || b.thread_id.as_deref() == Some(tid)
                || format!("bot-direct:{}", b.id) == tid
                || format!("bot-thread-{}", b.id) == tid
                || b.id == tid
        }) {
            return Some(bot);
        }
    }
    if let Some(handle) = agent_handle.map(str::trim).filter(|s| !s.is_empty()) {
        let norm = handle.trim_start_matches('@');
        if let Some(bot) = bots.iter().find(|b| {
            b.handle
                .trim()
                .trim_start_matches('@')
                .eq_ignore_ascii_case(norm)
        }) {
            return Some(bot);
        }
    }
    None
}

async fn resolve_canonical_thread_id(state: &MobileGatewayState, raw_thread_id: &str) -> String {
    let store = state.runtime.store().clone();
    let bots = tokio::task::spawn_blocking(move || store.list_bots())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    find_hosted_bot(&bots, Some(raw_thread_id), None)
        .map(canonical_bot_thread_id)
        .unwrap_or_else(|| raw_thread_id.to_string())
}

fn bot_badge(name: &str, handle: &str) -> String {
    let source = if !handle.trim_start_matches('@').is_empty() {
        handle.trim_start_matches('@')
    } else {
        name.trim()
    };
    source
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "B".to_string())
}

async fn dispatch_supernode_mobile_rpc(
    state: &Arc<MobileGatewayState>,
    caller: &CertBundle,
    req: MobileRpcInnerRequest,
) -> MobileRpcInnerResponse {
    let latest_seq = state.event_bus.latest_seq();

    // 1. Default-Deny 16-branch mobile RPC whitelist.
    let Some(required_scope) = required_mobile_rpc_scope(&req.method) else {
        return inner_err(
            req.id,
            latest_seq,
            "MOBILE_METHOD_FORBIDDEN",
            format!("方法 '{}' 不在移动端白名单内", req.method),
        );
    };

    // 2. Scope enforcement.
    if !caller.scopes().contains(required_scope) {
        return inner_err(
            req.id,
            latest_seq,
            "SCOPE_FORBIDDEN",
            format!("缺少执行 '{}' 所需的 '{}' 权限", req.method, required_scope),
        );
    }

    match req.method.as_str() {
        "list_bots" => {
            let store = state.runtime.store().clone();
            let bots = match tokio::task::spawn_blocking(move || store.list_bots()).await {
                Ok(Ok(list)) => list,
                Ok(Err(err)) => {
                    return inner_err(req.id, latest_seq, "INTERNAL_ERROR", err.to_string());
                }
                Err(err) => {
                    return inner_err(req.id, latest_seq, "INTERNAL_ERROR", err.to_string());
                }
            };
            let pending_perms = state
                .runtime
                .bot_runner()
                .acp_runtime()
                .list_pending_permissions()
                .await;
            let super_id_hex = state.super_node_id().to_hex();
            let host_name = state.runtime.host_name().to_string();

            let items: Vec<Value> = bots
                .into_iter()
                .map(|bot| {
                    let thread_id = canonical_bot_thread_id(&bot);
                    let handle = normalize_bot_handle(&bot.handle);
                    let pending_count = pending_perms
                        .iter()
                        .filter(|p| p.bot_id == bot.id || p.thread_id == thread_id)
                        .count();
                    json!({
                        "id": bot.id,
                        "name": bot.name,
                        "handle": handle,
                        "badge": bot_badge(&bot.name, &bot.handle),
                        "isChief": false,
                        "hostNodeId": super_id_hex,
                        "hostNodeName": host_name,
                        "isRemoteSuperNode": true,
                        "engine": bot.engine,
                        "modelId": bot.model_id,
                        "effort": bot.effort,
                        "threadId": thread_id,
                        "status": bot.status,
                        "pendingDecisionCount": pending_count,
                        "runningSubagentCount": 0,
                        "lastActivitySnippet": bot.last_summary.unwrap_or_default(),
                        "updatedAt": bot.updated_at,
                    })
                })
                .collect();

            inner_ok(req.id, state.event_bus.latest_seq(), json!({ "bots": items }))
        }

        "list_workspace_threads" => inner_ok(
            req.id,
            latest_seq,
            json!({
                "projectGroups": [],
                "freeSpace": [],
                "summary": {
                    "totalPendingDecisions": 0,
                    "totalRunningSubagents": 0,
                }
            }),
        ),

        "load_thread_stream" => {
            let thread_id = req
                .params
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(thread_id) = thread_id else {
                return inner_err(
                    req.id,
                    latest_seq,
                    "INVALID_PARAMS",
                    "load_thread_stream requires 'threadId'",
                );
            };
            let limit = req
                .params
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(40)
                .clamp(1, 100) as usize;
            let before_seq = req.params.get("beforeSeq").and_then(Value::as_u64);

            let store = state.runtime.store().clone();
            let bots = match tokio::task::spawn_blocking(move || store.list_bots()).await {
                Ok(Ok(b)) => b,
                _ => Vec::new(),
            };
            let Some(bot) = find_hosted_bot(&bots, Some(thread_id), None).cloned() else {
                return inner_err(
                    req.id,
                    latest_seq,
                    "NOT_FOUND",
                    format!("SuperNode 托管 Bot 会话 '{thread_id}' 不存在"),
                );
            };

            let canonical_tid = canonical_bot_thread_id(&bot);
            let (mut all_items, live_turn) = {
                let guard = state.local_chat.lock().ok();
                let items = guard
                    .as_ref()
                    .and_then(|g| g.threads.get(&canonical_tid))
                    .map(|q| q.iter().cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                let live = guard
                    .as_ref()
                    .and_then(|g| g.live_turns.get(&canonical_tid))
                    .map(LocalLiveTurnState::to_snapshot);
                (items, live)
            };

            // Hydrate from persisted `hub_bot_runs` if no interactive items exist in memory yet.
            if all_items.is_empty() {
                let store = state.runtime.store().clone();
                let bot_id_clone = bot.id.clone();
                let runs = tokio::task::spawn_blocking(move || {
                    store.list_bot_runs(&bot_id_clone, limit)
                })
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();

                let handle = normalize_bot_handle(&bot.handle);
                for (idx, run) in runs.into_iter().rev().enumerate() {
                    let seq = (idx as u64) + 1;
                    let text = if !run.stdout_log.trim().is_empty() {
                        run.stdout_log
                    } else if !run.stderr_log.trim().is_empty() {
                        run.stderr_log
                    } else {
                        run.summary
                    };
                    all_items.push(StoredLocalStreamItem {
                        seq,
                        item: json!({
                            "type": "assistant",
                            "id": run.run_id,
                            "engine": bot.engine,
                            "author": handle,
                            "time": run.started_at,
                            "text": text,
                        }),
                    });
                }
            }

            let total_count = all_items.len();
            let filtered: Vec<StoredLocalStreamItem> = match before_seq {
                Some(cursor) => all_items.into_iter().filter(|it| it.seq < cursor).collect(),
                None => all_items,
            };
            let has_more = filtered.len() > limit;
            let start = filtered.len().saturating_sub(limit);
            let page = &filtered[start..];
            let oldest_seq = page.first().map(|it| it.seq);

            let serialized_items: Vec<Value> = page
                .iter()
                .map(|it| {
                    json!({
                        "seq": it.seq,
                        "item": it.item,
                    })
                })
                .collect();

            inner_ok(
                req.id,
                state.event_bus.latest_seq(),
                json!({
                    "threadId": canonical_tid,
                    "title": bot.name,
                    "repoName": null,
                    "branch": null,
                    "firewall": false,
                    "firewallMobilePolicy": "e2ee_command",
                    "items": serialized_items,
                    "totalCount": total_count,
                    "hasMore": has_more,
                    "oldestSeq": oldest_seq,
                    "liveTurn": live_turn,
                    "reminderStrip": {
                        "pendingDecisionCount": 0,
                        "runningSubagentCount": 0,
                        "primaryPendingTodoSeq": null,
                    }
                }),
            )
        }

        "get_live_turn_snapshot" => {
            let raw_tid = req
                .params
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let canonical_tid = resolve_canonical_thread_id(state, raw_tid).await;
            let live_turn = state
                .local_chat
                .lock()
                .ok()
                .and_then(|g| g.live_turns.get(&canonical_tid).map(LocalLiveTurnState::to_snapshot));
            inner_ok(
                req.id,
                state.event_bus.latest_seq(),
                json!({ "liveTurn": live_turn }),
            )
        }

        "enqueue_thread_prompt" => {
            let thread_id = req
                .params
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::trim);
            let agent_handle = req
                .params
                .get("agentHandle")
                .and_then(Value::as_str)
                .map(str::trim);
            let text = req
                .params
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            let client_op_id = req
                .params
                .get("clientOperationId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if text.is_empty() {
                return inner_err(
                    req.id,
                    latest_seq,
                    "INVALID_PARAMS",
                    "enqueue_thread_prompt requires non-empty 'text'",
                );
            }

            if let Some(ref op_id) = client_op_id {
                if let Ok(guard) = state.local_chat.lock() {
                    if let Some(cached) = guard.idempotency_results.get(op_id) {
                        return inner_ok(req.id, state.event_bus.latest_seq(), cached.clone());
                    }
                }
            }

            let store = state.runtime.store().clone();
            let bots = match tokio::task::spawn_blocking(move || store.list_bots()).await {
                Ok(Ok(b)) => b,
                _ => Vec::new(),
            };
            let Some(bot) = find_hosted_bot(&bots, thread_id, agent_handle).cloned() else {
                return inner_err(
                    req.id,
                    latest_seq,
                    "NOT_FOUND",
                    "未找到对应的 SuperNode 本机托管 Bot",
                );
            };

            let canonical_tid = canonical_bot_thread_id(&bot);
            let turn_id = format!("turn_{}", hex::encode(csprng_bytes::<8>()));
            let now_ms = Utc::now().timestamp_millis();
            let now_time = Utc::now().format("%H:%M").to_string();
            let bot_handle = normalize_bot_handle(&bot.handle);
            let model_override = req
                .params
                .get("modelOverride")
                .and_then(Value::as_str)
                .map(str::to_string);
            let effort_override = req
                .params
                .get("effortOverride")
                .and_then(Value::as_str)
                .map(str::to_string);

            let result_val = json!({
                "status": "dispatched",
                "turnId": turn_id,
                "queuedCardId": null,
                "queueDepth": 0,
            });

            if let Ok(mut guard) = state.local_chat.lock() {
                if let Some(ref op_id) = client_op_id {
                    if let Some(cached) = guard.idempotency_results.get(op_id) {
                        return inner_ok(req.id, state.event_bus.latest_seq(), cached.clone());
                    }
                    if guard.idempotency_order.len() >= MAX_IDEMPOTENCY_ENTRIES {
                        if let Some(oldest) = guard.idempotency_order.pop_front() {
                            guard.idempotency_results.remove(&oldest);
                        }
                    }
                    guard.idempotency_order.push_back(op_id.clone());
                    guard
                        .idempotency_results
                        .insert(op_id.clone(), result_val.clone());
                }

                guard.next_item_seq = guard.next_item_seq.saturating_add(1);
                let user_seq = guard.next_item_seq;
                append_local_thread_item(
                    &mut guard.threads,
                    &canonical_tid,
                    StoredLocalStreamItem {
                        seq: user_seq,
                        item: json!({
                            "type": "user",
                            "id": format!("msg_{}", hex::encode(csprng_bytes::<8>())),
                            "time": now_time,
                            "text": text,
                            "attachments": [],
                        }),
                    },
                );
                guard.live_turns.insert(
                    canonical_tid.clone(),
                    LocalLiveTurnState {
                        turn_id: turn_id.clone(),
                        thread_id: canonical_tid.clone(),
                        engine: bot.engine.clone(),
                        author: bot_handle.clone(),
                        started_at_ms: now_ms,
                        ttft_ms: None,
                        phase: "thinking".to_string(),
                        text: String::new(),
                        thought: String::new(),
                        active_tool_name: None,
                        total_tool_calls: 0,
                        recent_tool_events: VecDeque::new(),
                    },
                );
            }

            let seq_started = state.event_bus.publish(
                "acp:turn_started",
                json!({
                    "threadId": canonical_tid,
                    "turnId": turn_id,
                    "botId": bot.id,
                    "handle": bot_handle,
                    "engine": bot.engine,
                }),
            );

            let state_bg = Arc::clone(state);
            let caller_id_hex = caller.node_id().to_hex();
            let tid_bg = canonical_tid.clone();
            let turn_bg = turn_id.clone();
            tokio::spawn(async move {
                execute_supernode_bot_turn(
                    state_bg,
                    bot,
                    tid_bg,
                    turn_bg,
                    text,
                    caller_id_hex,
                    model_override,
                    effort_override,
                )
                .await;
            });

            inner_ok(req.id, seq_started, result_val)
        }

        "cancel_thread_turn" => {
            let raw_tid = req
                .params
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(raw_tid) = raw_tid else {
                return inner_err(
                    req.id,
                    latest_seq,
                    "INVALID_PARAMS",
                    "cancel_thread_turn requires 'threadId'",
                );
            };
            let canonical_tid = resolve_canonical_thread_id(state, raw_tid).await;
            let cancelled = state
                .runtime
                .bot_runner()
                .acp_runtime()
                .cancel_session(Some(&canonical_tid), None)
                .await
                .unwrap_or(false);
            let removed_live = state
                .local_chat
                .lock()
                .ok()
                .and_then(|mut g| g.live_turns.remove(&canonical_tid))
                .is_some();
            inner_ok(
                req.id,
                state.event_bus.latest_seq(),
                json!({ "cancelled": cancelled || removed_live }),
            )
        }

        "mesh_status" => {
            let super_id = state.super_node_id().to_hex();
            let mut nodes = vec![json!({
                "nodeId": super_id,
                "displayName": state.runtime.host_name(),
                "role": NodeRole::SuperNode.as_str(),
                "platform": format!("{:?}", state.runtime.capabilities().platform).to_ascii_lowercase(),
                "online": true,
                "transportMode": "https_gateway",
                "rttMs": 0,
            })];
            let mut online_count = 1usize;
            for ws in state.bridge_hub.list_workstations() {
                if ws.online {
                    online_count += 1;
                }
                nodes.push(json!({
                    "nodeId": ws.node_id,
                    "displayName": ws.display_name,
                    "role": NodeRole::Workstation.as_str(),
                    "platform": ws.platform,
                    "online": ws.online,
                    "transportMode": "reverse_bridge",
                    "rttMs": ws.bridge_rtt_ms,
                }));
            }
            let total_count = nodes.len();
            inner_ok(
                req.id,
                state.event_bus.latest_seq(),
                json!({
                    "meshId": state.mesh_id().to_hex(),
                    "meshName": "Keel Mesh",
                    "onlineCount": online_count,
                    "totalCount": total_count,
                    "firewallRepoCount": 0,
                    "firewallMobilePolicy": "e2ee_command",
                    "nodes": nodes,
                }),
            )
        }

        "list_bot_todos" => inner_ok(
            req.id,
            latest_seq,
            json!({
                "todos": [],
                "counts": { "pending": 0, "active": 0, "done": 0 }
            }),
        ),

        "list_subagents" => inner_ok(
            req.id,
            latest_seq,
            json!({
                "running": [],
                "completed": []
            }),
        ),

        "get_bot_todo"
        | "create_workspace_thread"
        | "upload_attachment"
        | "create_bot_todo"
        | "submit_todo_decision"
        | "steer_subagent"
        | "cancel_subagent" => inner_err(
            req.id,
            latest_seq,
            "NOT_FOUND",
            format!("方法 '{}' 仅在主力桌面工作站上可用", req.method),
        ),

        _ => inner_err(
            req.id,
            latest_seq,
            "MOBILE_METHOD_FORBIDDEN",
            format!("方法 '{}' 不在移动端白名单内", req.method),
        ),
    }
}

fn append_local_thread_item(
    threads: &mut HashMap<String, VecDeque<StoredLocalStreamItem>>,
    thread_id: &str,
    item: StoredLocalStreamItem,
) {
    if !threads.contains_key(thread_id) && threads.len() >= MAX_SUPERNODE_TRACKED_THREADS {
        if let Some(evict_key) = threads.keys().next().cloned() {
            threads.remove(&evict_key);
        }
    }
    let q = threads.entry(thread_id.to_string()).or_default();
    if q.len() >= MAX_SUPERNODE_THREAD_ITEMS {
        q.pop_front();
    }
    q.push_back(item);
}

/// Parses structured JSON frames emitted by `AcpRuntime` (`session_update`, `permission_request`,
/// `session_closed`) and updates `LocalLiveTurnState` + `SuperNodeMobileEventBus` with strict
/// `<= 1 MiB` byte bounds per buffer.
fn apply_acp_stream_chunk(
    local_chat: &Mutex<SuperNodeLocalChatState>,
    event_bus: &SuperNodeMobileEventBus,
    thread_id: &str,
    turn_id: &str,
    data: &[u8],
) {
    if data.is_empty() {
        return;
    }

    if let Ok(mut val) = serde_json::from_slice::<Value>(data) {
        if let Some(event_name) = val.get("event").and_then(Value::as_str).map(str::to_string) {
            match event_name.as_str() {
                "session_update" => {
                    let kind = val
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("status")
                        .to_string();
                    let text = val.get("text").and_then(Value::as_str).map(str::to_string);
                    let tool_name = val
                        .get("toolName")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let status = val
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let session_id = val
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| turn_id.to_string());
                    let mut engine = val
                        .get("engine")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let mut author = val
                        .get("author")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let now_ms = Utc::now().timestamp_millis();

                    if let Ok(mut guard) = local_chat.lock() {
                        if let Some(lt) = guard.live_turns.get_mut(thread_id) {
                            if lt.turn_id == turn_id {
                                if engine.is_none() {
                                    engine = Some(lt.engine.clone());
                                }
                                if author.is_none() {
                                    author = Some(lt.author.clone());
                                }
                                match kind.as_str() {
                                    "text_delta" => {
                                        if let Some(ref delta) = text {
                                            if !delta.is_empty() {
                                                if lt.ttft_ms.is_none() {
                                                    lt.ttft_ms = Some(
                                                        now_ms
                                                            .saturating_sub(lt.started_at_ms)
                                                            .max(0)
                                                            as u64,
                                                    );
                                                }
                                                lt.phase = "streaming".to_string();
                                                if lt.text.len().saturating_add(delta.len())
                                                    <= MAX_LIVE_TURN_TEXT_BYTES
                                                {
                                                    lt.text.push_str(delta);
                                                }
                                            }
                                        }
                                    }
                                    "thought_delta" => {
                                        if let Some(ref delta) = text {
                                            if !delta.is_empty() {
                                                if lt.phase != "streaming" {
                                                    lt.phase = "thinking".to_string();
                                                }
                                                if lt.thought.len().saturating_add(delta.len())
                                                    <= MAX_LIVE_TURN_TEXT_BYTES
                                                {
                                                    lt.thought.push_str(delta);
                                                }
                                            }
                                        }
                                    }
                                    "tool_call" => {
                                        lt.phase = "tool".to_string();
                                        lt.active_tool_name = tool_name.clone();
                                        lt.total_tool_calls = lt.total_tool_calls.saturating_add(1);
                                        if lt.recent_tool_events.len() >= MAX_LIVE_TURN_RECENT_TOOLS
                                        {
                                            lt.recent_tool_events.pop_front();
                                        }
                                        let event_text = text
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .or_else(|| {
                                                tool_name
                                                    .as_deref()
                                                    .map(str::trim)
                                                    .filter(|s| !s.is_empty())
                                            })
                                            .unwrap_or("tool_call")
                                            .to_string();
                                        lt.recent_tool_events.push_back(
                                            MobileAcpLiveTurnToolEvent {
                                                kind: "tool_call".to_string(),
                                                tool_name: tool_name.clone(),
                                                text: event_text,
                                                time: Utc::now().format("%H:%M:%S").to_string(),
                                            },
                                        );
                                    }
                                    "tool_result" => {
                                        lt.active_tool_name = None;
                                        lt.phase = if !lt.text.trim().is_empty() {
                                            "streaming".to_string()
                                        } else {
                                            "thinking".to_string()
                                        };
                                        if lt.recent_tool_events.len() >= MAX_LIVE_TURN_RECENT_TOOLS
                                        {
                                            lt.recent_tool_events.pop_front();
                                        }
                                        let event_text = text
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .or_else(|| {
                                                status
                                                    .as_deref()
                                                    .map(str::trim)
                                                    .filter(|s| !s.is_empty())
                                            })
                                            .or_else(|| {
                                                tool_name
                                                    .as_deref()
                                                    .map(str::trim)
                                                    .filter(|s| !s.is_empty())
                                            })
                                            .unwrap_or("completed")
                                            .to_string();
                                        lt.recent_tool_events.push_back(
                                            MobileAcpLiveTurnToolEvent {
                                                kind: "tool_result".to_string(),
                                                tool_name: tool_name.clone(),
                                                text: event_text,
                                                time: Utc::now().format("%H:%M:%S").to_string(),
                                            },
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }

                    event_bus.publish(
                        "acp:session_update",
                        json!({
                            "sessionId": session_id,
                            "threadId": thread_id,
                            "turnId": turn_id,
                            "engine": engine,
                            "kind": kind,
                            "text": text,
                            "toolName": tool_name,
                            "status": status,
                            "author": author,
                        }),
                    );
                }
                "permission_request" => {
                    if let Some(obj) = val.as_object_mut() {
                        obj.entry("threadId".to_string())
                            .or_insert_with(|| json!(thread_id));
                        obj.insert("turnId".to_string(), json!(turn_id));
                    }
                    event_bus.publish("acp:permission_request", val);
                }
                "session_closed" => {}
                _ => {}
            }
            return;
        }
    }

    // Plaintext fallback (only when a non-JSON chunk is emitted).
    let delta = String::from_utf8_lossy(data).to_string();
    if delta.is_empty() {
        return;
    }
    if let Ok(mut guard) = local_chat.lock() {
        if let Some(lt) = guard.live_turns.get_mut(thread_id) {
            if lt.turn_id == turn_id {
                if lt.ttft_ms.is_none() {
                    let elapsed = Utc::now()
                        .timestamp_millis()
                        .saturating_sub(lt.started_at_ms)
                        .max(0) as u64;
                    lt.ttft_ms = Some(elapsed);
                }
                lt.phase = "streaming".to_string();
                if lt.text.len().saturating_add(delta.len()) <= MAX_LIVE_TURN_TEXT_BYTES {
                    lt.text.push_str(&delta);
                }
            }
        }
    }
    event_bus.publish(
        "acp:session_update",
        json!({
            "threadId": thread_id,
            "turnId": turn_id,
            "kind": "text_delta",
            "text": delta,
        }),
    );
}

#[allow(clippy::too_many_arguments)]
async fn execute_supernode_bot_turn(
    state: Arc<MobileGatewayState>,
    bot: SharedBotSpec,
    thread_id: String,
    turn_id: String,
    prompt_text: String,
    caller_id_hex: String,
    model_override: Option<String>,
    effort_override: Option<String>,
) {
    let bot_handle = normalize_bot_handle(&bot.handle);
    let is_acp_bot =
        AcpEngineId::from_str_lossy(&bot.engine).is_some() && bot.command.is_empty();

    let final_result: Result<String, String> = if is_acp_bot {
        let (chunk_tx, mut chunk_rx) = mpsc::channel::<(ExecOutputChannel, Vec<u8>)>(64);
        let state_stream = Arc::clone(&state);
        let tid_stream = thread_id.clone();
        let turn_stream = turn_id.clone();
        let stream_pump = tokio::spawn(async move {
            while let Some((_ch, data)) = chunk_rx.recv().await {
                apply_acp_stream_chunk(
                    &state_stream.local_chat,
                    &state_stream.event_bus,
                    &tid_stream,
                    &turn_stream,
                    &data,
                );
            }
        });

        let req = RemoteAcpPromptRequest {
            bot_id: bot.id.clone(),
            thread_id: thread_id.clone(),
            engine: bot.engine.clone(),
            prompt: prompt_text,
            system_prompt: bot.system_prompt.clone(),
            model_id: model_override.or(bot.model_id.clone()),
            effort: effort_override.or(bot.effort.clone()),
            working_dir: bot.working_dir.clone(),
            permission_mode: Some(bot.permission_mode.clone()),
            author: Some(bot.name.clone()),
            bot_handle: Some(bot_handle.clone()),
            timeout_secs: Some(bot.timeout_secs.clamp(5, 1800)),
            permission_timeout_secs: None,
        };
        let outcome = state
            .runtime
            .bot_runner()
            .acp_runtime()
            .send_prompt(req, RpcStreamSender::new(chunk_tx))
            .await
            .map(|resp| resp.text)
            .map_err(|e| e.to_string());
        let _ = stream_pump.await;
        outcome
    } else {
        state
            .runtime
            .bot_runner()
            .trigger_bot_with_prompt(
                &bot.id,
                "mobile_rpc",
                Some(caller_id_hex),
                Some(prompt_text),
            )
            .await
            .map(|run| {
                if !run.stdout_log.trim().is_empty() {
                    run.stdout_log
                } else if !run.stderr_log.trim().is_empty() {
                    run.stderr_log
                } else {
                    run.summary
                }
            })
            .map_err(|e| e.to_string())
    };

    let (status_str, reply_text) = match final_result {
        Ok(text) => ("completed", text),
        Err(err) => ("error", format!("执行失败: {err}")),
    };

    let now_time = Utc::now().format("%H:%M").to_string();
    if let Ok(mut guard) = state.local_chat.lock() {
        // Only clear live_turn if it still belongs to this turn_id (prevents clobbering a newer turn).
        if guard
            .live_turns
            .get(&thread_id)
            .is_some_and(|lt| lt.turn_id == turn_id)
        {
            guard.live_turns.remove(&thread_id);
        }
        guard.next_item_seq = guard.next_item_seq.saturating_add(1);
        let assistant_seq = guard.next_item_seq;
        append_local_thread_item(
            &mut guard.threads,
            &thread_id,
            StoredLocalStreamItem {
                seq: assistant_seq,
                item: json!({
                    "type": "assistant",
                    "id": format!("msg_{}", hex::encode(csprng_bytes::<8>())),
                    "engine": bot.engine,
                    "author": bot_handle,
                    "time": now_time,
                    "text": reply_text,
                }),
            },
        );
    }

    state.event_bus.publish(
        "acp:turn_finished",
        json!({
            "threadId": thread_id,
            "turnId": turn_id,
            "botId": bot.id,
            "status": status_str,
            "text": reply_text,
        }),
    );
}

// ============================================================================
// Route 4: GET /api/mobile/v1/events (WebSocket Upgrade + since_seq Replay)
// ============================================================================

async fn handle_mobile_events(
    State(state): State<Arc<MobileGatewayState>>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    ws_result: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let now_ms = Utc::now().timestamp_millis();
    let path_and_query = uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or(uri.path());

    // 1. Authenticate BEFORE accepting WebSocket Upgrade (returns 401/403 on bad/revoked auth).
    let verified = match verify_mobile_http_auth(
        &state,
        &headers,
        &Method::GET,
        path_and_query,
        b"",
        Some(MeshScope::Read),
        now_ms,
    ) {
        Ok(v) => v,
        Err(err) => {
            return state.error_response(err.status, err.code, err.message, None);
        }
    };
    let nonce = verified.nonce;

    // 2. Parse query params (`routeNodeId` required, `sinceSeq` optional default 0).
    let mut route_node_hex: Option<String> = None;
    let mut since_seq: u64 = 0;
    if let Some(q) = uri.query() {
        for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
            match k.as_ref() {
                "routeNodeId" => route_node_hex = Some(v.into_owned()),
                "sinceSeq" => {
                    since_seq = match v.parse::<u64>() {
                        Ok(n) => n,
                        Err(_) => {
                            return state.error_response(
                                StatusCode::BAD_REQUEST,
                                "INVALID_PARAMS",
                                "invalid sinceSeq query parameter",
                                Some(&nonce),
                            );
                        }
                    };
                }
                _ => {}
            }
        }
    }

    let Some(route_hex) = route_node_hex else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "missing routeNodeId query parameter",
            Some(&nonce),
        );
    };
    let Ok(route_node_id) = NodeId::from_hex(route_hex.trim()) else {
        return state.error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_PARAMS",
            "invalid routeNodeId hex",
            Some(&nonce),
        );
    };

    // 3. Require valid WebSocket Upgrade headers.
    let ws = match ws_result {
        Ok(upgrade) => upgrade,
        Err(err) => {
            return state.error_response(
                StatusCode::UPGRADE_REQUIRED,
                "INVALID_PARAMS",
                format!("WebSocket upgrade required: {err}"),
                Some(&nonce),
            );
        }
    };

    let state_ws = Arc::clone(&state);
    let mut resp = ws.on_upgrade(move |socket| {
        run_mobile_events_websocket(state_ws, socket, verified, route_node_id, since_seq)
    });

    // Attach SuperNode response signature headers on HTTP 101 Switching Protocols (Spec §2.3.2).
    state.attach_signed_headers(&mut resp, &nonce, StatusCode::SWITCHING_PROTOCOLS);
    resp
}

async fn wait_kick(rx: &mut watch::Receiver<Option<MobileKickReason>>) -> MobileKickReason {
    if let Some(reason) = *rx.borrow() {
        return reason;
    }
    loop {
        if rx.changed().await.is_err() {
            return MobileKickReason::Revoked;
        }
        if let Some(reason) = *rx.borrow() {
            return reason;
        }
    }
}

enum WsSendOutcome {
    Sent,
    Kicked(MobileKickReason),
    Failed,
}

async fn send_ws_msg_bounded(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    kick_rx: &mut watch::Receiver<Option<MobileKickReason>>,
    msg: Message,
) -> WsSendOutcome {
    if let Some(reason) = *kick_rx.borrow() {
        return WsSendOutcome::Kicked(reason);
    }
    tokio::select! {
        biased;
        reason = wait_kick(kick_rx) => WsSendOutcome::Kicked(reason),
        res = tokio::time::timeout(WS_WRITE_TIMEOUT, sender.send(msg)) => {
            match res {
                Ok(Ok(())) => WsSendOutcome::Sent,
                Ok(Err(_)) | Err(_) => WsSendOutcome::Failed,
            }
        }
    }
}

async fn send_ws_json_bounded(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    kick_rx: &mut watch::Receiver<Option<MobileKickReason>>,
    frame: &MobileWsDownlinkFrame,
) -> WsSendOutcome {
    let Ok(text) = serde_json::to_string(frame) else {
        return WsSendOutcome::Failed;
    };
    send_ws_msg_bounded(sender, kick_rx, Message::Text(text.into())).await
}

async fn close_ws_with_reason(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    reason: MobileKickReason,
) {
    let close_frame = match reason {
        MobileKickReason::Revoked => CloseFrame {
            code: 4003,
            reason: "NODE_REVOKED".into(),
        },
        MobileKickReason::SlowConsumer => CloseFrame {
            code: 4008,
            reason: "SLOW_CONSUMER".into(),
        },
    };
    let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, sender.send(Message::Close(Some(close_frame))))
        .await;
}

async fn run_mobile_events_websocket(
    state: Arc<MobileGatewayState>,
    socket: WebSocket,
    verified: VerifiedMobileCaller,
    route_node_id: NodeId,
    since_seq: u64,
) {
    // Ensure the single shared 250ms revocation watcher is running (zero per-connection snapshot cloning).
    state.ensure_revocation_watcher_started();

    let mobile_node_id = verified.caller_cert.node_id();
    let mobile_node_hex = mobile_node_id.to_hex();
    let caller_x25519_pub = verified.caller_cert.leaf.payload.enc_pubkey;
    let route_hex = route_node_id.to_hex();
    let is_super_node_route = route_node_id == state.super_node_id();

    let (mut ws_tx, mut ws_rx) = socket.split();

    let mut sub_handle = match state.bridge_hub.subscribe_mobile_events(
        route_node_id,
        &verified.caller_cert,
        verified.caller_cert_b64,
        since_seq,
    ) {
        Ok(h) => h,
        Err(_) => {
            let _ = tokio::time::timeout(
                WS_CLOSE_TIMEOUT,
                ws_tx.send(Message::Close(Some(CloseFrame {
                    code: 1013,
                    reason: "TOO_MANY_SUBSCRIPTIONS".into(),
                }))),
            )
            .await;
            return;
        }
    };

    // Single initial revocation check covering both direct & issuing-Admin cascade revocation.
    if state.bridge_hub.is_mobile_node_revoked(&mobile_node_id)
        || state
            .runtime
            .mesh_node()
            .revocations_snapshot()
            .is_cert_bundle_revoked(&verified.caller_cert)
    {
        close_ws_with_reason(&mut ws_tx, MobileKickReason::Revoked).await;
        sub_handle.unsubscribe();
        return;
    }

    let workstation_online = if is_super_node_route {
        true
    } else {
        state.bridge_hub.is_workstation_online(&route_node_id)
    };

    match send_ws_json_bounded(
        &mut ws_tx,
        &mut sub_handle.kick_rx,
        &MobileWsDownlinkFrame::Connected {
            route_node_id: route_hex.clone(),
            workstation_online,
            server_time_ms: Utc::now().timestamp_millis(),
        },
    )
    .await
    {
        WsSendOutcome::Sent => {}
        WsSendOutcome::Kicked(reason) => {
            close_ws_with_reason(&mut ws_tx, reason).await;
            sub_handle.unsubscribe();
            return;
        }
        WsSendOutcome::Failed => {
            sub_handle.unsubscribe();
            return;
        }
    }

    // Pre-derive the s2c ChaCha20Poly1305 cipher ONCE for SuperNode local bot streams (avoids per-event X25519).
    let mesh_id = state.mesh_id();
    let super_id = state.super_node_id();
    let mesh_id_hex = mesh_id.to_hex();
    let super_id_hex = super_id.to_hex();
    let mut supernode_cipher: Option<ChaCha20Poly1305> = None;
    let mut supernode_live_rx: Option<broadcast::Receiver<SuperNodeSeqEvent>> = None;
    let mut last_sent_super_seq = since_seq;

    if is_super_node_route {
        let my_x25519 = state.device_keys.x25519_secret();
        let Ok(key) = derive_mobile_e2ee_key(
            &my_x25519,
            &caller_x25519_pub,
            MOBILE_E2EE_DIR_S2C,
            &mesh_id,
            &super_id,
            &mobile_node_id,
        ) else {
            sub_handle.unsubscribe();
            return;
        };
        let Ok(cipher) = ChaCha20Poly1305::new_from_slice(&*key) else {
            sub_handle.unsubscribe();
            return;
        };

        match state.event_bus.subscribe_from(since_seq) {
            SuperNodeReplayPlan::ReplayGap {
                oldest_available_seq,
                latest_seq,
                live_rx,
            } => {
                let inner = MobileEventInnerPayload::ReplayGap {
                    oldest_available_seq,
                    latest_seq,
                };
                if let Ok(pt) = serde_json::to_vec(&inner) {
                    if let Ok(e2ee) = seal_mobile_e2ee_with_cipher(
                        &cipher,
                        &mesh_id_hex,
                        &super_id_hex,
                        &mobile_node_hex,
                        Utc::now().timestamp_millis(),
                        csprng_bytes::<12>(),
                        &pt,
                    ) {
                        match send_ws_json_bounded(
                            &mut ws_tx,
                            &mut sub_handle.kick_rx,
                            &MobileWsDownlinkFrame::E2eeEvent {
                                route_node_id: route_hex.clone(),
                                seq: latest_seq,
                                e2ee,
                            },
                        )
                        .await
                        {
                            WsSendOutcome::Sent => {}
                            WsSendOutcome::Kicked(reason) => {
                                close_ws_with_reason(&mut ws_tx, reason).await;
                                sub_handle.unsubscribe();
                                return;
                            }
                            WsSendOutcome::Failed => {
                                sub_handle.unsubscribe();
                                return;
                            }
                        }
                    }
                }
                last_sent_super_seq = latest_seq;
                supernode_live_rx = Some(live_rx);
            }
            SuperNodeReplayPlan::Events { events, live_rx } => {
                for ev in events {
                    match send_supernode_e2ee_event(
                        &mut ws_tx,
                        &mut sub_handle.kick_rx,
                        &cipher,
                        &mesh_id_hex,
                        &super_id_hex,
                        &mobile_node_hex,
                        &route_hex,
                        &ev,
                    )
                    .await
                    {
                        WsSendOutcome::Sent => {
                            last_sent_super_seq = last_sent_super_seq.max(ev.seq);
                        }
                        WsSendOutcome::Kicked(reason) => {
                            close_ws_with_reason(&mut ws_tx, reason).await;
                            sub_handle.unsubscribe();
                            return;
                        }
                        WsSendOutcome::Failed => {
                            sub_handle.unsubscribe();
                            return;
                        }
                    }
                }
                supernode_live_rx = Some(live_rx);
            }
        }
        supernode_cipher = Some(cipher);
    }

    let mut keepalive_tick = tokio::time::interval(state.ws_keepalive_interval);
    keepalive_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    keepalive_tick.tick().await;

    loop {
        tokio::select! {
            biased;
            reason = wait_kick(&mut sub_handle.kick_rx) => {
                close_ws_with_reason(&mut ws_tx, reason).await;
                break;
            }
            maybe_frame = sub_handle.rx.recv() => {
                let Some(frame) = maybe_frame else { break };
                match send_ws_json_bounded(&mut ws_tx, &mut sub_handle.kick_rx, &frame).await {
                    WsSendOutcome::Sent => {}
                    WsSendOutcome::Kicked(reason) => {
                        close_ws_with_reason(&mut ws_tx, reason).await;
                        break;
                    }
                    WsSendOutcome::Failed => break,
                }
            }
            super_ev = recv_opt_broadcast(&mut supernode_live_rx) => {
                let Some(ref cipher) = supernode_cipher else { break };
                match super_ev {
                    Ok(ev) => {
                        if ev.seq <= last_sent_super_seq {
                            continue;
                        }
                        match send_supernode_e2ee_event(
                            &mut ws_tx,
                            &mut sub_handle.kick_rx,
                            cipher,
                            &mesh_id_hex,
                            &super_id_hex,
                            &mobile_node_hex,
                            &route_hex,
                            &ev,
                        )
                        .await
                        {
                            WsSendOutcome::Sent => {
                                last_sent_super_seq = ev.seq;
                            }
                            WsSendOutcome::Kicked(reason) => {
                                close_ws_with_reason(&mut ws_tx, reason).await;
                                break;
                            }
                            WsSendOutcome::Failed => break,
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let latest_seq = state.event_bus.latest_seq();
                        let oldest_available = state.event_bus.oldest_available_seq();
                        let inner = MobileEventInnerPayload::ReplayGap {
                            oldest_available_seq: oldest_available,
                            latest_seq,
                        };
                        if let Ok(pt) = serde_json::to_vec(&inner) {
                            if let Ok(e2ee) = seal_mobile_e2ee_with_cipher(
                                cipher,
                                &mesh_id_hex,
                                &super_id_hex,
                                &mobile_node_hex,
                                Utc::now().timestamp_millis(),
                                csprng_bytes::<12>(),
                                &pt,
                            ) {
                                match send_ws_json_bounded(
                                    &mut ws_tx,
                                    &mut sub_handle.kick_rx,
                                    &MobileWsDownlinkFrame::E2eeEvent {
                                        route_node_id: route_hex.clone(),
                                        seq: latest_seq,
                                        e2ee,
                                    },
                                )
                                .await
                                {
                                    WsSendOutcome::Sent => {}
                                    WsSendOutcome::Kicked(reason) => {
                                        close_ws_with_reason(&mut ws_tx, reason).await;
                                        break;
                                    }
                                    WsSendOutcome::Failed => break,
                                }
                            }
                        }
                        last_sent_super_seq = latest_seq;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = keepalive_tick.tick() => {
                let ka = MobileWsDownlinkFrame::Keepalive {
                    server_time_ms: Utc::now().timestamp_millis(),
                };
                match send_ws_json_bounded(&mut ws_tx, &mut sub_handle.kick_rx, &ka).await {
                    WsSendOutcome::Sent => {}
                    WsSendOutcome::Kicked(reason) => {
                        close_ws_with_reason(&mut ws_tx, reason).await;
                        break;
                    }
                    WsSendOutcome::Failed => break,
                }
                match send_ws_msg_bounded(&mut ws_tx, &mut sub_handle.kick_rx, Message::Ping(Vec::new().into())).await {
                    WsSendOutcome::Sent => {}
                    WsSendOutcome::Kicked(reason) => {
                        close_ws_with_reason(&mut ws_tx, reason).await;
                        break;
                    }
                    WsSendOutcome::Failed => break,
                }
            }
            inbound = ws_rx.next() => {
                match inbound {
                    Some(Ok(Message::Ping(payload))) => {
                        match send_ws_msg_bounded(&mut ws_tx, &mut sub_handle.kick_rx, Message::Pong(payload)).await {
                            WsSendOutcome::Sent => {}
                            WsSendOutcome::Kicked(reason) => {
                                close_ws_with_reason(&mut ws_tx, reason).await;
                                break;
                            }
                            WsSendOutcome::Failed => break,
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }

    sub_handle.unsubscribe();
}

async fn recv_opt_broadcast(
    rx: &mut Option<broadcast::Receiver<SuperNodeSeqEvent>>,
) -> Result<SuperNodeSeqEvent, broadcast::error::RecvError> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_supernode_e2ee_event(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    kick_rx: &mut watch::Receiver<Option<MobileKickReason>>,
    cipher: &ChaCha20Poly1305,
    mesh_id_hex: &str,
    super_id_hex: &str,
    mobile_node_hex: &str,
    route_hex: &str,
    ev: &SuperNodeSeqEvent,
) -> WsSendOutcome {
    let inner = MobileEventInnerPayload::Event {
        seq: ev.seq,
        timestamp: ev.timestamp.clone(),
        event: ev.event.clone(),
        payload: ev.payload.clone(),
    };
    let Ok(pt) = serde_json::to_vec(&inner) else {
        return WsSendOutcome::Failed;
    };
    let Ok(e2ee) = seal_mobile_e2ee_with_cipher(
        cipher,
        mesh_id_hex,
        super_id_hex,
        mobile_node_hex,
        Utc::now().timestamp_millis(),
        csprng_bytes::<12>(),
        &pt,
    ) else {
        return WsSendOutcome::Failed;
    };

    send_ws_json_bounded(
        ws_tx,
        kick_rx,
        &MobileWsDownlinkFrame::E2eeEvent {
            route_node_id: route_hex.to_string(),
            seq: ev.seq,
            e2ee,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn e2ee_x963_chacha20_poly1305_roundtrip_and_direction_isolation() {
        let mesh_id = MeshId([0x11u8; 32]);
        let kp_mobile = DeviceKeypair::from_raw([0x22u8; 32], [0x33u8; 32]);
        let kp_server = DeviceKeypair::from_raw([0x44u8; 32], [0x55u8; 32]);
        let nonce = [
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
        ];
        let ts_ms = 1_765_955_123_456i64;
        let plaintext = br#"{"id":"req-1","method":"list_bots","params":{}}"#;

        let env = seal_mobile_e2ee_envelope_with_nonce(
            &kp_mobile.x25519_secret(),
            &kp_server.enc_pubkey(),
            MOBILE_E2EE_DIR_C2S,
            &mesh_id,
            &kp_mobile.node_id(),
            &kp_server.node_id(),
            ts_ms,
            nonce,
            plaintext,
        )
        .expect("seal c2s envelope");

        let raw_ct = URL_SAFE_NO_PAD.decode(&env.ciphertext_b64).unwrap();
        assert_eq!(raw_ct.len(), plaintext.len() + 16);

        let opened = open_mobile_e2ee_envelope(
            &kp_server.x25519_secret(),
            &kp_mobile.enc_pubkey(),
            MOBILE_E2EE_DIR_C2S,
            &mesh_id,
            &kp_mobile.node_id(),
            &kp_server.node_id(),
            ts_ms + 500,
            &env,
        )
        .expect("open c2s envelope");
        assert_eq!(opened, plaintext);

        assert!(open_mobile_e2ee_envelope(
            &kp_server.x25519_secret(),
            &kp_mobile.enc_pubkey(),
            MOBILE_E2EE_DIR_S2C,
            &mesh_id,
            &kp_mobile.node_id(),
            &kp_server.node_id(),
            ts_ms + 500,
            &env,
        )
        .is_err());

        assert!(derive_mobile_e2ee_key(
            &kp_server.x25519_secret(),
            &[0u8; 32],
            MOBILE_E2EE_DIR_C2S,
            &mesh_id,
            &kp_mobile.node_id(),
            &kp_server.node_id(),
        )
        .is_err());
    }

    #[test]
    fn mobile_rpc_whitelist_is_strict_default_deny() {
        for forbidden in [
            "pty_spawn",
            "pty_write",
            "read_local_file",
            "git_diff_summary",
            "set_repo_firewall",
            "worktree_create",
            "bot_delete",
            "bot_upsert",
            "exec",
            "hub_push_events",
            "",
        ] {
            assert!(
                required_mobile_rpc_scope(forbidden).is_none(),
                "method '{forbidden}' must not be whitelisted"
            );
        }
        assert_eq!(
            required_mobile_rpc_scope("list_bots"),
            Some(MeshScope::Read)
        );
        assert_eq!(
            required_mobile_rpc_scope("enqueue_thread_prompt"),
            Some(MeshScope::Interact)
        );
        assert_eq!(
            required_mobile_rpc_scope("submit_todo_decision"),
            Some(MeshScope::Approve)
        );
    }

    #[test]
    fn supernode_event_bus_replays_and_detects_gap_including_restart_and_zero_overflow() {
        let bus = SuperNodeMobileEventBus::new(8);
        for i in 1..=10u64 {
            let seq = bus.publish("acp:session_update", json!({ "n": i }));
            assert_eq!(seq, i);
        }
        // Buffer retains seq 3..=10 (oldest_available = 3).
        // 1. since_seq = 1 => 1 + 1 < 3 => ReplayGap!
        match bus.subscribe_from(1) {
            SuperNodeReplayPlan::ReplayGap {
                oldest_available_seq,
                latest_seq,
                ..
            } => {
                assert_eq!(oldest_available_seq, 3);
                assert_eq!(latest_seq, 10);
            }
            _ => panic!("expected ReplayGap for since_seq=1"),
        }
        // 2. since_seq = 0 after overflow (oldest_available = 3 > 1) => ReplayGap!
        match bus.subscribe_from(0) {
            SuperNodeReplayPlan::ReplayGap {
                oldest_available_seq,
                latest_seq,
                ..
            } => {
                assert_eq!(oldest_available_seq, 3);
                assert_eq!(latest_seq, 10);
            }
            _ => panic!("expected ReplayGap for since_seq=0 when ring overflowed"),
        }
        // 3. since_seq > latest_seq (simulates client reconnecting after server restart) => ReplayGap!
        match bus.subscribe_from(999) {
            SuperNodeReplayPlan::ReplayGap {
                oldest_available_seq,
                latest_seq,
                ..
            } => {
                assert_eq!(oldest_available_seq, 3);
                assert_eq!(latest_seq, 10);
            }
            _ => panic!("expected ReplayGap for since_seq > latest_seq"),
        }
        // 4. since_seq = 2 => 2 + 1 == 3 => exact contiguous replay of 3..=10!
        match bus.subscribe_from(2) {
            SuperNodeReplayPlan::Events { events, .. } => {
                assert_eq!(events.len(), 8);
                assert_eq!(events.first().unwrap().seq, 3);
                assert_eq!(events.last().unwrap().seq, 10);
            }
            _ => panic!("expected contiguous replay for since_seq=2"),
        }
    }

    #[test]
    fn ip_rate_limiter_enforces_10_per_60s_window_and_rejects_spoofed_headers() {
        let limiter = IpRateLimiter::new(10, 60_000);
        let t0 = 1_765_955_000_000i64;
        for i in 0..10 {
            assert!(limiter.check_and_record("198.51.100.10", t0 + i * 100));
        }
        assert!(!limiter.check_and_record("198.51.100.10", t0 + 5_000));
        assert!(limiter.check_and_record("198.51.100.11", t0 + 5_000));
        assert!(limiter.check_and_record("198.51.100.10", t0 + 60_001));

        // Spoofing check: rightmost valid IP in X-Forwarded-For wins over leftmost client spoof & X-Real-IP.
        let mut hdrs = HeaderMap::new();
        hdrs.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 198.51.100.99"),
        );
        hdrs.insert("x-real-ip", HeaderValue::from_static("9.9.9.9"));
        let loopback = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 55555)));
        assert_eq!(
            extract_client_ip_key(Some(&loopback), &hdrs),
            "198.51.100.99"
        );

        // Missing ConnectInfo fails closed and ignores forwarded headers.
        assert_eq!(extract_client_ip_key(None, &hdrs), "direct-unknown");

        // Non-loopback peer ignores forwarded headers and uses socket IP.
        let remote = ConnectInfo(SocketAddr::from(([203, 0, 113, 5], 44321)));
        assert_eq!(extract_client_ip_key(Some(&remote), &hdrs), "203.0.113.5");

        // Multiple X-Forwarded-For headers: rightmost header's rightmost valid IP wins.
        let mut multi_hdrs = HeaderMap::new();
        multi_hdrs.append("x-forwarded-for", HeaderValue::from_static("10.0.0.1"));
        multi_hdrs.append(
            "x-forwarded-for",
            HeaderValue::from_static("192.0.2.5, 198.51.100.42"),
        );
        assert_eq!(
            extract_client_ip_key(Some(&loopback), &multi_hdrs),
            "198.51.100.42"
        );
    }

    #[test]
    fn acp_stream_chunk_parses_structured_json_events_and_enforces_1mib_cap() {
        let chat = Mutex::new(SuperNodeLocalChatState::default());
        let bus = SuperNodeMobileEventBus::new(32);
        let tid = "bot-thread-ops-hk";
        let turn_id = "turn-1";

        chat.lock().unwrap().live_turns.insert(
            tid.to_string(),
            LocalLiveTurnState {
                turn_id: turn_id.to_string(),
                thread_id: tid.to_string(),
                engine: "CLAUDE".to_string(),
                author: "@ops-hk".to_string(),
                started_at_ms: 1_765_955_000_000,
                ttft_ms: None,
                phase: "thinking".to_string(),
                text: String::new(),
                thought: String::new(),
                active_tool_name: None,
                total_tool_calls: 0,
                recent_tool_events: VecDeque::new(),
            },
        );

        // 1. thought_delta updates thought (NOT text)
        apply_acp_stream_chunk(
            &chat,
            &bus,
            tid,
            turn_id,
            br#"{"event":"session_update","kind":"thought_delta","text":"checking disk"}"#,
        );
        // 2. tool_call updates phase/tool metrics
        apply_acp_stream_chunk(
            &chat,
            &bus,
            tid,
            turn_id,
            br#"{"event":"session_update","kind":"tool_call","toolName":"df","status":"running"}"#,
        );
        // 3. permission_request publishes acp:permission_request and NEVER pollutes text
        apply_acp_stream_chunk(
            &chat,
            &bus,
            tid,
            turn_id,
            br#"{"event":"permission_request","requestId":"perm-1","title":"Restart nginx"}"#,
        );
        // 4. tool_result clears active_tool_name and restores phase from "tool" -> "thinking"
        apply_acp_stream_chunk(
            &chat,
            &bus,
            tid,
            turn_id,
            br#"{"event":"session_update","sessionId":"sess-1","engine":"CLAUDE","author":"@ops-hk","kind":"tool_result","toolName":"df","status":"completed","text":"ok"}"#,
        );
        {
            let mid_snap = chat
                .lock()
                .unwrap()
                .live_turns
                .get(tid)
                .unwrap()
                .to_snapshot();
            assert_eq!(mid_snap.phase, "thinking");
            assert_eq!(mid_snap.active_tool_name, None);
        }
        // 5. text_delta updates text & phase = streaming
        apply_acp_stream_chunk(
            &chat,
            &bus,
            tid,
            turn_id,
            br#"{"event":"session_update","sessionId":"sess-1","engine":"CLAUDE","author":"@ops-hk","kind":"text_delta","text":"Disk is healthy."}"#,
        );
        // 6. session_closed is ignored cleanly
        apply_acp_stream_chunk(&chat, &bus, tid, turn_id, br#"{"event":"session_closed"}"#);
        // 7. Oversized delta (> 1 MiB) is clamped without panicking or exceeding MAX_LIVE_TURN_TEXT_BYTES
        let huge = serde_json::to_vec(&json!({
            "event": "session_update",
            "kind": "text_delta",
            "text": "x".repeat(MAX_LIVE_TURN_TEXT_BYTES + 64),
        }))
        .unwrap();
        apply_acp_stream_chunk(&chat, &bus, tid, turn_id, &huge);

        let snap = chat
            .lock()
            .unwrap()
            .live_turns
            .get(tid)
            .unwrap()
            .to_snapshot();
        assert_eq!(snap.thought, "checking disk");
        assert_eq!(snap.text, "Disk is healthy.");
        assert_eq!(snap.phase, "streaming");
        assert_eq!(snap.total_tool_calls, 1);
        assert_eq!(snap.active_tool_name, None);
        assert_eq!(snap.recent_tool_events.len(), 2);
        assert!(snap.ttft_ms.is_some());

        // Verify serialized recentToolEvents match AcpLiveTurnToolEvent (`kind`, `toolName`, non-null `text`, `time`)!
        let snap_json = serde_json::to_value(&snap).unwrap();
        let ev0 = &snap_json["recentToolEvents"][0];
        assert_eq!(ev0["kind"], "tool_call");
        assert_eq!(ev0["toolName"], "df");
        assert_eq!(ev0["text"], "df");
        assert!(ev0["time"].is_string());
        assert!(ev0.get("status").is_none());

        let ev1 = &snap_json["recentToolEvents"][1];
        assert_eq!(ev1["kind"], "tool_result");
        assert_eq!(ev1["toolName"], "df");
        assert_eq!(ev1["text"], "ok");
        assert!(ev1["time"].is_string());
        assert!(ev1.get("status").is_none());

        match bus.subscribe_from(0) {
            SuperNodeReplayPlan::Events { events, .. } => {
                assert!(events.iter().any(|e| e.event == "acp:permission_request"
                    && e.payload["requestId"] == "perm-1"));
                assert!(events.iter().any(|e| e.event == "acp:session_update"
                    && e.payload["kind"] == "text_delta"
                    && e.payload["text"] == "Disk is healthy."
                    && e.payload["sessionId"] == "sess-1"
                    && e.payload["engine"] == "CLAUDE"
                    && e.payload["author"] == "@ops-hk"));
                assert!(!events.iter().any(|e| e.event == "session_closed"));
            }
            _ => panic!("expected buffered events"),
        }
    }
}

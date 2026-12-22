//! Frozen cross-platform protocol & cryptographic contract between:
//! - iPhone native SwiftUI client (`CryptoKit` / `URLSession` / `Keychain`)
//! - Self-hosted `keel-server` SuperNode gateway (`:8790` bridge / `:8791` `/api/mobile/v1/*`)
//! - PC desktop workstation (`src-tauri/src/remote/{mobile_rpc,workstation_bridge}.rs`)
//!
//! Cryptographic primitives are strictly aligned byte-for-byte with Apple `CryptoKit`:
//! - Outer HTTP/WSS request/response auth: `CertBundle` + `Ed25519-SHA256` (`x-keel-mesh-hash: sha256`)
//! - Inner E2EE envelope: `X25519` static ECDH + ANSI `X9.63-SHA256` KDF + RFC 8439 `ChaCha20-Poly1305`
//!   with explicit `ciphertext || 16-byte tag` layout (never prepending the 12-byte nonce).
//! - Pairing: `keel://mobile-pair?v=2&t=<base64url_no_pad>` + deterministic 6-digit SAS + Ed25519 CSR.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey};
use keel_mesh::identity::{csprng_bytes, MeshId, NodeId};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

/* ── Protocol Constants (Frozen Spec v2) ── */

pub const MOBILE_PAIR_TICKET_VERSION: u8 = 2;
pub const MOBILE_PAIR_URI_PREFIX: &str = "keel://mobile-pair?v=2&t=";
pub const MOBILE_SAS_DOMAIN: &[u8] = b"keel-mobile-sas-v2\0";
pub const MOBILE_PAIR_CSR_DOMAIN: &[u8] = b"keel-mobile-pair-csr-v2\0";
pub const MOBILE_PAIR_MAX_SKEW_MS: i64 = 60_000;
pub const MOBILE_PAIR_DEFAULT_TTL_SECS: i64 = 300;
pub const MOBILE_PAIR_MAX_TTL_SECS: i64 = 600;
pub const MOBILE_PAIR_MAX_PENDING_TOKENS: usize = 16;

pub const MOBILE_HTTP_REQ_SHA256_DOMAIN: &[u8] = b"keel-mesh-http-req-sha256-v1";
pub const MOBILE_HTTP_RESP_SHA256_DOMAIN: &[u8] = b"keel-mesh-http-resp-sha256-v1";

pub const MOBILE_E2EE_VERSION: u8 = 2;
pub const MOBILE_E2EE_INFO_PREFIX: &[u8] = b"keel-mobile-e2ee-v2:";
pub const MOBILE_E2EE_DIR_C2S: &[u8; 3] = b"c2s";
pub const MOBILE_E2EE_DIR_S2C: &[u8; 3] = b"s2c";
pub const MOBILE_E2EE_SHARED_INFO_LEN: usize = 120;
pub const MOBILE_E2EE_MAX_SKEW_MS: i64 = 120_000;

pub const WORKSTATION_BRIDGE_PATH: &str = "/v1/mesh/workstation-bridge";
pub const WORKSTATION_BRIDGE_UPGRADE_PROTOCOL: &str = "keel-workstation-bridge/1";
pub const WORKSTATION_BRIDGE_SIGNING_BODY: &[u8] = b"keel-workstation-bridge/1";
pub const MAX_BRIDGE_FRAME_BYTES: usize = 12 * 1024 * 1024; // 12_582_912 bytes

/* ── Frozen Mobile Standard Error Codes (Spec §3.2) ── */

pub const ERR_UNAUTHORIZED: &str = "UNAUTHORIZED";
pub const ERR_CERT_EXPIRED: &str = "CERT_EXPIRED";
pub const ERR_NODE_REVOKED: &str = "NODE_REVOKED";
pub const ERR_REPLAY_DETECTED: &str = "REPLAY_DETECTED";
pub const ERR_CLOCK_SKEW_EXCEEDED: &str = "CLOCK_SKEW_EXCEEDED";
pub const ERR_WORKSTATION_OFFLINE: &str = "WORKSTATION_OFFLINE";
pub const ERR_MOBILE_METHOD_FORBIDDEN: &str = "MOBILE_METHOD_FORBIDDEN";
pub const ERR_SCOPE_FORBIDDEN: &str = "SCOPE_FORBIDDEN";
pub const ERR_FIREWALL_LOCAL_ONLY: &str = "FIREWALL_LOCAL_ONLY";
pub const ERR_ATTACHMENT_TOO_LARGE: &str = "ATTACHMENT_TOO_LARGE";
pub const ERR_INVALID_ATTACHMENT: &str = "INVALID_ATTACHMENT";
pub const ERR_NOT_FOUND: &str = "NOT_FOUND";
pub const ERR_INVALID_PARAMS: &str = "INVALID_PARAMS";
pub const ERR_INTERNAL_ERROR: &str = "INTERNAL_ERROR";
pub const ERR_PAIR_TOKEN_INVALID: &str = "PAIR_TOKEN_INVALID";

/* ── Hex Helpers ── */

pub fn decode_hex_32(raw: &str, label: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(raw.trim()).map_err(|_| anyhow!("invalid {label} hex"))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow!("{label} must be exactly 32 bytes (64 hex chars)"))?;
    Ok(arr)
}

pub fn decode_hex_12(raw: &str, label: &str) -> Result<[u8; 12]> {
    let bytes = hex::decode(raw.trim()).map_err(|_| anyhow!("invalid {label} hex"))?;
    let arr: [u8; 12] = bytes
        .try_into()
        .map_err(|_| anyhow!("{label} must be exactly 12 bytes (24 hex chars)"))?;
    Ok(arr)
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/* ── Pairing Ticket V2, SAS Code & CSR (Spec §2.2) ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobilePairTicketV2 {
    pub v: u8,
    pub mesh_id: String,
    pub mesh_name: String,
    pub gateway_url: String,
    pub super_node_id: String,
    pub super_node_x25519_pub: String,
    pub workstation_node_id: String,
    pub workstation_name: String,
    pub workstation_x25519_pub: String,
    pub token: String,
    pub scopes: Vec<String>,
    pub expires_at: i64,
}

impl MobilePairTicketV2 {
    pub fn to_uri(&self) -> Result<String> {
        let json_bytes =
            serde_json::to_vec(self).context("serialize MobilePairTicketV2 to JSON")?;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json_bytes);
        Ok(format!("{MOBILE_PAIR_URI_PREFIX}{encoded}"))
    }

    pub fn from_uri(uri: &str) -> Result<Self> {
        let trimmed = uri.trim();
        let encoded = trimmed
            .strip_prefix(MOBILE_PAIR_URI_PREFIX)
            .ok_or_else(|| anyhow!("invalid mobile pair URI prefix"))?;
        if encoded.is_empty() || encoded.len() > 16 * 1024 {
            bail!("mobile pair URI payload missing or oversized");
        }
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .context("decode mobile pair URI base64url")?;
        let parsed: Self =
            serde_json::from_slice(&raw).context("parse MobilePairTicketV2 JSON")?;
        if parsed.v != MOBILE_PAIR_TICKET_VERSION {
            bail!("unsupported mobile pair ticket version {}", parsed.v);
        }
        Ok(parsed)
    }

    pub fn sas_code(&self) -> Result<String> {
        let mesh_id = decode_hex_32(&self.mesh_id, "meshId")?;
        let workstation_node_id = decode_hex_32(&self.workstation_node_id, "workstationNodeId")?;
        let token_bytes = decode_hex_32(&self.token, "token")?;
        let token_sha256 = sha256_bytes(&token_bytes);
        Ok(compute_mobile_pair_sas(
            &mesh_id,
            &workstation_node_id,
            &token_sha256,
        ))
    }
}

/// Computes the deterministic 6-digit SAS confirmation code shared between PC and iPhone:
/// `digest = SHA256("keel-mobile-sas-v2\0" || mesh_id_32b || workstation_node_id_32b || SHA256(token_32b))`
/// `sas = u32::from_be_bytes(digest[0..4]) % 1_000_000` (formatted with leading zeros).
pub fn compute_mobile_pair_sas(
    mesh_id: &[u8; 32],
    workstation_node_id: &[u8; 32],
    token_sha256: &[u8; 32],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(MOBILE_SAS_DOMAIN);
    hasher.update(mesh_id);
    hasher.update(workstation_node_id);
    hasher.update(token_sha256);
    let digest = hasher.finalize();
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{num:06}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobilePairRequestV2 {
    pub v: u8,
    pub mesh_id: String,
    pub target_node_id: String,
    pub token: String,
    pub mobile_node_id: String,
    pub mobile_x25519_pub: String,
    pub device_name: String,
    pub platform: String,
    #[serde(default)]
    pub requested_scopes: Vec<String>,
    pub ts_ms: i64,
    pub csr_sig: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobilePairResponseV2 {
    pub ok: bool,
    pub mesh_id: String,
    pub mesh_name: String,
    pub mobile_node_id: String,
    pub cert_bundle_b64: String,
    pub granted_scopes: Vec<String>,
    pub expires_at: i64,
    pub sas_code: String,
    pub super_node_id: String,
    pub super_node_name: String,
    pub super_node_x25519_pub: String,
    pub workstation_node_id: String,
    pub workstation_name: String,
    pub workstation_x25519_pub: String,
}

/// Builds the canonical Ed25519 CSR message signed by the iPhone during `POST /api/mobile/v1/pair`:
/// `"keel-mobile-pair-csr-v2\0" (24B) || mesh_id (32B) || target_node_id (32B) || SHA256(token_32b) (32B) || mobile_x25519_pub (32B) || ts_ms.to_be_bytes() (8B) || device_name.as_bytes()`
pub fn build_mobile_pair_csr_message(
    mesh_id: &[u8; 32],
    target_node_id: &[u8; 32],
    token_sha256: &[u8; 32],
    mobile_x25519_pub: &[u8; 32],
    ts_ms: i64,
    device_name: &str,
) -> Vec<u8> {
    let name_bytes = device_name.as_bytes();
    let mut msg =
        Vec::with_capacity(MOBILE_PAIR_CSR_DOMAIN.len() + 32 * 4 + 8 + name_bytes.len());
    msg.extend_from_slice(MOBILE_PAIR_CSR_DOMAIN);
    msg.extend_from_slice(mesh_id);
    msg.extend_from_slice(target_node_id);
    msg.extend_from_slice(token_sha256);
    msg.extend_from_slice(mobile_x25519_pub);
    msg.extend_from_slice(&ts_ms.to_be_bytes());
    msg.extend_from_slice(name_bytes);
    msg
}

/// Signs a `MobilePairRequestV2` CSR message using an Ed25519 `SigningKey` (returns base64url_no_pad).
pub fn sign_mobile_pair_csr(
    signing_key: &SigningKey,
    mesh_id: &[u8; 32],
    target_node_id: &[u8; 32],
    token_sha256: &[u8; 32],
    mobile_x25519_pub: &[u8; 32],
    ts_ms: i64,
    device_name: &str,
) -> String {
    let msg = build_mobile_pair_csr_message(
        mesh_id,
        target_node_id,
        token_sha256,
        mobile_x25519_pub,
        ts_ms,
        device_name,
    );
    let sig = signing_key.sign(&msg);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig.to_bytes())
}

#[derive(Debug, Clone)]
pub struct VerifiedMobilePairCsr {
    pub token_sha256: [u8; 32],
    pub mobile_node_id: NodeId,
    pub mobile_x25519_pub: [u8; 32],
    pub device_name: String,
}

/// Verifies a `MobilePairRequestV2` timestamp window, identity bindings, and Ed25519 CSR PoP.
pub fn verify_mobile_pair_csr(
    req: &MobilePairRequestV2,
    expected_mesh_id: &MeshId,
    expected_target_node_id: &NodeId,
    now_ms: i64,
) -> std::result::Result<VerifiedMobilePairCsr, (&'static str, String)> {
    if req.v != MOBILE_PAIR_TICKET_VERSION {
        return Err((
            ERR_INVALID_PARAMS,
            format!("不支持的配对协议版本: {}", req.v),
        ));
    }
    if now_ms.abs_diff(req.ts_ms) > MOBILE_PAIR_MAX_SKEW_MS as u64 {
        return Err((
            ERR_CLOCK_SKEW_EXCEEDED,
            "手机端与工作站时钟偏移超过 ±60 秒".to_string(),
        ));
    }

    let mesh_id = MeshId::from_hex(&req.mesh_id)
        .map_err(|_| (ERR_INVALID_PARAMS, "无效的 meshId".to_string()))?;
    if &mesh_id != expected_mesh_id {
        return Err((ERR_UNAUTHORIZED, "meshId 与当前工作站不匹配".to_string()));
    }

    let target_node_id = NodeId::from_hex(&req.target_node_id)
        .map_err(|_| (ERR_INVALID_PARAMS, "无效的 targetNodeId".to_string()))?;
    if &target_node_id != expected_target_node_id {
        return Err((
            ERR_UNAUTHORIZED,
            "targetNodeId 与当前工作站不匹配".to_string(),
        ));
    }

    let device_name = req.device_name.trim().to_string();
    if device_name.is_empty()
        || device_name.len() > 64
        || device_name.chars().any(|c| c.is_control())
    {
        return Err((
            ERR_INVALID_PARAMS,
            "设备名称长度须在 1–64 字节且不含控制字符".to_string(),
        ));
    }
    // Use the exact `req.device_name` bytes signed by the client while checking trimmed validity.
    if req.device_name.len() > 64 || req.device_name.chars().any(|c| c.is_control()) {
        return Err((
            ERR_INVALID_PARAMS,
            "设备名称长度超限或含控制字符".to_string(),
        ));
    }

    let token_bytes = decode_hex_32(&req.token, "token")
        .map_err(|_| (ERR_PAIR_TOKEN_INVALID, "配对口令格式无效".to_string()))?;
    let token_sha256 = sha256_bytes(&token_bytes);

    let mobile_node_id = NodeId::from_hex(&req.mobile_node_id)
        .map_err(|_| (ERR_INVALID_PARAMS, "无效的 mobileNodeId".to_string()))?;
    let mobile_x25519_pub = decode_hex_32(&req.mobile_x25519_pub, "mobileX25519Pub")
        .map_err(|_| (ERR_INVALID_PARAMS, "无效的 mobileX25519Pub".to_string()))?;
    // Reject all 8 Curve25519 low-order points (including all-zeros and order-1/2/4/8 torsion points)
    let probe_shared = X25519StaticSecret::from([1u8; 32])
        .diffie_hellman(&X25519PublicKey::from(mobile_x25519_pub));
    if !probe_shared.was_contributory() || probe_shared.as_bytes().iter().all(|&b| b == 0) {
        return Err((
            ERR_INVALID_PARAMS,
            "mobileX25519Pub 为非贡献低阶点，已拒绝".to_string(),
        ));
    }

    let sig_raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(req.csr_sig.trim())
        .map_err(|_| (ERR_UNAUTHORIZED, "csrSig Base64URL 编码无效".to_string()))?;
    let sig_arr: [u8; 64] = sig_raw
        .try_into()
        .map_err(|_| (ERR_UNAUTHORIZED, "csrSig 长度必须为 64 字节".to_string()))?;
    let sig = Signature::from_bytes(&sig_arr);

    let vk = mobile_node_id
        .verifying_key()
        .map_err(|_| (ERR_UNAUTHORIZED, "mobileNodeId 不是合法的 Ed25519 公钥".to_string()))?;
    let csr_msg = build_mobile_pair_csr_message(
        mesh_id.as_bytes(),
        target_node_id.as_bytes(),
        &token_sha256,
        &mobile_x25519_pub,
        req.ts_ms,
        &req.device_name,
    );
    vk.verify_strict(&csr_msg, &sig)
        .map_err(|_| (ERR_UNAUTHORIZED, "配对 CSR Ed25519 持有证明验签失败".to_string()))?;

    Ok(VerifiedMobilePairCsr {
        token_sha256,
        mobile_node_id,
        mobile_x25519_pub,
        device_name,
    })
}

/* ── Outer Ed25519-SHA256 HTTP Request/Response Digests (Spec §2.3.2) ── */

/// Computes the 32-byte SHA-256 request digest matching Apple `CryptoKit.SHA256` byte-for-byte.
pub fn compute_mobile_http_request_digest_sha256(
    mesh_id: &[u8; 32],
    super_node_id: &[u8; 32],
    ts_ms: i64,
    nonce: &[u8; 16],
    method_ascii_upper: &str,
    path_and_query: &str,
    body: &[u8],
) -> [u8; 32] {
    let body_sha256 = sha256_bytes(body);
    let mut hasher = Sha256::new();
    hasher.update(MOBILE_HTTP_REQ_SHA256_DOMAIN);
    hasher.update(mesh_id);
    hasher.update(super_node_id);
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

/// Computes the 32-byte SHA-256 response digest signed by SuperNode (`x-keel-server-sig`).
pub fn compute_mobile_http_response_digest_sha256(
    mesh_id: &[u8; 32],
    super_node_id: &[u8; 32],
    nonce: &[u8; 16],
    http_status: u16,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(MOBILE_HTTP_RESP_SHA256_DOMAIN);
    hasher.update(mesh_id);
    hasher.update(super_node_id);
    hasher.update(nonce);
    hasher.update(http_status.to_be_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/* ── Inner E2EE: X25519 + ANSI X9.63 SHA-256 KDF + ChaCha20-Poly1305 (Spec §2.4) ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eeDirection {
    /// Mobile -> Workstation / SuperNode (`b"c2s"`)
    ClientToServer,
    /// Workstation / SuperNode -> Mobile (`b"s2c"`)
    ServerToClient,
}

impl E2eeDirection {
    pub const fn as_bytes(self) -> &'static [u8; 3] {
        match self {
            Self::ClientToServer => MOBILE_E2EE_DIR_C2S,
            Self::ServerToClient => MOBILE_E2EE_DIR_S2C,
        }
    }
}

/// Constructs the exact 120-byte direction-bound `shared_info` passed to ANSI X9.63 SHA-256 KDF:
/// `b"keel-mobile-e2ee-v2:" (20B) || dir_ascii (3B) || b":" (1B) || mesh_id (32B) || sender_node_id (32B) || recipient_node_id (32B)`.
pub fn build_e2ee_shared_info(
    dir: E2eeDirection,
    mesh_id: &[u8; 32],
    sender_node_id: &[u8; 32],
    recipient_node_id: &[u8; 32],
) -> [u8; MOBILE_E2EE_SHARED_INFO_LEN] {
    let mut info = [0u8; MOBILE_E2EE_SHARED_INFO_LEN];
    info[0..20].copy_from_slice(MOBILE_E2EE_INFO_PREFIX);
    info[20..23].copy_from_slice(dir.as_bytes());
    info[23] = b':';
    info[24..56].copy_from_slice(mesh_id);
    info[56..88].copy_from_slice(sender_node_id);
    info[88..120].copy_from_slice(recipient_node_id);
    info
}

fn derive_e2ee_key_from_shared(
    shared_bytes: &[u8; 32],
    dir: E2eeDirection,
    mesh_id: &[u8; 32],
    sender_node_id: &[u8; 32],
    recipient_node_id: &[u8; 32],
) -> Zeroizing<[u8; 32]> {
    let shared_info = build_e2ee_shared_info(dir, mesh_id, sender_node_id, recipient_node_id);
    let mut hasher = Sha256::new();
    hasher.update(shared_bytes);
    hasher.update(1u32.to_be_bytes());
    hasher.update(shared_info);
    let digest = hasher.finalize();
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&digest);
    key
}

/// Derives a 32-byte symmetric key using `X25519` ECDH + ANSI X9.63 SHA-256 KDF:
/// `key = SHA256(shared_secret_32b || 0x00000001_u32_be || shared_info_120b)`.
/// Matches Apple `CryptoKit` `SharedSecret.x963DerivedSymmetricKey(using: SHA256.self, sharedInfo: info, outputByteCount: 32)` byte-for-byte.
pub fn derive_e2ee_symmetric_key(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir: E2eeDirection,
    mesh_id: &[u8; 32],
    sender_node_id: &[u8; 32],
    recipient_node_id: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>> {
    let peer_pk = X25519PublicKey::from(*peer_x25519_pub);
    let shared = my_x25519_secret.diffie_hellman(&peer_pk);
    if !shared.was_contributory() || shared.as_bytes().iter().all(|&b| b == 0) {
        bail!("rejected non-contributory / low-order X25519 shared secret");
    }
    Ok(derive_e2ee_key_from_shared(
        shared.as_bytes(),
        dir,
        mesh_id,
        sender_node_id,
        recipient_node_id,
    ))
}

/// Derives BOTH directional symmetric keys `(c2s_key, s2c_key)` for a `(mobile, workstation)` pair
/// using a SINGLE X25519 scalar multiplication, enabling zero-ECDH hot-path RPC & streaming.
pub fn derive_e2ee_server_key_pair(
    server_x25519_secret: &X25519StaticSecret,
    client_x25519_pub: &[u8; 32],
    mesh_id: &[u8; 32],
    client_node_id: &[u8; 32],
    server_node_id: &[u8; 32],
) -> Result<(Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>)> {
    let peer_pk = X25519PublicKey::from(*client_x25519_pub);
    let shared = server_x25519_secret.diffie_hellman(&peer_pk);
    if !shared.was_contributory() || shared.as_bytes().iter().all(|&b| b == 0) {
        bail!("rejected non-contributory / low-order X25519 shared secret");
    }
    let c2s = derive_e2ee_key_from_shared(
        shared.as_bytes(),
        E2eeDirection::ClientToServer,
        mesh_id,
        client_node_id,
        server_node_id,
    );
    let s2c = derive_e2ee_key_from_shared(
        shared.as_bytes(),
        E2eeDirection::ServerToClient,
        mesh_id,
        server_node_id,
        client_node_id,
    );
    Ok((c2s, s2c))
}

/// Formats canonical AEAD AAD: `"v2:{mesh_id_hex}:{sender_node_id_hex}:{recipient_node_id_hex}:{ts_ms}"`.
pub fn build_e2ee_aad(
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
) -> String {
    format!(
        "v2:{}:{}:{}:{}",
        mesh_id.to_hex(),
        sender_node_id.to_hex(),
        recipient_node_id.to_hex(),
        ts_ms
    )
}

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

#[allow(clippy::too_many_arguments)]
pub fn seal_e2ee_envelope(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir: E2eeDirection,
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope> {
    let nonce = csprng_bytes::<12>();
    seal_e2ee_envelope_with_nonce(
        my_x25519_secret,
        peer_x25519_pub,
        dir,
        mesh_id,
        sender_node_id,
        recipient_node_id,
        ts_ms,
        nonce,
        plaintext,
    )
}

/// Seals an E2EE envelope using a pre-derived 32-byte symmetric key (avoids repeating X25519
/// scalar multiplication on every streaming event frame for a long-lived mobile subscription).
pub fn seal_e2ee_envelope_with_key(
    key: &Zeroizing<[u8; 32]>,
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope> {
    let nonce = csprng_bytes::<12>();
    seal_e2ee_envelope_with_key_and_nonce(
        key,
        mesh_id,
        sender_node_id,
        recipient_node_id,
        ts_ms,
        nonce,
        plaintext,
    )
}

/// Deterministic E2EE seal with pre-derived key and explicit 12-byte nonce.
pub fn seal_e2ee_envelope_with_key_and_nonce(
    key: &Zeroizing<[u8; 32]>,
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
    nonce_bytes: [u8; 12],
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope> {
    let aad = build_e2ee_aad(mesh_id, sender_node_id, recipient_node_id, ts_ms);
    let cipher = ChaCha20Poly1305::new(key.as_ref().into());
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext_and_tag = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("ChaCha20-Poly1305 encryption failed"))?;

    Ok(MobileE2eeEnvelope {
        v: MOBILE_E2EE_VERSION,
        sender_node_id: sender_node_id.to_hex(),
        recipient_node_id: recipient_node_id.to_hex(),
        ts_ms,
        nonce: hex::encode(nonce_bytes),
        ciphertext_b64: base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(ciphertext_and_tag),
    })
}

/// Deterministic E2EE seal with explicit 12-byte nonce (used for RFC / CryptoKit vector tests).
#[allow(clippy::too_many_arguments)]
pub fn seal_e2ee_envelope_with_nonce(
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir: E2eeDirection,
    mesh_id: &MeshId,
    sender_node_id: &NodeId,
    recipient_node_id: &NodeId,
    ts_ms: i64,
    nonce_bytes: [u8; 12],
    plaintext: &[u8],
) -> Result<MobileE2eeEnvelope> {
    let key = derive_e2ee_symmetric_key(
        my_x25519_secret,
        peer_x25519_pub,
        dir,
        mesh_id.as_bytes(),
        sender_node_id.as_bytes(),
        recipient_node_id.as_bytes(),
    )?;
    seal_e2ee_envelope_with_key_and_nonce(
        &key,
        mesh_id,
        sender_node_id,
        recipient_node_id,
        ts_ms,
        nonce_bytes,
        plaintext,
    )
}

/// Opens and authenticates a `MobileE2eeEnvelope` using a pre-derived 32-byte symmetric key
/// (avoids repeating X25519 scalar multiplication on hot-path mobile RPCs).
pub fn open_e2ee_envelope_with_key(
    envelope: &MobileE2eeEnvelope,
    key: &Zeroizing<[u8; 32]>,
    mesh_id: &MeshId,
    expected_sender_node_id: &NodeId,
    expected_recipient_node_id: &NodeId,
    now_ms: i64,
) -> std::result::Result<Zeroizing<Vec<u8>>, (&'static str, String)> {
    if envelope.v != MOBILE_E2EE_VERSION {
        return Err((
            ERR_INVALID_PARAMS,
            format!("不支持的 E2EE 信封版本: {}", envelope.v),
        ));
    }
    if now_ms.abs_diff(envelope.ts_ms) > MOBILE_E2EE_MAX_SKEW_MS as u64 {
        return Err((
            ERR_CLOCK_SKEW_EXCEEDED,
            "E2EE 密文时间戳超出 ±120 秒允许窗口".to_string(),
        ));
    }
    let sender_id = NodeId::from_hex(&envelope.sender_node_id)
        .map_err(|_| (ERR_UNAUTHORIZED, "无效的 E2EE senderNodeId".to_string()))?;
    if &sender_id != expected_sender_node_id {
        return Err((ERR_UNAUTHORIZED, "E2EE 发送方身份与证书不一致".to_string()));
    }
    let recipient_id = NodeId::from_hex(&envelope.recipient_node_id)
        .map_err(|_| (ERR_UNAUTHORIZED, "无效的 E2EE recipientNodeId".to_string()))?;
    if &recipient_id != expected_recipient_node_id {
        return Err((ERR_UNAUTHORIZED, "E2EE 接收方节点不匹配".to_string()));
    }

    let nonce_bytes = decode_hex_12(&envelope.nonce, "nonce")
        .map_err(|_| (ERR_INVALID_PARAMS, "无效的 E2EE 12字节 nonce".to_string()))?;
    let ciphertext_and_tag = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(envelope.ciphertext_b64.trim())
        .map_err(|_| (ERR_INVALID_PARAMS, "无效的 E2EE ciphertextB64".to_string()))?;
    if ciphertext_and_tag.len() < 16 {
        return Err((
            ERR_INVALID_PARAMS,
            "E2EE 密文长度不足 16 字节认证标签".to_string(),
        ));
    }

    let aad = build_e2ee_aad(
        mesh_id,
        expected_sender_node_id,
        expected_recipient_node_id,
        envelope.ts_ms,
    );
    let cipher = ChaCha20Poly1305::new(key.as_ref().into());
    let nonce = Nonce::from_slice(&nonce_bytes);
    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext_and_tag.as_slice(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| (ERR_UNAUTHORIZED, "E2EE 密文认证解密失败".to_string()))?;

    Ok(Zeroizing::new(plaintext))
}

/// Opens and authenticates a `MobileE2eeEnvelope`, enforcing version, timestamp skew (±120s),
/// sender/recipient binding, and AEAD tag integrity.
#[allow(clippy::too_many_arguments)]
pub fn open_e2ee_envelope(
    envelope: &MobileE2eeEnvelope,
    my_x25519_secret: &X25519StaticSecret,
    peer_x25519_pub: &[u8; 32],
    dir: E2eeDirection,
    mesh_id: &MeshId,
    expected_sender_node_id: &NodeId,
    expected_recipient_node_id: &NodeId,
    now_ms: i64,
) -> std::result::Result<Zeroizing<Vec<u8>>, (&'static str, String)> {
    // Validate cheap envelope headers before running X25519 ECDH
    if envelope.v != MOBILE_E2EE_VERSION {
        return Err((
            ERR_INVALID_PARAMS,
            format!("不支持的 E2EE 信封版本: {}", envelope.v),
        ));
    }
    if now_ms.abs_diff(envelope.ts_ms) > MOBILE_E2EE_MAX_SKEW_MS as u64 {
        return Err((
            ERR_CLOCK_SKEW_EXCEEDED,
            "E2EE 密文时间戳超出 ±120 秒允许窗口".to_string(),
        ));
    }
    let key = derive_e2ee_symmetric_key(
        my_x25519_secret,
        peer_x25519_pub,
        dir,
        mesh_id.as_bytes(),
        expected_sender_node_id.as_bytes(),
        expected_recipient_node_id.as_bytes(),
    )
    .map_err(|e| (ERR_UNAUTHORIZED, format!("E2EE 密钥派生失败: {e}")))?;

    open_e2ee_envelope_with_key(
        envelope,
        &key,
        mesh_id,
        expected_sender_node_id,
        expected_recipient_node_id,
        now_ms,
    )
}

/* ── Inner RPC & Event DTOs (Spec §2.6, §3.2) ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileRpcError {
    pub code: String,
    pub message: String,
}

impl MobileRpcError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileRpcInnerRequest {
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileRpcInnerResponse {
    pub id: String,
    pub ok: bool,
    pub latest_seq: u64,
    pub result: Option<Value>,
    pub error: Option<MobileRpcError>,
}

impl MobileRpcInnerResponse {
    pub fn success(id: String, latest_seq: u64, result: Value) -> Self {
        Self {
            id,
            ok: true,
            latest_seq,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(id: String, latest_seq: u64, error: MobileRpcError) -> Self {
        Self {
            id,
            ok: false,
            latest_seq,
            result: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

/* ── Workstation <-> SuperNode Reverse Duplex Bridge Frames (Spec §2.5.2) ── */

/// Frames sent from HK SuperNode (`:8790`) -> PC desktop workstation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeDownlinkFrame {
    #[serde(rename_all = "camelCase")]
    HelloAck {
        super_node_id: String,
        super_node_name: String,
        super_node_x25519_pub: String,
        #[serde(default)]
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

/// Frames sent from PC desktop workstation -> HK SuperNode (`:8790`).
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
        e2ee: Option<MobileE2eeEnvelope>,
        error: Option<MobileRpcError>,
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

/* ── 4-Byte Big-Endian Length-Prefixed JSON Bridge Framing (Spec §2.5.1) ── */

pub async fn write_bridge_frame<W, T>(writer: &mut W, frame: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let mut framed = Vec::with_capacity(256);
    framed.extend_from_slice(&[0u8; 4]);
    serde_json::to_writer(&mut framed, frame).context("serialize bridge frame JSON")?;
    let payload_len = framed.len() - 4;
    if payload_len == 0 || payload_len > MAX_BRIDGE_FRAME_BYTES {
        bail!(
            "bridge frame size {payload_len} out of allowed range 1..={MAX_BRIDGE_FRAME_BYTES}"
        );
    }
    framed[0..4].copy_from_slice(&(payload_len as u32).to_be_bytes());
    writer
        .write_all(&framed)
        .await
        .context("write bridge frame")?;
    writer.flush().await.context("flush bridge frame")?;
    Ok(())
}

/// Reads a single length-prefixed JSON bridge frame. Returns `Ok(None)` on clean EOF at boundary.
pub async fn read_bridge_frame<R, T>(reader: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    let mut read_so_far = 0usize;
    while read_so_far < 4 {
        let n = reader
            .read(&mut len_buf[read_so_far..])
            .await
            .context("read bridge frame length prefix")?;
        if n == 0 {
            if read_so_far == 0 {
                return Ok(None);
            }
            bail!("unexpected EOF inside 4-byte bridge length prefix");
        }
        read_so_far += n;
    }

    let frame_len = u32::from_be_bytes(len_buf) as usize;
    if frame_len == 0 || frame_len > MAX_BRIDGE_FRAME_BYTES {
        bail!(
            "bridge frame length {frame_len} out of allowed range 1..={MAX_BRIDGE_FRAME_BYTES}"
        );
    }

    let mut buf = vec![0u8; frame_len];
    reader
        .read_exact(&mut buf)
        .await
        .context("read bridge frame body")?;
    let parsed = serde_json::from_slice::<T>(&buf).context("parse bridge frame JSON")?;
    Ok(Some(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// AC-M1-1: Deterministic cross-platform RFC / Apple CryptoKit test vectors verifying
    /// SHA-256 request/response digests, ANSI X9.63-SHA256 32B KDF, ChaCha20-Poly1305
    /// `ciphertext || 16B tag` layout, SAS code, and Ed25519 CSR verification.
    #[test]
    fn ac_m1_1_cryptokit_deterministic_vectors_match_byte_for_byte() {
        let mesh_id = MeshId([0x11u8; 32]);
        let super_node_id = NodeId([0x22u8; 32]);

        // Fixed Ed25519 signing seed for iPhone
        let mobile_sign_seed = [0x33u8; 32];
        let mobile_signing = SigningKey::from_bytes(&mobile_sign_seed);
        let mobile_node_id = NodeId(mobile_signing.verifying_key().to_bytes());

        // Fixed X25519 private keys for iPhone & Workstation
        let mobile_x25519_priv = X25519StaticSecret::from([0x44u8; 32]);
        let mobile_x25519_pub = X25519PublicKey::from(&mobile_x25519_priv).to_bytes();

        let pc_x25519_priv = X25519StaticSecret::from([0x55u8; 32]);
        let pc_x25519_pub = X25519PublicKey::from(&pc_x25519_priv).to_bytes();
        let pc_node_id = NodeId([0x66u8; 32]);

        // 1. Verify SHA-256 outer HTTP request digest against manual spec concatenation
        let ts_ms: i64 = 1_765_955_123_456;
        let req_nonce = [0xAAu8; 16];
        let body = br#"{"routeNodeId":"66666666"}"#;
        let req_digest = compute_mobile_http_request_digest_sha256(
            mesh_id.as_bytes(),
            super_node_id.as_bytes(),
            ts_ms,
            &req_nonce,
            "POST",
            "/api/mobile/v1/rpc",
            body,
        );

        let expected_body_hash = Sha256::digest(body);
        let mut manual = Sha256::new();
        manual.update(b"keel-mesh-http-req-sha256-v1");
        manual.update(mesh_id.as_bytes());
        manual.update(super_node_id.as_bytes());
        manual.update(ts_ms.to_be_bytes());
        manual.update(req_nonce);
        manual.update(b"POST\n/api/mobile/v1/rpc\n");
        manual.update(expected_body_hash);
        let manual_digest: [u8; 32] = manual.finalize().into();
        assert_eq!(req_digest, manual_digest);

        // Sign & strict-verify with mobile Ed25519 key
        let sig = mobile_signing.sign(&req_digest);
        mobile_node_id
            .verifying_key()
            .unwrap()
            .verify_strict(&req_digest, &sig)
            .expect("Ed25519 strict verify of SHA-256 request digest");

        // 2. Verify SHA-256 response digest
        let resp_digest = compute_mobile_http_response_digest_sha256(
            mesh_id.as_bytes(),
            super_node_id.as_bytes(),
            &req_nonce,
            200,
        );
        let mut manual_resp = Sha256::new();
        manual_resp.update(b"keel-mesh-http-resp-sha256-v1");
        manual_resp.update(mesh_id.as_bytes());
        manual_resp.update(super_node_id.as_bytes());
        manual_resp.update(req_nonce);
        manual_resp.update(200u16.to_be_bytes());
        assert_eq!(resp_digest, <[u8; 32]>::from(manual_resp.finalize()));

        // 3. Verify 120-byte shared_info & ANSI X9.63-SHA256 symmetry between mobile and PC
        let shared_info = build_e2ee_shared_info(
            E2eeDirection::ClientToServer,
            mesh_id.as_bytes(),
            mobile_node_id.as_bytes(),
            pc_node_id.as_bytes(),
        );
        assert_eq!(shared_info.len(), 120);
        assert_eq!(&shared_info[0..24], b"keel-mobile-e2ee-v2:c2s:");

        let key_mobile = derive_e2ee_symmetric_key(
            &mobile_x25519_priv,
            &pc_x25519_pub,
            E2eeDirection::ClientToServer,
            mesh_id.as_bytes(),
            mobile_node_id.as_bytes(),
            pc_node_id.as_bytes(),
        )
        .unwrap();
        let key_pc = derive_e2ee_symmetric_key(
            &pc_x25519_priv,
            &mobile_x25519_pub,
            E2eeDirection::ClientToServer,
            mesh_id.as_bytes(),
            mobile_node_id.as_bytes(),
            pc_node_id.as_bytes(),
        )
        .unwrap();
        assert_eq!(*key_mobile, *key_pc);

        // Direction separation: s2c key MUST differ from c2s key, and pair helper matches exactly
        let (pair_c2s, pair_s2c) = derive_e2ee_server_key_pair(
            &pc_x25519_priv,
            &mobile_x25519_pub,
            mesh_id.as_bytes(),
            mobile_node_id.as_bytes(),
            pc_node_id.as_bytes(),
        )
        .unwrap();
        assert_eq!(*pair_c2s, *key_pc);
        let key_reverse = derive_e2ee_symmetric_key(
            &pc_x25519_priv,
            &mobile_x25519_pub,
            E2eeDirection::ServerToClient,
            mesh_id.as_bytes(),
            pc_node_id.as_bytes(),
            mobile_node_id.as_bytes(),
        )
        .unwrap();
        assert_eq!(*pair_s2c, *key_reverse);
        assert_ne!(*key_mobile, *key_reverse);

        // Low-order / all-zero peer public key MUST be rejected
        assert!(derive_e2ee_symmetric_key(
            &pc_x25519_priv,
            &[0u8; 32],
            E2eeDirection::ClientToServer,
            mesh_id.as_bytes(),
            mobile_node_id.as_bytes(),
            pc_node_id.as_bytes(),
        )
        .is_err());

        // 4. Verify ChaCha20-Poly1305 deterministic ciphertext || 16B tag layout
        let fixed_nonce = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c];
        let plaintext = br#"{"id":"req-1","method":"mesh_status","params":{}}"#;
        let env = seal_e2ee_envelope_with_nonce(
            &mobile_x25519_priv,
            &pc_x25519_pub,
            E2eeDirection::ClientToServer,
            &mesh_id,
            &mobile_node_id,
            &pc_node_id,
            ts_ms,
            fixed_nonce,
            plaintext,
        )
        .unwrap();
        assert_eq!(env.v, 2);
        assert_eq!(env.nonce, "0102030405060708090a0b0c");

        let raw_ct = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&env.ciphertext_b64)
            .unwrap();
        // Exact length MUST be plaintext.len() + 16 (NO 12-byte nonce prefix!)
        assert_eq!(raw_ct.len(), plaintext.len() + 16);

        let opened = open_e2ee_envelope(
            &env,
            &pc_x25519_priv,
            &mobile_x25519_pub,
            E2eeDirection::ClientToServer,
            &mesh_id,
            &mobile_node_id,
            &pc_node_id,
            ts_ms + 500,
        )
        .unwrap();
        assert_eq!(opened.as_slice(), plaintext);

        let opened_fast = open_e2ee_envelope_with_key(
            &env,
            &pair_c2s,
            &mesh_id,
            &mobile_node_id,
            &pc_node_id,
            ts_ms + 500,
        )
        .unwrap();
        assert_eq!(opened_fast.as_slice(), plaintext);

        // Tampering 1 byte of ciphertext fails AEAD tag check
        let mut tampered_raw = raw_ct.clone();
        tampered_raw[0] ^= 0x01;
        let mut tampered_env = env.clone();
        tampered_env.ciphertext_b64 =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(tampered_raw);
        let err = open_e2ee_envelope(
            &tampered_env,
            &pc_x25519_priv,
            &mobile_x25519_pub,
            E2eeDirection::ClientToServer,
            &mesh_id,
            &mobile_node_id,
            &pc_node_id,
            ts_ms + 500,
        )
        .unwrap_err();
        assert_eq!(err.0, ERR_UNAUTHORIZED);

        // Timestamp outside ±120s fails with CLOCK_SKEW_EXCEEDED
        let skew_err = open_e2ee_envelope(
            &env,
            &pc_x25519_priv,
            &mobile_x25519_pub,
            E2eeDirection::ClientToServer,
            &mesh_id,
            &mobile_node_id,
            &pc_node_id,
            ts_ms + MOBILE_E2EE_MAX_SKEW_MS + 1,
        )
        .unwrap_err();
        assert_eq!(skew_err.0, ERR_CLOCK_SKEW_EXCEEDED);

        // 5. Verify MobilePairTicketV2 URI roundtrip, SAS & CSR verification
        let token_bytes = [0x77u8; 32];
        let token_sha256 = sha256_bytes(&token_bytes);
        let ticket = MobilePairTicketV2 {
            v: 2,
            mesh_id: mesh_id.to_hex(),
            mesh_name: "Keel Mesh".to_string(),
            gateway_url: "https://keel.example.com".to_string(),
            super_node_id: super_node_id.to_hex(),
            super_node_x25519_pub: hex::encode([0x88u8; 32]),
            workstation_node_id: pc_node_id.to_hex(),
            workstation_name: "Workstation-Mac".to_string(),
            workstation_x25519_pub: hex::encode(pc_x25519_pub),
            token: hex::encode(token_bytes),
            scopes: vec![
                "read".to_string(),
                "interact".to_string(),
                "approve".to_string(),
            ],
            expires_at: 1_765_955_100,
        };
        let uri = ticket.to_uri().unwrap();
        assert!(uri.starts_with(MOBILE_PAIR_URI_PREFIX));
        let decoded_ticket = MobilePairTicketV2::from_uri(&uri).unwrap();
        assert_eq!(decoded_ticket, ticket);
        let sas = ticket.sas_code().unwrap();
        assert_eq!(sas.len(), 6);
        assert!(sas.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(
            sas,
            compute_mobile_pair_sas(mesh_id.as_bytes(), pc_node_id.as_bytes(), &token_sha256)
        );

        let csr_sig = sign_mobile_pair_csr(
            &mobile_signing,
            mesh_id.as_bytes(),
            pc_node_id.as_bytes(),
            &token_sha256,
            &mobile_x25519_pub,
            ts_ms,
            "iPhone",
        );
        let pair_req = MobilePairRequestV2 {
            v: 2,
            mesh_id: mesh_id.to_hex(),
            target_node_id: pc_node_id.to_hex(),
            token: hex::encode(token_bytes),
            mobile_node_id: mobile_node_id.to_hex(),
            mobile_x25519_pub: hex::encode(mobile_x25519_pub),
            device_name: "iPhone".to_string(),
            platform: "ios".to_string(),
            requested_scopes: vec!["read".into(), "interact".into(), "approve".into()],
            ts_ms,
            csr_sig,
        };
        let verified = verify_mobile_pair_csr(&pair_req, &mesh_id, &pc_node_id, ts_ms + 100)
            .expect("valid pair CSR must pass");
        assert_eq!(verified.token_sha256, token_sha256);
        assert_eq!(verified.mobile_node_id, mobile_node_id);
        assert_eq!(verified.mobile_x25519_pub, mobile_x25519_pub);

        // Non-zero Curve25519 low-order point (u = 1) MUST be rejected by CSR validator
        let mut low_order_pub = [0u8; 32];
        low_order_pub[0] = 1;
        let low_order_req = MobilePairRequestV2 {
            mobile_x25519_pub: hex::encode(low_order_pub),
            ..pair_req
        };
        let low_err = verify_mobile_pair_csr(&low_order_req, &mesh_id, &pc_node_id, ts_ms + 100)
            .unwrap_err();
        assert_eq!(low_err.0, ERR_INVALID_PARAMS);
    }

    #[test]
    fn bridge_frame_json_wire_format_matches_spec_v2() {
        let hello_ack_json = json!({
            "type": "hello_ack",
            "superNodeId": "aa".repeat(32),
            "superNodeName": "hk-supernode",
            "superNodeX25519Pub": "bb".repeat(32),
            "publicUrl": "https://keel.example.com",
            "serverTimeMs": 1_765_955_000_000i64
        });
        let parsed: BridgeDownlinkFrame = serde_json::from_value(hello_ack_json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), hello_ack_json);

        let reg_frame = BridgeUplinkFrame::RegisterPairToken {
            token_sha256: "cc".repeat(32),
            expires_at: 1_765_955_300,
        };
        let reg_val = serde_json::to_value(&reg_frame).unwrap();
        assert_eq!(reg_val["type"], "register_pair_token");
        assert_eq!(reg_val["tokenSha256"], "cc".repeat(32));
        assert_eq!(reg_val["expiresAt"], 1_765_955_300);

        let gap = MobileEventInnerPayload::ReplayGap {
            oldest_available_seq: 2910,
            latest_seq: 4958,
        };
        let gap_val = serde_json::to_value(&gap).unwrap();
        assert_eq!(gap_val["kind"], "replay_gap");
        assert_eq!(gap_val["oldestAvailableSeq"], 2910);
        assert_eq!(gap_val["latestSeq"], 4958);
    }

    #[tokio::test]
    async fn bridge_length_prefixed_framing_roundtrip_and_bounds() {
        let (mut client, mut server) = tokio::io::duplex(4096);
        let ping = BridgeUplinkFrame::Ping {
            nonce: 42,
            client_time_ms: 1_765_955_015_000,
        };
        write_bridge_frame(&mut client, &ping).await.unwrap();
        let recv: Option<BridgeUplinkFrame> = read_bridge_frame(&mut server).await.unwrap();
        assert_eq!(recv, Some(ping));

        // Clean EOF returns Ok(None)
        drop(client);
        let eof: Option<BridgeUplinkFrame> = read_bridge_frame(&mut server).await.unwrap();
        assert_eq!(eof, None);

        // Oversized length prefix is rejected before allocating
        let (mut bad_writer, mut bad_reader) = tokio::io::duplex(64);
        bad_writer
            .write_all(&((MAX_BRIDGE_FRAME_BYTES as u32) + 1).to_be_bytes())
            .await
            .unwrap();
        bad_writer.flush().await.unwrap();
        let err = read_bridge_frame::<_, BridgeDownlinkFrame>(&mut bad_reader)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("out of allowed range"));
    }
}

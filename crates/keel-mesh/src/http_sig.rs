//! Stateless mutual Ed25519 + `CertBundle` HTTP authentication headers for `keel-server`
//! loopback endpoints (`POST /v1/mesh/rpc` and `POST /v1/mesh/tunnel`) traversed over SSH
//! local port-forward tunnels (`ssh -N -T -L`).
//!
//! Security properties:
//! - Both client and server authenticate every request/response using their Ed25519 `DeviceKeypair`
//!   and Depth<=1 `CertBundle` verified offline against `mesh_id` & `RevocationSet`.
//! - Request signatures bind `(mesh_id, target_node_id, ts_ms, nonce, method, path, BLAKE3(body))`,
//!   preventing body tampering, method/path substitution, cross-node misrouting, and replay attacks.
//! - Response signatures bind `(mesh_id, super_node_id, nonce, http_status)`, preventing SSH
//!   tunnel misconfiguration from silently talking to a different host/node.
//! - Unauthenticated traffic NEVER enters the nonce replay cache (signature is verified first).

use crate::cert::CertBundle;
use crate::error::{MeshError, MeshResult};
use crate::identity::{csprng_bytes, DeviceKeypair, MeshId, NodeId};
use crate::revocation::RevocationSet;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

pub const HEADER_MESH_CERT: &str = "x-keel-mesh-cert";
pub const HEADER_MESH_TARGET: &str = "x-keel-mesh-target";
pub const HEADER_MESH_TS: &str = "x-keel-mesh-ts";
pub const HEADER_MESH_NONCE: &str = "x-keel-mesh-nonce";
pub const HEADER_MESH_SIG: &str = "x-keel-mesh-sig";

pub const HEADER_SERVER_CERT: &str = "x-keel-server-cert";
pub const HEADER_SERVER_SIG: &str = "x-keel-server-sig";

pub const HEADER_TUNNEL_HOST: &str = "x-keel-tunnel-host";
pub const HEADER_TUNNEL_PORT: &str = "x-keel-tunnel-port";
pub const TUNNEL_UPGRADE_PROTOCOL: &str = "keel-tunnel/1";

pub const HTTP_SIG_REQ_DOMAIN: &[u8] = b"keel-mesh-http-req-v1";
pub const HTTP_SIG_RESP_DOMAIN: &[u8] = b"keel-mesh-http-resp-v1";

/// Maximum allowed clock skew between client and server (`±60s`).
pub const HTTP_SIG_MAX_CLOCK_SKEW_MS: i64 = 60_000;
/// Replay cache entry TTL (`120s`, strictly >= 2 * max clock skew).
pub const HTTP_NONCE_TTL_MS: i64 = 120_000;
/// Maximum number of active nonces retained in the replay cache.
pub const HTTP_NONCE_MAX_ENTRIES: usize = 4096;
/// Safety cap on base64-encoded `CertBundle` header size (prevents OOM DoS on malformed headers).
pub const MAX_CERT_HEADER_B64_BYTES: usize = 16 * 1024;
/// Safety cap on base64-encoded 64-byte Ed25519 signature header size.
pub const MAX_SIG_HEADER_B64_BYTES: usize = 128;

/// Canonical signing payload bytes for `POST /v1/mesh/tunnel` binding `target_host` and `target_port`.
pub fn tunnel_signing_body(target_host: &str, target_port: u16) -> Vec<u8> {
    format!("{}:{target_port}", target_host.trim()).into_bytes()
}

/// Computes the 32-byte BLAKE3 request digest signed by the caller's Ed25519 `DeviceKeypair`.
pub fn compute_http_request_digest(
    mesh_id: &MeshId,
    target_node_id: &NodeId,
    ts_ms: i64,
    nonce: &[u8; 16],
    method_ascii: &str,
    path_ascii: &str,
    body: &[u8],
) -> [u8; 32] {
    let body_hash = blake3::hash(body);
    let mut hasher = blake3::Hasher::new();
    hasher.update(HTTP_SIG_REQ_DOMAIN);
    hasher.update(mesh_id.as_bytes());
    hasher.update(target_node_id.as_bytes());
    hasher.update(&ts_ms.to_be_bytes());
    hasher.update(nonce);
    hasher.update(method_ascii.as_bytes());
    hasher.update(b"\n");
    hasher.update(path_ascii.as_bytes());
    hasher.update(b"\n");
    hasher.update(body_hash.as_bytes());
    *hasher.finalize().as_bytes()
}

/// Computes the 32-byte BLAKE3 response digest signed by the SuperNode's Ed25519 `DeviceKeypair`.
pub fn compute_http_response_digest(
    mesh_id: &MeshId,
    super_node_id: &NodeId,
    nonce: &[u8; 16],
    http_status: u16,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(HTTP_SIG_RESP_DOMAIN);
    hasher.update(mesh_id.as_bytes());
    hasher.update(super_node_id.as_bytes());
    hasher.update(nonce);
    hasher.update(&http_status.to_be_bytes());
    *hasher.finalize().as_bytes()
}

/// Encodes a `CertBundle` to URL-safe no-pad Base64 Postcard bytes for HTTP transport.
pub fn encode_cert_header(bundle: &CertBundle) -> MeshResult<String> {
    let raw = postcard::to_stdvec(bundle)
        .map_err(|e| MeshError::Serialization(format!("postcard encode CertBundle: {e}")))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw))
}

/// Decodes a URL-safe no-pad Base64 Postcard `CertBundle` header with strict upper-bound guard.
pub fn decode_cert_header(raw_b64: &str) -> MeshResult<CertBundle> {
    let trimmed = raw_b64.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CERT_HEADER_B64_BYTES {
        return Err(MeshError::CertInvalid(
            "missing or oversized X-Keel-*-Cert header".to_string(),
        ));
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .map_err(|e| MeshError::CertInvalid(format!("invalid cert base64url: {e}")))?;
    postcard::from_bytes(&bytes)
        .map_err(|e| MeshError::CertInvalid(format!("invalid cert postcard: {e}")))
}

fn encode_sig_header(sig: &Signature) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig.to_bytes())
}

fn decode_sig_header(raw_b64: &str) -> MeshResult<Signature> {
    let trimmed = raw_b64.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SIG_HEADER_B64_BYTES {
        return Err(MeshError::CertInvalid(
            "missing or oversized signature header".to_string(),
        ));
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .map_err(|e| MeshError::CertInvalid(format!("invalid signature base64url: {e}")))?;
    let arr: [u8; 64] = bytes
        .try_into()
        .map_err(|_| MeshError::CertInvalid("signature must be 64 bytes".to_string()))?;
    Ok(Signature::from_bytes(&arr))
}

/// Signed HTTP request headers produced by the desktop/client side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedHttpRequestHeaders {
    pub cert_b64: String,
    pub target_hex: String,
    pub ts_ms: i64,
    pub nonce: [u8; 16],
    pub nonce_hex: String,
    pub sig_b64: String,
}

/// Signed HTTP response headers produced by `keel-server` SuperNode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedHttpResponseHeaders {
    pub server_cert_b64: String,
    pub server_sig_b64: String,
}

/// Extracted raw request auth header values passed into [`verify_http_request`].
#[derive(Debug, Clone, Copy)]
pub struct RawHttpAuthHeaders<'a> {
    pub cert_b64: &'a str,
    pub target_hex: &'a str,
    pub ts_ms_str: &'a str,
    pub nonce_hex: &'a str,
    pub sig_b64: &'a str,
}

/// Authenticated caller context produced by [`verify_http_request`].
#[derive(Debug, Clone)]
pub struct VerifiedHttpRequest {
    pub caller_cert: CertBundle,
    pub nonce: [u8; 16],
    pub ts_ms: i64,
}

/// Signs an outbound HTTP request (`POST /v1/mesh/rpc` or `POST /v1/mesh/tunnel`).
pub fn sign_http_request(
    device_keys: &DeviceKeypair,
    self_bundle: &CertBundle,
    target_node_id: &NodeId,
    method_ascii: &str,
    path_ascii: &str,
    body: &[u8],
    ts_ms: i64,
) -> MeshResult<SignedHttpRequestHeaders> {
    let nonce = csprng_bytes::<16>();
    sign_http_request_with_nonce(
        device_keys,
        self_bundle,
        target_node_id,
        method_ascii,
        path_ascii,
        body,
        ts_ms,
        nonce,
    )
}

/// Deterministic variant of [`sign_http_request`] allowing explicit nonce injection in tests.
#[allow(clippy::too_many_arguments)]
pub fn sign_http_request_with_nonce(
    device_keys: &DeviceKeypair,
    self_bundle: &CertBundle,
    target_node_id: &NodeId,
    method_ascii: &str,
    path_ascii: &str,
    body: &[u8],
    ts_ms: i64,
    nonce: [u8; 16],
) -> MeshResult<SignedHttpRequestHeaders> {
    let cert_b64 = encode_cert_header(self_bundle)?;
    let digest = compute_http_request_digest(
        &self_bundle.mesh_id(),
        target_node_id,
        ts_ms,
        &nonce,
        method_ascii,
        path_ascii,
        body,
    );
    let sig = device_keys.signing_key().sign(&digest);
    Ok(SignedHttpRequestHeaders {
        cert_b64,
        target_hex: target_node_id.to_hex(),
        ts_ms,
        nonce,
        nonce_hex: hex::encode(nonce),
        sig_b64: encode_sig_header(&sig),
    })
}

/// Signs an HTTP response on `keel-server` so the desktop verifies the tunnel reached the exact peer.
pub fn sign_http_response(
    device_keys: &DeviceKeypair,
    self_bundle: &CertBundle,
    nonce: &[u8; 16],
    http_status: u16,
) -> MeshResult<SignedHttpResponseHeaders> {
    let server_cert_b64 = encode_cert_header(self_bundle)?;
    let digest = compute_http_response_digest(
        &self_bundle.mesh_id(),
        &self_bundle.node_id(),
        nonce,
        http_status,
    );
    let sig = device_keys.signing_key().sign(&digest);
    Ok(SignedHttpResponseHeaders {
        server_cert_b64,
        server_sig_b64: encode_sig_header(&sig),
    })
}

/// Bounded O(1)-amortized replay cache for 16-byte HTTP request nonces (`TTL=120s`, `cap=4096`).
#[derive(Debug)]
pub struct HttpNonceReplayCache {
    ttl_ms: i64,
    max_entries: usize,
    inner: Mutex<ReplayInner>,
}

#[derive(Debug, Default)]
struct ReplayInner {
    seen: HashMap<[u8; 16], i64>,
    order: VecDeque<([u8; 16], i64)>,
}

impl Default for HttpNonceReplayCache {
    fn default() -> Self {
        Self::new(HTTP_NONCE_TTL_MS, HTTP_NONCE_MAX_ENTRIES)
    }
}

impl HttpNonceReplayCache {
    pub fn new(ttl_ms: i64, max_entries: usize) -> Self {
        Self {
            ttl_ms: ttl_ms.max(1_000),
            max_entries: max_entries.max(16),
            inner: Mutex::new(ReplayInner::default()),
        }
    }

    /// Atomically checks whether `nonce` has already been seen within TTL and records it if fresh.
    pub fn check_and_record(&self, nonce: [u8; 16], now_ms: i64) -> MeshResult<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| MeshError::ProtocolViolation("nonce replay cache poisoned".to_string()))?;

        // Evict expired entries from the front in O(1) amortized time.
        while let Some(&(old_nonce, exp_ms)) = guard.order.front() {
            if exp_ms <= now_ms {
                guard.order.pop_front();
                if guard.seen.get(&old_nonce).copied() == Some(exp_ms) {
                    guard.seen.remove(&old_nonce);
                }
            } else {
                break;
            }
        }

        if let Some(&exp_ms) = guard.seen.get(&nonce) {
            if exp_ms > now_ms {
                return Err(MeshError::ProtocolViolation(
                    "replayed HTTP request nonce".to_string(),
                ));
            }
        }

        // Enforce hard entry cap by evicting oldest entries once full.
        while guard.seen.len() >= self.max_entries {
            if let Some((old_nonce, exp_ms)) = guard.order.pop_front() {
                if guard.seen.get(&old_nonce).copied() == Some(exp_ms) {
                    guard.seen.remove(&old_nonce);
                }
            } else {
                break;
            }
        }

        let expires_at = now_ms.saturating_add(self.ttl_ms);
        guard.seen.insert(nonce, expires_at);
        guard.order.push_back((nonce, expires_at));
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.seen.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Verifies an inbound HTTP request on `keel-server`:
/// 1. Validates target `NodeId` == `expected_self_node_id`
/// 2. Validates timestamp skew `|now_ms - ts_ms| <= 60_000`
/// 3. Decodes & verifies caller `CertBundle` against `(expected_mesh_id, caller_node_id, now_secs, revocations)`
/// 4. Strictly verifies Ed25519 request signature BEFORE touching replay cache (prevents unauth cache DoS)
/// 5. Atomically checks & records nonce in `replay_cache`
#[allow(clippy::too_many_arguments)]
pub fn verify_http_request(
    headers: RawHttpAuthHeaders<'_>,
    expected_mesh_id: &MeshId,
    expected_self_node_id: &NodeId,
    revocations: &RevocationSet,
    replay_cache: &HttpNonceReplayCache,
    method_ascii: &str,
    path_ascii: &str,
    body: &[u8],
    now_ms: i64,
) -> MeshResult<VerifiedHttpRequest> {
    let target_node_id = NodeId::from_hex(headers.target_hex.trim())
        .map_err(|_| MeshError::ProtocolViolation("invalid X-Keel-Mesh-Target".to_string()))?;
    if &target_node_id != expected_self_node_id {
        return Err(MeshError::NodeIdMismatch);
    }

    let ts_ms: i64 = headers
        .ts_ms_str
        .trim()
        .parse()
        .map_err(|_| MeshError::ProtocolViolation("invalid X-Keel-Mesh-Ts".to_string()))?;
    if now_ms.saturating_sub(ts_ms).abs() > HTTP_SIG_MAX_CLOCK_SKEW_MS {
        return Err(MeshError::ProtocolViolation(format!(
            "HTTP auth timestamp outside allowed ±{}ms window",
            HTTP_SIG_MAX_CLOCK_SKEW_MS
        )));
    }

    let nonce_bytes = hex::decode(headers.nonce_hex.trim())
        .map_err(|_| MeshError::ProtocolViolation("invalid X-Keel-Mesh-Nonce hex".to_string()))?;
    let nonce: [u8; 16] = nonce_bytes.try_into().map_err(|_| {
        MeshError::ProtocolViolation("X-Keel-Mesh-Nonce must be 16 bytes (32 hex chars)".to_string())
    })?;

    let caller_cert = decode_cert_header(headers.cert_b64)?;
    let caller_node_id = caller_cert.node_id();
    let now_secs = now_ms.div_euclid(1000);
    caller_cert.verify(expected_mesh_id, &caller_node_id, now_secs, revocations)?;

    let sig = decode_sig_header(headers.sig_b64)?;
    let digest = compute_http_request_digest(
        expected_mesh_id,
        expected_self_node_id,
        ts_ms,
        &nonce,
        method_ascii,
        path_ascii,
        body,
    );
    let vk = caller_node_id.verifying_key()?;
    vk.verify_strict(&digest, &sig).map_err(|e| {
        MeshError::CertInvalid(format!("invalid X-Keel-Mesh-Sig Ed25519 signature: {e}"))
    })?;

    // Only insert into replay cache AFTER cryptographic authentication passes.
    replay_cache.check_and_record(nonce, now_ms)?;

    Ok(VerifiedHttpRequest {
        caller_cert,
        nonce,
        ts_ms,
    })
}

/// Verifies `X-Keel-Server-Cert` & `X-Keel-Server-Sig` returned by `keel-server`.
pub fn verify_http_response(
    server_cert_b64: &str,
    server_sig_b64: &str,
    expected_mesh_id: &MeshId,
    expected_peer_id: &NodeId,
    revocations: &RevocationSet,
    request_nonce: &[u8; 16],
    http_status: u16,
    now_secs: i64,
) -> MeshResult<CertBundle> {
    let server_cert = decode_cert_header(server_cert_b64)?;
    server_cert.verify(expected_mesh_id, expected_peer_id, now_secs, revocations)?;

    let sig = decode_sig_header(server_sig_b64)?;
    let digest = compute_http_response_digest(
        expected_mesh_id,
        expected_peer_id,
        request_nonce,
        http_status,
    );
    let vk = expected_peer_id.verifying_key()?;
    vk.verify_strict(&digest, &sig).map_err(|e| {
        MeshError::CertInvalid(format!("invalid X-Keel-Server-Sig Ed25519 signature: {e}"))
    })?;
    Ok(server_cert)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cert::{CertConstraints, NodePlatform};
    use crate::identity::MeshRootKey;
    use crate::revocation::{RevocationBundle, RevocationReason};
    use crate::scope::NodeRole;

    fn make_pair() -> (
        MeshRootKey,
        DeviceKeypair,
        CertBundle,
        DeviceKeypair,
        CertBundle,
        i64,
    ) {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let now_secs = 1_750_000_000i64;

        let kp_admin = DeviceKeypair::generate();
        let admin_cert = CertBundle::issue_by_root(
            &root,
            kp_admin.node_id(),
            kp_admin.enc_pubkey(),
            NodeRole::Admin,
            NodePlatform::MacOs,
            "MacAdmin",
            NodeRole::Admin.default_scopes(),
            now_secs,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        let kp_sup = DeviceKeypair::generate();
        let sup_cert = CertBundle::issue_by_root(
            &root,
            kp_sup.node_id(),
            kp_sup.enc_pubkey(),
            NodeRole::SuperNode,
            NodePlatform::Linux,
            "hk-server",
            NodeRole::SuperNode.default_scopes(),
            now_secs,
            90 * 86_400,
            1,
            CertConstraints::default(),
        )
        .unwrap();

        (root, kp_admin, admin_cert, kp_sup, sup_cert, now_secs)
    }

    #[test]
    fn mutual_http_sig_roundtrip_and_tamper_replay_revocation_checks() {
        let (root, kp_admin, admin_cert, kp_sup, sup_cert, now_secs) = make_pair();
        let now_ms = now_secs * 1000 + 500;
        let mesh_id = root.mesh_id();
        let body = br#"{"method":"ping","params":{}}"#;
        let cache = HttpNonceReplayCache::default();
        let revs = RevocationSet::new();

        let req_hdrs = sign_http_request(
            &kp_admin,
            &admin_cert,
            &kp_sup.node_id(),
            "POST",
            "/v1/mesh/rpc",
            body,
            now_ms,
        )
        .unwrap();

        let ts_str = req_hdrs.ts_ms.to_string();
        let raw = RawHttpAuthHeaders {
            cert_b64: &req_hdrs.cert_b64,
            target_hex: &req_hdrs.target_hex,
            ts_ms_str: &ts_str,
            nonce_hex: &req_hdrs.nonce_hex,
            sig_b64: &req_hdrs.sig_b64,
        };

        // 1. Tampered body rejected BEFORE consuming nonce
        assert!(verify_http_request(
            raw,
            &mesh_id,
            &kp_sup.node_id(),
            &revs,
            &cache,
            "POST",
            "/v1/mesh/rpc",
            br#"{"method":"bot_delete","params":{}}"#,
            now_ms,
        )
        .is_err());
        assert!(cache.is_empty(), "invalid signature must not pollute replay cache");

        // 2. Wrong target node rejected
        let kp_other = DeviceKeypair::generate();
        assert!(matches!(
            verify_http_request(
                raw,
                &mesh_id,
                &kp_other.node_id(),
                &revs,
                &cache,
                "POST",
                "/v1/mesh/rpc",
                body,
                now_ms,
            ),
            Err(MeshError::NodeIdMismatch)
        ));

        // 3. Stale timestamp (>60s) rejected
        assert!(verify_http_request(
            raw,
            &mesh_id,
            &kp_sup.node_id(),
            &revs,
            &cache,
            "POST",
            "/v1/mesh/rpc",
            body,
            now_ms + HTTP_SIG_MAX_CLOCK_SKEW_MS + 1,
        )
        .is_err());

        // 4. Valid request accepted
        let verified = verify_http_request(
            raw,
            &mesh_id,
            &kp_sup.node_id(),
            &revs,
            &cache,
            "POST",
            "/v1/mesh/rpc",
            body,
            now_ms + 1_000,
        )
        .unwrap();
        assert_eq!(verified.caller_cert.node_id(), kp_admin.node_id());

        // 5. Replay of exact same nonce rejected
        assert!(verify_http_request(
            raw,
            &mesh_id,
            &kp_sup.node_id(),
            &revs,
            &cache,
            "POST",
            "/v1/mesh/rpc",
            body,
            now_ms + 1_001,
        )
        .is_err());

        // 6. Server signs response & client verifies server identity
        let resp_hdrs = sign_http_response(&kp_sup, &sup_cert, &verified.nonce, 200).unwrap();
        let verified_server = verify_http_response(
            &resp_hdrs.server_cert_b64,
            &resp_hdrs.server_sig_b64,
            &mesh_id,
            &kp_sup.node_id(),
            &revs,
            &req_hdrs.nonce,
            200,
            now_secs + 1,
        )
        .unwrap();
        assert_eq!(verified_server.node_id(), kp_sup.node_id());

        // Wrong expected peer ID fails response verification (prevents misrouted SSH tunnel)
        assert!(verify_http_response(
            &resp_hdrs.server_cert_b64,
            &resp_hdrs.server_sig_b64,
            &mesh_id,
            &kp_other.node_id(),
            &revs,
            &req_hdrs.nonce,
            200,
            now_secs + 1,
        )
        .is_err());

        // 7. Revoked caller rejected immediately
        let mut revs_after = RevocationSet::new();
        let rev_bundle = RevocationBundle::issue_by_root(
            &root,
            2,
            kp_admin.node_id(),
            admin_cert.leaf.payload.expires_at,
            now_secs + 2,
            RevocationReason::Compromised,
            true,
        )
        .unwrap();
        revs_after
            .merge_bundle(rev_bundle, &mesh_id, now_secs + 2)
            .unwrap();
        let req2 = sign_http_request(
            &kp_admin,
            &admin_cert,
            &kp_sup.node_id(),
            "POST",
            "/v1/mesh/rpc",
            body,
            now_ms + 2_000,
        )
        .unwrap();
        let ts2 = req2.ts_ms.to_string();
        assert!(matches!(
            verify_http_request(
                RawHttpAuthHeaders {
                    cert_b64: &req2.cert_b64,
                    target_hex: &req2.target_hex,
                    ts_ms_str: &ts2,
                    nonce_hex: &req2.nonce_hex,
                    sig_b64: &req2.sig_b64,
                },
                &mesh_id,
                &kp_sup.node_id(),
                &revs_after,
                &cache,
                "POST",
                "/v1/mesh/rpc",
                body,
                now_ms + 2_000,
            ),
            Err(MeshError::NodeRevoked(_))
        ));
    }
}

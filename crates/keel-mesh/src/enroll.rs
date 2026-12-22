use crate::cert::{CertBundle, NodePlatform};
use crate::error::{MeshError, MeshResult};
use crate::identity::{csprng_bytes, Blake3Hash, MeshId, NodeId};
use crate::key_rotation::KeyRotationBundle;
use crate::revocation::RevocationBundle;
use crate::scope::{MeshScope, NodeRole, ScopeSet};
use crate::serde_helpers;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey};
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use subtle::ConstantTimeEq;

pub const ENROLL_URI_PREFIX: &str = "keel://enroll?v=2&t=";
pub const ENROLL_TICKET_VERSION: u8 = 2;
pub const MIN_ENROLL_TTL_SECS: i64 = 30;
pub const DEFAULT_ENROLL_TTL_SECS: i64 = 300;
pub const MAX_ENROLL_TTL_SECS: i64 = 600;
pub const MAX_MESH_NAME_BYTES: usize = 32;
pub const CTX_ENROLL_SAS: &str = "keel.mesh.v2.enroll-sas";
pub const DOMAIN_SEP_ENROLL_CSR: &[u8] = b"keel.mesh.v2.enroll_csr\0";

/// Compact one-time enrollment ticket encoded as `keel://enroll?v=2&t=<base64url(postcard)>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollTicketV2 {
    pub v: u8,
    pub mesh_id: MeshId,
    pub mesh_name: String,
    pub enroller_addr: EndpointAddr,
    pub token: [u8; 32],
    pub intended_role: NodeRole,
    pub max_scopes: ScopeSet,
    pub expires_at: i64,
}

impl EnrollTicketV2 {
    pub fn new(
        mesh_id: MeshId,
        mesh_name: impl Into<String>,
        enroller_addr: EndpointAddr,
        intended_role: NodeRole,
        max_scopes: ScopeSet,
        now_secs: i64,
        ttl_secs: i64,
    ) -> MeshResult<Self> {
        let mesh_name = mesh_name.into();
        if mesh_name.is_empty() || mesh_name.len() > MAX_MESH_NAME_BYTES {
            return Err(MeshError::EnrollRejected(format!(
                "mesh_name must be 1..={MAX_MESH_NAME_BYTES} bytes"
            )));
        }
        if intended_role == NodeRole::Admin {
            return Err(MeshError::RolePrivilegeCeiling {
                role: intended_role.as_str().to_string(),
                forbidden: "Admin enrollment requires offline MeshRootKey ceremony".to_string(),
            });
        }
        // Strip desktop scopes & enforce role ceiling
        let sanitized_scopes = max_scopes
            .without(MeshScope::DesktopView)
            .without(MeshScope::DesktopControl)
            .without(MeshScope::MeshAdmin);
        intended_role.validate_scopes(sanitized_scopes)?;

        let clamped_ttl = ttl_secs.clamp(MIN_ENROLL_TTL_SECS, MAX_ENROLL_TTL_SECS);
        Ok(Self {
            v: ENROLL_TICKET_VERSION,
            mesh_id,
            mesh_name,
            enroller_addr,
            token: csprng_bytes::<32>(),
            intended_role,
            max_scopes: sanitized_scopes,
            expires_at: now_secs.saturating_add(clamped_ttl),
        })
    }

    pub fn enroller_node_id(&self) -> NodeId {
        NodeId::from(self.enroller_addr.id)
    }

    pub fn token_hash(&self) -> Blake3Hash {
        Blake3Hash::of(&self.token)
    }

    pub fn validate(&self, now_secs: i64) -> MeshResult<()> {
        if self.v != ENROLL_TICKET_VERSION {
            return Err(MeshError::UnsupportedVersion(self.v));
        }
        if self.mesh_name.is_empty() || self.mesh_name.len() > MAX_MESH_NAME_BYTES {
            return Err(MeshError::EnrollRejected("invalid mesh_name length".to_string()));
        }
        if now_secs > self.expires_at {
            return Err(MeshError::EnrollRejected("enrollment ticket expired".to_string()));
        }
        self.intended_role.validate_scopes(self.max_scopes)?;
        Ok(())
    }

    pub fn to_uri(&self) -> MeshResult<String> {
        let raw = postcard::to_stdvec(self)
            .map_err(|e| MeshError::Serialization(format!("postcard encode EnrollTicketV2: {e}")))?;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
        Ok(format!("{ENROLL_URI_PREFIX}{encoded}"))
    }

    pub fn from_uri(uri: &str) -> MeshResult<Self> {
        let rest = uri.trim().strip_prefix(ENROLL_URI_PREFIX).ok_or_else(|| {
            MeshError::EnrollRejected(format!("URI must start with '{ENROLL_URI_PREFIX}'"))
        })?;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(rest)
            .map_err(|e| MeshError::EnrollRejected(format!("invalid ticket base64url: {e}")))?;
        let ticket: Self = postcard::from_bytes(&raw)
            .map_err(|e| MeshError::EnrollRejected(format!("invalid ticket postcard: {e}")))?;
        if ticket.v != ENROLL_TICKET_VERSION {
            return Err(MeshError::UnsupportedVersion(ticket.v));
        }
        ticket.intended_role.validate_scopes(ticket.max_scopes)?;
        Ok(ticket)
    }

    /// Deterministic 6-digit SAS code bound to `(mesh_id, enroller_id, enrollee_id, token_hash)`.
    pub fn sas_code_for(&self, enrollee_node_id: &NodeId) -> String {
        compute_sas_code(
            &self.mesh_id,
            &self.enroller_node_id(),
            enrollee_node_id,
            &self.token_hash(),
        )
    }

    /// Deterministic 6-digit ticket SAS code displayable before an enrollee connects.
    pub fn ticket_sas_code(&self) -> String {
        compute_sas_code(
            &self.mesh_id,
            &self.enroller_node_id(),
            &NodeId::ZERO,
            &self.token_hash(),
        )
    }
}

/// Deterministic 6-digit zero-padded Short Authentication String (SAS) (`000000..=999999`).
pub fn compute_sas_code(
    mesh_id: &MeshId,
    enroller_id: &NodeId,
    enrollee_id: &NodeId,
    token_hash: &Blake3Hash,
) -> String {
    let mut input = Vec::with_capacity(32 * 4);
    input.extend_from_slice(mesh_id.as_bytes());
    input.extend_from_slice(enroller_id.as_bytes());
    input.extend_from_slice(enrollee_id.as_bytes());
    input.extend_from_slice(token_hash.as_bytes());
    let derived = blake3::derive_key(CTX_ENROLL_SAS, &input);
    let num = u32::from_be_bytes([derived[0], derived[1], derived[2], derived[3]]) % 1_000_000;
    format!("{num:06}")
}

/// Server-side one-time enrollment record storing ONLY `BLAKE3(token)` (never the plaintext token).
#[derive(Debug, Clone)]
pub struct PendingEnrollment {
    pub token_hash: Blake3Hash,
    pub intended_role: NodeRole,
    pub max_scopes: ScopeSet,
    pub expires_at: i64,
}

#[derive(Debug, Default)]
pub struct PendingEnrollmentStore {
    entries: HashMap<Blake3Hash, PendingEnrollment>,
}

impl PendingEnrollmentStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_ticket(&mut self, ticket: &EnrollTicketV2) {
        let token_hash = ticket.token_hash();
        self.entries.insert(
            token_hash,
            PendingEnrollment {
                token_hash,
                intended_role: ticket.intended_role,
                max_scopes: ticket.max_scopes,
                expires_at: ticket.expires_at,
            },
        );
    }

    /// Constant-time verification and atomic one-time consumption of an enrollment token.
    pub fn verify_and_consume(
        &mut self,
        presented_token: &[u8; 32],
        now_secs: i64,
    ) -> MeshResult<PendingEnrollment> {
        // Prune expired entries first
        self.entries.retain(|_, v| v.expires_at >= now_secs);

        let candidate_hash = Blake3Hash::of(presented_token);
        let mut matched_key: Option<Blake3Hash> = None;
        for key in self.entries.keys() {
            if bool::from(key.as_bytes().ct_eq(candidate_hash.as_bytes())) {
                matched_key = Some(*key);
            }
        }
        let key = matched_key
            .ok_or_else(|| MeshError::EnrollRejected("invalid or already consumed token".to_string()))?;
        let entry = self
            .entries
            .remove(&key)
            .ok_or_else(|| MeshError::EnrollRejected("token already consumed".to_string()))?;
        if now_secs > entry.expires_at {
            return Err(MeshError::EnrollRejected("enrollment ticket expired".to_string()));
        }
        Ok(entry)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollRequest {
    pub token: [u8; 32],
    pub enc_pubkey: [u8; 32],
    pub display_name: String,
    pub platform: NodePlatform,
    pub requested_scopes: ScopeSet,
    /// Proof-of-possession Ed25519 signature by the enrollee's transport key over
    /// `DOMAIN_SEP_ENROLL_CSR || BLAKE3(token) || enc_pubkey || display_name`.
    #[serde(with = "serde_helpers::bytes64")]
    pub csr_sig: [u8; 64],
}

impl EnrollRequest {
    pub fn sign_new(
        token: [u8; 32],
        enc_pubkey: [u8; 32],
        display_name: impl Into<String>,
        platform: NodePlatform,
        requested_scopes: ScopeSet,
        enrollee_signing_key: &SigningKey,
    ) -> Self {
        let display_name = display_name.into();
        let msg = Self::csr_message(&token, &enc_pubkey, &display_name);
        let csr_sig = enrollee_signing_key.sign(&msg).to_bytes();
        Self {
            token,
            enc_pubkey,
            display_name,
            platform,
            requested_scopes,
            csr_sig,
        }
    }

    pub fn verify_csr(&self, transport_peer_id: &NodeId) -> MeshResult<()> {
        let vk = transport_peer_id.verifying_key()?;
        let msg = Self::csr_message(&self.token, &self.enc_pubkey, &self.display_name);
        let sig = Signature::from_bytes(&self.csr_sig);
        vk.verify_strict(&msg, &sig)
            .map_err(|e| MeshError::EnrollRejected(format!("invalid CSR proof-of-possession: {e}")))
    }

    fn csr_message(token: &[u8; 32], enc_pubkey: &[u8; 32], display_name: &str) -> Vec<u8> {
        let token_hash = Blake3Hash::of(token);
        let mut msg = Vec::with_capacity(DOMAIN_SEP_ENROLL_CSR.len() + 32 + 32 + display_name.len());
        msg.extend_from_slice(DOMAIN_SEP_ENROLL_CSR);
        msg.extend_from_slice(token_hash.as_bytes());
        msg.extend_from_slice(enc_pubkey);
        msg.extend_from_slice(display_name.as_bytes());
        msg
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollResponse {
    pub ok: bool,
    #[serde(default)]
    pub cert_bundle: Option<CertBundle>,
    #[serde(default)]
    pub revocations: Vec<RevocationBundle>,
    #[serde(default)]
    pub key_rotations: Vec<KeyRotationBundle>,
    #[serde(default)]
    pub peer_hints: Vec<EndpointAddr>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollAck {
    pub ok: bool,
}

/// Pure-SSH zero-UDP first-time enrollment: Step 1 (Admin Desktop -> `keel-server enroll --stdio` stdin).
/// Sent over encrypted SSH stdin so the one-time ticket NEVER appears in process `argv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEnrollChallenge {
    pub ticket_uri: String,
    #[serde(default)]
    pub host_name: Option<String>,
    #[serde(default)]
    pub data_dir: Option<String>,
}

/// Pure-SSH zero-UDP first-time enrollment: Step 2 (`keel-server enroll --stdio` stdout -> Admin Desktop).
/// Carries the server's `NodeId` and Ed25519-signed CSR `EnrollRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEnrollClientEnvelope {
    pub node_id: String,
    pub request: EnrollRequest,
}

/// Pure-SSH zero-UDP first-time enrollment: Step 4 (`keel-server enroll --stdio` final stdout JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEnrollCompleteReport {
    pub ok: bool,
    pub node_id: String,
    pub mesh_id: String,
    pub role: String,
    pub display_name: String,
    pub sas_code: String,
    #[serde(default)]
    pub cert_path: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{DeviceKeypair, MeshRootKey};

    #[test]
    fn enroll_ticket_uri_sas_and_one_time_consumption() {
        let (root, _) = MeshRootKey::generate("").unwrap();
        let enroller = DeviceKeypair::generate();
        let enrollee = DeviceKeypair::generate();
        let now = 1_750_000_000;

        let addr = EndpointAddr::new(enroller.endpoint_id());
        let ticket = EnrollTicketV2::new(
            root.mesh_id(),
            "My Personal Mesh",
            addr,
            NodeRole::Workstation,
            NodeRole::Workstation.default_scopes(),
            now,
            300,
        )
        .unwrap();

        let uri = ticket.to_uri().unwrap();
        assert!(uri.starts_with(ENROLL_URI_PREFIX));

        let parsed = EnrollTicketV2::from_uri(&uri).unwrap();
        assert_eq!(parsed, ticket);
        parsed.validate(now + 10).unwrap();

        // Deterministic 6-digit SAS code
        let sas1 = ticket.sas_code_for(&enrollee.node_id());
        let sas2 = parsed.sas_code_for(&enrollee.node_id());
        assert_eq!(sas1, sas2);
        assert_eq!(sas1.len(), 6);
        assert!(sas1.chars().all(|c| c.is_ascii_digit()));

        // One-time token consumption prevents replay
        let mut store = PendingEnrollmentStore::new();
        store.register_ticket(&ticket);
        let consumed = store.verify_and_consume(&ticket.token, now + 10).unwrap();
        assert_eq!(consumed.intended_role, NodeRole::Workstation);
        assert!(matches!(
            store.verify_and_consume(&ticket.token, now + 11),
            Err(MeshError::EnrollRejected(_))
        ));
    }
}

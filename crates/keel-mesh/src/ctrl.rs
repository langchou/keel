use crate::capability::NodeCapabilityManifest;
use crate::cert::{CertBundle, CertRenewRequest, CertRenewResponse};
use crate::enroll::{EnrollAck, EnrollRequest, EnrollResponse};
use crate::error::{MeshError, MeshResult};
use crate::identity::{Blake3Hash, NodeId};
use crate::key_rotation::KeyRotationBundle;
use crate::revocation::RevocationBundle;
use crate::scope::ScopeSet;
use crate::serde_helpers;
use ed25519_dalek::{Signature, Signer, SigningKey};
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DOMAIN_SEP_GOSSIP_RECORD: &[u8] = b"keel.mesh.v2.gossip_record\0";

/// `keel/ctrl/1` Bi-Stream #0 (`PRI +100`) authentication, enrollment, pre-auth delta sync, and renewal frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CtrlAuthFrame {
    EnrollRequest(EnrollRequest),
    EnrollResponse(EnrollResponse),
    EnrollAck(EnrollAck),
    AuthHello {
        cert_bundle: CertBundle,
        rev_epoch: u64,
        rev_digest: Blake3Hash,
        key_rot_digest: Blake3Hash,
        nonce: [u8; 32],
    },
    RevocationAndKeyDeltaRequest {
        known_rev_hashes: Vec<Blake3Hash>,
        known_key_rot_hashes: Vec<Blake3Hash>,
    },
    RevocationAndKeyDeltaResponse {
        revocations: Vec<RevocationBundle>,
        key_rotations: Vec<KeyRotationBundle>,
        responder_known_rev_hashes: Vec<Blake3Hash>,
        responder_known_key_rot_hashes: Vec<Blake3Hash>,
    },
    RevocationAndKeyDeltaPush {
        revocations: Vec<RevocationBundle>,
        key_rotations: Vec<KeyRotationBundle>,
    },
    AuthOk {
        advertised_inbound_cap: ScopeSet,
        current_rev_epoch: u64,
    },
    AuthReject {
        code: u32,
        reason: String,
    },
    CertRenewRequest(CertRenewRequest),
    CertRenewResponse(CertRenewResponse),
}

/// `0x0110..0x011F`: Heartbeat and clock-skew telemetry frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeartbeatFrame {
    Ping {
        seq: u64,
        sent_mono_us: u64,
        active_path_hint: String,
    },
    Pong {
        seq: u64,
        echo_mono_us: u64,
        peer_unix_ms: i64,
        cpu_load_permille: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerPresenceState {
    Online,
    Draining,
    Sleeping,
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerGossipPayload {
    pub node_id: NodeId,
    pub incarnation: u64,
    pub state: PeerPresenceState,
    pub endpoint_addr: EndpointAddr,
    pub updated_at_unix_ms: i64,
}

impl PeerGossipPayload {
    pub fn canonical_signing_bytes(&self) -> MeshResult<Vec<u8>> {
        let body = postcard::to_stdvec(self)
            .map_err(|e| MeshError::Serialization(format!("postcard gossip payload: {e}")))?;
        let mut out = Vec::with_capacity(DOMAIN_SEP_GOSSIP_RECORD.len() + body.len());
        out.extend_from_slice(DOMAIN_SEP_GOSSIP_RECORD);
        out.extend_from_slice(&body);
        Ok(out)
    }
}

/// Self-signed peer presence and address record propagated via `keel/ctrl/1` Gossip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerGossipRecord {
    pub payload: PeerGossipPayload,
    #[serde(with = "serde_helpers::bytes64")]
    pub signature: [u8; 64],
}

impl PeerGossipRecord {
    pub fn sign(payload: PeerGossipPayload, signing_key: &SigningKey) -> MeshResult<Self> {
        let msg = payload.canonical_signing_bytes()?;
        let signature = signing_key.sign(&msg).to_bytes();
        Ok(Self { payload, signature })
    }

    pub fn verify(&self) -> MeshResult<()> {
        let vk = self.payload.node_id.verifying_key()?;
        let msg = self.payload.canonical_signing_bytes()?;
        let sig = Signature::from_bytes(&self.signature);
        vk.verify_strict(&msg, &sig)
            .map_err(|e| MeshError::ProtocolViolation(format!("invalid gossip sig: {e}")))
    }
}

/// `0x0120..0x012F`: Peer topology, revocation, and key-rotation Gossip frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GossipFrame {
    Digest {
        peer_incarnations: BTreeMap<NodeId, u64>,
        rev_digest: Blake3Hash,
        key_rot_digest: Blake3Hash,
    },
    Delta {
        peers: Vec<PeerGossipRecord>,
        revocations: Vec<RevocationBundle>,
        key_rotations: Vec<KeyRotationBundle>,
    },
}

/// `0x0130..0x013F`: Capability manifest update frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityFrame {
    Manifest(NodeCapabilityManifest),
}

/// `0x0160..0x016F`: High-risk session Consent signaling frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CtrlConsentFrame {
    RequestConsent {
        requested_scopes: ScopeSet,
        ttl_secs: i64,
        allow_clipboard: bool,
        reason: String,
    },
    ConsentDecision {
        approved: bool,
        grant_id: Option<[u8; 16]>,
        granted_scopes: ScopeSet,
        expires_at: Option<i64>,
        deny_reason: Option<String>,
    },
    RenewConsent {
        grant_id: [u8; 16],
        extend_secs: i64,
    },
    DowngradeConsent {
        grant_id: [u8; 16],
    },
    RevokeConsent {
        grant_id: [u8; 16],
        reason: String,
    },
}

/// Multiplexed post-authentication control message on `keel/ctrl/1` Bi-Stream #0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CtrlMessage {
    Heartbeat(HeartbeatFrame),
    Gossip(GossipFrame),
    Capability(CapabilityFrame),
    Consent(CtrlConsentFrame),
    CertRenewRequest(CertRenewRequest),
    CertRenewResponse(CertRenewResponse),
}

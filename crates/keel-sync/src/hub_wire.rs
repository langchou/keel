//! Zero-knowledge E2EE `KeelHubMailbox` wire DTOs and bounded JSON codecs.
//!
//! Designed for Tier-2 Super-Node Hub synchronization over `keel/rpc/1` and loopback HTTP
//! (`/v1/hub/*`). Every event batch and blob carried on the wire is already encrypted client-side
//! with `XChaCha20-Poly1305` ([`EncryptedEventBatch`], [`EncryptedBlob`]), so the Hub never sees
//! plaintext prompts, diffs, or source code.

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::crypto::{EncryptedBlob, EncryptedEventBatch};
use crate::error::SyncError;
use crate::event::{BlobHash, MeshId, NodeId, VectorFrontier};
use crate::lease::{LeaseCasOutcome, LeaseCasRequest, SingleWriterLease};
use crate::mailbox::PushReceipt;

/// Current wire protocol version for `KeelHubMailbox` frames.
pub const HUB_WIRE_VERSION: u16 = 1;

/// Maximum wire frame size accepted by [`decode_hub_json`] / [`encode_hub_json`] (64 MiB).
pub const MAX_HUB_WIRE_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// Canonical `keel/rpc/1` method names for the Tier-2 `KeelHubMailbox`.
pub const HUB_METHOD_PUSH_EVENTS: &str = "hub.push_events";
pub const HUB_METHOD_PULL_EVENTS: &str = "hub.pull_events";
pub const HUB_METHOD_PUT_BLOB: &str = "hub.put_blob";
pub const HUB_METHOD_GET_BLOB: &str = "hub.get_blob";
pub const HUB_METHOD_CAS_LEASE: &str = "hub.cas_lease";
pub const HUB_METHOD_READ_LEASE: &str = "hub.read_lease";
pub const HUB_METHOD_ANNOUNCE_PEER: &str = "hub.announce_peer";
pub const HUB_METHOD_LIST_PEERS: &str = "hub.list_peers";

/// Request to push a single zero-knowledge [`EncryptedEventBatch`] to `KeelHubMailbox`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPushEventsRequest {
    pub mesh_id: MeshId,
    pub batch: EncryptedEventBatch,
}

impl HubPushEventsRequest {
    /// Verifies mesh consistency and cryptographic BLAKE3 batch integrity without decrypting.
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.mesh_id.as_str().trim().is_empty() {
            return Err(SyncError::Mailbox("mesh_id cannot be empty".to_string()));
        }
        if self.batch.mesh_id != self.mesh_id {
            return Err(SyncError::Mailbox(format!(
                "batch mesh_id `{}` does not match request mesh_id `{}`",
                self.batch.mesh_id, self.mesh_id
            )));
        }
        if self.batch.ciphertext.is_empty() {
            return Err(SyncError::Mailbox(
                "encrypted event batch ciphertext cannot be empty".to_string(),
            ));
        }
        self.batch.verify_integrity()
    }
}

/// Response acknowledging storage (or idempotent deduplication) of an [`EncryptedEventBatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPushEventsResponse {
    pub receipt: PushReceipt,
    pub deduplicated: bool,
    pub server_time: DateTime<Utc>,
}

/// Request to pull encrypted event batches strictly newer than `frontier`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPullEventsRequest {
    pub mesh_id: MeshId,
    pub frontier: VectorFrontier,
    pub limit: usize,
}

impl HubPullEventsRequest {
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.mesh_id.as_str().trim().is_empty() {
            return Err(SyncError::Mailbox("mesh_id cannot be empty".to_string()));
        }
        if self.limit == 0 {
            return Err(SyncError::Mailbox("pull limit must be >= 1".to_string()));
        }
        Ok(())
    }
}

/// Response carrying opaque [`EncryptedEventBatch`] envelopes newer than the caller's frontier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPullEventsResponse {
    #[serde(default)]
    pub batches: Vec<EncryptedEventBatch>,
    pub has_more: bool,
    pub hub_frontier: VectorFrontier,
    pub server_time: DateTime<Utc>,
}

/// Request to upload a zero-knowledge content-addressed [`EncryptedBlob`] to `KeelHubMailbox`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPutBlobRequest {
    pub mesh_id: MeshId,
    pub blob: EncryptedBlob,
}

impl HubPutBlobRequest {
    /// Verifies mesh consistency and basic ciphertext presence without decrypting.
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.mesh_id.as_str().trim().is_empty() {
            return Err(SyncError::Mailbox("mesh_id cannot be empty".to_string()));
        }
        if self.blob.mesh_id != self.mesh_id {
            return Err(SyncError::Mailbox(format!(
                "blob mesh_id `{}` does not match request mesh_id `{}`",
                self.blob.mesh_id, self.mesh_id
            )));
        }
        if self.blob.ciphertext.is_empty() {
            return Err(SyncError::Mailbox(
                "encrypted blob ciphertext cannot be empty".to_string(),
            ));
        }
        Ok(())
    }
}

/// Response acknowledging content-addressed [`EncryptedBlob`] storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPutBlobResponse {
    pub blob_hash: BlobHash,
    pub stored_bytes: u64,
    pub deduplicated: bool,
    pub server_time: DateTime<Utc>,
}

/// Request to fetch an [`EncryptedBlob`] by its plaintext BLAKE3 hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubGetBlobRequest {
    pub mesh_id: MeshId,
    pub blob_hash: BlobHash,
}

/// Response carrying an optional [`EncryptedBlob`] (or `None` when not present on the Hub).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubGetBlobResponse {
    pub blob_hash: BlobHash,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<EncryptedBlob>,
}

/// Request to atomically compare-and-swap a [`SingleWriterLease`] via the Tier-2 Hub Witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubCasLeaseRequest {
    pub mesh_id: MeshId,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_holder: Option<NodeId>,
    pub proposed: SingleWriterLease,
}

impl HubCasLeaseRequest {
    /// Builds a [`HubCasLeaseRequest`] from a [`MeshId`] and [`LeaseCasRequest`].
    pub fn from_lease_cas(mesh_id: MeshId, req: LeaseCasRequest) -> Self {
        Self {
            mesh_id,
            thread_id: req.thread_id,
            expected_epoch: req.expected_epoch,
            expected_holder: req.expected_holder,
            proposed: req.proposed,
        }
    }

    /// Converts this wire request into a [`LeaseCasRequest`] suitable for
    /// [`crate::lease::validate_cas_transition`].
    pub fn to_lease_cas_request(&self) -> LeaseCasRequest {
        LeaseCasRequest {
            thread_id: self.thread_id.clone(),
            expected_epoch: self.expected_epoch,
            expected_holder: self.expected_holder.clone(),
            proposed: self.proposed.clone(),
        }
    }

    /// Consumes this wire request and returns a [`LeaseCasRequest`].
    pub fn into_lease_cas_request(self) -> LeaseCasRequest {
        LeaseCasRequest {
            thread_id: self.thread_id,
            expected_epoch: self.expected_epoch,
            expected_holder: self.expected_holder,
            proposed: self.proposed,
        }
    }

    /// Validates structural and canonical fencing-token invariants before touching storage.
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.mesh_id.as_str().trim().is_empty() {
            return Err(SyncError::Mailbox("mesh_id cannot be empty".to_string()));
        }
        if self.thread_id.trim().is_empty() {
            return Err(SyncError::Mailbox("thread_id cannot be empty".to_string()));
        }
        if self.proposed.thread_id != self.thread_id {
            return Err(SyncError::LeaseConflict {
                thread_id: self.thread_id.clone(),
                reason: format!(
                    "proposed thread_id `{}` != request thread_id `{}`",
                    self.proposed.thread_id, self.thread_id
                ),
            });
        }
        if self.proposed.lease_epoch == 0 {
            return Err(SyncError::LeaseConflict {
                thread_id: self.thread_id.clone(),
                reason: "lease_epoch must be >= 1".to_string(),
            });
        }
        let expected_token = SingleWriterLease::compute_fencing_token(
            &self.proposed.thread_id,
            self.proposed.lease_epoch,
            &self.proposed.holder_node_id,
        );
        if self.proposed.fencing_token != expected_token {
            return Err(SyncError::LeaseConflict {
                thread_id: self.thread_id.clone(),
                reason: "proposed fencing_token does not match canonical token".to_string(),
            });
        }
        Ok(())
    }
}

/// Response from the Tier-2 Hub Witness carrying the linearizable [`LeaseCasOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubCasLeaseResponse {
    pub thread_id: String,
    pub outcome: LeaseCasOutcome,
    pub witness_time: DateTime<Utc>,
}

/// Request to read the current [`SingleWriterLease`] for a thread from the Hub Witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubReadLeaseRequest {
    pub mesh_id: MeshId,
    pub thread_id: String,
}

/// Response carrying the current [`SingleWriterLease`] (if any) stored by the Hub Witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubReadLeaseResponse {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<SingleWriterLease>,
    pub witness_time: DateTime<Utc>,
}

/// Rendezvous peer directory record cached by a Tier-2 Super-Node Hub to accelerate NAT discovery.
///
/// Contains only node identity, reachability hints, capability tags, and optional Ed25519
/// signature — never plaintext project files, prompts, or private keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPeerRecord {
    pub mesh_id: MeshId,
    pub node_id: NodeId,
    pub display_name: String,
    pub role: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_addrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capability_tags: Vec<String>,
    pub online: bool,
    pub last_seen_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_hex: Option<String>,
}

impl HubPeerRecord {
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.mesh_id.as_str().trim().is_empty() {
            return Err(SyncError::Mailbox(
                "peer record mesh_id cannot be empty".to_string(),
            ));
        }
        if self.node_id.as_str().trim().is_empty() {
            return Err(SyncError::Mailbox(
                "peer record node_id cannot be empty".to_string(),
            ));
        }
        if self.display_name.trim().is_empty() {
            return Err(SyncError::Mailbox(
                "peer record display_name cannot be empty".to_string(),
            ));
        }
        Ok(())
    }
}

/// Request to upsert a [`HubPeerRecord`] into the Hub rendezvous directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPeerAnnounceRequest {
    pub record: HubPeerRecord,
}

/// Request to list peers known to the Hub for `mesh_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPeerListRequest {
    pub mesh_id: MeshId,
    #[serde(default)]
    pub online_only: bool,
}

/// Response returning cached [`HubPeerRecord`] entries for `mesh_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPeerListResponse {
    pub mesh_id: MeshId,
    #[serde(default)]
    pub peers: Vec<HubPeerRecord>,
    pub server_time: DateTime<Utc>,
}

/// Unified tagged wire envelope covering all `KeelHubMailbox` request and response DTOs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HubWireFrame {
    PushEventsRequest(HubPushEventsRequest),
    PushEventsResponse(HubPushEventsResponse),
    PullEventsRequest(HubPullEventsRequest),
    PullEventsResponse(HubPullEventsResponse),
    PutBlobRequest(HubPutBlobRequest),
    PutBlobResponse(HubPutBlobResponse),
    GetBlobRequest(HubGetBlobRequest),
    GetBlobResponse(HubGetBlobResponse),
    CasLeaseRequest(HubCasLeaseRequest),
    CasLeaseResponse(HubCasLeaseResponse),
    ReadLeaseRequest(HubReadLeaseRequest),
    ReadLeaseResponse(HubReadLeaseResponse),
    PeerAnnounceRequest(HubPeerAnnounceRequest),
    PeerListRequest(HubPeerListRequest),
    PeerListResponse(HubPeerListResponse),
}

/// Serializes any Hub wire DTO to UTF-8 JSON while enforcing [`MAX_HUB_WIRE_FRAME_BYTES`].
pub fn encode_hub_json<T: Serialize>(value: &T) -> Result<Vec<u8>, SyncError> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_HUB_WIRE_FRAME_BYTES {
        return Err(SyncError::Mailbox(format!(
            "hub wire frame size {} B exceeds maximum {} B",
            bytes.len(),
            MAX_HUB_WIRE_FRAME_BYTES
        )));
    }
    Ok(bytes)
}

/// Deserializes any Hub wire DTO from UTF-8 JSON while enforcing [`MAX_HUB_WIRE_FRAME_BYTES`].
pub fn decode_hub_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, SyncError> {
    if bytes.len() > MAX_HUB_WIRE_FRAME_BYTES {
        return Err(SyncError::Mailbox(format!(
            "hub wire frame size {} B exceeds maximum {} B",
            bytes.len(),
            MAX_HUB_WIRE_FRAME_BYTES
        )));
    }
    Ok(serde_json::from_slice(bytes)?)
}

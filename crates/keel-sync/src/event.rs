use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::SyncError;
use crate::project_key::{ProjectCatalogEntry, ProjectKey};

/// Payloads at or above this threshold (64 KiB) are offloaded to content-addressed BLAKE3 blobs.
pub const BLOB_OFFLOAD_THRESHOLD_BYTES: usize = 64 * 1024;

/// Maximum inline preview length attached to a `BlobRef` (< 2 KiB).
pub const INLINE_PREVIEW_MAX_BYTES: usize = 2048;

/// Domain separation prefix for canonical `SyncEvent` ID hashing.
const DOMAIN_SEP_SYNC_EVENT: &[u8] = b"keel.sync.v1.event\0";

/// 32-byte BLAKE3 hash serialized as a 64-character lowercase hex string.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Blake3Hash(pub [u8; 32]);

impl Blake3Hash {
    pub fn hash(data: &[u8]) -> Self {
        Self(*blake3::hash(data).as_bytes())
    }

    pub fn keyed_domain(domain: &[u8], data: &[u8]) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(domain);
        hasher.update(data);
        Self(*hasher.finalize().as_bytes())
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, SyncError> {
        let bytes = hex::decode(s).map_err(|e| SyncError::InvalidHash(e.to_string()))?;
        if bytes.len() != 32 {
            return Err(SyncError::InvalidHash(format!(
                "expected 32 bytes (64 hex chars), got {} bytes",
                bytes.len()
            )));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for Blake3Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Blake3Hash({})", self.to_hex())
    }
}

impl fmt::Display for Blake3Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Blake3Hash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Blake3Hash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

pub type EventId = Blake3Hash;
pub type BlobHash = Blake3Hash;

/// Strongly typed mesh identifier (e.g. 64-char hex or `kmesh_...`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeshId(pub String);

impl MeshId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(hex::encode(bytes))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MeshId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for MeshId {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for MeshId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

/// Strongly typed node identifier (e.g. 64-char hex Ed25519 pubkey or readable node slug).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub String);

impl NodeId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(hex::encode(bytes))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for NodeId {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for NodeId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

/// Hybrid Logical Clock timestamp establishing a deterministic cross-device total order
/// `(physical_ms, logical, node_id)` with a 60-second future drift guard.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HlcTimestamp {
    pub physical_ms: u64,
    pub logical: u16,
    pub node_id: NodeId,
}

impl HlcTimestamp {
    /// Maximum allowed remote future clock skew (60 seconds).
    pub const MAX_CLOCK_DRIFT_MS: u64 = 60_000;

    pub fn new(physical_ms: u64, logical: u16, node_id: NodeId) -> Self {
        Self {
            physical_ms,
            logical,
            node_id,
        }
    }

    /// Advances the local HLC on a local event.
    pub fn tick_local(last: &Self, now_ms: u64, self_node: NodeId) -> Self {
        if now_ms > last.physical_ms {
            Self {
                physical_ms: now_ms,
                logical: 0,
                node_id: self_node,
            }
        } else if let Some(next_logical) = last.logical.checked_add(1) {
            Self {
                physical_ms: last.physical_ms,
                logical: next_logical,
                node_id: self_node,
            }
        } else {
            Self {
                physical_ms: last.physical_ms.saturating_add(1),
                logical: 0,
                node_id: self_node,
            }
        }
    }

    /// Merges a received remote HLC timestamp into the local clock, rejecting timestamps
    /// that exceed the 60-second future drift guardrail.
    pub fn merge_remote(
        last: &Self,
        remote: &Self,
        now_ms: u64,
        self_node: NodeId,
    ) -> Result<Self, SyncError> {
        if remote.physical_ms > now_ms.saturating_add(Self::MAX_CLOCK_DRIFT_MS) {
            return Err(SyncError::ClockDriftExceeded {
                remote_ms: remote.physical_ms,
                local_ms: now_ms,
                max_drift_ms: Self::MAX_CLOCK_DRIFT_MS,
            });
        }

        let max_phys = now_ms.max(last.physical_ms).max(remote.physical_ms);
        let (physical_ms, logical) = if max_phys == last.physical_ms && max_phys == remote.physical_ms
        {
            bump_logical(max_phys, last.logical.max(remote.logical))
        } else if max_phys == last.physical_ms {
            bump_logical(max_phys, last.logical)
        } else if max_phys == remote.physical_ms {
            bump_logical(max_phys, remote.logical)
        } else {
            (max_phys, 0)
        };

        Ok(Self {
            physical_ms,
            logical,
            node_id: self_node,
        })
    }
}

fn bump_logical(physical_ms: u64, current_logical: u16) -> (u64, u16) {
    match current_logical.checked_add(1) {
        Some(next) => (physical_ms, next),
        None => (physical_ms.saturating_add(1), 0),
    }
}

/// Stateful Hybrid Logical Clock (HLC) generator for a local node.
#[derive(Debug, Clone)]
pub struct HybridLogicalClock {
    node_id: NodeId,
    last: HlcTimestamp,
}

impl HybridLogicalClock {
    pub fn new(node_id: NodeId) -> Self {
        Self {
            last: HlcTimestamp::new(0, 0, node_id.clone()),
            node_id,
        }
    }

    pub fn with_initial(last: HlcTimestamp) -> Self {
        Self {
            node_id: last.node_id.clone(),
            last,
        }
    }

    pub fn node_id(&self) -> &NodeId {
        &self.node_id
    }

    pub fn current(&self) -> &HlcTimestamp {
        &self.last
    }

    /// Generates the next monotonic HLC timestamp using an explicit wall-clock `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> HlcTimestamp {
        let next = HlcTimestamp::tick_local(&self.last, now_ms, self.node_id.clone());
        self.last = next.clone();
        next
    }

    /// Generates the next monotonic HLC timestamp using current system UTC milliseconds.
    pub fn tick_now(&mut self) -> HlcTimestamp {
        let now_ms = Utc::now().timestamp_millis().max(0) as u64;
        self.tick(now_ms)
    }

    /// Merges a remote event's HLC timestamp using an explicit wall-clock `now_ms`.
    pub fn merge(&mut self, remote: &HlcTimestamp, now_ms: u64) -> Result<HlcTimestamp, SyncError> {
        let next = HlcTimestamp::merge_remote(&self.last, remote, now_ms, self.node_id.clone())?;
        self.last = next.clone();
        Ok(next)
    }

    /// Merges a remote event's HLC timestamp using current system UTC milliseconds.
    pub fn merge_now(&mut self, remote: &HlcTimestamp) -> Result<HlcTimestamp, SyncError> {
        let now_ms = Utc::now().timestamp_millis().max(0) as u64;
        self.merge(remote, now_ms)
    }
}

/// Per-node sequence watermark used for exact delta anti-entropy synchronization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorFrontier {
    pub seq_by_node: BTreeMap<NodeId, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tip_event_ids: Vec<EventId>,
}

impl VectorFrontier {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seq_for(&self, node_id: &NodeId) -> u64 {
        self.seq_by_node.get(node_id).copied().unwrap_or(0)
    }

    pub fn contains(&self, node_id: &NodeId, seq: u64) -> bool {
        self.seq_for(node_id) >= seq
    }

    pub fn observe(&mut self, event: &SyncEvent) {
        let entry = self
            .seq_by_node
            .entry(event.origin_node_id.clone())
            .or_insert(0);
        if event.origin_seq > *entry {
            *entry = event.origin_seq;
        }
        // Maintain DAG tips: remove parents now superseded by this event, add event_id.
        self.tip_event_ids.retain(|tip| !event.parents.contains(tip));
        if !self.tip_event_ids.contains(&event.event_id) {
            self.tip_event_ids.push(event.event_id);
            self.tip_event_ids.sort();
        }
    }

    pub fn merge(&mut self, other: &VectorFrontier) {
        for (node, &seq) in &other.seq_by_node {
            let entry = self.seq_by_node.entry(node.clone()).or_insert(0);
            if seq > *entry {
                *entry = seq;
            }
        }
        for &tip in &other.tip_event_ids {
            if !self.tip_event_ids.contains(&tip) {
                self.tip_event_ids.push(tip);
            }
        }
        self.tip_event_ids.sort();
    }
}

/// Compression algorithm applied to offloaded blob bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobCompression {
    #[default]
    None,
    Deflate,
}

/// Content-addressed BLAKE3 reference for payloads `>= 64 KiB` or binary attachments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobRef {
    pub hash: BlobHash,
    pub size_bytes: u64,
    pub mime_type: String,
    #[serde(default)]
    pub compression: BlobCompression,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_preview: Option<String>,
}

impl BlobRef {
    /// Returns the canonical `keel-blob://blake3/<64hex>` URI.
    pub fn uri(&self) -> String {
        format!("keel-blob://blake3/{}", self.hash.to_hex())
    }
}

/// Explicit record of a file skipped by the Shadow WIP security or size guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    SecretGuard,
    SizeLimit,
}

/// Metadata entry for a file omitted from Shadow WIP (never stores file content).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFile {
    pub path: String,
    pub reason: SkipReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

/// Semantic domain event payloads replicated via the append-only `SyncEvent` DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventPayload {
    ProjectUpserted(ProjectCatalogEntry),
    ThreadCreated {
        thread_id: String,
        project_key: ProjectKey,
        slug: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_thread_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swarm_goal: Option<String>,
    },
    ThreadUpdated {
        thread_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slug: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_state: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swarm_goal: Option<String>,
    },
    MessageAppended {
        thread_id: String,
        message_id: String,
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_inline: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_blob: Option<BlobRef>,
        turn_index: u64,
    },
    ToolSummary {
        thread_id: String,
        call_id: String,
        tool_name: String,
        status: String,
        summary_inline: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_blob: Option<BlobRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    DecisionProposed {
        thread_id: String,
        decision_id: String,
        title: String,
        prompt: String,
        options: Vec<String>,
    },
    DecisionResolved {
        thread_id: String,
        decision_id: String,
        option_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rationale: Option<String>,
        resolved_by_node: NodeId,
    },
    InlineNoteAdded {
        thread_id: String,
        note_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        body: String,
        #[serde(default)]
        dispatched: bool,
    },
    ArtifactRef {
        thread_id: String,
        artifact_id: String,
        title: String,
        artifact_kind: String,
        version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_inline: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_blob: Option<BlobRef>,
    },
    LeaseAcquired {
        thread_id: String,
        holder_node_id: NodeId,
        lease_epoch: u64,
        fencing_token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_wip_oid: Option<String>,
        ttl_ms: u64,
    },
    LeaseReleased {
        thread_id: String,
        holder_node_id: NodeId,
        lease_epoch: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_wip_oid: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handoff_to: Option<NodeId>,
    },
    LeaseFenced {
        thread_id: String,
        fenced_node_id: NodeId,
        stale_epoch: u64,
        observed_epoch: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diverged_wip_ref: Option<String>,
    },
    WipCheckpoint {
        thread_id: String,
        lease_epoch: u64,
        base_commit_oid: String,
        wip_commit_oid: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        staged_tree_oid: Option<String>,
        diff_stat: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped_files: Vec<SkippedFile>,
    },
    SharedBotEvent {
        bot_id: String,
        bot_handle: String,
        thread_id: String,
        host_node_id: NodeId,
        event_kind: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metadata_json: Option<String>,
    },
    RehydrationCheckpoint {
        thread_id: String,
        up_to_turn: u64,
        summary_text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        key_files: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        open_todos: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latest_test_result: Option<String>,
    },
    MemoryUpserted {
        memory_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_key: Option<ProjectKey>,
        tier: String,
        content: String,
        enabled: bool,
    },
}

/// Append-only, content-addressed causal DAG event envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncEvent {
    pub schema_version: u16,
    pub event_id: EventId,
    pub mesh_id: MeshId,
    pub origin_node_id: NodeId,
    pub origin_seq: u64,
    pub hlc: HlcTimestamp,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<EventId>,
    pub aggregate_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blob_refs: Vec<BlobRef>,
    pub payload: EventPayload,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CanonicalEventBody<'a> {
    schema_version: u16,
    mesh_id: &'a MeshId,
    origin_node_id: &'a NodeId,
    origin_seq: u64,
    hlc: &'a HlcTimestamp,
    parents: &'a [EventId],
    aggregate_id: &'a str,
    lease_epoch: Option<u64>,
    blob_refs: &'a [BlobRef],
    payload: &'a EventPayload,
}

impl SyncEvent {
    pub const SCHEMA_VERSION: u16 = 1;

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mesh_id: MeshId,
        origin_node_id: NodeId,
        origin_seq: u64,
        hlc: HlcTimestamp,
        mut parents: Vec<EventId>,
        aggregate_id: impl Into<String>,
        lease_epoch: Option<u64>,
        blob_refs: Vec<BlobRef>,
        payload: EventPayload,
    ) -> Result<Self, SyncError> {
        parents.sort();
        parents.dedup();
        let aggregate_id = aggregate_id.into();
        let event_id = Self::compute_id(
            Self::SCHEMA_VERSION,
            &mesh_id,
            &origin_node_id,
            origin_seq,
            &hlc,
            &parents,
            &aggregate_id,
            lease_epoch,
            &blob_refs,
            &payload,
        )?;
        Ok(Self {
            schema_version: Self::SCHEMA_VERSION,
            event_id,
            mesh_id,
            origin_node_id,
            origin_seq,
            hlc,
            parents,
            aggregate_id,
            lease_epoch,
            blob_refs,
            payload,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_id(
        schema_version: u16,
        mesh_id: &MeshId,
        origin_node_id: &NodeId,
        origin_seq: u64,
        hlc: &HlcTimestamp,
        parents: &[EventId],
        aggregate_id: &str,
        lease_epoch: Option<u64>,
        blob_refs: &[BlobRef],
        payload: &EventPayload,
    ) -> Result<EventId, SyncError> {
        let body = CanonicalEventBody {
            schema_version,
            mesh_id,
            origin_node_id,
            origin_seq,
            hlc,
            parents,
            aggregate_id,
            lease_epoch,
            blob_refs,
            payload,
        };
        let bytes = serde_json::to_vec(&body)?;
        Ok(Blake3Hash::keyed_domain(DOMAIN_SEP_SYNC_EVENT, &bytes))
    }

    /// Recomputes and validates the event's BLAKE3 content hash.
    pub fn verify_id(&self) -> Result<(), SyncError> {
        let computed = Self::compute_id(
            self.schema_version,
            &self.mesh_id,
            &self.origin_node_id,
            self.origin_seq,
            &self.hlc,
            &self.parents,
            &self.aggregate_id,
            self.lease_epoch,
            &self.blob_refs,
            &self.payload,
        )?;
        if computed != self.event_id {
            return Err(SyncError::EventIntegrityMismatch {
                expected: self.event_id.to_hex(),
                actual: computed.to_hex(),
            });
        }
        Ok(())
    }
}

/// Deterministic causal topological sort over a set of `SyncEvent`s.
///
/// - Idempotently deduplicates events by `event_id`.
/// - Guarantees every parent present in the set appears strictly before its children.
/// - Breaks ties between concurrent events deterministically by `(hlc, event_id)`.
/// - Returns `SyncError::CycleDetected` if the parent graph contains a cycle.
pub fn topological_sort_events(events: &[SyncEvent]) -> Result<Vec<SyncEvent>, SyncError> {
    let mut by_id: BTreeMap<EventId, SyncEvent> = BTreeMap::new();
    for event in events {
        by_id.entry(event.event_id).or_insert_with(|| event.clone());
    }

    let mut in_degree: HashMap<EventId, usize> = HashMap::with_capacity(by_id.len());
    let mut children: HashMap<EventId, Vec<EventId>> = HashMap::new();

    for (&id, ev) in &by_id {
        let mut degree = 0usize;
        for &parent_id in &ev.parents {
            if by_id.contains_key(&parent_id) {
                degree += 1;
                children.entry(parent_id).or_default().push(id);
            }
        }
        in_degree.insert(id, degree);
    }

    // Priority queue ordered deterministically by (HLC, EventId).
    let mut ready: BTreeSet<(HlcTimestamp, EventId)> = BTreeSet::new();
    for (&id, &deg) in &in_degree {
        if deg == 0 {
            let ev = &by_id[&id];
            ready.insert((ev.hlc.clone(), id));
        }
    }

    let mut ordered = Vec::with_capacity(by_id.len());
    while let Some((_hlc, id)) = ready.pop_first() {
        let ev = by_id[&id].clone();
        ordered.push(ev);

        if let Some(kids) = children.get(&id) {
            for &kid_id in kids {
                if let Some(deg) = in_degree.get_mut(&kid_id) {
                    *deg -= 1;
                    if *deg == 0 {
                        let kid = &by_id[&kid_id];
                        ready.insert((kid.hlc.clone(), kid_id));
                    }
                }
            }
        }
    }

    if ordered.len() != by_id.len() {
        return Err(SyncError::CycleDetected(format!(
            "sorted {} of {} events",
            ordered.len(),
            by_id.len()
        )));
    }

    Ok(ordered)
}

/// Summary of an idempotent `SyncEventLog::merge` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeStats {
    pub inserted: usize,
    pub duplicates_ignored: usize,
}

/// In-memory append-only `SyncEvent` log with idempotent merge, causal ordering, and frontier delta.
#[derive(Debug, Clone, Default)]
pub struct SyncEventLog {
    events: BTreeMap<EventId, SyncEvent>,
    frontier: VectorFrontier,
}

impl SyncEventLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn contains(&self, event_id: &EventId) -> bool {
        self.events.contains_key(event_id)
    }

    pub fn get(&self, event_id: &EventId) -> Option<&SyncEvent> {
        self.events.get(event_id)
    }

    pub fn frontier(&self) -> &VectorFrontier {
        &self.frontier
    }

    /// Idempotently appends a single verified event. Returns `Ok(true)` if newly inserted,
    /// `Ok(false)` if already present.
    pub fn append(&mut self, event: SyncEvent) -> Result<bool, SyncError> {
        event.verify_id()?;
        if self.events.contains_key(&event.event_id) {
            return Ok(false);
        }
        self.frontier.observe(&event);
        self.events.insert(event.event_id, event);
        Ok(true)
    }

    /// Idempotently merges an iterator of events (in any order, including duplicates).
    pub fn merge<I: IntoIterator<Item = SyncEvent>>(
        &mut self,
        incoming: I,
    ) -> Result<MergeStats, SyncError> {
        let mut inserted = 0usize;
        let mut duplicates_ignored = 0usize;
        for event in incoming {
            if self.append(event)? {
                inserted += 1;
            } else {
                duplicates_ignored += 1;
            }
        }
        Ok(MergeStats {
            inserted,
            duplicates_ignored,
        })
    }

    /// Returns all events in deterministic causal topological order.
    pub fn ordered_events(&self) -> Result<Vec<SyncEvent>, SyncError> {
        let all: Vec<SyncEvent> = self.events.values().cloned().collect();
        topological_sort_events(&all)
    }

    /// Returns all events for a single aggregate (e.g. a `thread_id`) in causal order.
    pub fn events_for_aggregate(&self, aggregate_id: &str) -> Result<Vec<SyncEvent>, SyncError> {
        let filtered: Vec<SyncEvent> = self
            .events
            .values()
            .filter(|ev| ev.aggregate_id == aggregate_id)
            .cloned()
            .collect();
        topological_sort_events(&filtered)
    }

    /// Returns the causal delta of events unseen by `remote_frontier`.
    pub fn delta_since(&self, remote_frontier: &VectorFrontier) -> Result<Vec<SyncEvent>, SyncError> {
        let unseen: Vec<SyncEvent> = self
            .events
            .values()
            .filter(|ev| !remote_frontier.contains(&ev.origin_node_id, ev.origin_seq))
            .cloned()
            .collect();
        topological_sort_events(&unseen)
    }
}

/// Configuration for `ContentAddressedBlobStore` quota and LRU watermarks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlobStoreConfig {
    /// Soft/hard byte quota for cached blobs.
    pub quota_bytes: u64,
    /// Eviction trigger ratio (default `0.75` = 75% of quota so steady-state stays `<= 75%`).
    pub high_watermark_ratio: f64,
    /// Target byte ratio after LRU sweep (default `0.65` = 65% of quota, strictly `<= 75%`).
    pub target_watermark_ratio: f64,
}

impl BlobStoreConfig {
    pub fn with_quota(quota_bytes: u64) -> Self {
        Self {
            quota_bytes,
            high_watermark_ratio: 0.75,
            target_watermark_ratio: 0.65,
        }
    }

    pub fn high_watermark_bytes(&self) -> u64 {
        ((self.quota_bytes as f64) * self.high_watermark_ratio.clamp(0.1, 1.0)).floor() as u64
    }

    pub fn target_watermark_bytes(&self) -> u64 {
        ((self.quota_bytes as f64) * self.target_watermark_ratio.clamp(0.05, 0.75)).floor() as u64
    }
}

impl Default for BlobStoreConfig {
    fn default() -> Self {
        // 1 GiB laptop default per PERSONAL_MESH_ARCHITECTURE.md §3.4
        Self::with_quota(1024 * 1024 * 1024)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlobIndexEntry {
    hash: BlobHash,
    size_bytes: u64,
    mime_type: String,
    last_accessed_seq: u64,
    outbox_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pinned_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedBlobIndex {
    access_counter: u64,
    entries: Vec<BlobIndexEntry>,
}

/// Snapshot of blob store disk usage and pin counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobStoreStats {
    pub total_bytes: u64,
    pub clean_bytes: u64,
    pub outbox_pending_bytes: u64,
    pub pinned_bytes: u64,
    pub blob_count: usize,
    pub outbox_pending_count: usize,
    pub quota_bytes: u64,
}

/// Result of an LRU eviction sweep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EvictionReport {
    pub evicted_count: usize,
    pub freed_bytes: u64,
}

enum BlobBacking {
    Disk(PathBuf),
    Memory(HashMap<BlobHash, Vec<u8>>),
}

/// Content-addressed BLAKE3 blob store with strict byte quota & LRU eviction.
///
/// **Safety invariant**: Blobs marked `outbox_pending == true` (or explicitly pinned)
/// are **NEVER** evicted under any quota pressure.
pub struct ContentAddressedBlobStore {
    config: BlobStoreConfig,
    backing: BlobBacking,
    entries: HashMap<BlobHash, BlobIndexEntry>,
    access_counter: u64,
    total_bytes: u64,
}

impl ContentAddressedBlobStore {
    /// Opens or creates a disk-backed content-addressed blob store at `root_dir`.
    pub fn open(root_dir: impl AsRef<Path>, config: BlobStoreConfig) -> Result<Self, SyncError> {
        let root = root_dir.as_ref().to_path_buf();
        fs::create_dir_all(root.join("blobs"))?;

        let index_path = root.join("blob_index.json");
        let mut entries = HashMap::new();
        let mut access_counter = 0u64;
        let mut total_bytes = 0u64;

        if index_path.exists() {
            let raw = fs::read(&index_path)?;
            let persisted: PersistedBlobIndex = serde_json::from_slice(&raw)?;
            access_counter = persisted.access_counter;
            for entry in persisted.entries {
                if blob_disk_path(&root, &entry.hash).exists() {
                    total_bytes = total_bytes.saturating_add(entry.size_bytes);
                    entries.insert(entry.hash, entry);
                }
            }
        }

        Ok(Self {
            config,
            backing: BlobBacking::Disk(root),
            entries,
            access_counter,
            total_bytes,
        })
    }

    /// Creates an in-memory content-addressed blob store (useful for tests or ephemeral runners).
    pub fn in_memory(config: BlobStoreConfig) -> Self {
        Self {
            config,
            backing: BlobBacking::Memory(HashMap::new()),
            entries: HashMap::new(),
            access_counter: 0,
            total_bytes: 0,
        }
    }

    /// Stores raw bytes, returning a `BlobRef` and running LRU eviction if usage exceeds the high watermark.
    ///
    /// Blobs marked `outbox_pending = true` are pinned until `mark_outbox_synced()` is called
    /// and will NEVER be evicted.
    pub fn put(
        &mut self,
        data: &[u8],
        mime_type: &str,
        outbox_pending: bool,
    ) -> Result<BlobRef, SyncError> {
        let hash = Blake3Hash::hash(data);
        let size_bytes = data.len() as u64;
        let preview = build_inline_preview(data, mime_type);

        self.write_raw(&hash, data)?;

        self.access_counter = self.access_counter.saturating_add(1);
        let seq = self.access_counter;

        if let Some(existing) = self.entries.get_mut(&hash) {
            existing.last_accessed_seq = seq;
            existing.outbox_pending |= outbox_pending;
            if existing.size_bytes != size_bytes {
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(existing.size_bytes)
                    .saturating_add(size_bytes);
                existing.size_bytes = size_bytes;
            }
        } else {
            self.total_bytes = self.total_bytes.saturating_add(size_bytes);
            self.entries.insert(
                hash,
                BlobIndexEntry {
                    hash,
                    size_bytes,
                    mime_type: mime_type.to_string(),
                    last_accessed_seq: seq,
                    outbox_pending,
                    pinned_reason: None,
                },
            );
        }

        self.evict_lru_if_needed_excluding(Some(&hash))?;
        self.persist_index()?;

        Ok(BlobRef {
            hash,
            size_bytes,
            mime_type: mime_type.to_string(),
            compression: BlobCompression::None,
            inline_preview: preview,
        })
    }

    /// Automatically offloads UTF-8 payloads `>= 64 KiB` (`BLOB_OFFLOAD_THRESHOLD_BYTES`) to the
    /// blob store, keeping smaller payloads inline.
    pub fn maybe_offload_text(
        &mut self,
        text: &str,
        mime_type: &str,
        outbox_pending: bool,
    ) -> Result<(Option<String>, Option<BlobRef>), SyncError> {
        if text.len() < BLOB_OFFLOAD_THRESHOLD_BYTES {
            Ok((Some(text.to_string()), None))
        } else {
            let blob_ref = self.put(text.as_bytes(), mime_type, outbox_pending)?;
            Ok((None, Some(blob_ref)))
        }
    }

    /// Retrieves a blob by BLAKE3 hash, verifies integrity, and updates its LRU recency.
    pub fn get(&mut self, hash: &BlobHash) -> Result<Option<Vec<u8>>, SyncError> {
        if !self.entries.contains_key(hash) {
            return Ok(None);
        }
        let Some(data) = self.read_raw(hash)? else {
            return Ok(None);
        };
        let actual = Blake3Hash::hash(&data);
        if actual != *hash {
            return Err(SyncError::BlobIntegrityMismatch {
                expected: hash.to_hex(),
                actual: actual.to_hex(),
            });
        }
        self.access_counter = self.access_counter.saturating_add(1);
        if let Some(entry) = self.entries.get_mut(hash) {
            entry.last_accessed_seq = self.access_counter;
        }
        self.persist_index()?;
        Ok(Some(data))
    }

    pub fn contains(&self, hash: &BlobHash) -> bool {
        self.entries.contains_key(hash)
    }

    pub fn is_outbox_pending(&self, hash: &BlobHash) -> bool {
        self.entries
            .get(hash)
            .map(|e| e.outbox_pending)
            .unwrap_or(false)
    }

    pub fn mark_outbox_pending(&mut self, hash: &BlobHash) -> Result<(), SyncError> {
        if let Some(entry) = self.entries.get_mut(hash) {
            entry.outbox_pending = true;
            self.persist_index()?;
        }
        Ok(())
    }

    /// Clears `outbox_pending` once confirmed durable on at least one peer/mailbox,
    /// and triggers LRU eviction if currently over watermark.
    pub fn mark_outbox_synced(&mut self, hash: &BlobHash) -> Result<EvictionReport, SyncError> {
        if let Some(entry) = self.entries.get_mut(hash) {
            entry.outbox_pending = false;
        }
        let report = self.evict_lru_if_needed()?;
        self.persist_index()?;
        Ok(report)
    }

    pub fn pin(&mut self, hash: &BlobHash, reason: impl Into<String>) -> Result<(), SyncError> {
        if let Some(entry) = self.entries.get_mut(hash) {
            entry.pinned_reason = Some(reason.into());
            self.persist_index()?;
        }
        Ok(())
    }

    pub fn unpin(&mut self, hash: &BlobHash) -> Result<EvictionReport, SyncError> {
        if let Some(entry) = self.entries.get_mut(hash) {
            entry.pinned_reason = None;
        }
        let report = self.evict_lru_if_needed()?;
        self.persist_index()?;
        Ok(report)
    }

    /// Runs LRU eviction whenever `total_bytes` exceeds the configured high watermark.
    ///
    /// Evicts oldest clean, unpinned blobs until `total_bytes <= target_watermark_bytes`
    /// (default `70%`, strictly `<= 75%` of quota). Never evicts `outbox_pending` or pinned blobs.
    pub fn evict_lru_if_needed(&mut self) -> Result<EvictionReport, SyncError> {
        self.evict_lru_if_needed_excluding(None)
    }

    fn evict_lru_if_needed_excluding(
        &mut self,
        protect_just_written: Option<&BlobHash>,
    ) -> Result<EvictionReport, SyncError> {
        let high = self.config.high_watermark_bytes();
        let target = self.config.target_watermark_bytes();
        if self.total_bytes <= high {
            return Ok(EvictionReport::default());
        }

        // Collect all evictable candidates (STRICTLY excluding outbox_pending and pinned blobs).
        let mut candidates: Vec<(u64, BlobHash)> = self
            .entries
            .values()
            .filter(|e| !e.outbox_pending && e.pinned_reason.is_none())
            .filter(|e| protect_just_written != Some(&e.hash))
            .map(|e| (e.last_accessed_seq, e.hash))
            .collect();
        candidates.sort_by_key(|(seq, _)| *seq);

        let mut report = EvictionReport::default();
        for (_seq, hash) in candidates {
            if self.total_bytes <= target {
                break;
            }
            if let Some(removed) = self.entries.remove(&hash) {
                self.delete_raw(&hash)?;
                self.total_bytes = self.total_bytes.saturating_sub(removed.size_bytes);
                report.evicted_count += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(removed.size_bytes);
            }
        }

        // If still above quota even after evicting all other clean blobs, check whether
        // the just-written blob itself is clean and exceeds target on its own.
        if self.total_bytes > self.config.quota_bytes {
            if let Some(just_hash) = protect_just_written {
                let is_evictable = self
                    .entries
                    .get(just_hash)
                    .map(|e| !e.outbox_pending && e.pinned_reason.is_none())
                    .unwrap_or(false);
                if is_evictable && self.total_bytes > target {
                    // Only evict if there were no other clean blobs and keeping it breaches quota.
                    if let Some(removed) = self.entries.remove(just_hash) {
                        self.delete_raw(just_hash)?;
                        self.total_bytes = self.total_bytes.saturating_sub(removed.size_bytes);
                        report.evicted_count += 1;
                        report.freed_bytes = report.freed_bytes.saturating_add(removed.size_bytes);
                    }
                }
            }
        }

        Ok(report)
    }

    pub fn stats(&self) -> BlobStoreStats {
        let mut clean_bytes = 0u64;
        let mut outbox_pending_bytes = 0u64;
        let mut pinned_bytes = 0u64;
        let mut outbox_pending_count = 0usize;

        for entry in self.entries.values() {
            if entry.outbox_pending {
                outbox_pending_bytes = outbox_pending_bytes.saturating_add(entry.size_bytes);
                outbox_pending_count += 1;
            } else if entry.pinned_reason.is_some() {
                pinned_bytes = pinned_bytes.saturating_add(entry.size_bytes);
            } else {
                clean_bytes = clean_bytes.saturating_add(entry.size_bytes);
            }
        }

        BlobStoreStats {
            total_bytes: self.total_bytes,
            clean_bytes,
            outbox_pending_bytes,
            pinned_bytes,
            blob_count: self.entries.len(),
            outbox_pending_count,
            quota_bytes: self.config.quota_bytes,
        }
    }

    fn write_raw(&mut self, hash: &BlobHash, data: &[u8]) -> Result<(), SyncError> {
        match &mut self.backing {
            BlobBacking::Disk(root) => {
                let final_path = blob_disk_path(root, hash);
                if final_path.exists() {
                    return Ok(());
                }
                if let Some(parent) = final_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                atomic_write_file(&final_path, data)
            }
            BlobBacking::Memory(map) => {
                map.entry(*hash).or_insert_with(|| data.to_vec());
                Ok(())
            }
        }
    }

    fn read_raw(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>, SyncError> {
        match &self.backing {
            BlobBacking::Disk(root) => {
                let path = blob_disk_path(root, hash);
                if !path.exists() {
                    return Ok(None);
                }
                Ok(Some(fs::read(path)?))
            }
            BlobBacking::Memory(map) => Ok(map.get(hash).cloned()),
        }
    }

    fn delete_raw(&mut self, hash: &BlobHash) -> Result<(), SyncError> {
        match &mut self.backing {
            BlobBacking::Disk(root) => {
                let path = blob_disk_path(root, hash);
                if path.exists() {
                    fs::remove_file(path)?;
                }
                Ok(())
            }
            BlobBacking::Memory(map) => {
                map.remove(hash);
                Ok(())
            }
        }
    }

    fn persist_index(&self) -> Result<(), SyncError> {
        let BlobBacking::Disk(root) = &self.backing else {
            return Ok(());
        };
        let mut entries: Vec<BlobIndexEntry> = self.entries.values().cloned().collect();
        entries.sort_by_key(|e| e.last_accessed_seq);
        let persisted = PersistedBlobIndex {
            access_counter: self.access_counter,
            entries,
        };
        let bytes = serde_json::to_vec(&persisted)?;
        atomic_write_file(&root.join("blob_index.json"), &bytes)
    }
}

fn blob_disk_path(root: &Path, hash: &BlobHash) -> PathBuf {
    let hex_str = hash.to_hex();
    root.join("blobs").join(&hex_str[0..2]).join(&hex_str)
}

pub(crate) fn atomic_write_file(path: &Path, data: &[u8]) -> Result<(), SyncError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut rand_suffix = [0u8; 8];
    OsRng.fill_bytes(&mut rand_suffix);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{file_name}.{}.tmp", hex::encode(rand_suffix)));
    fs::write(&tmp_path, data)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

fn build_inline_preview(data: &[u8], mime_type: &str) -> Option<String> {
    let is_text = mime_type.starts_with("text/")
        || mime_type == "application/json"
        || mime_type.ends_with("+json")
        || mime_type == "application/xml";
    if !is_text {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    Some(truncate_utf8_bytes(text, INLINE_PREVIEW_MAX_BYTES))
}

pub(crate) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

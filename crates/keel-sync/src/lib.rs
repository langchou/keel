//! `keel-sync` — Standalone pure-Rust M2 Local-First Session Sync Engine.
//!
//! Provides:
//! - Canonical cross-platform [`ProjectKey`] normalization (`project_key`)
//! - Append-only causal DAG [`SyncEvent`], [`HybridLogicalClock`], and quota-enforced
//!   [`ContentAddressedBlobStore`] (`event`)
//! - Zero-knowledge `XChaCha20-Poly1305` AEAD envelopes (`crypto`)
//! - Pluggable [`SyncMailbox`] trait with [`InMemoryMailbox`], [`FolderMailbox`],
//!   and zero-VPS [`GitRefMailbox`] (`mailbox`)
//! - Non-polluting 2-Tree [`ShadowWipEngine`] with hardcoded Secret Guardlist (`shadow_wip`)
//! - [`SingleWriterLease`], CAS takeover, and non-destructive split-brain `diverged` ref
//!   preservation (`lease`)
//! - Deterministic 6-section [`ContextRehydrationPack`] strictly capped to `<= 32 KiB` (`rehydration`)
//! - M3 Heterogeneous Compute Federation [`EphemeralWorkspaceManager`] enforcing all 5 SSD Iron Laws
//!   (`federation`)
//! - Zero-knowledge E2EE `KeelHubMailbox` wire DTOs and codecs (`hub_wire`)

pub mod crypto;
pub mod error;
pub mod event;
pub mod federation;
pub mod hub_wire;
pub mod lease;
pub mod mailbox;
pub mod project_key;
pub mod rehydration;
pub mod shadow_wip;

pub use crypto::{
    decrypt_blob, decrypt_event_batch, encrypt_blob, encrypt_event_batch, DataEpochKey,
    EncryptedBlob, EncryptedEventBatch, KeyRing,
};
pub use error::SyncError;
pub use event::{
    topological_sort_events, Blake3Hash, BlobCompression, BlobHash, BlobRef, BlobStoreConfig,
    BlobStoreStats, ContentAddressedBlobStore, EventId, EventPayload, EvictionReport, HlcTimestamp,
    HybridLogicalClock, MergeStats, MeshId, NodeId, SkipReason, SkippedFile, SyncEvent,
    SyncEventLog, VectorFrontier, BLOB_OFFLOAD_THRESHOLD_BYTES,
};
pub use federation::{
    dir_size_bytes, project_mirror_hash, BorrowedExecRequest, BorrowedExecResult, CancelToken,
    DiskBudgetPolicy, DiskBudgetSnapshot, EphemeralEntryKind, EphemeralEntryStatus,
    EphemeralWorkspaceManager, FederationError, GcEvictedEntry, GcEvictionReason, GcReport,
    HostFreeBytesProvider, RedirectedEnv, WorkspaceLifecycleState, DEFAULT_HOST_FREE_FLOOR_BYTES,
    DEFAULT_MAX_OUTPUT_BYTES, DEFAULT_MIRROR_TTL_SECS, DEFAULT_PER_TASK_CAP_BYTES,
    DEFAULT_TOTAL_BUDGET_BYTES, DEFAULT_WARM_CACHE_TTL_SECS, DEFAULT_WATCHDOG_INTERVAL_MS, GIB,
    MANDATORY_REDIRECTED_ENV_KEYS, MIB,
};
pub use hub_wire::{
    decode_hub_json, encode_hub_json, HubCasLeaseRequest, HubCasLeaseResponse, HubGetBlobRequest,
    HubGetBlobResponse, HubPeerAnnounceRequest, HubPeerListRequest, HubPeerListResponse,
    HubPeerRecord, HubPullEventsRequest, HubPullEventsResponse, HubPushEventsRequest,
    HubPushEventsResponse, HubPutBlobRequest, HubPutBlobResponse, HubReadLeaseRequest,
    HubReadLeaseResponse, HubWireFrame, HUB_METHOD_ANNOUNCE_PEER, HUB_METHOD_CAS_LEASE,
    HUB_METHOD_GET_BLOB, HUB_METHOD_LIST_PEERS, HUB_METHOD_PULL_EVENTS, HUB_METHOD_PUSH_EVENTS,
    HUB_METHOD_PUT_BLOB, HUB_METHOD_READ_LEASE, HUB_WIRE_VERSION, MAX_HUB_WIRE_FRAME_BYTES,
};
pub use lease::{
    diverged_ref_name, evaluate_fencing, sanitize_ref_component, validate_cas_transition,
    FencingEvaluation, LeaseCasOutcome, LeaseCasRequest, LeaseCoordinator, LeaseState,
    SingleWriterLease, SplitBrainResolution, TakeoverResult,
};
pub use mailbox::{
    FolderMailbox, GitRefMailbox, InMemoryMailbox, MailboxCapabilities, MailboxTier, PushReceipt,
    SyncMailbox,
};
pub use project_key::{
    canonicalize_git_remote, LocalProjectBinding, ProjectBindingMode, ProjectCatalogEntry,
    ProjectKey, ProjectSyncPolicy,
};
pub use rehydration::{
    clamp_tool_output, ContextRehydrationPack, MemorySnippet, PendingNoteItem, RehydrationInput,
    RehydrationPackBuilder, ResolvedDecisionItem, RollingSummarySection, ThreadIdentitySection,
    ToolOutputItem, VerbatimTurn, WorkspaceSnapshotSection, DEFAULT_VERBATIM_TAIL_TURNS,
    MAX_REHYDRATION_PACK_BYTES, MAX_REHYDRATION_TOKENS, TOOL_OUTPUT_CLAMP_BYTES,
};
pub use shadow_wip::{
    is_secret_guarded, wip_ref_name, MaterializedWorktree, ShadowWipConfig, ShadowWipEngine,
    ShadowWipSnapshot, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_TOTAL_DELTA_BYTES,
};

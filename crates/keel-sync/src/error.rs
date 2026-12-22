use thiserror::Error;

/// Unified error type for `keel-sync`.
#[derive(Debug, Error)]
pub enum SyncError {
    #[error("invalid project key or git remote URL: {0}")]
    InvalidProjectKey(String),

    #[error("HLC clock drift exceeded: remote={remote_ms}ms local={local_ms}ms max_drift={max_drift_ms}ms")]
    ClockDriftExceeded {
        remote_ms: u64,
        local_ms: u64,
        max_drift_ms: u64,
    },

    #[error("causal DAG cycle detected while sorting sync events: {0}")]
    CycleDetected(String),

    #[error("sync event integrity mismatch: expected {expected}, computed {actual}")]
    EventIntegrityMismatch { expected: String, actual: String },

    #[error("invalid BLAKE3 hex hash: {0}")]
    InvalidHash(String),

    #[error("cryptographic error: {0}")]
    Crypto(String),

    #[error("encryption key ID mismatch: expected {expected}, got {actual}")]
    KeyMismatch { expected: String, actual: String },

    #[error("blob integrity mismatch: expected {expected}, actual {actual}")]
    BlobIntegrityMismatch { expected: String, actual: String },

    #[error("mailbox error: {0}")]
    Mailbox(String),

    #[error("git command `{command}` failed: {stderr}")]
    GitCommandFailed { command: String, stderr: String },

    #[error("lease fenced for thread `{thread_id}`: local epoch {local_epoch} < observed epoch {observed_epoch}")]
    LeaseFenced {
        thread_id: String,
        local_epoch: u64,
        observed_epoch: u64,
    },

    #[error("lease CAS conflict for thread `{thread_id}`: {reason}")]
    LeaseConflict { thread_id: String, reason: String },

    #[error("refusing destructive operation on existing non-empty worktree path `{path}`")]
    DirtyWorktreeGuard { path: String },

    #[error("shadow WIP error: {0}")]
    ShadowWip(String),

    #[error("rehydration error: {0}")]
    Rehydration(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

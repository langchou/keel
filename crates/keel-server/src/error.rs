use thiserror::Error;

/// Unified error type for the headless Tier-2 `keel-server` Super-Node.
#[derive(Debug, Error)]
pub enum ServerError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("mesh protocol error: {0}")]
    Mesh(#[from] keel_mesh::MeshError),

    #[error("sync engine error: {0}")]
    Sync(#[from] keel_sync::SyncError),

    #[error("SuperNode privilege ceiling violated: {0}")]
    PrivilegeViolation(String),

    #[error("hub blob quota exceeded: requested {requested} bytes, available {available} bytes")]
    QuotaExceeded { requested: u64, available: u64 },

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("bot execution error: {0}")]
    BotExecution(String),

    #[error("bot `{bot_id}` timed out after {timeout_secs}s")]
    BotTimeout { bot_id: String, timeout_secs: u64 },

    #[error("http / webhook error: {0}")]
    Http(String),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type ServerResult<T> = Result<T, ServerError>;

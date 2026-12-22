use iroh::endpoint::VarInt;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Unified QUIC application close codes and stream reset codes (`0x4B00..=0x4B3F`, `'K' = 0x4B`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MeshCloseCode {
    // Lifecycle (0x4B00..0x4B0F)
    NormalClose = 0x4B00,
    ClientDisconnect = 0x4B01,
    ReplacedByNewerConn = 0x4B02,
    GoingToSleep = 0x4B03,

    // Identity, authorization & privacy (0x4B10..0x4B1F)
    NodeRevoked = 0x4B10,
    CertInvalid = 0x4B11,
    CertExpired = 0x4B12,
    MeshIdMismatch = 0x4B13,
    EnrollRejected = 0x4B14,
    ScopeForbidden = 0x4B15,
    ConsentRequired = 0x4B16,
    ConsentRevoked = 0x4B17,
    EpochStale = 0x4B18,
    PrivacyPolicyBlocked = 0x4B19,

    // Wire protocol & DoS guards (0x4B20..0x4B2F)
    UnsupportedVersion = 0x4B20,
    ProtocolViolation = 0x4B21,
    FrameTooLarge = 0x4B22,
    DecompressLimitExceeded = 0x4B23,

    // Stream resets & resource governance (0x4B30..0x4B3F)
    StreamCancelled = 0x4B30,
    MediaSupersededIdr = 0x4B31,
    DiskBudgetExceeded = 0x4B32,
    LeaseFenced = 0x4B33,
    RelayQuotaBlocked = 0x4B34,
}

impl MeshCloseCode {
    pub fn as_u32(self) -> u32 {
        self as u32
    }

    pub fn as_varint(self) -> VarInt {
        VarInt::from_u32(self as u32)
    }

    pub fn from_u32(code: u32) -> Option<Self> {
        match code {
            0x4B00 => Some(Self::NormalClose),
            0x4B01 => Some(Self::ClientDisconnect),
            0x4B02 => Some(Self::ReplacedByNewerConn),
            0x4B03 => Some(Self::GoingToSleep),
            0x4B10 => Some(Self::NodeRevoked),
            0x4B11 => Some(Self::CertInvalid),
            0x4B12 => Some(Self::CertExpired),
            0x4B13 => Some(Self::MeshIdMismatch),
            0x4B14 => Some(Self::EnrollRejected),
            0x4B15 => Some(Self::ScopeForbidden),
            0x4B16 => Some(Self::ConsentRequired),
            0x4B17 => Some(Self::ConsentRevoked),
            0x4B18 => Some(Self::EpochStale),
            0x4B19 => Some(Self::PrivacyPolicyBlocked),
            0x4B20 => Some(Self::UnsupportedVersion),
            0x4B21 => Some(Self::ProtocolViolation),
            0x4B22 => Some(Self::FrameTooLarge),
            0x4B23 => Some(Self::DecompressLimitExceeded),
            0x4B30 => Some(Self::StreamCancelled),
            0x4B31 => Some(Self::MediaSupersededIdr),
            0x4B32 => Some(Self::DiskBudgetExceeded),
            0x4B33 => Some(Self::LeaseFenced),
            0x4B34 => Some(Self::RelayQuotaBlocked),
            _ => None,
        }
    }

    pub fn reason_bytes(self) -> &'static [u8] {
        match self {
            Self::NormalClose => b"normal_close",
            Self::ClientDisconnect => b"client_disconnect",
            Self::ReplacedByNewerConn => b"replaced_by_newer_conn",
            Self::GoingToSleep => b"going_to_sleep",
            Self::NodeRevoked => b"node_revoked",
            Self::CertInvalid => b"cert_invalid",
            Self::CertExpired => b"cert_expired",
            Self::MeshIdMismatch => b"mesh_id_mismatch",
            Self::EnrollRejected => b"enroll_rejected",
            Self::ScopeForbidden => b"scope_forbidden",
            Self::ConsentRequired => b"consent_required",
            Self::ConsentRevoked => b"consent_revoked",
            Self::EpochStale => b"epoch_stale",
            Self::PrivacyPolicyBlocked => b"privacy_policy_blocked",
            Self::UnsupportedVersion => b"unsupported_version",
            Self::ProtocolViolation => b"protocol_violation",
            Self::FrameTooLarge => b"frame_too_large",
            Self::DecompressLimitExceeded => b"decompress_limit_exceeded",
            Self::StreamCancelled => b"stream_cancelled",
            Self::MediaSupersededIdr => b"media_superseded_idr",
            Self::DiskBudgetExceeded => b"disk_budget_exceeded",
            Self::LeaseFenced => b"lease_fenced",
            Self::RelayQuotaBlocked => b"relay_quota_blocked",
        }
    }
}

impl From<MeshCloseCode> for VarInt {
    fn from(code: MeshCloseCode) -> Self {
        code.as_varint()
    }
}

#[derive(Debug, Error)]
pub enum MeshError {
    #[error("invalid public key bytes")]
    InvalidPublicKey,

    #[error("invalid mnemonic phrase: {0}")]
    InvalidMnemonic(String),

    #[error("key vault error: {0}")]
    Vault(String),

    #[error("invalid certificate: {0}")]
    CertInvalid(String),

    #[error("certificate expired (expires_at={expires_at}, now={now})")]
    CertExpired { expires_at: i64, now: i64 },

    #[error("certificate not yet valid (issued_at={issued_at}, now={now})")]
    CertNotYetValid { issued_at: i64, now: i64 },

    #[error("mesh id mismatch")]
    MeshIdMismatch,

    #[error("node id mismatch with transport peer identity")]
    NodeIdMismatch,

    #[error("role privilege ceiling violated for {role}: forbidden scopes {forbidden}")]
    RolePrivilegeCeiling { role: String, forbidden: String },

    #[error("node revoked: {0}")]
    NodeRevoked(String),

    #[error("revocation invalid: {0}")]
    RevocationInvalid(String),

    #[error("key rotation error: {0}")]
    KeyRotation(String),

    #[error("decryption failed: {0}")]
    Crypto(String),

    #[error("enrollment rejected: {0}")]
    EnrollRejected(String),

    #[error("scope forbidden: {0}")]
    ScopeForbidden(String),

    #[error("session consent required: {0}")]
    ConsentRequired(String),

    #[error("session consent revoked or expired: {0}")]
    ConsentRevoked(String),

    #[error("remote controlled guard mode blocked sensitive action: {0}")]
    GuardModeBlocked(String),

    #[error("privacy policy blocked connection: {0}")]
    PrivacyPolicyBlocked(String),

    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u8),

    #[error("protocol violation: {0}")]
    ProtocolViolation(String),

    #[error("frame too large: {size} bytes exceeds limit {limit}")]
    FrameTooLarge { size: usize, limit: usize },

    #[error("decompression limit exceeded (limit {limit} bytes)")]
    DecompressLimitExceeded { limit: usize },

    #[error("port not allowed for target {target}: {reason}")]
    PortNotAllowed { target: String, reason: String },

    #[error("disk budget exceeded: requested {requested} bytes, available {available} bytes")]
    DiskBudgetExceeded { requested: u64, available: u64 },

    #[error("tunnel error: {0}")]
    Tunnel(String),

    #[error("media error: {0}")]
    Media(String),

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error("transport error: {0}")]
    Transport(String),

    #[error("peer not authenticated: {0}")]
    PeerNotAuthenticated(String),

    #[error("operation timed out: {0}")]
    Timeout(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl MeshError {
    pub fn close_code(&self) -> MeshCloseCode {
        match self {
            Self::NodeRevoked(_) => MeshCloseCode::NodeRevoked,
            Self::CertInvalid(_)
            | Self::CertNotYetValid { .. }
            | Self::NodeIdMismatch
            | Self::RolePrivilegeCeiling { .. }
            | Self::PeerNotAuthenticated(_) => MeshCloseCode::CertInvalid,
            Self::CertExpired { .. } => MeshCloseCode::CertExpired,
            Self::MeshIdMismatch => MeshCloseCode::MeshIdMismatch,
            Self::EnrollRejected(_) => MeshCloseCode::EnrollRejected,
            Self::ScopeForbidden(_) | Self::GuardModeBlocked(_) | Self::PortNotAllowed { .. } => {
                MeshCloseCode::ScopeForbidden
            }
            Self::ConsentRequired(_) => MeshCloseCode::ConsentRequired,
            Self::ConsentRevoked(_) => MeshCloseCode::ConsentRevoked,
            Self::PrivacyPolicyBlocked(_) => MeshCloseCode::PrivacyPolicyBlocked,
            Self::UnsupportedVersion(_) => MeshCloseCode::UnsupportedVersion,
            Self::FrameTooLarge { .. } => MeshCloseCode::FrameTooLarge,
            Self::DecompressLimitExceeded { .. } => MeshCloseCode::DecompressLimitExceeded,
            Self::DiskBudgetExceeded { .. } => MeshCloseCode::DiskBudgetExceeded,
            _ => MeshCloseCode::ProtocolViolation,
        }
    }
}

pub type MeshResult<T> = Result<T, MeshError>;

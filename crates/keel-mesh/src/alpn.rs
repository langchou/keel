use serde::{Deserialize, Serialize};

/// Channel 1: Persistent control plane (Auth, Revocation, KeyRotation, Heartbeat, Gossip, Capability, Lease, Consent, SyncStream).
pub const ALPN_CTRL_V1: &[u8] = b"keel/ctrl/1";
/// Channel 2: Interactive RPC, streaming execution logs, and high-priority remote input control.
pub const ALPN_RPC_V1: &[u8] = b"keel/rpc/1";
/// Channel 3: Lazy bulk data plane (Loopback TCP-over-QUIC forwarding, Git Bundle / Content-Addressed Blob transfer).
pub const ALPN_TUNNEL_V1: &[u8] = b"keel/tunnel/1";
/// Channel 4: Lazy low-latency media plane (RFC 9221 Datagrams + short-lived Uni IDR keyframes).
pub const ALPN_MEDIA_V1: &[u8] = b"keel/media/1";
/// Legacy v1 transitional sync ALPN (`keel/sync/1`).
pub const ALPN_LEGACY_SYNC_V1: &[u8] = b"keel/sync/1";

pub const MAX_CTRL_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_RPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TUNNEL_CHUNK_BYTES: usize = 1024 * 1024;
pub const MAX_MEDIA_CTRL_FRAME_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshChannel {
    Ctrl,
    Rpc,
    Tunnel,
    Media,
    LegacySync,
}

impl MeshChannel {
    pub const fn alpn(self) -> &'static [u8] {
        match self {
            Self::Ctrl => ALPN_CTRL_V1,
            Self::Rpc => ALPN_RPC_V1,
            Self::Tunnel => ALPN_TUNNEL_V1,
            Self::Media => ALPN_MEDIA_V1,
            Self::LegacySync => ALPN_LEGACY_SYNC_V1,
        }
    }

    pub const fn alpn_str(self) -> &'static str {
        match self {
            Self::Ctrl => "keel/ctrl/1",
            Self::Rpc => "keel/rpc/1",
            Self::Tunnel => "keel/tunnel/1",
            Self::Media => "keel/media/1",
            Self::LegacySync => "keel/sync/1",
        }
    }

    pub fn from_alpn(alpn: &[u8]) -> Option<Self> {
        match alpn {
            ALPN_CTRL_V1 => Some(Self::Ctrl),
            ALPN_RPC_V1 => Some(Self::Rpc),
            ALPN_TUNNEL_V1 => Some(Self::Tunnel),
            ALPN_MEDIA_V1 => Some(Self::Media),
            ALPN_LEGACY_SYNC_V1 => Some(Self::LegacySync),
            _ => None,
        }
    }

    pub const fn max_frame_bytes(self) -> usize {
        match self {
            Self::Ctrl => MAX_CTRL_FRAME_BYTES,
            Self::Rpc => MAX_RPC_FRAME_BYTES,
            Self::Tunnel => MAX_TUNNEL_CHUNK_BYTES,
            Self::Media => MAX_MEDIA_CTRL_FRAME_BYTES,
            Self::LegacySync => MAX_RPC_FRAME_BYTES,
        }
    }
}

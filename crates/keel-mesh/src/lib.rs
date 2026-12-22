//! `keel-mesh` — Pure-Rust L3 Personal Mesh networking & zero-trust PKI crate.
//!
//! Zero `tauri`, zero `uniffi`, zero C/OpenSSL dependencies. Built over `iroh = "1.6"` (RFC 9000
//! multipath QUIC + TLS 1.3 mutual Ed25519 authentication) with:
//! - Offline BIP-39 12-word `MeshRootKey` + Depth <= 1 Ed25519 PKI (`CertBundle`)
//! - Grow-only CRDT `RevocationSet` with cascade Admin invalidation & immediate `0x4B10` kickout
//! - Online X25519 `DataEpochKey` envelope rotation with `RootRecoveryEncPubKey` disaster recovery
//! - 3-layer zero-trust authorization (`Cert ∩ LocalInboundPolicy ∩ SessionConsentGrant`)
//! - 4-channel ALPN multiplexing (`keel/ctrl/1`, `keel/rpc/1`, `keel/tunnel/1`, `keel/media/1`)
//! - SSRF-guarded loopback-only TCP-over-QUIC tunneling & forward-compatible 16B Datagram media contract

pub mod alpn;
pub mod capability;
pub mod cert;
pub mod config;
pub mod ctrl;
pub mod enroll;
pub mod error;
pub mod http_sig;
pub mod identity;
pub mod key_rotation;
pub mod media;
pub mod node;
pub mod policy;
pub mod revocation;
pub mod rpc;
pub mod scope;
pub(crate) mod serde_helpers;
pub mod telemetry;
pub mod tunnel;
pub mod wire;

pub use alpn::{
    MeshChannel, ALPN_CTRL_V1, ALPN_LEGACY_SYNC_V1, ALPN_MEDIA_V1, ALPN_RPC_V1, ALPN_TUNNEL_V1,
    MAX_CTRL_FRAME_BYTES, MAX_MEDIA_CTRL_FRAME_BYTES, MAX_RPC_FRAME_BYTES, MAX_TUNNEL_CHUNK_BYTES,
};
pub use capability::{
    rank_candidates, CapabilityMatchScore, CapabilityQuery, DesktopMediaCaps,
    NodeCapabilityManifest, NodeDiskBudget,
};
pub use cert::{
    CertBundle, CertConstraints, CertIssuer, CertRenewRequest, CertRenewResponse, NodeCert,
    NodeCertPayload, NodePlatform,
};
pub use config::{MeshConfig, PrivacyMode, RelayEndpointSpec};
pub use ctrl::{
    CapabilityFrame, CtrlAuthFrame, CtrlConsentFrame, CtrlMessage, GossipFrame, HeartbeatFrame,
    PeerGossipPayload, PeerGossipRecord, PeerPresenceState,
};
pub use enroll::{
    compute_sas_code, EnrollAck, EnrollRequest, EnrollResponse, EnrollTicketV2, PendingEnrollment,
    PendingEnrollmentStore, SshEnrollChallenge, SshEnrollClientEnvelope, SshEnrollCompleteReport,
    ENROLL_URI_PREFIX,
};
pub use error::{MeshCloseCode, MeshError, MeshResult};
pub use http_sig::{
    compute_http_request_digest, compute_http_response_digest, decode_cert_header,
    encode_cert_header, sign_http_request, sign_http_request_with_nonce, sign_http_response,
    tunnel_signing_body, verify_http_request, verify_http_response, HttpNonceReplayCache,
    RawHttpAuthHeaders, SignedHttpRequestHeaders, SignedHttpResponseHeaders, VerifiedHttpRequest,
    HEADER_MESH_CERT, HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS,
    HEADER_SERVER_CERT, HEADER_SERVER_SIG, HEADER_TUNNEL_HOST, HEADER_TUNNEL_PORT,
    HTTP_NONCE_MAX_ENTRIES, HTTP_NONCE_TTL_MS, HTTP_SIG_MAX_CLOCK_SKEW_MS,
    TUNNEL_UPGRADE_PROTOCOL,
};
pub use identity::{
    Blake3Hash, DeviceKeyPair, DeviceKeypair, FileKeyVault, KeyVault, MemoryKeyVault, MeshId,
    MeshRootKey, NodeId,
};
pub use key_rotation::{
    DataEpochKey, KeyRotationBundle, KeyRotationPayload, KeyRotationStore, RecipientKey,
    WrappedEpochKey, ROOT_RECOVERY_RECIPIENT_ID,
};
pub use media::{
    max_media_fragment_payload, pack_cursor_datagram, packetize_pframe, reassembly_deadline_ms,
    recv_idr_unistream, send_idr_unistream, send_media_datagram, should_early_drop_pframe,
    should_enable_xor_fec, unpack_cursor_datagram, xor_fec_compute, xor_fec_recover, AbrEnvelope,
    CursorDatagramPayload, GccAbrController, IdrFrameHeader, MediaControlFrame,
    MediaDatagramHeader, MediaDatagramOutput, MediaReassembler, MediaTrack, ReassembledVideoFrame,
    ReassemblerStats, TokenBucketPacer, VideoCodec,
};
pub use node::{
    ConsentHandler, DefaultMediaStreamHandler, InboundMediaSession, InputControlHandler,
    MediaSessionAnswer, MediaStreamHandler, MeshNode, NoopConsentHandler, NoopInputControlHandler,
    VerifiedPeer, MAX_CLIPBOARD_SYNC_BYTES,
};
pub use policy::{
    authorize_operation, LocalInboundPolicy, RemoteControlledGuardMode, SensitiveLocalAction,
    SessionConsentGrant,
};
pub use revocation::{
    RevocationBundle, RevocationPayload, RevocationReason, RevocationRecord, RevocationSet,
};
pub use rpc::{
    DefaultRpcHandler, ExecOutputChannel, InputControlEnvelope, InputControlEvent, RpcFrame,
    RpcHandler, RpcStreamSender, RpcWireError,
};
pub use scope::{MeshScope, NodeRole, ScopeSet};
pub use telemetry::{LinkTelemetrySnapshot, PathKind};
pub use tunnel::{
    handle_inbound_tcp_tunnel, open_tcp_tunnel, spawn_local_port_forwarder, validate_tunnel_target,
    DuplexQuicStream, TcpTunnelAck, TcpTunnelOpen, TransferAck, TransferKind, TransferOpen,
};
pub use wire::{
    compress_deflate, decompress_deflate_bounded, read_frame, read_json_frame, read_postcard_frame,
    write_frame, write_json_frame, write_postcard_frame, DecodedFrame, FrameCodec, MeshFrameHeader,
};

pub mod capability_probe;
pub mod desktop_media;
pub mod event_bus;
pub mod manager;
pub mod mesh_runtime;
pub mod mobile_contract;
pub mod mobile_rpc;
pub mod p2p;
pub mod protocol;
pub mod push;
pub mod rpc;
pub mod ssh_transport;
pub mod workstation_bridge;

#[cfg(test)]
mod tests;

pub use capability_probe::{
    capability_tags_from_manifest, detect_arch, detect_hostname, detect_os,
    probe_local_capabilities, probe_local_capabilities_sync,
};
pub use desktop_media::{probe_desktop_media_caps, DesktopMediaManager};

pub use event_bus::{ReplayOutcome, SeqEvent, SeqEventBus};
pub use manager::RemoteHostManager;
pub use mesh_runtime::{
    validate_strict_loopback_tunnel_target, ActiveTunnelRegistry, MeshRuntime,
};
pub use mobile_contract::{
    BridgeDownlinkFrame, BridgeUplinkFrame, MobileE2eeEnvelope, MobileEventInnerPayload,
    MobilePairRequestV2, MobilePairResponseV2, MobilePairTicketV2, MobileRpcError,
    MobileRpcInnerRequest, MobileRpcInnerResponse,
};
pub use mobile_rpc::{FirewallMobilePolicy, MobileCallerContext, MobileRpcDispatcher};
pub use p2p::{KeelP2pClient, KeelP2pServer, P2pRelayConfig, P2pServerConfig, PairedSession, RemoteEventStream, RemoteHostConn};
pub use protocol::{ClientFrame, PairingTicket, ServerFrame, KEEL_SYNC_ALPN};
pub use push::{
    build_blind_push_for_event, build_blind_push_for_event_with_store, build_webhook_payload,
    is_bark_webhook_url, send_test_push_webhook, spawn_blind_push_observer, ApnsRelayAdapterStub,
    ApnsRelayConfig, BarkWebhookAdapter, BlindPushKind, BlindPushNotification, PushChannelAdapter,
};
pub use rpc::{KernelRpc, KernelServices};
pub use ssh_transport::{
    build_ssh_enroll_args, build_ssh_tunnel_args, classify_ssh_stderr, cleanup_orphaned_tunnels,
    validate_ssh_target, validate_ssh_transport_config, SshTransportClient,
};
pub use workstation_bridge::{
    create_mobile_pair_ticket, WorkstationBridgeClient, WorkstationBridgeHandle,
};

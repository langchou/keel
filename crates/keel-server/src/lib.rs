//! `keel-server` — Standalone, ZERO-GUI headless Tier-2 Super-Node daemon.
//!
//! Architecture & security boundaries:
//! - Strictly ZERO `tauri`, ZERO WebKit/GTK/GUI, and ZERO OpenSSL dependencies.
//! - Enforces the `NodeRole::SuperNode` protocol privilege ceiling: a Super-Node NEVER holds
//!   `MeshRootKey`, `MeshAdmin`, `Approve`, `DesktopView`, or `DesktopControl`.
//! - Stores ONLY zero-knowledge E2EE ciphertexts in `KeelHubStore` (`hub_event_batches` &
//!   `hub_blobs`) with atomic SQLite `BEGIN IMMEDIATE` CAS lease arbitration (`hub_leases`).
//! - Executes bounded 7x24 Shared BOT tasks with strictly anonymized blind push notifications
//!   (event kind, short title, and deep link ONLY — zero source code, zero secrets, zero logs).

pub mod account_api;
pub mod account_store;
pub mod acp_runtime;
pub mod bot_runner;
pub mod config;
pub mod deploy_templates;
pub mod error;
pub mod http_api;
pub mod hub_store;
pub mod mobile_gateway;
pub mod super_node;
pub mod workstation_bridge_hub;

pub use account_api::{
    build_account_router, decode_and_validate_web_path, extract_session_token,
    validate_client_redirect_uri, AccountApiError, AccountApiState, MAX_ACCOUNT_HTTP_BODY_BYTES,
};
pub use account_store::{
    compute_pkce_s256_challenge, generate_exchange_code, generate_session_token, hash_password,
    hash_token_blake3, pbkdf2_hmac_sha256, verify_password, AccountMeshDevice, AccountSessionView,
    AccountStore, AccountStoreError, AccountStoreResult, AccountUser, AuthenticatedSession,
    ConsumedExchangeCode, CreatedSession, GoogleUserProfile, LinkedProviderView, OAuthFlowRecord,
    RecoveryVaultMeta, RecoveryVaultRecord, RegisterMeshDeviceInput, UpsertRecoveryVaultInput,
};
pub use acp_runtime::{
    is_destructive_permission, probe_acp_engines, probe_acp_engines_with_overrides, AcpEngineId,
    AcpRuntime, BotPermissionMode, PendingRemotePermissionView, PermissionAuditEntry,
    RemoteAcpEngineInfo, RemoteAcpPermissionOption, RemoteAcpPromptRequest,
    RemoteAcpPromptResponse, RemoteAcpSessionSummary,
};

pub use bot_runner::{
    build_blind_push_for_bot_run, build_blind_webhook_json, cron_matches, is_bark_webhook_url,
    BlindPushKind, BlindPushNotifier, BlindPushPayload, BotRunner, MAX_BOT_STREAM_BYTES,
};
pub use config::{
    default_allow_dev_login, is_localhost_url, load_or_create_api_token, parse_privacy_mode,
    AccountServerConfig, ServerConfig, ServerPaths, DEFAULT_ACCOUNT_LISTEN,
    DEFAULT_BLOB_QUOTA_BYTES, DEFAULT_GOOGLE_AUTH_BASE_URL, DEFAULT_GOOGLE_TOKEN_URL,
    DEFAULT_GOOGLE_USERINFO_URL, DEFAULT_HTTP_LISTEN, DEFAULT_PUBLIC_URL,
};
pub use error::{ServerError, ServerResult};
pub use http_api::{build_router, verify_bearer_token, HttpApiState};
pub use hub_store::{HubBotRun, HubPeerRecord, HubStoreStats, KeelHubStore, SharedBotSpec};
pub use mobile_gateway::{
    build_mobile_gateway_router, compute_mobile_http_request_digest_sha256,
    compute_mobile_http_response_digest_sha256, compute_mobile_pair_csr_message,
    compute_mobile_sas_code, derive_mobile_e2ee_key, open_mobile_e2ee_envelope,
    required_mobile_rpc_scope, seal_mobile_e2ee_envelope, seal_mobile_e2ee_envelope_with_nonce,
    MobileEventInnerPayload, MobileGatewayState, MobileRpcInnerRequest, MobileRpcInnerResponse,
    SuperNodeMobileEventBus, SuperNodeReplayPlan, SuperNodeSeqEvent, HEADER_MESH_HASH,
    HEADER_SERVER_NODE, MAX_MOBILE_HTTP_BODY_BYTES, MAX_MOBILE_PAIR_BODY_BYTES,
    MOBILE_E2EE_DIR_C2S, MOBILE_E2EE_DIR_S2C,
};
pub use super_node::{
    build_super_node_inbound_policy, complete_ssh_enroll_over_stdio,
    enforce_super_node_privilege_ceiling, enroll_super_node_from_ticket,
    enroll_super_node_over_stdio, load_revocations, load_super_node_cert, persist_enroller_peer,
    persist_revocations, persist_super_node_cert, probe_super_node_capabilities,
    read_ssh_enroll_challenge, SuperNodeRpcHandler, SuperNodeRuntime, SuperNodeStatus,
    SUPERNODE_FORBIDDEN_SCOPES,
};
pub use workstation_bridge_hub::{
    read_bridge_frame, write_bridge_frame, BridgeDownlinkFrame, BridgeForwardError,
    BridgeRpcOutcome, BridgeUplinkFrame, MobileE2eeEnvelope, MobileErrorBody, MobileKickReason,
    MobileSubscriptionHandle, MobileWsDownlinkFrame, WorkstationBridgeHub,
    WorkstationBridgeStatus, DEFAULT_BRIDGE_IDLE_TIMEOUT, MAX_BRIDGE_FRAME_BYTES,
    WORKSTATION_BRIDGE_UPGRADE_PROTOCOL,
};

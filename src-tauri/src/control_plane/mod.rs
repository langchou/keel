pub mod dispatcher;
pub mod envelope;
pub mod http_ws;
pub mod idempotency;
pub mod pending_approvals;
pub mod pty_stream;

pub(crate) mod dispatch_acp_queue;
pub(crate) mod dispatch_extensions;
pub(crate) mod dispatch_git_files;
pub(crate) mod dispatch_mcp_bots;
pub(crate) mod dispatch_mesh_account;
pub(crate) mod dispatch_security_rules;
pub(crate) mod dispatch_store_workspace;
pub(crate) mod dispatch_todos_qa;

#[cfg(test)]
mod tests;

pub use dispatcher::{
    ControlPlaneRpc, RpcCallerContext, CONTROL_PLANE_METHODS, REMOTE_LOCAL_ONLY_METHODS,
};
pub use envelope::{
    RpcRequestEnvelope, RpcResponseEnvelope, WsClientFrame, WsServerFrame,
    CONTROL_PLANE_PROTOCOL_VERSION,
};
pub use http_ws::{
    bind_loopback_listener, build_control_plane_router, validate_loopback_host, validate_origin,
    ControlPlaneHttpConfig, ControlPlaneHttpState, WsTicketStore,
    DEFAULT_WS_MAX_PENDING_CONTROL_BYTES, DEFAULT_WS_TICKET_TTL, HEADER_IDEMPOTENCY_KEY,
    WS_CLOSE_CODE_SLOW_CONSUMER,
};
pub use idempotency::{
    is_write_rpc_method, scoped_idempotency_key, IdempotencyAcquire, InFlightIdempotencyMap,
    InFlightLeaderGuard, DEFAULT_IDEMPOTENCY_CAPACITY, DEFAULT_IDEMPOTENCY_TTL,
};
pub use pending_approvals::PendingApprovalsRegistry;
pub use pty_stream::{
    PtyStreamEvent, PtyStreamHub, PtyWatchSubscription, DEFAULT_PTY_SOFT_WATERMARK_BYTES,
};

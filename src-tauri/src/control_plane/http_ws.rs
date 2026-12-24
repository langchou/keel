use crate::control_plane::dispatcher::ControlPlaneRpc;
use crate::control_plane::envelope::{
    RpcResponseEnvelope, WsClientFrame, WsServerFrame, CONTROL_PLANE_PROTOCOL_VERSION,
};
use crate::control_plane::pty_stream::{
    PtyStreamEvent, PtyWatchSubscription, DEFAULT_PTY_SOFT_WATERMARK_BYTES,
};
use crate::remote::event_bus::ReplayOutcome;
use crate::remote::rpc::KernelServices;
use anyhow::{bail, Result};
use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch, Notify, Semaphore};

pub const DEFAULT_WS_TICKET_TTL: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_WS_TICKETS: usize = 10_000;
/// Hard non-replay outbound queue ceiling per WebSocket connection (`8 MiB`, Spec Section 3.4 & AC-1.3).
pub const DEFAULT_WS_MAX_PENDING_CONTROL_BYTES: usize = 8 * 1024 * 1024;
/// Maximum HTTP RPC request body size (`8 MiB`) to accommodate large `workspace_write_file` / pasted images.
pub const DEFAULT_HTTP_MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Maximum inbound WebSocket message frame size (`4 MiB`) to prevent single-frame memory DoS.
pub const DEFAULT_WS_MAX_INBOUND_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum concurrent `pty.watch` subscriptions allowed on a single WS connection.
pub const MAX_PTY_WATCHES_PER_WS: usize = 64;
/// Maximum concurrent in-flight `cmd` RPC invocations per WS connection.
pub const MAX_CONCURRENT_WS_CMDS: usize = 32;
/// WebSocket close code 1001 (Going Away) sent during graceful `keeld` shutdown / hot upgrade.
pub const WS_CLOSE_CODE_GOING_AWAY: u16 = 1001;
/// WebSocket close code 1008 (Policy Violation) sent when kicking a slow consumer.
pub const WS_CLOSE_CODE_SLOW_CONSUMER: u16 = 1008;
pub const HEADER_IDEMPOTENCY_KEY: &str = "x-keel-idempotency-key";

#[derive(Clone)]
pub struct ControlPlaneHttpConfig {
    pub auth_token: String,
    pub extra_allowed_origins: Vec<String>,
    pub ticket_ttl: Duration,
    pub max_tickets: usize,
    pub ws_max_pending_control_bytes: usize,
    pub ws_pty_soft_watermark_bytes: usize,
    pub ws_close_write_timeout: Duration,
}

impl std::fmt::Debug for ControlPlaneHttpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlPlaneHttpConfig")
            .field("auth_token", &"[REDACTED]")
            .field("extra_allowed_origins", &self.extra_allowed_origins)
            .field("ticket_ttl", &self.ticket_ttl)
            .field("max_tickets", &self.max_tickets)
            .field(
                "ws_max_pending_control_bytes",
                &self.ws_max_pending_control_bytes,
            )
            .field(
                "ws_pty_soft_watermark_bytes",
                &self.ws_pty_soft_watermark_bytes,
            )
            .field("ws_close_write_timeout", &self.ws_close_write_timeout)
            .finish()
    }
}

impl ControlPlaneHttpConfig {
    pub fn with_token(auth_token: impl Into<String>) -> Self {
        Self {
            auth_token: auth_token.into(),
            extra_allowed_origins: Vec::new(),
            ticket_ttl: DEFAULT_WS_TICKET_TTL,
            max_tickets: DEFAULT_MAX_WS_TICKETS,
            ws_max_pending_control_bytes: DEFAULT_WS_MAX_PENDING_CONTROL_BYTES,
            ws_pty_soft_watermark_bytes: DEFAULT_PTY_SOFT_WATERMARK_BYTES,
            ws_close_write_timeout: Duration::from_secs(2),
        }
    }
}

/// Bind a TCP listener strictly on a loopback address (`127.0.0.1` or `::1`).
/// Code-level refusal of non-loopback binds (`0.0.0.0`, LAN IPs) per Spec Section 3.7.
pub async fn bind_loopback_listener(addr: SocketAddr) -> Result<TcpListener> {
    if !addr.ip().is_loopback() {
        bail!(
            "ERR_NON_LOOPBACK_BIND: control-plane HTTP/WS listener must bind strictly to loopback, got {}",
            addr
        );
    }
    Ok(TcpListener::bind(addr).await?)
}

/// Single-use 30s WebSocket handshake ticket store (`kwt_*` / `owt_*` prefixes).
pub struct WsTicketStore {
    ttl: Duration,
    max_entries: usize,
    entries: StdMutex<HashMap<String, Instant>>,
}

impl WsTicketStore {
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ttl,
            max_entries: max_entries.max(16),
            entries: StdMutex::new(HashMap::new()),
        }
    }

    pub fn mint(&self) -> Result<String> {
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, exp| *exp > now);
        if guard.len() >= self.max_entries {
            bail!("WS ticket capacity reached");
        }
        let token = format!(
            "kwt_{}{}",
            uuid::Uuid::new_v4().simple(),
            &uuid::Uuid::new_v4().simple().to_string()[..16]
        );
        guard.insert(token.clone(), now + self.ttl);
        Ok(token)
    }

    pub fn is_valid(&self, raw_ticket: &str) -> bool {
        let trimmed = raw_ticket.trim();
        if !(trimmed.starts_with("kwt_") || trimmed.starts_with("owt_")) || trimmed.len() < 12 {
            return false;
        }
        let now = Instant::now();
        let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.get(trimmed).is_some_and(|exp| *exp > now)
    }

    pub fn redeem(&self, raw_ticket: &str) -> bool {
        let trimmed = raw_ticket.trim();
        if !(trimmed.starts_with("kwt_") || trimmed.starts_with("owt_")) || trimmed.len() < 12 {
            return false;
        }
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let Some(expires_at) = guard.remove(trimmed) else {
            return false;
        };
        expires_at > now
    }

    pub fn active_count(&self) -> usize {
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, exp| *exp > now);
        guard.len()
    }
}

/// Methods that start brand-new agent turns, sessions, or PTYs and are rejected while `keeld`
/// is in `DrainMode` (reads and in-flight approvals/cancellations/PTY writes remain allowed).
pub fn is_new_work_rpc_blocked_while_draining(method: &str) -> bool {
    matches!(
        method,
        "send_acp_prompt"
            | "enqueue_thread_prompt"
            | "start_acp_session"
            | "start_swarm_run"
            | "dispatch_swarm_worker"
            | "delegate_child_task"
            | "send_child_thread_message"
            | "retry_delegated_child"
            | "wake_bot_todo"
            | "handoff_thread"
            | "fork_acp_session"
            | "send_queued_message_now"
            | "send_all_queued_messages"
            | "resume_thread_queue"
            | "run_independent_ai_review"
            | "summarize_thread_title"
            | "test_acp_engine"
            | "execute_shared_bot_live"
            | "run_shared_bot"
            | "pty_spawn"
    )
}

/// Shared state for the loopback Control Plane Axum router.
pub struct ControlPlaneHttpState {
    pub kernel: Arc<KernelServices>,
    pub tickets: Arc<WsTicketStore>,
    token_sha256: [u8; 32],
    extra_allowed_origins: Vec<String>,
    ws_max_pending_control_bytes: usize,
    ws_pty_soft_watermark_bytes: usize,
    ws_close_write_timeout: Duration,
    active_ws_connections: AtomicUsize,
    draining: Arc<AtomicBool>,
    extra_active_turns: Arc<AtomicUsize>,
    version_override: Option<String>,
    shutdown_rx: Option<watch::Receiver<bool>>,
}

impl ControlPlaneHttpState {
    pub fn new(kernel: Arc<KernelServices>, config: ControlPlaneHttpConfig) -> Arc<Self> {
        Self::new_with_daemon_controls(
            kernel,
            config,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicUsize::new(0)),
            None,
            None,
        )
    }

    pub fn new_with_daemon_controls(
        kernel: Arc<KernelServices>,
        config: ControlPlaneHttpConfig,
        draining: Arc<AtomicBool>,
        extra_active_turns: Arc<AtomicUsize>,
        version_override: Option<String>,
        shutdown_rx: Option<watch::Receiver<bool>>,
    ) -> Arc<Self> {
        let mut hasher = Sha256::new();
        hasher.update(config.auth_token.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();

        Arc::new(Self {
            kernel,
            tickets: Arc::new(WsTicketStore::new(config.ticket_ttl, config.max_tickets)),
            token_sha256: digest,
            extra_allowed_origins: config.extra_allowed_origins,
            ws_max_pending_control_bytes: config.ws_max_pending_control_bytes.max(4096),
            ws_pty_soft_watermark_bytes: config.ws_pty_soft_watermark_bytes.max(1024),
            ws_close_write_timeout: config.ws_close_write_timeout,
            active_ws_connections: AtomicUsize::new(0),
            draining,
            extra_active_turns,
            version_override,
            shutdown_rx,
        })
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub async fn active_turns(&self) -> usize {
        self.kernel
            .active_turn_count()
            .await
            .saturating_add(self.extra_active_turns.load(Ordering::Acquire))
    }

    pub fn active_ptys(&self) -> usize {
        self.kernel.active_pty_count()
    }

    pub fn reported_version(&self) -> String {
        self.version_override
            .clone()
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
    }

    pub fn active_ws_connections(&self) -> usize {
        self.active_ws_connections.load(Ordering::Relaxed)
    }

    pub(crate) fn verify_bearer(&self, headers: &HeaderMap) -> bool {
        let Some(raw) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        let trimmed = raw.trim();
        if trimmed.len() <= 7 || !trimmed[..7].eq_ignore_ascii_case("bearer ") {
            return false;
        }
        let provided = trimmed[7..].trim();
        if provided.is_empty() {
            return false;
        }
        let mut hasher = Sha256::new();
        hasher.update(provided.as_bytes());
        let provided_digest: [u8; 32] = hasher.finalize().into();
        bool::from(provided_digest.ct_eq(&self.token_sha256))
    }
}

/// Validates that the HTTP `Host` header strictly targets a loopback host to prevent DNS Rebinding.
pub fn validate_loopback_host(headers: &HeaderMap) -> Result<(), (StatusCode, &'static str)> {
    let mut host_iter = headers.get_all(header::HOST).iter();
    let Some(first) = host_iter.next() else {
        return Err((StatusCode::FORBIDDEN, "ERR_MISSING_HOST"));
    };
    if host_iter.next().is_some() {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
    }
    let Ok(raw) = first.to_str() else {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
    };
    let host = raw.trim();
    if host.is_empty()
        || host.bytes().any(|b| b.is_ascii_whitespace() || b == b'@' || b == b'/')
    {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
    }

    let hostname = if let Some(rest) = host.strip_prefix('[') {
        let Some((ipv6, suffix)) = rest.split_once(']') else {
            return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
        };
        if !suffix.is_empty() {
            let Some(port_str) = suffix.strip_prefix(':') else {
                return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
            };
            if port_str.is_empty()
                || !port_str.bytes().all(|b| b.is_ascii_digit())
                || port_str.parse::<u16>().is_err()
            {
                return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
            }
        }
        if ipv6 == "::1" {
            "::1"
        } else {
            return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
        }
    } else if let Some((h, port_str)) = host.rsplit_once(':') {
        if h.contains(':')
            || port_str.is_empty()
            || !port_str.bytes().all(|b| b.is_ascii_digit())
            || port_str.parse::<u16>().is_err()
        {
            return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"));
        }
        h
    } else {
        host
    };

    if hostname == "127.0.0.1"
        || hostname == "::1"
        || hostname.eq_ignore_ascii_case("localhost")
    {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_HOST"))
    }
}

/// Validates that any present `Origin` header strictly belongs to a loopback or Tauri shell origin.
pub fn validate_origin(
    headers: &HeaderMap,
    extra_allowed: &[String],
) -> Result<(), (StatusCode, &'static str)> {
    let mut origin_iter = headers.get_all(header::ORIGIN).iter();
    let Some(raw_val) = origin_iter.next() else {
        return Ok(());
    };
    if origin_iter.next().is_some() {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"));
    }
    let Ok(origin_str) = raw_val.to_str() else {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"));
    };
    let origin = origin_str.trim();
    if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"));
    }
    if extra_allowed.iter().any(|allowed| allowed == origin) {
        return Ok(());
    }
    let Ok(parsed) = url::Url::parse(origin) else {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"));
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || (parsed.path() != "/" && !parsed.path().is_empty())
    {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"));
    }
    let scheme = parsed.scheme();
    let Some(host) = parsed.host_str() else {
        return Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"));
    };
    let allowed = match scheme {
        "tauri" => host.eq_ignore_ascii_case("localhost"),
        "http" => {
            host == "127.0.0.1"
                || host == "[::1]"
                || host.eq_ignore_ascii_case("localhost")
                || host.eq_ignore_ascii_case("tauri.localhost")
        }
        "https" => host.eq_ignore_ascii_case("tauri.localhost"),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, "ERR_FORBIDDEN_ORIGIN"))
    }
}

fn error_response(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (status, Json(RpcResponseEnvelope::err(None, code, message))).into_response()
}

pub(crate) fn check_host_and_origin(
    state: &ControlPlaneHttpState,
    headers: &HeaderMap,
) -> Result<(), Response> {
    if let Err((status, code)) = validate_loopback_host(headers) {
        return Err(error_response(
            status,
            code,
            "Host header must target loopback (DNS rebinding protection)",
        ));
    }
    if let Err((status, code)) = validate_origin(headers, &state.extra_allowed_origins) {
        return Err(error_response(
            status,
            code,
            "Origin header is not in the loopback/desktop allowlist",
        ));
    }
    Ok(())
}

/// Strict loopback Host/Origin validator + CORS preflight (`OPTIONS`) & response header layer.
///
/// Desktop WebViews run on `tauri://localhost` (macOS/Linux), `http(s)://tauri.localhost` (Windows),
/// or `http://127.0.0.1:5173` (Vite dev) while calling `http://127.0.0.1:<ephemeral_port>` with
/// `Authorization: Bearer` + `X-Keel-Idempotency-Key`. Every cross-origin fetch triggers a browser
/// `OPTIONS` preflight without credentials and requires an echoed allowlisted `Access-Control-Allow-Origin`.
/// Disallowed `Host` or `Origin` headers are rejected with `403` and ZERO CORS headers.
pub(crate) async fn cors_and_host_origin_middleware(
    State(state): State<Arc<ControlPlaneHttpState>>,
    req: Request,
    next: Next,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state, req.headers()) {
        return resp;
    }

    let validated_origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| HeaderValue::from_str(s).ok());

    if req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        let headers = resp.headers_mut();
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        if let Some(origin_val) = validated_origin {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_val);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, OPTIONS"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(
                    "Authorization, Content-Type, X-Keel-CSRF, X-Keel-Idempotency-Key",
                ),
            );
            headers.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static("600"),
            );
        }
        return resp;
    }

    let mut resp = next.run(req).await;
    if resp.status() != StatusCode::SWITCHING_PROTOCOLS {
        if let Some(origin_val) = validated_origin {
            let headers = resp.headers_mut();
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_val);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
            headers.append(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
    resp
}

/// Build the Axum Control Plane v1 HTTP + WebSocket router.
pub fn build_control_plane_router(state: Arc<ControlPlaneHttpState>) -> Router {
    Router::new()
        .route("/api/v1/healthz", get(handle_healthz))
        .route("/api/v1/ws-ticket", post(handle_ws_ticket))
        .route("/api/v1/rpc/{method}", post(handle_rpc))
        .route("/api/v1/ws", get(handle_ws))
        .layer(DefaultBodyLimit::max(DEFAULT_HTTP_MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            cors_and_host_origin_middleware,
        ))
        .with_state(state)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthzResponse {
    ok: bool,
    pid: u32,
    version: String,
    protocol_version: u32,
    draining: bool,
    active_turns: usize,
    active_ptys: usize,
    latest_seq: u64,
    pending_approvals: usize,
    active_ws_connections: usize,
}

async fn handle_healthz(
    State(state): State<Arc<ControlPlaneHttpState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state, &headers) {
        return resp;
    }
    let active_turns = state.active_turns().await;
    let active_ptys = state.active_ptys();
    Json(HealthzResponse {
        ok: true,
        pid: std::process::id(),
        version: state.reported_version(),
        protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
        draining: state.is_draining(),
        active_turns,
        active_ptys,
        latest_seq: state.kernel.event_bus.latest_seq(),
        pending_approvals: state.kernel.pending_approvals.count(),
        active_ws_connections: state.active_ws_connections(),
    })
    .into_response()
}

async fn handle_ws_ticket(
    State(state): State<Arc<ControlPlaneHttpState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state, &headers) {
        return resp;
    }
    if !state.verify_bearer(&headers) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "ERR_UNAUTHORIZED",
            "Missing or invalid Bearer token",
        );
    }
    match state.tickets.mint() {
        Ok(ticket) => (
            StatusCode::OK,
            Json(json!({
                "ticket": ticket,
                "expiresInSecs": state.tickets.ttl.as_secs(),
            })),
        )
            .into_response(),
        Err(err) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "ERR_TICKET_CAPACITY",
            err.to_string(),
        ),
    }
}

fn classify_rpc_error_status(err_msg: &str) -> (StatusCode, &'static str) {
    if err_msg.contains("unknown RPC method") {
        (StatusCode::NOT_FOUND, "ERR_METHOD_NOT_FOUND")
    } else if err_msg.contains("FORBIDDEN") || err_msg.contains("FIREWALL_") {
        (StatusCode::FORBIDDEN, "ERR_FORBIDDEN")
    } else if err_msg.contains("missing required") || err_msg.contains("invalid argument") {
        (StatusCode::BAD_REQUEST, "ERR_INVALID_PARAMS")
    } else {
        (StatusCode::INTERNAL_SERVER_ERROR, "ERR_RPC_FAILED")
    }
}

async fn handle_rpc(
    State(state): State<Arc<ControlPlaneHttpState>>,
    AxumPath(method): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state, &headers) {
        return resp;
    }
    if !state.verify_bearer(&headers) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "ERR_UNAUTHORIZED",
            "Missing or invalid Bearer token",
        );
    }

    if state.is_draining() && is_new_work_rpc_blocked_while_draining(&method) {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "ERR_DAEMON_DRAINING",
            "keeld is draining for upgrade; new turns are paused until restart completes",
        );
    }

    let params: Value = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(err) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "ERR_INVALID_JSON",
                    format!("Invalid JSON body: {err}"),
                );
            }
        }
    };

    let idempotency_key = headers
        .get(HEADER_IDEMPOTENCY_KEY)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    match ControlPlaneRpc::dispatch_local_with_idempotency(
        &state.kernel,
        &method,
        params,
        idempotency_key.as_deref(),
    )
    .await
    {
        Ok(result) => (StatusCode::OK, Json(RpcResponseEnvelope::ok(None, result))).into_response(),
        Err(err) => {
            let msg = err.to_string();
            let (status, code) = classify_rpc_error_status(&msg);
            error_response(status, code, msg)
        }
    }
}

#[derive(Debug, Deserialize)]
struct WsQuery {
    ticket: Option<String>,
    since_seq: Option<u64>,
}

async fn handle_ws(
    State(state): State<Arc<ControlPlaneHttpState>>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
    ws_result: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state, &headers) {
        return resp;
    }
    let Some(ticket) = query
        .ticket
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "ERR_MISSING_WS_TICKET",
            "Missing one-time WebSocket ticket",
        );
    };
    if !state.tickets.is_valid(ticket) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "ERR_INVALID_WS_TICKET",
            "WebSocket ticket is invalid, expired, or already redeemed",
        );
    }

    let ws = match ws_result {
        Ok(upgrade) => upgrade,
        Err(rejection) => {
            return error_response(
                StatusCode::UPGRADE_REQUIRED,
                "ERR_WS_UPGRADE_REQUIRED",
                format!("WebSocket upgrade required: {rejection}"),
            );
        }
    };

    if !state.tickets.redeem(ticket) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "ERR_INVALID_WS_TICKET",
            "WebSocket ticket is invalid, expired, or already redeemed",
        );
    }

    let since_seq = query.since_seq.unwrap_or(0);
    let state_for_ws = state.clone();
    ws.write_buffer_size(64 * 1024)
        .max_write_buffer_size(256 * 1024)
        .max_message_size(DEFAULT_WS_MAX_INBOUND_MESSAGE_BYTES)
        .on_upgrade(move |socket| run_ws_connection(state_for_ws, socket, since_seq))
}

/* ── Per-Connection Bounded Control Queue (8 MiB Hard Ceiling -> 1008 Slow Consumer Kick) ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlCloseState {
    Open,
    Kicked,
    Shutdown,
    Closed,
}

struct ControlQueueInner {
    frames: VecDeque<String>,
    pending_bytes: usize,
    kicked: bool,
    shutdown: bool,
    closed: bool,
}

enum ControlPop {
    Frame(String),
    KickSlowConsumer,
    ShutdownGoingAway,
    Closed,
}

struct ControlOutboundQueue {
    max_bytes: usize,
    inner: StdMutex<ControlQueueInner>,
    data_notify: Notify,
    state_tx: watch::Sender<ControlCloseState>,
    state_rx: watch::Receiver<ControlCloseState>,
    kicked_flag: AtomicBool,
    shutdown_flag: AtomicBool,
}

impl ControlOutboundQueue {
    fn new(max_bytes: usize) -> Arc<Self> {
        let (state_tx, state_rx) = watch::channel(ControlCloseState::Open);
        Arc::new(Self {
            max_bytes,
            inner: StdMutex::new(ControlQueueInner {
                frames: VecDeque::new(),
                pending_bytes: 0,
                kicked: false,
                shutdown: false,
                closed: false,
            }),
            data_notify: Notify::new(),
            state_tx,
            state_rx,
            kicked_flag: AtomicBool::new(false),
            shutdown_flag: AtomicBool::new(false),
        })
    }

    /// Enqueue a serialized JSON control frame. Returns `false` if the connection exceeded
    /// `max_bytes` (triggering immediate backlog flush + `1008` slow consumer disconnect) or closed.
    fn push(&self, payload: String) -> bool {
        let len = payload.len();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed || guard.kicked || guard.shutdown {
            return false;
        }
        if guard.pending_bytes.saturating_add(len) > self.max_bytes {
            guard.kicked = true;
            guard.frames.clear();
            guard.pending_bytes = 0;
            self.kicked_flag.store(true, Ordering::SeqCst);
            drop(guard);
            let _ = self.state_tx.send(ControlCloseState::Kicked);
            self.data_notify.notify_waiters();
            return false;
        }
        guard.pending_bytes = guard.pending_bytes.saturating_add(len);
        guard.frames.push_back(payload);
        drop(guard);
        self.data_notify.notify_one();
        true
    }

    fn pending_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending_bytes
    }

    fn is_kicked(&self) -> bool {
        self.kicked_flag.load(Ordering::SeqCst)
    }

    fn is_shutdown(&self) -> bool {
        self.shutdown_flag.load(Ordering::SeqCst)
    }

    /// Trigger graceful daemon shutdown disconnect (`CloseFrame 1001 Going Away`),
    /// discarding pending outbound frames so the socket closes promptly (<50ms).
    fn trigger_shutdown(&self) {
        let should_notify = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.kicked || guard.closed || guard.shutdown {
                false
            } else {
                guard.shutdown = true;
                guard.frames.clear();
                guard.pending_bytes = 0;
                self.shutdown_flag.store(true, Ordering::SeqCst);
                true
            }
        };
        if should_notify {
            let _ = self.state_tx.send(ControlCloseState::Shutdown);
            self.data_notify.notify_waiters();
        }
    }

    async fn wait_closed_or_kicked(&self) -> ControlCloseState {
        let mut rx = self.state_rx.clone();
        loop {
            let current = *rx.borrow_and_update();
            if current != ControlCloseState::Open {
                return current;
            }
            if rx.changed().await.is_err() {
                return ControlCloseState::Closed;
            }
        }
    }

    fn close(&self) {
        let should_notify_closed = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.closed = true;
            guard.frames.clear();
            guard.pending_bytes = 0;
            !guard.kicked && !guard.shutdown
        };
        if should_notify_closed {
            let _ = self.state_tx.send(ControlCloseState::Closed);
        }
        self.data_notify.notify_waiters();
    }

    async fn pop(&self) -> ControlPop {
        loop {
            let notified = self.data_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                if guard.kicked {
                    return ControlPop::KickSlowConsumer;
                }
                if guard.shutdown {
                    return ControlPop::ShutdownGoingAway;
                }
                if let Some(frame) = guard.frames.pop_front() {
                    guard.pending_bytes = guard.pending_bytes.saturating_sub(frame.len());
                    return ControlPop::Frame(frame);
                }
                if guard.closed {
                    return ControlPop::Closed;
                }
            }
            notified.await;
        }
    }
}

struct ActiveWsGuard {
    state: Arc<ControlPlaneHttpState>,
}

impl Drop for ActiveWsGuard {
    fn drop(&mut self) {
        self.state
            .active_ws_connections
            .fetch_sub(1, Ordering::Relaxed);
    }
}

fn serialize_ws_frame(frame: &WsServerFrame) -> Option<String> {
    serde_json::to_string(frame).ok()
}

async fn send_ws_close_1008(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    timeout: Duration,
) {
    let close_msg = Message::Close(Some(CloseFrame {
        code: WS_CLOSE_CODE_SLOW_CONSUMER,
        reason: "slow consumer".into(),
    }));
    let _ = tokio::time::timeout(timeout, ws_tx.send(close_msg)).await;
    let _ = tokio::time::timeout(Duration::from_millis(250), ws_tx.flush()).await;
}

async fn send_ws_close_1001(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    timeout: Duration,
) {
    let close_msg = Message::Close(Some(CloseFrame {
        code: WS_CLOSE_CODE_GOING_AWAY,
        reason: "daemon_restarting".into(),
    }));
    let _ = tokio::time::timeout(timeout, ws_tx.send(close_msg)).await;
    let _ = tokio::time::timeout(Duration::from_millis(150), ws_tx.flush()).await;
}

async fn wait_daemon_shutdown(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(watch_rx) => {
            let _ = watch_rx.wait_for(|v| *v).await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn run_ws_connection(
    state: Arc<ControlPlaneHttpState>,
    socket: WebSocket,
    initial_since_seq: u64,
) {
    state.active_ws_connections.fetch_add(1, Ordering::Relaxed);
    let _conn_guard = ActiveWsGuard {
        state: state.clone(),
    };

    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut shutdown_rx = state.shutdown_rx.clone();
    if shutdown_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
        send_ws_close_1001(&mut ws_tx, Duration::from_millis(250)).await;
        return;
    }

    // Atomically snapshot `latest_seq`, catch-up replay, and live broadcast receiver under
    // the SAME `SeqEventBus` read lock so zero events can be missed or skipped on fresh connect.
    let (latest_seq, initial_replay, mut live_rx) = if initial_since_seq > 0 {
        state
            .kernel
            .event_bus
            .subscribe_from_snapshot(initial_since_seq)
    } else {
        state.kernel.event_bus.subscribe_from_snapshot(u64::MAX)
    };
    let pending_approvals = state.kernel.pending_approvals.list(None);

    // 1. Handshake `hello` frame (replayed directly under natural flow control; does not count toward 8 MiB live cap).
    let hello = WsServerFrame::Hello {
        protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
        latest_seq,
        pending_approvals,
    };
    let Some(hello_text) = serialize_ws_frame(&hello) else {
        return;
    };
    if !tokio::time::timeout(
        Duration::from_secs(10),
        ws_tx.send(Message::Text(hello_text.into())),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false)
    {
        return;
    }

    // 2. Initial `since_seq` catch-up replay or `ReplayGap`.
    let mut last_delivered_seq = if initial_since_seq > 0 {
        initial_since_seq
    } else {
        latest_seq
    };
    if initial_since_seq > 0 {
        match initial_replay {
            ReplayOutcome::Events(events) => {
                for ev in events {
                    if ev.seq <= last_delivered_seq {
                        continue;
                    }
                    last_delivered_seq = ev.seq;
                    let frame = WsServerFrame::Event {
                        seq: ev.seq,
                        event: ev.event,
                        payload: ev.payload,
                    };
                    let Some(text) = serialize_ws_frame(&frame) else {
                        continue;
                    };
                    if !tokio::time::timeout(
                        Duration::from_secs(10),
                        ws_tx.send(Message::Text(text.into())),
                    )
                    .await
                    .map(|r| r.is_ok())
                    .unwrap_or(false)
                    {
                        return;
                    }
                }
            }
            ReplayOutcome::Gap {
                oldest_available_seq,
                latest_seq: gap_latest,
            } => {
                last_delivered_seq = gap_latest;
                let frame = WsServerFrame::ReplayGap {
                    expected_seq: initial_since_seq,
                    oldest_available_seq,
                    latest_seq: gap_latest,
                    reason: "ring_buffer_evicted".to_string(),
                };
                if let Some(text) = serialize_ws_frame(&frame) {
                    if !tokio::time::timeout(
                        Duration::from_secs(10),
                        ws_tx.send(Message::Text(text.into())),
                    )
                    .await
                    .map(|r| r.is_ok())
                    .unwrap_or(false)
                    {
                        return;
                    }
                }
            }
        }
    }

    // 3. Spawn dedicated per-connection writer:
    //    - Tier 1 `replay_out_rx`: self-flow-controlled `sub` replay channel (exempt from 8 MiB slow-consumer kick)
    //    - Tier 2 `control_queue`: live control/RPC channel with hard 8 MiB -> 1008 slow-consumer ceiling
    //    - Tier 3 `pty_out_rx`: isolated PTY channel backed by 1 MiB soft watermark (`pty:lagged`)
    let control_queue = ControlOutboundQueue::new(state.ws_max_pending_control_bytes);
    let (replay_out_tx, mut replay_out_rx) = mpsc::channel::<String>(64);
    let (pty_out_tx, mut pty_out_rx) = mpsc::channel::<String>(4);
    let (sub_cmd_tx, mut sub_cmd_rx) = mpsc::channel::<u64>(8);
    let watched_pty_keys: Arc<StdMutex<HashSet<String>>> = Arc::new(StdMutex::new(HashSet::new()));
    let close_timeout = state.ws_close_write_timeout;

    let writer_control = control_queue.clone();
    let mut writer_task = tokio::spawn(async move {
        let mut kick_requested = false;
        let mut shutdown_requested = false;
        let mut close_sent = false;
        let mut replay_rx_closed = false;
        let mut pty_rx_closed = false;
        loop {
            if writer_control.is_kicked() {
                kick_requested = true;
                break;
            }
            if writer_control.is_shutdown() {
                shutdown_requested = true;
                break;
            }
            let next_text: Option<String> = tokio::select! {
                biased;
                pop = writer_control.pop() => {
                    match pop {
                        ControlPop::Frame(text) => Some(text),
                        ControlPop::KickSlowConsumer => {
                            kick_requested = true;
                            break;
                        }
                        ControlPop::ShutdownGoingAway => {
                            shutdown_requested = true;
                            break;
                        }
                        ControlPop::Closed => break,
                    }
                }
                replay_frame = replay_out_rx.recv(), if !replay_rx_closed => {
                    match replay_frame {
                        Some(text) => Some(text),
                        None => {
                            replay_rx_closed = true;
                            None
                        }
                    }
                }
                pty_frame = pty_out_rx.recv(), if !pty_rx_closed => {
                    match pty_frame {
                        Some(text) => Some(text),
                        None => {
                            pty_rx_closed = true;
                            None
                        }
                    }
                }
            };
            let Some(text) = next_text else {
                continue;
            };
            // Race frame send against slow-consumer kick, daemon shutdown, and connection teardown
            // so a half-open or deadlocked TCP peer cannot leak the writer task or stall DrainMode.
            let send_fut = ws_tx.send(Message::Text(text.into()));
            tokio::pin!(send_fut);
            let sent_ok;
            tokio::select! {
                res = &mut send_fut => {
                    if res.is_err() {
                        writer_control.close();
                        break;
                    }
                    sent_ok = true;
                }
                close_state = writer_control.wait_closed_or_kicked() => {
                    match close_state {
                        ControlCloseState::Kicked => {
                            kick_requested = true;
                            if matches!(
                                tokio::time::timeout(close_timeout, &mut send_fut).await,
                                Ok(Ok(()))
                            ) {
                                send_ws_close_1008(&mut ws_tx, close_timeout).await;
                            }
                            close_sent = true;
                        }
                        ControlCloseState::Shutdown => {
                            shutdown_requested = true;
                            if matches!(
                                tokio::time::timeout(Duration::from_millis(200), &mut send_fut).await,
                                Ok(Ok(()))
                            ) {
                                send_ws_close_1001(&mut ws_tx, Duration::from_millis(250)).await;
                            }
                            close_sent = true;
                        }
                        ControlCloseState::Closed | ControlCloseState::Open => {}
                    }
                    break;
                }
            }
            if !sent_ok {
                break;
            }
        }
        if !close_sent {
            if kick_requested {
                send_ws_close_1008(&mut ws_tx, close_timeout).await;
            } else if shutdown_requested {
                send_ws_close_1001(&mut ws_tx, Duration::from_millis(250)).await;
            }
        }
    });

    // 4. Spawn live SeqEventBus control pump (also serializes mid-connection `sub` replay atomically).
    let pump_control = control_queue.clone();
    let pump_bus = state.kernel.event_bus.clone();
    let pump_watched_ptys = watched_pty_keys.clone();
    let pump_yield_threshold = state.ws_max_pending_control_bytes / 2;
    let event_pump_task = tokio::spawn(async move {
        let mut delivered_seq = last_delivered_seq;
        let mut sub_rx_closed = false;
        loop {
            tokio::select! {
                biased;
                sub_req = sub_cmd_rx.recv(), if !sub_rx_closed => {
                    match sub_req {
                        Some(since) => {
                            let (snap_latest, outcome, new_rx) =
                                pump_bus.subscribe_from_snapshot(since);
                            live_rx = new_rx;
                            match outcome {
                                ReplayOutcome::Events(events) => {
                                    for ev in events {
                                        delivered_seq = ev.seq;
                                        let frame = WsServerFrame::Event {
                                            seq: ev.seq,
                                            event: ev.event,
                                            payload: ev.payload,
                                        };
                                        if let Some(json_str) = serialize_ws_frame(&frame) {
                                            if replay_out_tx.send(json_str).await.is_err() {
                                                return;
                                            }
                                        }
                                    }
                                    if since == 0 && snap_latest > delivered_seq {
                                        delivered_seq = snap_latest;
                                    }
                                }
                                ReplayOutcome::Gap {
                                    oldest_available_seq,
                                    latest_seq: gap_latest,
                                } => {
                                    delivered_seq = gap_latest;
                                    let frame = WsServerFrame::ReplayGap {
                                        expected_seq: since,
                                        oldest_available_seq,
                                        latest_seq: gap_latest,
                                        reason: "ring_buffer_evicted".to_string(),
                                    };
                                    if let Some(json_str) = serialize_ws_frame(&frame) {
                                        if replay_out_tx.send(json_str).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        None => {
                            sub_rx_closed = true;
                        }
                    }
                }
                recv_res = live_rx.recv() => {
                    match recv_res {
                        Ok(ev) => {
                            if ev.seq <= delivered_seq {
                                continue;
                            }
                            delivered_seq = ev.seq;
                            // Avoid duplicate `pty:exit` delivery when this WS is already
                            // watching the same session via `PtyStreamHub` (`WsServerFrame::PtyExit`).
                            if ev.event == "pty:exit" {
                                let sk = ev
                                    .payload
                                    .get("sessionKey")
                                    .or_else(|| ev.payload.get("session_key"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if !sk.is_empty()
                                    && pump_watched_ptys
                                        .lock()
                                        .unwrap_or_else(|p| p.into_inner())
                                        .contains(sk)
                                {
                                    continue;
                                }
                            }
                            let frame = WsServerFrame::Event {
                                seq: ev.seq,
                                event: ev.event,
                                payload: ev.payload,
                            };
                            if let Some(text) = serialize_ws_frame(&frame) {
                                if pump_control.pending_bytes().saturating_add(text.len())
                                    > pump_yield_threshold
                                {
                                    tokio::task::yield_now().await;
                                }
                                if !pump_control.push(text) {
                                    break;
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            let latest = pump_bus.latest_seq();
                            let oldest = pump_bus.oldest_available_seq().unwrap_or(latest);
                            let frame = WsServerFrame::ReplayGap {
                                expected_seq: delivered_seq,
                                oldest_available_seq: oldest,
                                latest_seq: latest,
                                reason: format!("broadcast_lagged_{skipped}"),
                            };
                            delivered_seq = latest;
                            if let Some(text) = serialize_ws_frame(&frame) {
                                if !pump_control.push(text) {
                                    break;
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    // 5. Inbound client frame loop (`ping`, `sub`, `pty.watch`, `cmd`).
    let mut pty_watch_tasks: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut cmd_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let cmd_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_WS_CMDS));

    loop {
        let next_msg = tokio::select! {
            biased;
            _ = wait_daemon_shutdown(&mut shutdown_rx) => {
                control_queue.trigger_shutdown();
                break;
            }
            _ = control_queue.wait_closed_or_kicked() => {
                break;
            }
            msg = ws_rx.next() => msg,
        };
        let Some(Ok(msg)) = next_msg else {
            break;
        };
        match msg {
            Message::Text(text) => {
                let parsed: WsClientFrame = match serde_json::from_str(&text) {
                    Ok(frame) => frame,
                    Err(err) => {
                        if let Some(err_json) = serialize_ws_frame(&WsServerFrame::Error {
                            code: Some("ERR_INVALID_FRAME".to_string()),
                            message: format!("Invalid WS client frame: {err}"),
                        }) {
                            if !control_queue.push(err_json) {
                                break;
                            }
                        }
                        continue;
                    }
                };
                match parsed {
                    WsClientFrame::Ping { ts, .. } => {
                        let pong = WsServerFrame::Pong {
                            ts,
                            latest_seq: state.kernel.event_bus.latest_seq(),
                        };
                        if let Some(pong_json) = serialize_ws_frame(&pong) {
                            if !control_queue.push(pong_json) {
                                break;
                            }
                        }
                    }
                    WsClientFrame::Sub { since_seq, .. } => {
                        if let Some(since) = since_seq {
                            let _ = sub_cmd_tx.try_send(since);
                        }
                    }
                    WsClientFrame::PtyWatch { session_key, watch } => {
                        let key = session_key.trim().to_string();
                        if key.is_empty() {
                            continue;
                        }
                        if watch {
                            if !pty_watch_tasks.contains_key(&key) {
                                if pty_watch_tasks.len() >= MAX_PTY_WATCHES_PER_WS {
                                    if let Some(err_json) =
                                        serialize_ws_frame(&WsServerFrame::Error {
                                            code: Some("ERR_TOO_MANY_PTY_WATCHES".to_string()),
                                            message: format!(
                                                "Maximum concurrent PTY watch limit ({MAX_PTY_WATCHES_PER_WS}) reached"
                                            ),
                                        })
                                    {
                                        if !control_queue.push(err_json) {
                                            break;
                                        }
                                    }
                                    continue;
                                }
                                watched_pty_keys
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .insert(key.clone());
                                let sub: PtyWatchSubscription = state
                                    .kernel
                                    .pty_stream
                                    .watch_with_limit(
                                        key.clone(),
                                        state.ws_pty_soft_watermark_bytes,
                                    );
                                let tx = pty_out_tx.clone();
                                let handle = tokio::spawn(async move {
                                    while let Some(ev) = sub.recv().await {
                                        let frame = match ev {
                                            PtyStreamEvent::Output { session_key, data } => {
                                                WsServerFrame::PtyOutput {
                                                    session_key,
                                                    data: data.to_string(),
                                                }
                                            }
                                            PtyStreamEvent::Exit {
                                                session_key,
                                                exit_code,
                                            } => WsServerFrame::PtyExit {
                                                session_key,
                                                exit_code,
                                            },
                                            PtyStreamEvent::Lagged {
                                                session_key,
                                                dropped_bytes,
                                                dropped_frames,
                                            } => WsServerFrame::PtyLagged {
                                                session_key,
                                                dropped_bytes,
                                                dropped_frames,
                                            },
                                        };
                                        let Some(json_str) = serialize_ws_frame(&frame) else {
                                            continue;
                                        };
                                        if tx.send(json_str).await.is_err() {
                                            break;
                                        }
                                    }
                                });
                                pty_watch_tasks.insert(key, handle);
                            }
                        } else {
                            watched_pty_keys
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .remove(&key);
                            if let Some(handle) = pty_watch_tasks.remove(&key) {
                                handle.abort();
                            }
                        }
                    }
                    WsClientFrame::Cmd {
                        id,
                        method,
                        params,
                        idempotency_key,
                    } => {
                        if state.is_draining() && is_new_work_rpc_blocked_while_draining(&method) {
                            let resp = RpcResponseEnvelope::err(
                                id,
                                "ERR_DAEMON_DRAINING",
                                "keeld is draining for upgrade; new turns are paused until restart completes",
                            );
                            if let Some(res_json) =
                                serialize_ws_frame(&WsServerFrame::from_rpc_response(resp))
                            {
                                if !control_queue.push(res_json) {
                                    break;
                                }
                            }
                            continue;
                        }
                        let Ok(permit) = cmd_semaphore.clone().try_acquire_owned() else {
                            let resp = RpcResponseEnvelope::err(
                                id,
                                "ERR_TOO_MANY_INFLIGHT_CMDS",
                                format!(
                                    "Too many concurrent WS commands (limit {MAX_CONCURRENT_WS_CMDS})"
                                ),
                            );
                            if let Some(res_json) =
                                serialize_ws_frame(&WsServerFrame::from_rpc_response(resp))
                            {
                                if !control_queue.push(res_json) {
                                    break;
                                }
                            }
                            continue;
                        };
                        let kernel_c = state.kernel.clone();
                        let queue_c = control_queue.clone();
                        cmd_tasks.retain(|h| !h.is_finished());
                        let handle = tokio::spawn(async move {
                            let _permit = permit;
                            let resp = match ControlPlaneRpc::dispatch_local_with_idempotency(
                                &kernel_c,
                                &method,
                                params,
                                idempotency_key.as_deref(),
                            )
                            .await
                            {
                                Ok(result) => RpcResponseEnvelope::ok(id, result),
                                Err(err) => {
                                    let msg = err.to_string();
                                    let (_, code) = classify_rpc_error_status(&msg);
                                    RpcResponseEnvelope::err(id, code, msg)
                                }
                            };
                            if let Some(res_json) =
                                serialize_ws_frame(&WsServerFrame::from_rpc_response(resp))
                            {
                                let _ = queue_c.push(res_json);
                            }
                        });
                        cmd_tasks.push(handle);
                    }
                }
            }
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
        }
    }

    // Clean teardown: cancel PTY watchers, event pump, and wait briefly for writer 1008 close flush,
    // explicitly aborting `writer_task` on timeout so half-open sockets never leak tasks or FDs.
    for (_, handle) in pty_watch_tasks.drain() {
        handle.abort();
    }
    for handle in cmd_tasks.drain(..) {
        handle.abort();
    }
    event_pump_task.abort();
    if !control_queue.is_kicked() && !control_queue.is_shutdown() {
        control_queue.close();
    }
    let join_budget = if control_queue.is_kicked() {
        close_timeout.saturating_mul(2) + Duration::from_millis(500)
    } else if control_queue.is_shutdown() {
        Duration::from_millis(450)
    } else {
        Duration::from_millis(500)
    };
    if tokio::time::timeout(join_budget, &mut writer_task)
        .await
        .is_err()
    {
        writer_task.abort();
    }
}

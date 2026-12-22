use crate::bot_runner::BotRunner;
use crate::error::ServerError;
use crate::hub_store::{HubPeerRecord, KeelHubStore, SharedBotSpec};
use crate::super_node::{enforce_super_node_privilege_ceiling, SuperNodeRuntime};
use crate::workstation_bridge_hub::{WorkstationBridgeHub, WORKSTATION_BRIDGE_UPGRADE_PROTOCOL};
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use keel_mesh::capability::NodeCapabilityManifest;
use keel_mesh::error::MeshError;
use keel_mesh::http_sig::{
    tunnel_signing_body, verify_http_request, HttpNonceReplayCache, RawHttpAuthHeaders,
    HEADER_MESH_CERT, HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS,
    HEADER_SERVER_CERT, HEADER_SERVER_SIG, HEADER_TUNNEL_HOST, HEADER_TUNNEL_PORT,
    TUNNEL_UPGRADE_PROTOCOL,
};
use keel_mesh::policy::authorize_operation;
use keel_mesh::rpc::{required_scope_for_method, ExecOutputChannel, RpcHandler, RpcStreamSender};
use keel_mesh::scope::{MeshScope, NodeRole};
use keel_mesh::tunnel::{
    validate_tunnel_target, TUNNEL_ERR_PORT_NOT_ALLOWED, TUNNEL_SPLICE_BUF_BYTES,
};
use keel_sync::{BlobHash, EncryptedBlob, EncryptedEventBatch, LeaseCasRequest, VectorFrontier};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::time::MissedTickBehavior;
use tokio_stream::wrappers::ReceiverStream;

/// Hard request body cap (16 MiB) for internal loopback ops/hub HTTP endpoints.
pub const MAX_HTTP_BODY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct HttpApiState {
    pub api_token: String,
    pub host_name: String,
    pub store: KeelHubStore,
    pub bot_runner: Arc<BotRunner>,
    pub runtime: Option<Arc<SuperNodeRuntime>>,
    pub bridge_hub: Arc<WorkstationBridgeHub>,
    pub capabilities: NodeCapabilityManifest,
    pub started_at: Instant,
}

impl std::fmt::Debug for HttpApiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpApiState")
            .field("host_name", &self.host_name)
            .field("token_configured", &(!self.api_token.trim().is_empty()))
            .field("has_runtime", &self.runtime.is_some())
            .finish()
    }
}

/// Constant-time bearer token verification using fixed-size BLAKE3 digests + `subtle::ConstantTimeEq`.
///
/// Fails closed if `expected_token` is empty.
pub fn verify_bearer_token(headers: &HeaderMap, expected_token: &str) -> bool {
    let expected = expected_token.trim();
    if expected.is_empty() {
        return false;
    }
    let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(provided) = auth_val.strip_prefix("Bearer ").map(str::trim) else {
        return false;
    };
    if provided.is_empty() {
        return false;
    }
    // Hash both inputs to fixed 32-byte digests so neither token length nor byte prefixes leak timing.
    let provided_digest = blake3::hash(provided.as_bytes());
    let expected_digest = blake3::hash(expected.as_bytes());
    bool::from(provided_digest.as_bytes().ct_eq(expected_digest.as_bytes()))
}

async fn bearer_auth_middleware(
    State(state): State<HttpApiState>,
    req: Request,
    next: Next,
) -> Response {
    if !verify_bearer_token(req.headers(), &state.api_token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "ok": false,
                "error": "unauthorized: valid Authorization: Bearer <token> required",
            })),
        )
            .into_response();
    }
    next.run(req).await
}

/// Keepalive interval for streaming NDJSON `POST /v1/mesh/rpc` responses (Spec §3.3).
pub const STREAM_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone)]
struct MeshPkiRouteState {
    api: HttpApiState,
    replay_cache: Arc<HttpNonceReplayCache>,
}

/// Builds the loopback Axum router:
/// - `GET /healthz`: unauthenticated lightweight liveness probe (zero secrets/PII)
/// - `GET /status` & `/v1/hub/*`: authenticated via constant-time Bearer token middleware
/// - `POST /v1/mesh/rpc` & `POST /v1/mesh/tunnel`: mutual `CertBundle` + Ed25519 PKI signed
///   endpoints sharing `SuperNodeRpcHandler` and SSRF loopback tunnel guard (traversed over SSH `-L`)
pub fn build_router(state: HttpApiState) -> Router {
    let protected = Router::new()
        .route("/status", get(handle_status))
        .route("/v1/hub/events/push", post(handle_push_events))
        .route("/v1/hub/events/pull", post(handle_pull_events))
        .route("/v1/hub/blobs", post(handle_put_blob))
        .route("/v1/hub/blobs/{hash}", get(handle_get_blob))
        .route("/v1/hub/leases/cas", post(handle_cas_lease))
        .route("/v1/hub/leases/{thread_id}", get(handle_read_lease))
        .route("/v1/hub/peers", get(handle_list_peers).post(handle_upsert_peer))
        .route("/v1/hub/peers/{node_id}", get(handle_get_peer))
        .route("/v1/hub/bots", get(handle_list_bots).post(handle_upsert_bot))
        .route("/v1/hub/bots/{bot_id}", get(handle_get_bot).delete(handle_delete_bot))
        .route("/v1/hub/bots/{bot_id}/trigger", post(handle_trigger_bot))
        .route("/v1/hub/bots/{bot_id}/runs", get(handle_list_bot_runs))
        .route("/v1/hub/acp/engines", get(handle_acp_engines))
        .route("/v1/hub/acp/sessions", get(handle_acp_sessions))
        .route("/v1/hub/acp/permissions", get(handle_acp_permissions))
        .route(
            "/v1/hub/acp/permissions/{request_id}",
            post(handle_acp_respond_permission),
        )
        .route("/v1/hub/capabilities", get(handle_capabilities))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            bearer_auth_middleware,
        ));

    let mesh_pki_state = MeshPkiRouteState {
        api: state.clone(),
        replay_cache: Arc::new(HttpNonceReplayCache::default()),
    };
    let mesh_pki_routes = Router::new()
        .route("/v1/mesh/rpc", post(handle_mesh_rpc))
        .route("/v1/mesh/tunnel", post(handle_mesh_tunnel))
        .route(
            "/v1/mesh/workstation-bridge",
            post(handle_mesh_workstation_bridge),
        )
        .with_state(mesh_pki_state);

    Router::new()
        .route("/healthz", get(handle_healthz))
        .merge(protected)
        .with_state(state)
        .merge(mesh_pki_routes)
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
}

async fn handle_healthz(State(state): State<HttpApiState>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "service": "keel-server",
        "role": NodeRole::SuperNode.as_str(),
        "version": env!("CARGO_PKG_VERSION"),
        "uptimeSecs": state.started_at.elapsed().as_secs(),
    }))
}

async fn handle_status(State(state): State<HttpApiState>) -> Result<Json<Value>, ApiError> {
    if let Some(ref runtime) = state.runtime {
        let status = runtime.status_snapshot()?;
        return Ok(Json(serde_json::to_value(status)?));
    }
    let stats = state.store.stats()?;
    Ok(Json(json!({
        "service": "keel-server",
        "version": env!("CARGO_PKG_VERSION"),
        "hostName": state.host_name,
        "role": NodeRole::SuperNode.as_str(),
        "uptimeSecs": state.started_at.elapsed().as_secs(),
        "hubStats": stats,
        "capabilities": state.capabilities,
    })))
}

async fn handle_push_events(
    State(state): State<HttpApiState>,
    Json(batch): Json<EncryptedEventBatch>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let receipt = tokio::task::spawn_blocking(move || store.push_event_batch(batch))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::to_value(receipt)?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullEventsBody {
    #[serde(default)]
    frontier: Option<Value>,
    #[serde(default)]
    mesh_id: Option<String>,
    #[serde(default = "default_pull_limit")]
    limit: usize,
}

fn default_pull_limit() -> usize {
    100
}

async fn handle_pull_events(
    State(state): State<HttpApiState>,
    Json(body): Json<PullEventsBody>,
) -> Result<Json<Value>, ApiError> {
    let frontier: VectorFrontier = match body.frontier {
        None | Some(Value::Null) => VectorFrontier::default(),
        Some(Value::Object(map)) if map.is_empty() => VectorFrontier::default(),
        Some(val) => serde_json::from_value(val)
            .map_err(|e| ApiError::bad_request(format!("invalid VectorFrontier: {e}")))?,
    };
    let store = state.store.clone();
    let batches = tokio::task::spawn_blocking(move || {
        store.pull_event_batches(&frontier, body.mesh_id.as_deref(), body.limit)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "batches": batches })))
}

async fn handle_put_blob(
    State(state): State<HttpApiState>,
    Json(blob): Json<EncryptedBlob>,
) -> Result<Json<Value>, ApiError> {
    let hash_hex = blob.blob_hash.to_hex();
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || store.put_blob(blob))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "stored": true, "blobHash": hash_hex })))
}

async fn handle_get_blob(
    State(state): State<HttpApiState>,
    Path(hash_str): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let hash = BlobHash::from_hex(&hash_str).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let store = state.store.clone();
    let blob = tokio::task::spawn_blocking(move || store.get_blob(&hash))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    match blob {
        Some(b) => Ok(Json(serde_json::to_value(b)?)),
        None => Err(ApiError::not_found(format!("blob '{hash_str}' not found"))),
    }
}

async fn handle_cas_lease(
    State(state): State<HttpApiState>,
    Json(req): Json<LeaseCasRequest>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let outcome = tokio::task::spawn_blocking(move || store.cas_lease(req))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::to_value(outcome)?))
}

async fn handle_read_lease(
    State(state): State<HttpApiState>,
    Path(thread_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let tid = thread_id.clone();
    let lease = tokio::task::spawn_blocking(move || store.read_lease(&tid))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    match lease {
        Some(l) => Ok(Json(serde_json::to_value(l)?)),
        None => Err(ApiError::not_found(format!(
            "lease for thread '{thread_id}' not found"
        ))),
    }
}

async fn handle_list_peers(State(state): State<HttpApiState>) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let peers = tokio::task::spawn_blocking(move || store.list_peers(None))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "peers": peers })))
}

async fn handle_upsert_peer(
    State(state): State<HttpApiState>,
    Json(peer): Json<HubPeerRecord>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let saved = peer.clone();
    tokio::task::spawn_blocking(move || store.upsert_peer(&saved))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "ok": true, "peer": peer })))
}

async fn handle_get_peer(
    State(state): State<HttpApiState>,
    Path(node_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let nid = node_id.clone();
    let peer = tokio::task::spawn_blocking(move || store.get_peer(&nid))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    match peer {
        Some(p) => Ok(Json(serde_json::to_value(p)?)),
        None => Err(ApiError::not_found(format!("peer '{node_id}' not found"))),
    }
}

async fn handle_list_bots(State(state): State<HttpApiState>) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let bots = tokio::task::spawn_blocking(move || store.list_bots())
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "bots": bots })))
}

async fn handle_upsert_bot(
    State(state): State<HttpApiState>,
    Json(mut bot): Json<SharedBotSpec>,
) -> Result<Json<Value>, ApiError> {
    if bot.host_node_name.is_empty() {
        bot.host_node_name = state.host_name.clone();
    }
    if bot.host_node_id.is_empty() {
        if let Some(ref rt) = state.runtime {
            bot.host_node_id = rt.mesh_node().node_id().to_hex();
        }
    }
    let store = state.store.clone();
    let saved = tokio::task::spawn_blocking(move || store.upsert_bot(bot))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(serde_json::to_value(saved)?))
}

async fn handle_get_bot(
    State(state): State<HttpApiState>,
    Path(bot_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let bid = bot_id.clone();
    let (bot, runs) = tokio::task::spawn_blocking(move || {
        let bot = store.get_bot(&bid)?;
        let runs = store.list_bot_runs(&bid, 20)?;
        Ok::<_, ServerError>((bot, runs))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    match bot {
        Some(b) => Ok(Json(json!({ "bot": b, "runs": runs }))),
        None => Err(ApiError::not_found(format!("shared bot '{bot_id}' not found"))),
    }
}

async fn handle_delete_bot(
    State(state): State<HttpApiState>,
    Path(bot_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let deleted = tokio::task::spawn_blocking(move || store.delete_bot(&bot_id))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "deleted": deleted })))
}

async fn handle_trigger_bot(
    State(state): State<HttpApiState>,
    Path(bot_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let run = state.bot_runner.trigger_bot(&bot_id, "http", None).await?;
    Ok(Json(serde_json::to_value(run)?))
}

#[derive(Debug, Deserialize)]
struct RunsQuery {
    #[serde(default = "default_runs_limit")]
    limit: usize,
}

fn default_runs_limit() -> usize {
    20
}

async fn handle_list_bot_runs(
    State(state): State<HttpApiState>,
    Path(bot_id): Path<String>,
    Query(q): Query<RunsQuery>,
) -> Result<Json<Value>, ApiError> {
    let store = state.store.clone();
    let runs = tokio::task::spawn_blocking(move || store.list_bot_runs(&bot_id, q.limit))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({ "runs": runs })))
}

async fn handle_acp_engines(State(state): State<HttpApiState>) -> Result<Json<Value>, ApiError> {
    let engines = state.bot_runner.acp_runtime().probe_engines();
    Ok(Json(json!({ "engines": engines })))
}

async fn handle_acp_sessions(State(state): State<HttpApiState>) -> Result<Json<Value>, ApiError> {
    let sessions = state.bot_runner.acp_runtime().list_sessions().await;
    Ok(Json(json!({ "sessions": sessions })))
}

async fn handle_acp_permissions(
    State(state): State<HttpApiState>,
) -> Result<Json<Value>, ApiError> {
    let permissions = state
        .bot_runner
        .acp_runtime()
        .list_pending_permissions()
        .await;
    Ok(Json(json!({ "permissions": permissions })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RespondPermissionBody {
    option_id: String,
}

async fn handle_acp_respond_permission(
    State(state): State<HttpApiState>,
    Path(request_id): Path<String>,
    Json(body): Json<RespondPermissionBody>,
) -> Result<Json<Value>, ApiError> {
    state
        .bot_runner
        .acp_runtime()
        .respond_permission(&request_id, &body.option_id)
        .await?;
    Ok(Json(json!({
        "ok": true,
        "requestId": request_id,
        "optionId": body.option_id,
    })))
}

async fn handle_capabilities(State(state): State<HttpApiState>) -> Result<Json<Value>, ApiError> {
    let caps = state
        .runtime
        .as_ref()
        .map(|r| r.capabilities().clone())
        .unwrap_or_else(|| state.capabilities.clone());
    Ok(Json(serde_json::to_value(caps)?))
}

/* ── Mutual PKI Signed Loopback Endpoints (`/v1/mesh/rpc` & `/v1/mesh/tunnel`) ── */

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeshHttpRpcRequest {
    method: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    expect_stream: bool,
    #[serde(default)]
    deadline_ms: Option<u32>,
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn extract_mesh_auth_headers<'a>(headers: &'a HeaderMap) -> Option<RawHttpAuthHeaders<'a>> {
    Some(RawHttpAuthHeaders {
        cert_b64: header_str(headers, HEADER_MESH_CERT)?,
        target_hex: header_str(headers, HEADER_MESH_TARGET)?,
        ts_ms_str: header_str(headers, HEADER_MESH_TS)?,
        nonce_hex: header_str(headers, HEADER_MESH_NONCE)?,
        sig_b64: header_str(headers, HEADER_MESH_SIG)?,
    })
}

fn mesh_error_code(err: &MeshError) -> &'static str {
    match err {
        MeshError::NodeRevoked(_) => "NODE_REVOKED",
        MeshError::ScopeForbidden(_) | MeshError::RolePrivilegeCeiling { .. } => "SCOPE_FORBIDDEN",
        MeshError::PortNotAllowed { .. } => TUNNEL_ERR_PORT_NOT_ALLOWED,
        MeshError::CertInvalid(_) | MeshError::CertExpired { .. } | MeshError::CertNotYetValid { .. } => {
            "CERT_INVALID"
        }
        MeshError::MeshIdMismatch => "MESH_ID_MISMATCH",
        MeshError::NodeIdMismatch => "NODE_ID_MISMATCH",
        MeshError::Timeout(_) => "TIMEOUT",
        MeshError::DiskBudgetExceeded { .. } => "DISK_BUDGET_EXCEEDED",
        MeshError::Serialization(_) => "SERIALIZATION_ERROR",
        _ => "RPC_ERROR",
    }
}

fn attach_server_sig_headers(
    resp: &mut Response,
    runtime: &SuperNodeRuntime,
    nonce: &[u8; 16],
    status: StatusCode,
) {
    if let Ok(signed) = runtime
        .mesh_node()
        .sign_http_response_headers(nonce, status.as_u16())
    {
        if let (Ok(cert_val), Ok(sig_val)) = (
            HeaderValue::from_str(&signed.server_cert_b64),
            HeaderValue::from_str(&signed.server_sig_b64),
        ) {
            resp.headers_mut()
                .insert(HeaderName::from_static(HEADER_SERVER_CERT), cert_val);
            resp.headers_mut()
                .insert(HeaderName::from_static(HEADER_SERVER_SIG), sig_val);
        }
    }
}

fn mesh_json_response(
    status: StatusCode,
    payload: Value,
    runtime: Option<&SuperNodeRuntime>,
    nonce: Option<&[u8; 16]>,
) -> Response {
    let mut resp = (status, Json(payload)).into_response();
    if let (Some(rt), Some(n)) = (runtime, nonce) {
        attach_server_sig_headers(&mut resp, rt, n, status);
    }
    resp
}

fn auth_error_status(err: &MeshError) -> StatusCode {
    match err {
        MeshError::NodeRevoked(_) | MeshError::ScopeForbidden(_) | MeshError::RolePrivilegeCeiling { .. } => {
            StatusCode::FORBIDDEN
        }
        _ => StatusCode::UNAUTHORIZED,
    }
}

fn channel_to_wire_str(ch: ExecOutputChannel) -> &'static str {
    match ch {
        ExecOutputChannel::Stdout => "stdout",
        ExecOutputChannel::Stderr => "stderr",
        ExecOutputChannel::AcpDelta => "acp_delta",
        ExecOutputChannel::PtyRaw => "pty_raw",
    }
}

async fn handle_mesh_rpc(
    State(state): State<MeshPkiRouteState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(runtime) = state.api.runtime.clone() else {
        return mesh_json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "ok": false,
                "error": { "code": "NOT_ENROLLED", "message": "SuperNode runtime is not active" }
            }),
            None,
            None,
        );
    };

    let Some(raw_auth) = extract_mesh_auth_headers(&headers) else {
        return mesh_json_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "ok": false,
                "error": { "code": "UNAUTHORIZED", "message": "missing X-Keel-Mesh-* authentication headers" }
            }),
            None,
            None,
        );
    };

    let mesh_node = runtime.mesh_node();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let now_secs = now_ms.div_euclid(1000);
    let revocations = mesh_node.revocations_snapshot();

    let verified = match verify_http_request(
        raw_auth,
        &mesh_node.mesh_id(),
        &mesh_node.node_id(),
        &revocations,
        &state.replay_cache,
        "POST",
        "/v1/mesh/rpc",
        &body,
        now_ms,
    ) {
        Ok(v) => v,
        Err(err) => {
            return mesh_json_response(
                auth_error_status(&err),
                json!({
                    "ok": false,
                    "error": { "code": mesh_error_code(&err), "message": err.to_string() }
                }),
                None,
                None,
            );
        }
    };

    let nonce = verified.nonce;

    if let Err(err) = enforce_super_node_privilege_ceiling(&mesh_node.self_bundle()) {
        return mesh_json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": { "code": "PRIVILEGE_VIOLATION", "message": err.to_string() }
            }),
            Some(runtime.as_ref()),
            Some(&nonce),
        );
    }

    let rpc_req: MeshHttpRpcRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            return mesh_json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "ok": false,
                    "error": { "code": "INVALID_JSON", "message": format!("invalid RPC body: {err}") }
                }),
                Some(runtime.as_ref()),
                Some(&nonce),
            );
        }
    };

    let required_scope = required_scope_for_method(&rpc_req.method);
    let inbound_policy = mesh_node.inbound_policy();
    if let Err(err) = authorize_operation(
        &verified.caller_cert,
        &inbound_policy,
        &[],
        required_scope,
        now_secs,
    ) {
        return mesh_json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": { "code": mesh_error_code(&err), "message": err.to_string() }
            }),
            Some(runtime.as_ref()),
            Some(&nonce),
        );
    }

    let deadline_ms = rpc_req.deadline_ms.unwrap_or(30_000).clamp(1_000, 600_000);
    let deadline = Duration::from_millis(u64::from(deadline_ms));

    if !rpc_req.expect_stream {
        let handler = runtime.rpc_handler();
        let rpc_result = tokio::time::timeout(
            deadline,
            handler.handle_request(&verified.caller_cert, &rpc_req.method, rpc_req.params),
        )
        .await;

        return match rpc_result {
            Ok(Ok(val)) => mesh_json_response(
                StatusCode::OK,
                json!({ "ok": true, "result": val }),
                Some(runtime.as_ref()),
                Some(&nonce),
            ),
            Ok(Err(err)) => {
                let status = if matches!(
                    err,
                    MeshError::ScopeForbidden(_)
                        | MeshError::RolePrivilegeCeiling { .. }
                        | MeshError::NodeRevoked(_)
                ) {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::OK
                };
                mesh_json_response(
                    status,
                    json!({
                        "ok": false,
                        "error": { "code": mesh_error_code(&err), "message": err.to_string() }
                    }),
                    Some(runtime.as_ref()),
                    Some(&nonce),
                )
            }
            Err(_) => mesh_json_response(
                StatusCode::GATEWAY_TIMEOUT,
                json!({
                    "ok": false,
                    "error": {
                        "code": "TIMEOUT",
                        "message": format!("RPC '{}' timed out after {}ms", rpc_req.method, deadline_ms)
                    }
                }),
                Some(runtime.as_ref()),
                Some(&nonce),
            ),
        };
    }

    // Streaming NDJSON response (`expectStream == true`)
    let signed_headers = match mesh_node.sign_http_response_headers(&nonce, StatusCode::OK.as_u16())
    {
        Ok(h) => h,
        Err(err) => {
            return mesh_json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "ok": false,
                    "error": { "code": "SIGN_ERROR", "message": err.to_string() }
                }),
                None,
                None,
            );
        }
    };

    let (chunk_tx, mut chunk_rx) = mpsc::channel::<(ExecOutputChannel, Vec<u8>)>(128);
    let (http_tx, http_rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(128);
    let (result_tx, result_rx) = oneshot::channel::<Result<Value, MeshError>>();

    let handler = runtime.rpc_handler().clone();
    let caller_cert = verified.caller_cert;
    let method = rpc_req.method;
    let params = rpc_req.params;

    let handler_task = tokio::spawn(async move {
        let sender = RpcStreamSender::new(chunk_tx);
        let outcome = match tokio::time::timeout(
            deadline,
            handler.handle_stream_request(&caller_cert, &method, params, sender),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err(MeshError::Timeout(format!(
                "streaming RPC '{method}' timed out after {}ms",
                deadline_ms
            ))),
        };
        let _ = result_tx.send(outcome);
    });

    tokio::spawn(async move {
        let mut seq: u64 = 0;
        let mut keepalive = tokio::time::interval(STREAM_KEEPALIVE_INTERVAL);
        keepalive.set_missed_tick_behavior(MissedTickBehavior::Delay);
        keepalive.tick().await; // skip immediate tick at t=0

        let mut client_disconnected = false;
        loop {
            tokio::select! {
                biased;
                _ = http_tx.closed() => {
                    client_disconnected = true;
                    break;
                }
                maybe_chunk = chunk_rx.recv() => {
                    match maybe_chunk {
                        Some((channel, data)) => {
                            seq = seq.saturating_add(1);
                            let data_b64 = base64::engine::general_purpose::STANDARD.encode(&data);
                            let line = format!(
                                "{}\n",
                                json!({
                                    "type": "stream_chunk",
                                    "seq": seq,
                                    "channel": channel_to_wire_str(channel),
                                    "dataB64": data_b64,
                                })
                            );
                            if http_tx.send(Ok(Bytes::from(line))).await.is_err() {
                                client_disconnected = true;
                                break;
                            }
                        }
                        None => {
                            // `RpcStreamSender` dropped after `handle_stream_request` finished;
                            // every queued chunk has been drained before sending final response.
                            break;
                        }
                    }
                }
                _ = keepalive.tick() => {
                    let line = format!(
                        "{}\n",
                        json!({
                            "type": "keepalive",
                            "timestampMs": chrono::Utc::now().timestamp_millis(),
                        })
                    );
                    if http_tx.send(Ok(Bytes::from(line))).await.is_err() {
                        client_disconnected = true;
                        break;
                    }
                }
            }
        }

        if client_disconnected {
            handler_task.abort();
            return;
        }

        let final_frame = match result_rx.await {
            Ok(Ok(val)) => json!({
                "type": "response",
                "ok": true,
                "result": val,
            }),
            Ok(Err(err)) => json!({
                "type": "response",
                "ok": false,
                "error": {
                    "code": mesh_error_code(&err),
                    "message": err.to_string(),
                }
            }),
            Err(_) => json!({
                "type": "response",
                "ok": false,
                "error": {
                    "code": "INTERNAL_ERROR",
                    "message": "RPC handler task terminated unexpectedly",
                }
            }),
        };
        let final_line = format!("{final_frame}\n");
        let _ = http_tx.send(Ok(Bytes::from(final_line))).await;
    });

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-ndjson")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no");

    if let (Ok(cert_val), Ok(sig_val)) = (
        HeaderValue::from_str(&signed_headers.server_cert_b64),
        HeaderValue::from_str(&signed_headers.server_sig_b64),
    ) {
        builder = builder
            .header(HeaderName::from_static(HEADER_SERVER_CERT), cert_val)
            .header(HeaderName::from_static(HEADER_SERVER_SIG), sig_val);
    }

    builder
        .body(Body::from_stream(ReceiverStream::new(http_rx)))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn handle_mesh_tunnel(
    State(state): State<MeshPkiRouteState>,
    req: Request,
) -> Response {
    let Some(runtime) = state.api.runtime.clone() else {
        return mesh_json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "ok": false,
                "error": { "code": "NOT_ENROLLED", "message": "SuperNode runtime is not active" }
            }),
            None,
            None,
        );
    };

    let headers = req.headers();
    let has_upgrade_conn = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|val| {
            val.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
        });
    let upgrade_proto = header_str(headers, "upgrade")
        .map(str::trim)
        .unwrap_or_default();
    if !has_upgrade_conn || !upgrade_proto.eq_ignore_ascii_case(TUNNEL_UPGRADE_PROTOCOL) {
        return mesh_json_response(
            StatusCode::UPGRADE_REQUIRED,
            json!({
                "ok": false,
                "error": {
                    "code": "UPGRADE_REQUIRED",
                    "message": format!("expected Connection: Upgrade and Upgrade: {TUNNEL_UPGRADE_PROTOCOL}")
                }
            }),
            None,
            None,
        );
    }

    let Some(target_host_raw) = header_str(headers, HEADER_TUNNEL_HOST).map(str::trim) else {
        return mesh_json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "ok": false,
                "error": { "code": "BAD_REQUEST", "message": "missing X-Keel-Tunnel-Host header" }
            }),
            None,
            None,
        );
    };
    let Some(target_port) = header_str(headers, HEADER_TUNNEL_PORT)
        .and_then(|s| s.trim().parse::<u16>().ok())
    else {
        return mesh_json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "ok": false,
                "error": { "code": "BAD_REQUEST", "message": "missing or invalid X-Keel-Tunnel-Port header" }
            }),
            None,
            None,
        );
    };
    let target_host = target_host_raw.to_string();

    let Some(raw_auth) = extract_mesh_auth_headers(headers) else {
        return mesh_json_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "ok": false,
                "error": { "code": "UNAUTHORIZED", "message": "missing X-Keel-Mesh-* authentication headers" }
            }),
            None,
            None,
        );
    };

    let mesh_node = runtime.mesh_node();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let now_secs = now_ms.div_euclid(1000);
    let revocations = mesh_node.revocations_snapshot();
    let signing_body = tunnel_signing_body(&target_host, target_port);

    let verified = match verify_http_request(
        raw_auth,
        &mesh_node.mesh_id(),
        &mesh_node.node_id(),
        &revocations,
        &state.replay_cache,
        "POST",
        "/v1/mesh/tunnel",
        &signing_body,
        now_ms,
    ) {
        Ok(v) => v,
        Err(err) => {
            return mesh_json_response(
                auth_error_status(&err),
                json!({
                    "ok": false,
                    "error": { "code": mesh_error_code(&err), "message": err.to_string() }
                }),
                None,
                None,
            );
        }
    };
    let nonce = verified.nonce;

    if let Err(err) = enforce_super_node_privilege_ceiling(&mesh_node.self_bundle()) {
        return mesh_json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": { "code": "PRIVILEGE_VIOLATION", "message": err.to_string() }
            }),
            Some(runtime.as_ref()),
            Some(&nonce),
        );
    }

    let inbound_policy = mesh_node.inbound_policy();
    if let Err(err) = authorize_operation(
        &verified.caller_cert,
        &inbound_policy,
        &[],
        MeshScope::Tunnel,
        now_secs,
    ) {
        return mesh_json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": { "code": mesh_error_code(&err), "message": err.to_string() }
            }),
            Some(runtime.as_ref()),
            Some(&nonce),
        );
    }

    // Strict SSRF + allow_tunnel_ports loopback guard (identical to `keel/tunnel/1`).
    let target_addr = match validate_tunnel_target(&target_host, target_port, &inbound_policy) {
        Ok(addr) => addr,
        Err(err) => {
            return mesh_json_response(
                StatusCode::FORBIDDEN,
                json!({
                    "ok": false,
                    "error": { "code": TUNNEL_ERR_PORT_NOT_ALLOWED, "message": err.to_string() }
                }),
                Some(runtime.as_ref()),
                Some(&nonce),
            );
        }
    };

    let mut target_tcp = match tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect(target_addr),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(err)) => {
            return mesh_json_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "ok": false,
                    "error": {
                        "code": "TARGET_CONNECT_FAILED",
                        "message": format!("failed to connect {target_addr}: {err}")
                    }
                }),
                Some(runtime.as_ref()),
                Some(&nonce),
            );
        }
        Err(_) => {
            return mesh_json_response(
                StatusCode::GATEWAY_TIMEOUT,
                json!({
                    "ok": false,
                    "error": {
                        "code": "TARGET_CONNECT_TIMEOUT",
                        "message": format!("timed out connecting to {target_addr}")
                    }
                }),
                Some(runtime.as_ref()),
                Some(&nonce),
            );
        }
    };
    let _ = target_tcp.set_nodelay(true);

    let signed_headers = match mesh_node
        .sign_http_response_headers(&nonce, StatusCode::SWITCHING_PROTOCOLS.as_u16())
    {
        Ok(h) => h,
        Err(err) => {
            return mesh_json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "ok": false,
                    "error": { "code": "SIGN_ERROR", "message": err.to_string() }
                }),
                None,
                None,
            );
        }
    };

    let on_upgrade = hyper::upgrade::on(req);
    tokio::spawn(async move {
        match on_upgrade.await {
            Ok(upgraded) => {
                let mut io = hyper_util::rt::TokioIo::new(upgraded);
                let _ = tokio::io::copy_bidirectional_with_sizes(
                    &mut io,
                    &mut target_tcp,
                    TUNNEL_SPLICE_BUF_BYTES,
                    TUNNEL_SPLICE_BUF_BYTES,
                )
                .await;
            }
            Err(err) => {
                tracing::debug!(%err, "HTTP tunnel upgrade aborted before splice");
            }
        }
    });

    let mut builder = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, TUNNEL_UPGRADE_PROTOCOL);

    if let (Ok(cert_val), Ok(sig_val)) = (
        HeaderValue::from_str(&signed_headers.server_cert_b64),
        HeaderValue::from_str(&signed_headers.server_sig_b64),
    ) {
        builder = builder
            .header(HeaderName::from_static(HEADER_SERVER_CERT), cert_val)
            .header(HeaderName::from_static(HEADER_SERVER_SIG), sig_val);
    }

    builder
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn handle_mesh_workstation_bridge(
    State(state): State<MeshPkiRouteState>,
    req: Request,
) -> Response {
    let Some(runtime) = state.api.runtime.clone() else {
        return mesh_json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "ok": false,
                "error": { "code": "NOT_ENROLLED", "message": "SuperNode runtime is not active" }
            }),
            None,
            None,
        );
    };

    let headers = req.headers();
    let has_upgrade_conn = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|val| {
            val.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
        });
    let upgrade_proto = header_str(headers, "upgrade")
        .map(str::trim)
        .unwrap_or_default();
    if !has_upgrade_conn
        || !upgrade_proto.eq_ignore_ascii_case(WORKSTATION_BRIDGE_UPGRADE_PROTOCOL)
    {
        return mesh_json_response(
            StatusCode::UPGRADE_REQUIRED,
            json!({
                "ok": false,
                "error": {
                    "code": "UPGRADE_REQUIRED",
                    "message": format!(
                        "expected Connection: Upgrade and Upgrade: {WORKSTATION_BRIDGE_UPGRADE_PROTOCOL}"
                    )
                }
            }),
            None,
            None,
        );
    }

    let Some(raw_auth) = extract_mesh_auth_headers(headers) else {
        return mesh_json_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "ok": false,
                "error": { "code": "UNAUTHORIZED", "message": "missing X-Keel-Mesh-* authentication headers" }
            }),
            None,
            None,
        );
    };

    let mesh_node = runtime.mesh_node();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let revocations = mesh_node.revocations_snapshot();

    let verified = match verify_http_request(
        raw_auth,
        &mesh_node.mesh_id(),
        &mesh_node.node_id(),
        &revocations,
        &state.replay_cache,
        "POST",
        "/v1/mesh/workstation-bridge",
        WORKSTATION_BRIDGE_UPGRADE_PROTOCOL.as_bytes(),
        now_ms,
    ) {
        Ok(v) => v,
        Err(err) => {
            return mesh_json_response(
                auth_error_status(&err),
                json!({
                    "ok": false,
                    "error": { "code": mesh_error_code(&err), "message": err.to_string() }
                }),
                None,
                None,
            );
        }
    };
    let nonce = verified.nonce;

    if let Err(err) = enforce_super_node_privilege_ceiling(&mesh_node.self_bundle()) {
        return mesh_json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": { "code": "PRIVILEGE_VIOLATION", "message": err.to_string() }
            }),
            Some(runtime.as_ref()),
            Some(&nonce),
        );
    }

    // Only Admin or Workstation nodes may register as reverse workstation bridges (Spec §2.5.1).
    if !matches!(
        verified.caller_cert.role(),
        NodeRole::Admin | NodeRole::Workstation
    ) {
        return mesh_json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": {
                    "code": "SCOPE_FORBIDDEN",
                    "message": format!(
                        "workstation-bridge requires Admin or Workstation role, got '{}'",
                        verified.caller_cert.role()
                    )
                }
            }),
            Some(runtime.as_ref()),
            Some(&nonce),
        );
    }

    let signed_headers = match mesh_node
        .sign_http_response_headers(&nonce, StatusCode::SWITCHING_PROTOCOLS.as_u16())
    {
        Ok(h) => h,
        Err(err) => {
            return mesh_json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "ok": false,
                    "error": { "code": "SIGN_ERROR", "message": err.to_string() }
                }),
                None,
                None,
            );
        }
    };

    let on_upgrade = hyper::upgrade::on(req);
    let bridge_hub = state.api.bridge_hub.clone();
    let caller_cert = verified.caller_cert;
    let super_node_id = mesh_node.node_id();
    let super_node_name = runtime.host_name().to_string();
    let super_node_x25519_pub = mesh_node.self_bundle().leaf.payload.enc_pubkey;

    tokio::spawn(async move {
        match on_upgrade.await {
            Ok(upgraded) => {
                let io = hyper_util::rt::TokioIo::new(upgraded);
                bridge_hub
                    .serve_upgraded_connection(
                        io,
                        caller_cert,
                        super_node_id,
                        super_node_name,
                        super_node_x25519_pub,
                    )
                    .await;
            }
            Err(err) => {
                tracing::debug!(%err, "workstation bridge HTTP upgrade aborted");
            }
        }
    });

    let mut builder = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, WORKSTATION_BRIDGE_UPGRADE_PROTOCOL);

    if let (Ok(cert_val), Ok(sig_val)) = (
        HeaderValue::from_str(&signed_headers.server_cert_b64),
        HeaderValue::from_str(&signed_headers.server_sig_b64),
    ) {
        builder = builder
            .header(HeaderName::from_static(HEADER_SERVER_CERT), cert_val)
            .header(HeaderName::from_static(HEADER_SERVER_SIG), sig_val);
    }

    builder
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: String) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message,
        }
    }

    fn not_found(message: String) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message,
        }
    }

    fn internal(message: String) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message,
        }
    }
}

impl From<ServerError> for ApiError {
    fn from(err: ServerError) -> Self {
        let status = match &err {
            ServerError::NotFound(_) => StatusCode::NOT_FOUND,
            ServerError::Unauthorized(_) | ServerError::PrivilegeViolation(_) => {
                StatusCode::FORBIDDEN
            }
            ServerError::QuotaExceeded { .. } => StatusCode::PAYLOAD_TOO_LARGE,
            ServerError::InvalidRequest(_) | ServerError::Sync(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self {
            status,
            message: err.to_string(),
        }
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(err: serde_json::Error) -> Self {
        Self::internal(err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({
                "ok": false,
                "error": self.message,
            })),
        )
            .into_response()
    }
}

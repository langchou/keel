use crate::diagnostics::DiagnosticsContext;
use crate::mcp_hub::tools::{self, TOOL_NAMES};
use crate::mcp_hub::SwarmRuntime;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Default, Deserialize)]
struct McpQueryParams {
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default, rename = "threadId")]
    thread_id_camel: Option<String>,
}

#[derive(Clone)]
pub struct McpServerState {
    pub swarm: SwarmRuntime,
    pub diagnostics: Option<DiagnosticsContext>,
    pub port: u16,
}

pub fn build_router(state: McpServerState) -> Router {
    Router::new()
        .route("/health", get(handle_health))
        .route("/mcp", post(handle_mcp_rpc))
        .with_state(state)
}

async fn handle_health(State(state): State<McpServerState>) -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "service": "keel-orchestrator-mcp",
        "version": "0.1.0",
        "port": state.port,
        "tools": TOOL_NAMES,
    }))
}

async fn handle_mcp_rpc(
    State(state): State<McpServerState>,
    headers: HeaderMap,
    Query(query): Query<McpQueryParams>,
    Json(payload): Json<Value>,
) -> Response {
    let extract_header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let default_thread_id = extract_header("x-keel-thread-id").or_else(|| {
        query
            .thread_id
            .or(query.thread_id_camel)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });

    let id = payload.get("id").cloned();
    let Some(method) = payload.get("method").and_then(Value::as_str) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "error": {
                    "code": -32600,
                    "message": "Invalid JSON-RPC request: missing 'method'"
                }
            })),
        )
            .into_response();
    };

    let params = payload.get("params").cloned().unwrap_or(Value::Null);

    // Notifications without an `id` return 202 Accepted with empty body per Streamable HTTP MCP spec.
    if method == "notifications/initialized"
        || method.starts_with("notifications/")
        || id.is_none()
    {
        if let Some(req_id) = id {
            return (
                StatusCode::OK,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {}
                })),
            )
                .into_response();
        }
        return StatusCode::ACCEPTED.into_response();
    }

    let req_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let client_proto = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2024-11-05");
            let negotiated = match client_proto {
                "2025-06-18" | "2025-03-26" | "2024-11-05" => client_proto,
                _ => "2024-11-05",
            };
            Json(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "keel-orchestrator-mcp",
                        "version": "0.1.0"
                    }
                }
            }))
            .into_response()
        }
        "server/discover" => Json(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "name": "keel-orchestrator-mcp",
                "version": "0.1.0"
            }
        }))
        .into_response(),
        "ping" => Json(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        }))
        .into_response(),
        "tools/list" => {
            let scoped_tools = tools::tools_list_json_for_thread(
                &state.swarm,
                state.diagnostics.as_ref(),
                default_thread_id.as_deref(),
            )
            .await;
            Json(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": scoped_tools
                }
            }))
            .into_response()
        }
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return Json(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": -32602,
                        "message": "tools/call missing required 'name'"
                    }
                }))
                .into_response();
            };

            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match tools::execute_tool(
                tool_name,
                &arguments,
                default_thread_id.as_deref(),
                &state.swarm,
                state.diagnostics.as_ref(),
            )
            .await
            {
                Ok(result) => Json(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }))
                .into_response(),
                Err(err) => {
                    let msg = err.to_string();
                    let code = if msg.starts_with("unknown MCP tool") {
                        -32601
                    } else {
                        -32602
                    };
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": code,
                            "message": msg
                        }
                    }))
                    .into_response()
                }
            }
        }
        other => Json(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {other}")
            }
        }))
        .into_response(),
    }
}

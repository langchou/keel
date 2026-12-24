use crate::types::{AcpPermissionOption, AcpPlanEntry, AcpSlashCommand};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Classified incoming NDJSON message from an ACP stdio agent.
#[derive(Debug, Clone)]
pub enum IncomingMessage {
    Response {
        id: Value,
        result: Option<Value>,
        error: Option<JsonRpcError>,
    },
    ServerRequest {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
}

pub fn parse_incoming(line: &str) -> Option<IncomingMessage> {
    let value: Value = serde_json::from_str(line).ok()?;
    let obj = value.as_object()?;
    let method = obj.get("method").and_then(Value::as_str).map(str::to_string);
    let id = obj.get("id").cloned();

    match (method, id) {
        (Some(method), Some(id)) => Some(IncomingMessage::ServerRequest {
            id,
            method,
            params: obj.get("params").cloned().unwrap_or(Value::Null),
        }),
        (Some(method), None) => Some(IncomingMessage::Notification {
            method,
            params: obj.get("params").cloned().unwrap_or(Value::Null),
        }),
        (None, Some(id)) => {
            let error = obj
                .get("error")
                .and_then(|e| serde_json::from_value::<JsonRpcError>(e.clone()).ok());
            let result = obj.get("result").cloned();
            Some(IncomingMessage::Response { id, result, error })
        }
        (None, None) => None,
    }
}

pub fn build_request(id: u64, method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
}

pub fn build_notification(method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    })
}

pub fn build_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

pub fn build_error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

pub fn build_initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": {
            "fs": {
                "readTextFile": true,
                "writeTextFile": true
            }
        },
        "clientInfo": {
            "name": "keel",
            "version": "0.1.0"
        }
    })
}

#[derive(Debug, Clone, Default)]
pub struct AgentCapabilitiesSummary {
    pub protocol_version: Option<u64>,
    pub supports_http_mcp: bool,
    pub supports_load_session: bool,
    pub supports_resume_session: bool,
    pub supports_fork_session: bool,
    pub supports_list_sessions: bool,
    pub supports_additional_directories: bool,
    pub supports_session_close: bool,
    pub supports_image_prompt: bool,
    pub supports_system_prompt_append: bool,
    pub supports_auto_review: bool,
    pub steering_capability: crate::types::SteeringCapability,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub auth_methods: Vec<String>,
}

fn capability_entry_enabled(obj: Option<&Value>, keys: &[&str]) -> bool {
    let Some(map) = obj else {
        return false;
    };
    for key in keys {
        if let Some(val) = map.get(*key) {
            if !val.is_null() && val.as_bool() != Some(false) {
                return true;
            }
        }
    }
    false
}

pub fn parse_initialize_result(result: &Value) -> AgentCapabilitiesSummary {
    let protocol_version = result
        .get("protocolVersion")
        .or_else(|| result.get("protocol_version"))
        .and_then(Value::as_u64);

    let caps = result.get("agentCapabilities");
    let explicit_http_mcp = caps
        .and_then(|c| c.get("mcpCapabilities").or_else(|| c.get("mcp_capabilities")))
        .and_then(|m| m.get("http"))
        .and_then(Value::as_bool);

    let session_caps = caps.and_then(|c| {
        c.get("sessionCapabilities")
            .or_else(|| c.get("session_capabilities"))
    });

    let supports_load_session = caps
        .and_then(|c| c.get("loadSession").or_else(|| c.get("load_session")))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || capability_entry_enabled(session_caps, &["load"]);

    let supports_resume_session = capability_entry_enabled(session_caps, &["resume"]);
    let supports_fork_session = capability_entry_enabled(session_caps, &["fork"]);
    let supports_list_sessions = capability_entry_enabled(session_caps, &["list"]);
    let supports_additional_directories = capability_entry_enabled(
        session_caps,
        &["additionalDirectories", "additional_directories"],
    );
    let supports_session_close = capability_entry_enabled(session_caps, &["close"]);

    let supports_image_prompt = caps
        .and_then(|c| {
            c.get("promptCapabilities")
                .or_else(|| c.get("prompt_capabilities"))
        })
        .and_then(|p| p.get("image"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let caps_meta = caps.and_then(|c| c.get("_meta")).or_else(|| result.get("_meta"));
    let agy_meta = caps_meta.and_then(|m| m.get("antigravity"));

    let supports_system_prompt_append = agy_meta
        .and_then(|a| a.get("systemPrompt").or_else(|| a.get("system_prompt")))
        .and_then(|sp| sp.get("append"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let supports_auto_review = agy_meta
        .and_then(|a| a.get("autoReview").or_else(|| a.get("auto_review")))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let supports_extension_steer = capability_entry_enabled(
        caps_meta,
        &["sessionSteering", "session_steering", "steering"],
    );

    let agent_info = result.get("agentInfo");
    let agent_name = agent_info
        .and_then(|i| i.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let agent_version = agent_info
        .and_then(|i| i.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);

    // Real `agy acp --stdio` omits `agentCapabilities.mcpCapabilities.http` even though it
    // natively speaks Streamable HTTP MCP (`type: "http"`). Infer `true` for Antigravity
    // unless the agent explicitly opts out with `"http": false`.
    let is_antigravity_agent = agy_meta.is_some()
        || agent_name
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains("antigravity"));
    let supports_http_mcp = explicit_http_mcp.unwrap_or(is_antigravity_agent);

    let explicit_prompt_steers = agy_meta
        .and_then(|a| a.get("promptSteers").or_else(|| a.get("prompt_steers")))
        .and_then(Value::as_bool);
    let steering_capability = if supports_extension_steer {
        crate::types::SteeringCapability::ExtensionSteer
    } else if explicit_prompt_steers.unwrap_or(is_antigravity_agent) {
        crate::types::SteeringCapability::ConcurrentPrompt
    } else {
        crate::types::SteeringCapability::QueueOnly
    };

    let auth_methods = result
        .get("authMethods")
        .or_else(|| result.get("auth_methods"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let name = m.get("name").and_then(Value::as_str);
                    let desc = m.get("description").and_then(Value::as_str);
                    let id = m.get("id").and_then(Value::as_str);
                    match (name, desc) {
                        (Some(n), Some(d)) if !d.is_empty() => Some(format!("{n}: {d}")),
                        (Some(n), _) => Some(n.to_string()),
                        (None, Some(d)) => Some(d.to_string()),
                        (None, None) => id.map(str::to_string),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    AgentCapabilitiesSummary {
        protocol_version,
        supports_http_mcp,
        supports_load_session,
        supports_resume_session,
        supports_fork_session,
        supports_list_sessions,
        supports_additional_directories,
        supports_session_close,
        supports_image_prompt,
        supports_system_prompt_append,
        supports_auto_review,
        steering_capability,
        agent_name,
        agent_version,
        auth_methods,
    }
}

/// Deterministic, collision-free 8-char hex tag derived from `thread_id` for per-session
/// MCP server disambiguation on multiplexed daemons (`keel-orchestrator-<short_tid>`).
pub fn short_thread_tag(thread_id: &str) -> String {
    let digest = Sha256::digest(thread_id.as_bytes());
    let encoded = hex::encode(digest);
    encoded[..8].to_string()
}

/// Append `?thread_id=<encoded>` (or `&thread_id=<encoded>`) to a base MCP Hub URL.
pub fn append_thread_id_query(base_url: &str, thread_id: &str) -> String {
    if thread_id.trim().is_empty() {
        return base_url.to_string();
    }
    if let Ok(mut parsed) = url::Url::parse(base_url) {
        parsed.query_pairs_mut().append_pair("thread_id", thread_id);
        return parsed.to_string();
    }
    let sep = if base_url.contains('?') { "&" } else { "?" };
    format!("{base_url}{sep}thread_id={thread_id}")
}

/// Build `mcpServers` array for ACP session RPCs (`session/new`, `session/resume`, `session/load`, `session/fork`).
///
/// - When `prefer_http_mcp && supports_http_mcp` (used on multiplexed `agy acp`), prefers native
///   HTTP MCP (`type: "http"`, `?thread_id=...`, unique `name: "keel-orchestrator-<short_tid>"`,
///   plus `X-Keel-Thread-Id` header) to avoid spawning per-session `keel-mcp-bridge` processes.
/// - Otherwise prefers `keel-mcp-bridge` stdio entry (`KEEL_MCP_URL` + `KEEL_THREAD_ID`) per ACP
///   universal spec, falling back to native HTTP MCP if the bridge binary isn't available.
pub fn build_mcp_servers(
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
    prefer_http_mcp: bool,
) -> Vec<Value> {
    let mut mcp_servers: Vec<Value> = Vec::new();
    let Some(url) = mcp_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return mcp_servers;
    };

    if prefer_http_mcp && supports_http_mcp {
        let isolated_url = append_thread_id_query(url, thread_id);
        let server_name = format!("keel-orchestrator-{}", short_thread_tag(thread_id));
        mcp_servers.push(json!({
            "type": "http",
            "name": server_name,
            "url": isolated_url,
            "headers": [
                { "name": "X-Keel-Thread-Id", "value": thread_id }
            ]
        }));
    } else if let Some(bridge) = bridge_bin.map(str::trim).filter(|b| !b.is_empty()) {
        mcp_servers.push(json!({
            "name": "keel-orchestrator",
            "command": bridge,
            "args": [],
            "env": [
                { "name": "KEEL_MCP_URL", "value": url },
                { "name": "KEEL_THREAD_ID", "value": thread_id }
            ]
        }));
    } else if supports_http_mcp {
        let isolated_url = append_thread_id_query(url, thread_id);
        mcp_servers.push(json!({
            "type": "http",
            "name": "keel-orchestrator",
            "url": isolated_url,
            "headers": [
                { "name": "X-Keel-Thread-Id", "value": thread_id }
            ]
        }));
    }

    mcp_servers
}

/// Build `session/new` params injecting Keel's embedded Orchestrator MCP Hub.
/// Backwards-compatible default prefers `keel-mcp-bridge` stdio when present.
pub fn build_session_new_params(
    cwd: &str,
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
) -> Value {
    build_session_new_params_ext(
        cwd,
        thread_id,
        mcp_url,
        bridge_bin,
        supports_http_mcp,
        false,
        None,
        &[],
    )
}

/// Extended `session/new` builder supporting native HTTP MCP preference, Antigravity
/// `_meta.antigravity.systemPrompt.append`, and `additionalDirectories`.
#[allow(clippy::too_many_arguments)]
pub fn build_session_new_params_ext(
    cwd: &str,
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
    prefer_http_mcp: bool,
    system_prompt_append: Option<&str>,
    additional_directories: &[String],
) -> Value {
    let mcp_servers = build_mcp_servers(
        thread_id,
        mcp_url,
        bridge_bin,
        supports_http_mcp,
        prefer_http_mcp,
    );
    let mut params = json!({
        "cwd": cwd,
        "mcpServers": mcp_servers,
    });
    if let Some(obj) = params.as_object_mut() {
        if !additional_directories.is_empty() {
            obj.insert(
                "additionalDirectories".to_string(),
                json!(additional_directories),
            );
        }
        if let Some(append) = system_prompt_append
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "_meta".to_string(),
                json!({
                    "antigravity": {
                        "systemPrompt": {
                            "append": append
                        }
                    }
                }),
            );
        }
    }
    params
}

/// Enrich Keel's own `keel-orchestrator*` entry inside `params["mcpServers"]` with:
/// - `Authorization: Bearer <token>` on native HTTP MCP entries (`type == "http"`) so `agy`
///   authenticates to `keeld`'s Bearer-protected loopback TCP `/mcp` endpoint.
/// - `KEEL_DATA_DIR` appended AFTER `KEEL_MCP_URL` & `KEEL_THREAD_ID` in `env` for stdio
///   `keel-mcp-bridge` entries so the bridge discovers `keeld.sock` and self-heals on restart.
pub fn apply_keel_mcp_runtime_context(
    params: &mut Value,
    auth_token: Option<&str>,
    data_dir: Option<&str>,
) {
    let clean_token = auth_token.map(str::trim).filter(|s| !s.is_empty());
    let clean_data_dir = data_dir.map(str::trim).filter(|s| !s.is_empty());
    if clean_token.is_none() && clean_data_dir.is_none() {
        return;
    }
    let Some(servers) = params.get_mut("mcpServers").and_then(Value::as_array_mut) else {
        return;
    };
    for srv in servers.iter_mut() {
        let is_keel_orch = srv
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| n == "keel-orchestrator" || n.starts_with("keel-orchestrator-"));
        if !is_keel_orch {
            continue;
        }
        let is_http = srv.get("type").and_then(Value::as_str) == Some("http");
        if is_http {
            if let Some(tok) = clean_token {
                let headers = srv
                    .as_object_mut()
                    .map(|obj| {
                        obj.entry("headers".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()))
                    })
                    .and_then(Value::as_array_mut);
                if let Some(arr) = headers {
                    let has_auth = arr.iter().any(|h| {
                        h.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.eq_ignore_ascii_case("authorization"))
                    });
                    if !has_auth {
                        arr.push(json!({
                            "name": "Authorization",
                            "value": format!("Bearer {tok}")
                        }));
                    }
                }
            }
        } else if let Some(dir) = clean_data_dir {
            if let Some(env_arr) = srv.get_mut("env").and_then(Value::as_array_mut) {
                let has_data_dir = env_arr.iter().any(|e| {
                    e.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n == "KEEL_DATA_DIR")
                });
                if !has_data_dir {
                    env_arr.push(json!({
                        "name": "KEEL_DATA_DIR",
                        "value": dir
                    }));
                }
            }
        }
    }
}

/// Merge external MCP server specs into an ACP session RPC params object's `mcpServers` array
/// alongside Keel's own Orchestrator MCP Hub without duplicating server names.
pub fn merge_extra_mcp_servers(params: &mut Value, extra_servers: &[Value]) {
    if extra_servers.is_empty() {
        return;
    }
    let Some(obj) = params.as_object_mut() else {
        return;
    };
    let entry = obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(arr) = entry.as_array_mut() else {
        return;
    };
    let mut seen_names: std::collections::HashSet<String> = arr
        .iter()
        .filter_map(|v| {
            v.get("name")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        })
        .collect();
    for srv in extra_servers {
        let name_key = srv
            .get("name")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if !name_key.is_empty() && !seen_names.insert(name_key) {
            continue;
        }
        arr.push(srv.clone());
    }
}

/// Build `session/load` params to reattach an existing ACP conversation (replays history).
pub fn build_session_load_params(
    acp_session_id: &str,
    cwd: &str,
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
) -> Value {
    build_session_load_params_ext(
        acp_session_id,
        cwd,
        thread_id,
        mcp_url,
        bridge_bin,
        supports_http_mcp,
        false,
    )
}

pub fn build_session_load_params_ext(
    acp_session_id: &str,
    cwd: &str,
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
    prefer_http_mcp: bool,
) -> Value {
    let mut base = build_session_new_params_ext(
        cwd,
        thread_id,
        mcp_url,
        bridge_bin,
        supports_http_mcp,
        prefer_http_mcp,
        None,
        &[],
    );
    if let Some(obj) = base.as_object_mut() {
        obj.insert(
            "sessionId".to_string(),
            Value::String(acp_session_id.to_string()),
        );
    }
    base
}

/// Build `session/resume` params for fast (~5ms, zero history replay) session reattachment.
pub fn build_session_resume_params(
    acp_session_id: &str,
    cwd: &str,
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
    prefer_http_mcp: bool,
) -> Value {
    build_session_load_params_ext(
        acp_session_id,
        cwd,
        thread_id,
        mcp_url,
        bridge_bin,
        supports_http_mcp,
        prefer_http_mcp,
    )
}

/// Build `session/fork` params to branch a live or persisted ACP conversation into a new session.
pub fn build_session_fork_params(
    acp_session_id: &str,
    cwd: &str,
    thread_id: &str,
    mcp_url: Option<&str>,
    bridge_bin: Option<&str>,
    supports_http_mcp: bool,
    prefer_http_mcp: bool,
) -> Value {
    build_session_load_params_ext(
        acp_session_id,
        cwd,
        thread_id,
        mcp_url,
        bridge_bin,
        supports_http_mcp,
        prefer_http_mcp,
    )
}

pub fn build_set_mode_params(acp_session_id: &str, mode_id: &str) -> Value {
    json!({
        "sessionId": acp_session_id,
        "modeId": mode_id,
    })
}

/// Extract remote ACP `sessionId` from incoming notification/request `params`.
pub fn extract_session_id(params: &Value) -> Option<&str> {
    params
        .get("sessionId")
        .or_else(|| params.get("session_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Extract `modes.currentModeId` from `session/new`, `session/resume`, `session/load`, or `session/fork` responses.
pub fn extract_current_mode_id(result: &Value) -> Option<String> {
    result
        .get("modes")
        .and_then(|m| m.get("currentModeId").or_else(|| m.get("current_mode_id")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Clone)]
pub struct PromptImageBlock {
    pub mime_type: String,
    pub data_base64: String,
}

pub fn build_session_prompt_params(acp_session_id: &str, text: &str) -> Value {
    build_session_prompt_params_with_images(acp_session_id, text, &[])
}

pub fn build_session_prompt_params_with_images(
    acp_session_id: &str,
    text: &str,
    images: &[PromptImageBlock],
) -> Value {
    let mut blocks: Vec<Value> = Vec::with_capacity(1 + images.len());
    blocks.push(json!({
        "type": "text",
        "text": text
    }));
    for img in images {
        blocks.push(json!({
            "type": "image",
            "mimeType": img.mime_type,
            "data": img.data_base64
        }));
    }
    json!({
        "sessionId": acp_session_id,
        "prompt": blocks
    })
}

pub fn build_set_config_option_params(
    acp_session_id: &str,
    config_id: &str,
    value: &str,
) -> Value {
    json!({
        "sessionId": acp_session_id,
        "configId": config_id,
        "value": value,
    })
}

pub fn build_set_model_params(acp_session_id: &str, model_id: &str) -> Value {
    json!({
        "sessionId": acp_session_id,
        "modelId": model_id,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub context_used: Option<u64>,
    pub context_size: Option<u64>,
}

impl ParsedUsage {
    pub fn is_empty(&self) -> bool {
        self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cached_read_tokens.is_none()
            && self.cached_write_tokens.is_none()
            && self.thought_tokens.is_none()
            && self.total_tokens.is_none()
            && self.context_used.is_none()
            && self.context_size.is_none()
    }

    pub fn merge_from(&mut self, other: &ParsedUsage) {
        if other.input_tokens.is_some() {
            self.input_tokens = other.input_tokens;
        }
        if other.output_tokens.is_some() {
            self.output_tokens = other.output_tokens;
        }
        if other.cached_read_tokens.is_some() {
            self.cached_read_tokens = other.cached_read_tokens;
        }
        if other.cached_write_tokens.is_some() {
            self.cached_write_tokens = other.cached_write_tokens;
        }
        if other.thought_tokens.is_some() {
            self.thought_tokens = other.thought_tokens;
        }
        if other.total_tokens.is_some() {
            self.total_tokens = other.total_tokens;
        }
        if other.context_used.is_some() {
            self.context_used = other.context_used;
        }
        if other.context_size.is_some() {
            self.context_size = other.context_size;
        }
    }
}

fn extract_u64_field(value: &Value, keys: &[&str]) -> Option<u64> {
    let obj = value.as_object()?;
    for key in keys {
        if let Some(raw) = obj.get(*key) {
            if let Some(n) = raw.as_u64() {
                return Some(n);
            }
            if let Some(f) = raw.as_f64() {
                if f.is_finite() && f >= 0.0 {
                    return Some(f.round() as u64);
                }
            }
        }
    }
    None
}

/// Parse token and context usage fields from either a `session/prompt` `usage` object
/// or a `session/update` `usage_update` payload (supports both camelCase and snake_case keys).
pub fn parse_usage_object(value: &Value) -> ParsedUsage {
    ParsedUsage {
        input_tokens: extract_u64_field(
            value,
            &["inputTokens", "input_tokens", "promptTokens", "prompt_tokens"],
        ),
        output_tokens: extract_u64_field(
            value,
            &[
                "outputTokens",
                "output_tokens",
                "completionTokens",
                "completion_tokens",
            ],
        ),
        cached_read_tokens: extract_u64_field(
            value,
            &[
                "cachedReadTokens",
                "cached_read_tokens",
                "cacheReadInputTokens",
                "cache_read_input_tokens",
                "cachedInputTokens",
                "cached_input_tokens",
                "cachedTokens",
                "cached_tokens",
            ],
        ),
        cached_write_tokens: extract_u64_field(
            value,
            &[
                "cachedWriteTokens",
                "cached_write_tokens",
                "cacheCreationInputTokens",
                "cache_creation_input_tokens",
            ],
        ),
        thought_tokens: extract_u64_field(
            value,
            &[
                "thoughtTokens",
                "thought_tokens",
                "reasoningTokens",
                "reasoning_tokens",
                "thinkingTokens",
                "thinking_tokens",
            ],
        ),
        total_tokens: extract_u64_field(value, &["totalTokens", "total_tokens"]),
        context_used: extract_u64_field(value, &["used", "contextUsed", "context_used"]),
        context_size: extract_u64_field(
            value,
            &[
                "size",
                "contextSize",
                "context_size",
                "contextWindow",
                "context_window",
            ],
        ),
    }
}

/// Extract token/context usage from an ACP `session/prompt` result object.
pub fn parse_prompt_usage(result: &Value) -> Option<ParsedUsage> {
    let mut combined = parse_usage_object(result);
    if let Some(usage_obj) = result
        .get("usage")
        .or_else(|| result.get("tokenUsage"))
        .or_else(|| result.get("token_usage"))
        .or_else(|| result.get("_meta").and_then(|m| m.get("usage")))
    {
        let parsed = parse_usage_object(usage_obj);
        combined.merge_from(&parsed);
    }
    if combined.is_empty() {
        None
    } else {
        Some(combined)
    }
}

#[derive(Debug, Clone)]
pub enum ParsedSessionUpdate {
    UserMessageDelta(String),
    TextDelta(String),
    ThoughtDelta(String),
    ToolCall {
        tool_call_id: Option<String>,
        tool_name: String,
        status: Option<String>,
        text: Option<String>,
        raw_input: Option<Value>,
        raw_output: Option<Value>,
        auto_review: Option<Value>,
    },
    ToolResult {
        tool_call_id: Option<String>,
        tool_name: String,
        status: Option<String>,
        text: Option<String>,
        raw_input: Option<Value>,
        raw_output: Option<Value>,
        auto_review: Option<Value>,
    },
    UsageUpdate(ParsedUsage),
    AvailableCommands(Vec<AcpSlashCommand>),
    Plan(Vec<AcpPlanEntry>),
    Status(String),
}

fn extract_text_from_content(value: &Value) -> Option<String> {
    if let Some(s) = value.as_str() {
        return Some(s.to_string());
    }
    if let Some(obj) = value.as_object() {
        if let Some(t) = obj.get("text").and_then(Value::as_str) {
            return Some(t.to_string());
        }
        if let Some(inner) = obj.get("content") {
            return extract_text_from_content(inner);
        }
    }
    if let Some(arr) = value.as_array() {
        let joined: String = arr
            .iter()
            .filter_map(extract_text_from_content)
            .collect::<Vec<_>>()
            .join("");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

fn truncate_hint_chars(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    let mut out = String::new();
    for (idx, ch) in trimmed.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn compact_path_hint(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        return Some(truncate_hint_chars(parts[0], 48));
    }
    let last = parts[parts.len() - 1];
    let prev = parts[parts.len() - 2];
    if matches!(
        last,
        "mod.rs" | "index.ts" | "index.tsx" | "index.js" | "lib.rs" | "main.rs" | "SKILL.md"
    ) {
        Some(truncate_hint_chars(&format!("{prev}/{last}"), 48))
    } else {
        Some(truncate_hint_chars(last, 48))
    }
}

/// Extract a concise, user-friendly target hint (summary, filename, query, or short command)
/// from ACP `rawInput` so live progress UI can render semantic activity without dumping logs.
pub fn extract_tool_target_hint(raw_input: Option<&Value>) -> Option<String> {
    let raw = raw_input?;
    let parsed_owned;
    let obj = match raw {
        Value::Object(map) => map,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') {
                parsed_owned = serde_json::from_str::<Value>(trimmed).ok()?;
                parsed_owned.as_object()?
            } else {
                return None;
            }
        }
        _ => return None,
    };

    for key in ["toolSummary", "tool_summary", "summary", "description"] {
        if let Some(s) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let first_line = s.lines().next().unwrap_or(s).trim();
            if !first_line.is_empty() {
                let safe = crate::security::redact_secrets(first_line).redacted_text;
                return Some(truncate_hint_chars(safe.trim(), 56));
            }
        }
    }

    for key in [
        "Path",
        "path",
        "file_path",
        "filePath",
        "TargetFile",
        "AbsolutePath",
        "file",
    ] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            if let Some(compact) = compact_path_hint(s) {
                return Some(compact);
            }
        }
    }

    for key in ["query", "Query", "pattern", "Pattern", "SearchPath"] {
        if let Some(s) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let first_line = s.lines().next().unwrap_or(s).trim();
            if !first_line.is_empty() {
                let safe = crate::security::redact_secrets(first_line).redacted_text;
                return Some(truncate_hint_chars(safe.trim(), 48));
            }
        }
    }

    for key in ["CommandLine", "command", "cmd"] {
        if let Some(s) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let first_line = s.lines().next().unwrap_or(s).trim();
            if !first_line.is_empty() {
                let safe = crate::security::redact_secrets(first_line).redacted_text;
                return Some(truncate_hint_chars(safe.trim(), 64));
            }
        }
    }

    None
}

fn parse_plan_entry_array(arr: &[Value]) -> Vec<AcpPlanEntry> {
    arr.iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let content = obj
                .get("content")
                .or_else(|| obj.get("title"))
                .or_else(|| obj.get("step"))
                .or_else(|| obj.get("description"))
                .or_else(|| obj.get("text"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let status = obj
                .get("status")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("pending")
                .to_string();
            let priority = obj
                .get("priority")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Some(AcpPlanEntry {
                content,
                status,
                priority,
            })
        })
        .collect()
}

/// Parse a plan/checklist array from either a direct JSON array or a JSON-encoded string array.
pub fn parse_plan_entries_from_value(value: &Value) -> Vec<AcpPlanEntry> {
    if let Some(arr) = value.as_array() {
        return parse_plan_entry_array(arr);
    }
    if let Some(s) = value.as_str() {
        let trimmed = s.trim();
        if trimmed.starts_with('[') {
            if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
                return parse_plan_entry_array(&arr);
            }
        }
    }
    Vec::new()
}

fn normalize_tool_identifier(tool_name: &str) -> String {
    let lower = tool_name.trim().to_ascii_lowercase();
    let stripped = lower
        .strip_prefix("default_api:")
        .or_else(|| lower.strip_prefix("functions."))
        .unwrap_or(&lower);
    stripped.to_string()
}

/// Bridge checklist tool calls (`update_steps`, `TodoWrite`, `update_plan`, `write_todos`)
/// into unified `AcpPlanEntry` lists so Keel's live checklist & focus bar stay in sync even when
/// an ACP engine emits checklist updates as tool calls rather than native `plan` notifications.
pub fn extract_plan_entries_from_tool_call(
    tool_name: &str,
    raw_input: Option<&Value>,
    raw_output: Option<&Value>,
) -> Option<Vec<AcpPlanEntry>> {
    let norm = normalize_tool_identifier(tool_name);
    let is_known_step_tool = matches!(
        norm.as_str(),
        "update_steps"
            | "update steps"
            | "updating steps"
            | "todo_write"
            | "todowrite"
            | "write_todos"
            | "update_plan"
            | "update plan"
    ) || norm.ends_with(":update_steps")
        || norm.ends_with("_update_steps")
        || norm.ends_with(":todo_write")
        || norm.ends_with(":update_plan");

    let parse_container = |container: &Value, require_status_field: bool| -> Option<Vec<AcpPlanEntry>> {
        let parsed_owned;
        let obj = match container {
            Value::Object(map) => map,
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('{') {
                    parsed_owned = serde_json::from_str::<Value>(trimmed).ok()?;
                    parsed_owned.as_object()?
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        for key in ["steps", "todos", "entries", "plan"] {
            if let Some(raw_list) = obj.get(key) {
                if require_status_field {
                    // Guard against unrelated tools that happen to have a `steps` field without statuses.
                    let arr_owned;
                    let arr = match raw_list {
                        Value::Array(a) => a,
                        Value::String(s) if s.trim().starts_with('[') => {
                            arr_owned = serde_json::from_str::<Vec<Value>>(s.trim()).ok()?;
                            &arr_owned
                        }
                        _ => continue,
                    };
                    let has_status = arr.iter().any(|item| {
                        item.as_object()
                            .and_then(|m| m.get("status"))
                            .and_then(Value::as_str)
                            .is_some()
                    });
                    if !has_status {
                        continue;
                    }
                }
                let entries = parse_plan_entries_from_value(raw_list);
                if !entries.is_empty() {
                    return Some(entries);
                }
            }
        }
        None
    };

    if let Some(input) = raw_input {
        if let Some(entries) = parse_container(input, !is_known_step_tool) {
            return Some(entries);
        }
    }
    if is_known_step_tool {
        if let Some(output) = raw_output {
            if let Some(entries) = parse_container(output, false) {
                return Some(entries);
            }
        }
    }
    None
}

/// Extract explicit live focus text from `update_focus` / `set_focus` tool calls.
pub fn extract_focus_from_tool_call(tool_name: &str, raw_input: Option<&Value>) -> Option<String> {
    let norm = normalize_tool_identifier(tool_name);
    let is_focus_tool = matches!(
        norm.as_str(),
        "update_focus" | "update focus" | "updating focus" | "set_focus"
    ) || norm.ends_with(":update_focus")
        || norm.ends_with("_update_focus");

    let raw = raw_input?;
    let parsed_owned;
    let obj = match raw {
        Value::Object(map) => map,
        Value::String(s) if s.trim().starts_with('{') => {
            parsed_owned = serde_json::from_str::<Value>(s.trim()).ok()?;
            parsed_owned.as_object()?
        }
        _ => return None,
    };

    if is_focus_tool {
        for key in ["focus", "status", "summary", "message", "text"] {
            if let Some(s) = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(truncate_hint_chars(s, 72));
            }
        }
    } else if norm.contains("focus") {
        if let Some(s) = obj
            .get("focus")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(truncate_hint_chars(s, 72));
        }
    }

    None
}

/// Returns `true` if `tool_name` refers to Keel's own MCP tool `ask_user_questions`,
/// which already persists & emits `qa:questions_created` directly inside `mcp_hub/tools.rs`.
pub(crate) fn is_keel_mcp_ask_user_questions_tool(tool_name: &str) -> bool {
    let norm = normalize_tool_identifier(tool_name);
    if norm.is_empty() {
        return false;
    }
    let leaf = norm
        .rsplit(|c| matches!(c, ':' | '/' | '.'))
        .next()
        .unwrap_or(&norm);
    let leaf = leaf.rsplit("__").next().unwrap_or(leaf).trim();
    let canonical: String = leaf
        .chars()
        .map(|c| if c == '-' || c == ' ' { '_' } else { c })
        .collect();
    let compact: String = canonical.chars().filter(|c| *c != '_').collect();

    canonical == "ask_user_questions"
        || canonical.ends_with("_ask_user_questions")
        || compact == "askuserquestions"
        || norm.contains("keel-orchestrator")
        || norm.contains("keel_orchestrator")
}

/// Returns `true` if `tool_name` is a native ACP/agent interactive question tool
/// (e.g. Antigravity `ask_question`, `default_api:ask_question`, Claude Code `AskUserQuestion`,
/// or `ask_questions`) while strictly excluding Keel's own `ask_user_questions` MCP tool.
pub(crate) fn is_native_ask_question_tool(tool_name: &str) -> bool {
    if is_keel_mcp_ask_user_questions_tool(tool_name) {
        return false;
    }
    let norm = normalize_tool_identifier(tool_name);
    if norm.is_empty() {
        return false;
    }
    let leaf = norm
        .rsplit(|c| matches!(c, ':' | '/' | '.'))
        .next()
        .unwrap_or(&norm);
    let leaf = leaf.rsplit("__").next().unwrap_or(leaf).trim();
    let canonical: String = leaf
        .chars()
        .map(|c| if c == '-' || c == ' ' { '_' } else { c })
        .collect();
    let compact: String = canonical.chars().filter(|c| *c != '_').collect();

    matches!(
        canonical.as_str(),
        "ask_question"
            | "ask_questions"
            | "ask_user_question"
            | "ask_user"
            | "asking_question"
            | "asking_questions"
    ) || matches!(
        compact.as_str(),
        "askquestion" | "askquestions" | "askuserquestion"
    ) || canonical.ends_with("_ask_question")
        || canonical.ends_with("_ask_questions")
        || canonical.ends_with("_ask_user_question")
}

fn parse_recommended_option_label(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    const PREFIXES: [&str; 6] = [
        "(recommended)",
        "[recommended]",
        "recommended:",
        "（推荐）",
        "(推荐)",
        "【推荐】",
    ];
    for prefix in PREFIXES {
        let len = prefix.len();
        if trimmed.len() >= len
            && trimmed.is_char_boundary(len)
            && trimmed[..len].eq_ignore_ascii_case(prefix)
        {
            let rest = trimmed[len..].trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, ':' | '：' | '-' | '—')
            });
            let clean = if rest.is_empty() { trimmed } else { rest };
            return (clean.to_string(), true);
        }
    }

    const SUFFIXES: [&str; 5] = [
        "(recommended)",
        "[recommended]",
        "（推荐）",
        "(推荐)",
        "【推荐】",
    ];
    for suffix in SUFFIXES {
        let len = suffix.len();
        if trimmed.len() >= len {
            let split_idx = trimmed.len() - len;
            if trimmed.is_char_boundary(split_idx)
                && trimmed[split_idx..].eq_ignore_ascii_case(suffix)
            {
                let rest = trimmed[..split_idx].trim();
                let clean = if rest.is_empty() { trimmed } else { rest };
                return (clean.to_string(), true);
            }
        }
    }

    (trimmed.to_string(), false)
}

fn parse_question_options(
    value: &Value,
) -> Vec<crate::commands::plan_qa::StructuredQuestionOption> {
    use crate::commands::plan_qa::StructuredQuestionOption;

    let owned_arr: Vec<Value>;
    let arr: &[Value] = match value {
        Value::Array(a) => a,
        Value::String(s) if s.trim().starts_with('[') => {
            let Ok(parsed) = serde_json::from_str::<Vec<Value>>(s.trim()) else {
                return Vec::new();
            };
            owned_arr = parsed;
            &owned_arr
        }
        _ => return Vec::new(),
    };

    let mut out = Vec::with_capacity(arr.len());
    let mut used_ids = std::collections::HashSet::new();

    for opt_val in arr {
        if let Some(raw_label) = opt_val.as_str() {
            let trimmed = raw_label.trim();
            if trimmed.is_empty() {
                continue;
            }
            let (label, recommended) = parse_recommended_option_label(trimmed);
            let mut id = format!("opt-{}", out.len() + 1);
            while !used_ids.insert(id.clone()) {
                id = format!("opt-{}", used_ids.len() + 1);
            }
            out.push(StructuredQuestionOption {
                id,
                label,
                description: None,
                recommended,
            });
        } else if let Some(obj) = opt_val.as_object() {
            let Some(raw_label) = obj
                .get("label")
                .or_else(|| obj.get("title"))
                .or_else(|| obj.get("name"))
                .or_else(|| obj.get("text"))
                .or_else(|| obj.get("value"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let (label, marker_recommended) = parse_recommended_option_label(raw_label);
            let explicit_recommended = obj
                .get("recommended")
                .or_else(|| obj.get("isRecommended"))
                .or_else(|| obj.get("is_recommended"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let description = obj
                .get("description")
                .or_else(|| obj.get("hint"))
                .or_else(|| obj.get("detail"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("opt-{}", out.len() + 1));
            if !used_ids.insert(id.clone()) {
                id = format!("opt-{}", out.len() + 1);
                while !used_ids.insert(id.clone()) {
                    id = format!("opt-{}", used_ids.len() + 1);
                }
            }
            out.push(StructuredQuestionOption {
                id,
                label,
                description,
                recommended: explicit_recommended || marker_recommended,
            });
        }
    }

    out
}

/// Extract structured clarification questions from native ACP interactive question tool calls
/// (such as Antigravity's `ask_question` / `default_api:ask_question` where `rawInput.questions`
/// may be either a JSON-encoded string or a direct JSON array, or Claude Code's `AskUserQuestion`).
///
/// Explicitly ignores Keel's own MCP tool `ask_user_questions` to prevent duplicate cards.
pub fn extract_questions_from_tool_call(
    tool_name: &str,
    raw_input: Option<&Value>,
) -> Option<(String, Vec<crate::commands::plan_qa::StructuredQuestionItem>)> {
    use crate::commands::plan_qa::StructuredQuestionItem;

    if !is_native_ask_question_tool(tool_name) {
        return None;
    }

    let raw = raw_input?;
    let parsed_raw_owned: Value;
    let effective_raw: &Value = match raw {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                parsed_raw_owned = serde_json::from_str::<Value>(trimmed).ok()?;
                &parsed_raw_owned
            } else {
                return None;
            }
        }
        other => other,
    };

    let mut top_title: Option<String> = None;
    let parsed_questions_owned: Vec<Value>;
    let raw_questions: &[Value] = match effective_raw {
        Value::Array(arr) => arr,
        Value::Object(obj) => {
            top_title = obj
                .get("title")
                .or_else(|| obj.get("heading"))
                .or_else(|| obj.get("header"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if let Some(q_val) = obj.get("questions") {
                match q_val {
                    Value::Array(arr) => arr,
                    Value::String(s) if s.trim().starts_with('[') => {
                        parsed_questions_owned = serde_json::from_str::<Vec<Value>>(s.trim()).ok()?;
                        &parsed_questions_owned
                    }
                    _ => return None,
                }
            } else if obj.get("question").is_some() || obj.get("prompt").is_some() {
                parsed_questions_owned = vec![Value::Object(obj.clone())];
                &parsed_questions_owned
            } else {
                return None;
            }
        }
        _ => return None,
    };

    let mut items: Vec<StructuredQuestionItem> = Vec::with_capacity(raw_questions.len());
    let mut used_q_ids = std::collections::HashSet::new();
    let mut single_item_header: Option<String> = None;

    for q_val in raw_questions {
        let Some(obj) = q_val.as_object() else {
            continue;
        };
        let Some(question_text) = obj
            .get("question")
            .or_else(|| obj.get("prompt"))
            .or_else(|| obj.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };

        if items.is_empty() {
            single_item_header = obj
                .get("header")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }

        let description = obj
            .get("description")
            .or_else(|| obj.get("hint"))
            .or_else(|| obj.get("context"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let multi_select = obj
            .get("is_multi_select")
            .or_else(|| obj.get("isMultiSelect"))
            .or_else(|| obj.get("multiSelect"))
            .or_else(|| obj.get("multi_select"))
            .or_else(|| obj.get("multiple"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let allow_free_text = obj
            .get("allow_free_text")
            .or_else(|| obj.get("allowFreeText"))
            .or_else(|| obj.get("allowOther"))
            .or_else(|| obj.get("allow_other"))
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let required = obj
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let options = obj
            .get("options")
            .or_else(|| obj.get("choices"))
            .map(parse_question_options)
            .unwrap_or_default();

        let mut id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("q-{}", items.len() + 1));
        if !used_q_ids.insert(id.clone()) {
            id = format!("q-{}", items.len() + 1);
            while !used_q_ids.insert(id.clone()) {
                id = format!("q-{}", used_q_ids.len() + 1);
            }
        }

        items.push(StructuredQuestionItem {
            id,
            question: question_text,
            description,
            multi_select,
            allow_free_text,
            required,
            options,
        });
    }

    if items.is_empty() {
        return None;
    }

    let title = top_title
        .or_else(|| if items.len() == 1 { single_item_header } else { None })
        .unwrap_or_else(|| "需要你的选择".to_string());

    Some((title, items))
}

/// Optional helper to extract `contextMarkdown` / `context_markdown` from `rawInput` if present.
pub(crate) fn extract_question_context_markdown(raw_input: Option<&Value>) -> Option<String> {
    let raw = raw_input?;
    let parsed_owned: Value;
    let obj = match raw {
        Value::Object(map) => map,
        Value::String(s) if s.trim().starts_with('{') => {
            parsed_owned = serde_json::from_str::<Value>(s.trim()).ok()?;
            parsed_owned.as_object()?
        }
        _ => return None,
    };
    obj.get("contextMarkdown")
        .or_else(|| obj.get("context_markdown"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Normalize real ACP `session/update` notifications across heterogeneous engines (`agy`, `opencode`, `codex-acp`, etc.).
pub fn parse_session_update(params: &Value) -> Option<ParsedSessionUpdate> {
    let update = params.get("update").unwrap_or(params);
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("type"))
        .or_else(|| update.get("kind"))
        .and_then(Value::as_str)?;

    match kind {
        "user_message_chunk" => {
            let text = update
                .get("content")
                .and_then(extract_text_from_content)
                .or_else(|| update.get("text").and_then(Value::as_str).map(str::to_string))?;
            Some(ParsedSessionUpdate::UserMessageDelta(text))
        }
        "agent_message_chunk" | "message_chunk" | "text_delta" => {
            let text = update
                .get("content")
                .and_then(extract_text_from_content)
                .or_else(|| update.get("text").and_then(Value::as_str).map(str::to_string))?;
            Some(ParsedSessionUpdate::TextDelta(text))
        }
        "agent_thought_chunk" | "thought_chunk" | "thought_delta" => {
            let text = update
                .get("content")
                .and_then(extract_text_from_content)
                .or_else(|| update.get("text").and_then(Value::as_str).map(str::to_string))?;
            Some(ParsedSessionUpdate::ThoughtDelta(text))
        }
        "tool_call" => {
            let tool_call_id = update
                .get("toolCallId")
                .or_else(|| update.get("tool_call_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let tool_name = update
                .get("title")
                .or_else(|| update.get("toolName"))
                .or_else(|| update.get("name"))
                .or_else(|| update.get("kind"))
                .or_else(|| update.get("toolCallId"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| Some("running".to_string()));
            let raw_input = update
                .get("rawInput")
                .or_else(|| update.get("raw_input"))
                .cloned();
            let text = update
                .get("content")
                .and_then(extract_text_from_content)
                .or_else(|| extract_tool_target_hint(raw_input.as_ref()));
            let raw_output = update
                .get("rawOutput")
                .or_else(|| update.get("raw_output"))
                .cloned();
            let auto_review = update
                .get("_meta")
                .and_then(|m| m.get("antigravity"))
                .and_then(|a| a.get("autoReview").or_else(|| a.get("auto_review")))
                .cloned();
            Some(ParsedSessionUpdate::ToolCall {
                tool_call_id,
                tool_name,
                status,
                text,
                raw_input,
                raw_output,
                auto_review,
            })
        }
        "tool_call_update" | "tool_result" => {
            let tool_call_id = update
                .get("toolCallId")
                .or_else(|| update.get("tool_call_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let tool_name = update
                .get("title")
                .or_else(|| update.get("toolName"))
                .or_else(|| update.get("name"))
                .or_else(|| update.get("toolCallId"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_string);
            let raw_input = update
                .get("rawInput")
                .or_else(|| update.get("raw_input"))
                .cloned();
            let raw_output = update
                .get("rawOutput")
                .or_else(|| update.get("raw_output"))
                .cloned();
            let auto_review = update
                .get("_meta")
                .and_then(|m| m.get("antigravity"))
                .and_then(|a| a.get("autoReview").or_else(|| a.get("auto_review")))
                .cloned();
            let status_lower = status
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase());
            let is_done = matches!(
                status_lower.as_deref(),
                Some("completed")
                    | Some("done")
                    | Some("succeeded")
                    | Some("success")
                    | Some("finished")
                    | Some("failed")
                    | Some("error")
                    | Some("cancelled")
                    | Some("canceled")
                    | Some("rejected")
                    | Some("denied")
                    | Some("aborted")
                    | Some("interrupted")
                    | Some("timed_out")
                    | Some("timeout")
            ) || kind == "tool_result";
            let text = update
                .get("content")
                .and_then(extract_text_from_content)
                .or_else(|| {
                    update
                        .get("rawOutput")
                        .and_then(|v| v.as_str().map(str::to_string))
                })
                .or_else(|| {
                    if is_done {
                        None
                    } else {
                        extract_tool_target_hint(raw_input.as_ref())
                    }
                });
            if is_done {
                Some(ParsedSessionUpdate::ToolResult {
                    tool_call_id,
                    tool_name,
                    status,
                    text,
                    raw_input,
                    raw_output,
                    auto_review,
                })
            } else {
                Some(ParsedSessionUpdate::ToolCall {
                    tool_call_id,
                    tool_name,
                    status,
                    text,
                    raw_input,
                    raw_output,
                    auto_review,
                })
            }
        }
        "plan" => {
            let entries: Vec<AcpPlanEntry> = update
                .get("entries")
                .or_else(|| update.get("steps"))
                .or_else(|| update.get("todos"))
                .map(parse_plan_entries_from_value)
                .unwrap_or_default();
            Some(ParsedSessionUpdate::Plan(entries))
        }
        "focus" | "focus_update" => {
            let focus = update
                .get("focus")
                .or_else(|| update.get("text"))
                .or_else(|| update.get("content"))
                .and_then(extract_text_from_content)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())?;
            Some(ParsedSessionUpdate::Status(format!(
                "focus:{}",
                truncate_hint_chars(&focus, 72)
            )))
        }
        "current_mode_update" => {
            let mode = update
                .get("currentModeId")
                .or_else(|| update.get("current_mode_id"))
                .and_then(Value::as_str)
                .unwrap_or("default");
            Some(ParsedSessionUpdate::Status(format!("mode:{mode}")))
        }
        "config_option_update" => Some(ParsedSessionUpdate::Status("config_updated".to_string())),
        "usage_update" => {
            let mut parsed = parse_usage_object(update);
            if let Some(nested) = update.get("usage") {
                parsed.merge_from(&parse_usage_object(nested));
            }
            if parsed.is_empty() {
                None
            } else {
                Some(ParsedSessionUpdate::UsageUpdate(parsed))
            }
        }
        "available_commands_update" => {
            let arr = update
                .get("availableCommands")
                .or_else(|| update.get("available_commands"))
                .or_else(|| update.get("commands"))
                .and_then(Value::as_array)?;
            let commands: Vec<AcpSlashCommand> = arr
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    let name = obj
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?
                        .trim_start_matches('/')
                        .to_string();
                    let description = obj
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    let input_hint = obj
                        .get("inputHint")
                        .or_else(|| obj.get("input_hint"))
                        .and_then(Value::as_str)
                        .or_else(|| {
                            obj.get("input")
                                .and_then(|inp| inp.get("hint"))
                                .and_then(Value::as_str)
                        })
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    Some(AcpSlashCommand {
                        name,
                        description,
                        input_hint,
                    })
                })
                .collect();
            Some(ParsedSessionUpdate::AvailableCommands(commands))
        }
        other => Some(ParsedSessionUpdate::Status(other.to_string())),
    }
}

#[derive(Debug, Clone)]
pub struct ParsedPermissionRequest {
    pub title: String,
    pub description: String,
    pub tool_name: String,
    pub command_text: String,
    pub tool_kind: Option<String>,
    pub is_destructive: bool,
    pub auto_review: Option<Value>,
    pub options: Vec<AcpPermissionOption>,
}

pub fn parse_permission_request(params: &Value) -> ParsedPermissionRequest {
    let tool_call = params.get("toolCall");

    let title = tool_call
        .and_then(|t| t.get("title"))
        .or_else(|| params.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("Agent Permission Request")
        .to_string();

    let tool_kind = tool_call
        .and_then(|t| t.get("kind"))
        .or_else(|| params.get("kind"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let tool_name = tool_call
        .and_then(|t| {
            t.get("toolName")
                .or_else(|| t.get("tool_name"))
                .or_else(|| t.get("name"))
        })
        .or_else(|| params.get("toolName").or_else(|| params.get("tool_name")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| tool_kind.clone())
        .unwrap_or_else(|| title.clone());

    let raw_input_val = tool_call.and_then(|t| t.get("rawInput").or_else(|| t.get("raw_input")));

    let raw_input_text = raw_input_val
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();

    let command_text = raw_input_val
        .and_then(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Object(map) => [
                "command",
                "cmd",
                "commandLine",
                "CommandLine",
                "path",
                "file_path",
                "filePath",
                "target_file",
                "url",
                "uri",
            ]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| Some(v.to_string())),
            _ => None,
        })
        .or_else(|| {
            params
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| title.clone());

    let description = params
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            if !raw_input_text.is_empty() {
                raw_input_text.clone()
            } else if let Some(kind) = &tool_kind {
                format!("Operation kind: {kind}")
            } else {
                title.clone()
            }
        });

    let mut options: Vec<AcpPermissionOption> = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let id = opt
                        .get("optionId")
                        .or_else(|| opt.get("id"))
                        .and_then(Value::as_str)?
                        .to_string();
                    let label = opt
                        .get("name")
                        .or_else(|| opt.get("label"))
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let kind = opt.get("kind").and_then(Value::as_str).map(str::to_string);
                    Some(AcpPermissionOption { id, label, kind })
                })
                .collect()
        })
        .unwrap_or_default();

    if options.is_empty() {
        options = vec![
            AcpPermissionOption {
                id: "allow_once".to_string(),
                label: "Allow once".to_string(),
                kind: Some("allow_once".to_string()),
            },
            AcpPermissionOption {
                id: "reject_once".to_string(),
                label: "Reject".to_string(),
                kind: Some("reject_once".to_string()),
            },
        ];
    }

    let is_destructive = is_destructive_operation(tool_kind.as_deref(), &title, &description);
    let auto_review = params
        .get("_meta")
        .or_else(|| tool_call.and_then(|t| t.get("_meta")))
        .and_then(|m| m.get("antigravity"))
        .and_then(|a| a.get("autoReview").or_else(|| a.get("auto_review")))
        .cloned();

    ParsedPermissionRequest {
        title,
        description,
        tool_name,
        command_text,
        tool_kind,
        is_destructive,
        auto_review,
        options,
    }
}

/// Classify whether a permission request represents a destructive / externally risky action.
pub fn is_destructive_operation(tool_kind: Option<&str>, title: &str, detail: &str) -> bool {
    if matches!(
        tool_kind.map(str::to_lowercase).as_deref(),
        Some("delete") | Some("destructive")
    ) {
        return true;
    }

    let combined = format!("{} {}", title.to_lowercase(), detail.to_lowercase());
    let risky_patterns = [
        "rm -rf",
        "rm -r ",
        "delete",
        "drop table",
        "drop database",
        "truncate ",
        "git push --force",
        "git push -f",
        "git reset --hard",
        "git clean -fd",
        "sudo ",
        "chmod 777",
        "mkfs",
        "dd if=",
        "deploy",
        "publish",
    ];
    risky_patterns.iter().any(|pat| combined.contains(pat))
}

/// Select the preferred allow option id when auto-approving non-destructive operations.
pub fn pick_auto_allow_option(options: &[AcpPermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| matches!(o.kind.as_deref(), Some("allow_once") | Some("allow_always")))
        .or_else(|| {
            options.iter().find(|o| {
                let lower = o.id.to_lowercase();
                lower.contains("allow") || lower.contains("approve")
            })
        })
        .map(|o| o.id.clone())
}

/// Select the preferred reject option id when a persistent deny rule blocks an operation.
pub fn pick_auto_reject_option(options: &[AcpPermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| matches!(o.kind.as_deref(), Some("reject_once") | Some("reject_always")))
        .or_else(|| {
            options.iter().find(|o| {
                let lower = o.id.to_lowercase();
                lower.contains("reject") || lower.contains("deny") || lower.contains("cancel")
            })
        })
        .map(|o| o.id.clone())
}

pub fn build_permission_response(option_id: &str) -> Value {
    let lower = option_id.trim().to_lowercase();
    if lower == "cancelled" || lower == "cancel" {
        json!({
            "outcome": {
                "outcome": "cancelled"
            }
        })
    } else {
        json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id
            }
        })
    }
}

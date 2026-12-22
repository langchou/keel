use crate::remote::event_bus::SeqEvent;
use crate::types::DeviceScope;
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const KEEL_SYNC_ALPN: &[u8] = b"keel/sync/1";
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const PAIRING_URI_PREFIX: &str = "keel://pair?v=1&t=";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingTicket {
    pub v: u8,
    pub host_name: String,
    pub endpoint_addr: iroh::EndpointAddr,
    pub token: String,
    pub expires_at: String,
    pub default_scopes: Vec<DeviceScope>,
}

impl PairingTicket {
    pub fn to_uri(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        Ok(format!("{PAIRING_URI_PREFIX}{encoded}"))
    }

    pub fn from_uri(uri: &str) -> Result<Self> {
        let trimmed = uri.trim();
        let encoded = trimmed
            .strip_prefix(PAIRING_URI_PREFIX)
            .ok_or_else(|| anyhow!("无效的 Keel 配对链接（应以 `{PAIRING_URI_PREFIX}` 开头）"))?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| anyhow!("配对票据 Base64 解码失败：{e}"))?;
        let ticket: Self =
            serde_json::from_slice(&bytes).map_err(|e| anyhow!("配对票据 JSON 解析失败：{e}"))?;
        if ticket.v != 1 {
            bail!("不支持的配对票据版本 v{}", ticket.v);
        }
        Ok(ticket)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    Pair {
        token: String,
        device_name: String,
        platform: String,
        #[serde(default)]
        requested_scopes: Vec<DeviceScope>,
    },
    Rpc {
        id: String,
        method: String,
        #[serde(default)]
        params: Value,
    },
    SubscribeEvents {
        since_seq: u64,
    },
    Ping {
        nonce: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    PairResult {
        ok: bool,
        host_id: Option<String>,
        host_name: Option<String>,
        granted_scopes: Vec<DeviceScope>,
        latest_seq: u64,
        error: Option<String>,
    },
    RpcResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event(SeqEvent),
    ReplayGap {
        oldest_available_seq: u64,
        latest_seq: u64,
    },
    Pong {
        nonce: u64,
        latest_seq: u64,
    },
    Error {
        code: String,
        message: String,
    },
}

pub async fn write_frame<W, T>(writer: &mut W, frame: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(frame)?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!("frame exceeds max size ({} > {})", payload.len(), MAX_FRAME_BYTES);
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    writer.write_all(&len_bytes).await?;
    writer.write_all(&payload).await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        bail!("invalid frame length: {len}");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    let val = serde_json::from_slice(&buf)?;
    Ok(Some(val))
}

/// Strictly narrow requested scopes against host-allowed scopes (never escalate privileges).
/// If `requested` is empty, returns `allowed` (excluding reserved remote desktop scopes).
pub fn narrow_scopes(requested: &[DeviceScope], allowed: &[DeviceScope]) -> Vec<DeviceScope> {
    let base: Vec<DeviceScope> = allowed
        .iter()
        .copied()
        .filter(|s| !matches!(s, DeviceScope::DesktopView | DeviceScope::DesktopControl))
        .collect();
    if requested.is_empty() {
        return base;
    }
    let mut out = Vec::new();
    for s in requested {
        if base.contains(s) && !out.contains(s) {
            out.push(*s);
        }
    }
    if out.is_empty() && base.contains(&DeviceScope::Read) {
        out.push(DeviceScope::Read);
    }
    out
}

pub fn required_scope_for_method(method: &str) -> DeviceScope {
    match method {
        // Read-only queries
        "ping"
        | "host_info"
        | "bootstrap_state"
        | "get_settings"
        | "list_repos"
        | "list_threads"
        | "list_global_agents"
        | "query_memories"
        | "list_extensions"
        | "worktree_list"
        | "git_diff_summary"
        | "pty_snapshot"
        | "pty_list"
        | "inspect_local_paths"
        | "read_image_preview"
        | "read_local_file"
        | "probe_engines"
        | "get_acp_config_options"
        | "list_acp_sessions"
        | "get_thread_queue_snapshot"
        | "get_mcp_hub_info"
        | "list_child_threads"
        | "get_runtime_diagnostics" => DeviceScope::Read,

        // Approval / decision gates
        "resolve_decision"
        | "respond_acp_permission"
        | "reply_delegated_question" => DeviceScope::Approve,

        // Interactive chat, steering, orchestration & Swarm execution
        "create_thread"
        | "save_thread"
        | "append_stream_item"
        | "publish_artifact"
        | "save_pasted_image"
        | "set_acp_config_option"
        | "start_acp_session"
        | "send_acp_prompt"
        | "enqueue_thread_prompt"
        | "send_queued_message_now"
        | "send_all_queued_messages"
        | "resume_thread_queue"
        | "clear_thread_queue"
        | "update_queued_message"
        | "manage_queued_edit_lease"
        | "move_queued_message"
        | "delete_queued_message"
        | "cancel_acp_session"
        | "cancel_acp_thread"
        | "close_acp_session"
        | "start_swarm_run"
        | "dispatch_swarm_worker"
        | "post_swarm_board_message"
        | "steer_swarm_worker"
        | "delegate_child_task"
        | "send_child_thread_message"
        | "cancel_delegated_child"
        | "handoff_thread" => DeviceScope::Chat,

        // Terminal / PTY access
        "pty_spawn" | "pty_write" | "pty_resize" | "pty_kill" => DeviceScope::Terminal,

        // Admin / device trust management
        "list_paired_devices"
        | "revoke_paired_device"
        | "delete_paired_device"
        | "list_remote_hosts"
        | "delete_remote_host"
        | "clear_runtime_logs" => DeviceScope::Admin,

        // Workspace / config / agent / memory mutations
        _ => DeviceScope::Write,
    }
}

/// Constant-time string comparison for one-time pairing tokens.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

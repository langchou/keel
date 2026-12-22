use crate::cert::CertBundle;
use crate::error::MeshError;
use crate::identity::NodeId;
use crate::scope::MeshScope;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;

pub const PRI_INPUT_CONTROL: i32 = 100;
pub const PRI_RPC_URGENT: i32 = 80;
pub const PRI_RPC_NORMAL: i32 = 50;
pub const PRI_EXEC_STREAM: i32 = 10;

pub const DEFAULT_RPC_DEADLINE_MS: u32 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecOutputChannel {
    Stdout,
    Stderr,
    AcpDelta,
    PtyRaw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcWireError {
    pub code: String,
    pub message: String,
}

/// `keel/rpc/1` wire frames (`0x0201..0x0205`, Spec §5.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcFrame {
    Request {
        request_id: [u8; 16],
        #[serde(default)]
        idempotency_key: Option<String>,
        method: String,
        params: serde_json::Value,
        #[serde(default)]
        expect_stream: bool,
        #[serde(default)]
        fencing_token: Option<(u64, NodeId)>,
        #[serde(default = "default_deadline_ms")]
        deadline_ms: u32,
    },
    StreamChunk {
        request_id: [u8; 16],
        seq: u64,
        channel: ExecOutputChannel,
        data: Vec<u8>,
    },
    StreamCredit {
        request_id: [u8; 16],
        grant_bytes: u32,
    },
    Response {
        request_id: [u8; 16],
        ok: bool,
        #[serde(default)]
        result: Option<serde_json::Value>,
        #[serde(default)]
        error: Option<RpcWireError>,
    },
    Cancel {
        request_id: [u8; 16],
        reason: String,
    },
}

fn default_deadline_ms() -> u32 {
    DEFAULT_RPC_DEADLINE_MS
}

/// `0x0220`: High-priority remote desktop input envelope bound to active `grant_id` and `keel/media/1` session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputControlEnvelope {
    pub grant_id: [u8; 16],
    pub session_id: u8,
    pub input_seq: u32,
    pub client_mono_us: u32,
    pub event: InputControlEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputControlEvent {
    PointerMoveAbs {
        display_id: u32,
        x_norm: u16,
        y_norm: u16,
    },
    PointerMoveRel {
        dx: i16,
        dy: i16,
    },
    MouseButton {
        button: u8,
        pressed: bool,
    },
    Wheel {
        dx: i16,
        dy: i16,
        precise_pixels: bool,
    },
    Key {
        usb_hid_usage: u16,
        pressed: bool,
        modifiers: u8,
    },
    ImeCommitText {
        utf8_text: String,
    },
    ClipboardSync {
        mime: String,
        payload: Vec<u8>,
    },
    ReleaseAllKeys,
}

/// Infers the minimum required `MeshScope` for an RPC method name.
pub fn required_scope_for_method(method: &str) -> MeshScope {
    if method.starts_with("pty_")
        || method.starts_with("worktree_")
        || method.starts_with("exec_")
        || method == "mesh_exec_borrowed"
        || method == "update_settings"
        || method == "add_repo"
        || method == "remove_repo"
    {
        MeshScope::Exec
    } else if method == "resolve_decision"
        || method == "respond_acp_permission"
        || method == "bot_acp_respond_permission"
        || method == "reply_delegated_question"
    {
        MeshScope::Approve
    } else if method.starts_with("mesh_admin_") || method == "revoke_node" {
        MeshScope::MeshAdmin
    } else if method.starts_with("desktop_control_") {
        MeshScope::DesktopControl
    } else if method.starts_with("create_")
        || method.starts_with("save_")
        || method.starts_with("delete_")
        || method.starts_with("append_")
        || method.starts_with("send_")
        || method.starts_with("start_")
        || method.starts_with("delegate_")
        || method.starts_with("upsert_")
        || matches!(
            method,
            "bot_upsert"
                | "bot_delete"
                | "bot_trigger"
                | "bot_acp_prompt"
                | "bot_acp_cancel"
                | "bot_acp_close"
        )
    {
        MeshScope::Interact
    } else {
        MeshScope::Read
    }
}

pub type BoxRpcFuture<'a> = Pin<Box<dyn Future<Output = Result<serde_json::Value, MeshError>> + Send + 'a>>;

/// Server-side incremental stream sink for `keel/rpc/1` requests with `expect_stream: true`.
#[derive(Debug, Clone, Default)]
pub struct RpcStreamSender {
    tx: Option<tokio::sync::mpsc::Sender<(ExecOutputChannel, Vec<u8>)>>,
}

impl RpcStreamSender {
    pub fn noop() -> Self {
        Self { tx: None }
    }

    pub fn new(tx: tokio::sync::mpsc::Sender<(ExecOutputChannel, Vec<u8>)>) -> Self {
        Self { tx: Some(tx) }
    }

    pub fn is_streaming(&self) -> bool {
        self.tx.is_some()
    }

    pub async fn send_bytes(&self, channel: ExecOutputChannel, data: Vec<u8>) -> Result<(), MeshError> {
        let Some(ref tx) = self.tx else {
            return Ok(());
        };
        tx.send((channel, data))
            .await
            .map_err(|_| MeshError::Transport("rpc stream receiver closed".to_string()))
    }

    pub async fn send_json(
        &self,
        channel: ExecOutputChannel,
        value: &serde_json::Value,
    ) -> Result<(), MeshError> {
        if self.tx.is_none() {
            return Ok(());
        }
        let bytes = serde_json::to_vec(value)
            .map_err(|e| MeshError::Serialization(format!("json encode rpc stream chunk: {e}")))?;
        self.send_bytes(channel, bytes).await
    }

    pub fn try_send_json(&self, channel: ExecOutputChannel, value: &serde_json::Value) {
        let Some(ref tx) = self.tx else {
            return;
        };
        if let Ok(bytes) = serde_json::to_vec(value) {
            let _ = tx.try_send((channel, bytes));
        }
    }
}

/// Application-layer RPC dispatcher pluggable into `MeshNode`.
pub trait RpcHandler: Send + Sync + std::fmt::Debug + 'static {
    fn handle_request<'a>(
        &'a self,
        caller: &'a CertBundle,
        method: &'a str,
        params: serde_json::Value,
    ) -> BoxRpcFuture<'a>;

    /// Optional streaming handler invoked when a `keel/rpc/1` request sets `expect_stream: true`.
    /// Defaults to delegating to `handle_request` without emitting stream chunks.
    fn handle_stream_request<'a>(
        &'a self,
        caller: &'a CertBundle,
        method: &'a str,
        params: serde_json::Value,
        _stream: RpcStreamSender,
    ) -> BoxRpcFuture<'a> {
        self.handle_request(caller, method, params)
    }
}

/// Default built-in handler supporting `ping`, `host_info`, and `echo`.
#[derive(Debug, Default)]
pub struct DefaultRpcHandler;

impl RpcHandler for DefaultRpcHandler {
    fn handle_request<'a>(
        &'a self,
        caller: &'a CertBundle,
        method: &'a str,
        params: serde_json::Value,
    ) -> BoxRpcFuture<'a> {
        let caller_id = caller.node_id().to_hex();
        let caller_name = caller.display_name().to_string();
        Box::pin(async move {
            match method {
                "ping" => Ok(serde_json::json!({
                    "pong": true,
                    "callerNodeId": caller_id,
                    "callerName": caller_name,
                    "timestampMs": chrono::Utc::now().timestamp_millis(),
                })),
                "echo" => Ok(serde_json::json!({
                    "echo": params,
                    "callerNodeId": caller_id,
                })),
                other => Err(MeshError::ProtocolViolation(format!(
                    "unhandled RPC method '{other}'"
                ))),
            }
        })
    }
}

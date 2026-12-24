use crate::types::AcpPermissionRequestEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Control Plane v1 protocol version advertised in `/api/v1/healthz` and WS `hello`.
pub const CONTROL_PLANE_PROTOCOL_VERSION: u32 = 1;

/// Unified Control Plane RPC request envelope.
/// Field names match `src/lib/transport/daemonHttpWsTransport.ts` and Spec Section 5 Phase 1.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcRequestEnvelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(
        default,
        alias = "idempotency_key",
        skip_serializing_if = "Option::is_none"
    )]
    pub idempotency_key: Option<String>,
}

/// Unified Control Plane RPC response envelope.
/// Serialized keys strictly stay within `{"id", "ok", "result", "error", "code"}`,
/// matching `RPC_ENVELOPE_KEYS` in `src/lib/transport/daemonHttpWsTransport.ts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcResponseEnvelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl RpcResponseEnvelope {
    pub fn ok(id: Option<String>, result: Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
            code: None,
        }
    }

    pub fn err(id: Option<String>, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(message.into()),
            code: Some(code.into()),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Client-to-server WebSocket JSON frame (`/api/v1/ws`).
/// Aligned byte-for-byte with `src/lib/transport/daemonHttpWsTransport.ts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WsClientFrame {
    #[serde(rename = "ping")]
    Ping {
        #[serde(default)]
        ts: Option<u64>,
        #[serde(default)]
        reason: Option<String>,
    },
    #[serde(rename = "sub")]
    Sub {
        #[serde(default, rename = "sinceSeq", alias = "since_seq")]
        since_seq: Option<u64>,
        #[serde(default)]
        topics: Option<Vec<String>>,
    },
    #[serde(rename = "pty.watch")]
    PtyWatch {
        #[serde(rename = "sessionKey", alias = "session_key")]
        session_key: String,
        #[serde(default = "default_true")]
        watch: bool,
    },
    #[serde(rename = "cmd")]
    Cmd {
        #[serde(default)]
        id: Option<String>,
        method: String,
        #[serde(default)]
        params: Value,
        #[serde(default, rename = "idempotencyKey", alias = "idempotency_key")]
        idempotency_key: Option<String>,
    },
}

/// Server-to-client WebSocket JSON frame (`/api/v1/ws`).
/// Aligned byte-for-byte with `WsServerFrame` in `src/lib/transport/daemonHttpWsTransport.ts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WsServerFrame {
    #[serde(rename = "hello", rename_all = "camelCase")]
    Hello {
        protocol_version: u32,
        latest_seq: u64,
        #[serde(default)]
        pending_approvals: Vec<AcpPermissionRequestEvent>,
    },
    #[serde(rename = "pong", rename_all = "camelCase")]
    Pong {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ts: Option<u64>,
        latest_seq: u64,
    },
    #[serde(rename = "event", rename_all = "camelCase")]
    Event {
        seq: u64,
        event: String,
        payload: Value,
    },
    #[serde(rename = "replay_gap", rename_all = "camelCase")]
    ReplayGap {
        expected_seq: u64,
        oldest_available_seq: u64,
        latest_seq: u64,
        reason: String,
    },
    #[serde(rename = "pty_output", rename_all = "camelCase")]
    PtyOutput { session_key: String, data: String },
    #[serde(rename = "pty_exit", rename_all = "camelCase")]
    PtyExit {
        session_key: String,
        exit_code: Option<i32>,
    },
    #[serde(rename = "pty_lagged", rename_all = "camelCase")]
    PtyLagged {
        session_key: String,
        dropped_bytes: u64,
        dropped_frames: u64,
    },
    #[serde(rename = "res", rename_all = "camelCase")]
    Res {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    #[serde(rename = "error", rename_all = "camelCase")]
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        message: String,
    },
}

impl WsServerFrame {
    pub fn from_rpc_response(resp: RpcResponseEnvelope) -> Self {
        Self::Res {
            id: resp.id,
            ok: resp.ok,
            result: resp.result,
            error: resp.error,
            code: resp.code,
        }
    }
}

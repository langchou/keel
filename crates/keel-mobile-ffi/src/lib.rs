pub mod protocol;

use crate::protocol::{
    read_frame, write_frame, ClientFrame, PairingTicket, ServerFrame, KEEL_SYNC_ALPN,
};
use base64::Engine as _;
use iroh::endpoint::{presets, Connection, RelayMode};
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayUrl, SecretKey};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum KeelMobileError {
    #[error("配对票据无效：{message}")]
    InvalidTicket { message: String },
    #[error("连接宿主机失败：{message}")]
    ConnectionFailed { message: String },
    #[error("配对被拒绝：{message}")]
    PairingRejected { message: String },
    #[error("远端 RPC 执行失败：{message}")]
    RpcError { message: String },
    #[error("宿主机未连接：{host_id}")]
    NotConnected { host_id: String },
    #[error("本地存储或 I/O 错误：{message}")]
    Io { message: String },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PairingTicketPreview {
    pub host_id: String,
    pub host_name: String,
    pub expires_at: String,
    pub default_scopes: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PairedHostInfo {
    pub host_id: String,
    pub host_name: String,
    pub endpoint_addr_json: String,
    pub granted_scopes: Vec<String>,
    pub latest_seq: u64,
}

#[uniffi::export(with_foreign)]
pub trait MobileEventCallback: Send + Sync {
    fn on_event(
        &self,
        host_id: String,
        seq: u64,
        timestamp: String,
        event: String,
        payload_json: String,
    );
    fn on_replay_gap(&self, host_id: String, oldest_available_seq: u64, latest_seq: u64);
    fn on_status_changed(&self, host_id: String, connected: bool, detail: Option<String>);
}

#[uniffi::export]
pub fn parse_pairing_ticket(uri: String) -> Result<PairingTicketPreview, KeelMobileError> {
    let ticket = PairingTicket::from_uri(&uri).map_err(|e| KeelMobileError::InvalidTicket {
        message: e.to_string(),
    })?;
    Ok(PairingTicketPreview {
        host_id: ticket.endpoint_addr.id.to_string(),
        host_name: ticket.host_name,
        expires_at: ticket.expires_at,
        default_scopes: ticket.default_scopes,
    })
}

fn load_or_create_secret_key(storage_dir: &Path) -> Result<SecretKey, KeelMobileError> {
    std::fs::create_dir_all(storage_dir).map_err(|e| KeelMobileError::Io {
        message: format!("无法创建密钥目录：{e}"),
    })?;
    let key_path = storage_dir.join("mobile_node.key");
    if key_path.exists() {
        let raw = std::fs::read_to_string(&key_path).map_err(|e| KeelMobileError::Io {
            message: format!("读取 mobile_node.key 失败：{e}"),
        })?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(raw.trim())
            .map_err(|e| KeelMobileError::Io {
                message: format!("解析 mobile_node.key 失败：{e}"),
            })?;
        if decoded.len() != 32 {
            return Err(KeelMobileError::Io {
                message: format!("mobile_node.key 长度无效：{}", decoded.len()),
            });
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&decoded);
        return Ok(SecretKey::from_bytes(&arr));
    }

    let mut raw_bytes = [0u8; 32];
    raw_bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw_bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let key = SecretKey::from_bytes(&raw_bytes);
    let encoded = base64::engine::general_purpose::STANDARD.encode(key.to_bytes());
    std::fs::write(&key_path, encoded).map_err(|e| KeelMobileError::Io {
        message: format!("写入 mobile_node.key 失败：{e}"),
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(key)
}

async fn bind_client_endpoint(
    secret_key: SecretKey,
    relay_url: Option<&str>,
    disable_relay: bool,
) -> Result<Endpoint, KeelMobileError> {
    let builder = if disable_relay {
        Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
    } else if let Some(url_str) = relay_url.map(str::trim).filter(|s| !s.is_empty()) {
        let url: RelayUrl = url_str
            .parse()
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("无效的自定义 Relay 地址 '{url_str}'：{e}"),
            })?;
        Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Custom(RelayMap::from(url)))
    } else {
        Endpoint::builder(presets::N0)
    };

    builder
        .secret_key(secret_key)
        .bind()
        .await
        .map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("初始化 iroh 客户端节点失败：{e}"),
        })
}

struct ActiveHostState {
    conn: Connection,
    stream_task: Option<JoinHandle<()>>,
}

#[derive(uniffi::Object)]
pub struct KeelMobileClient {
    endpoint: Endpoint,
    endpoint_id_str: String,
    hosts: Arc<Mutex<HashMap<String, ActiveHostState>>>,
}

#[uniffi::export(async_runtime = "tokio")]
impl KeelMobileClient {
    #[uniffi::constructor]
    pub async fn new(
        storage_dir: String,
        relay_url: Option<String>,
    ) -> Result<Arc<Self>, KeelMobileError> {
        Self::new_with_options(storage_dir, relay_url, false).await
    }

    #[uniffi::constructor]
    pub async fn new_with_options(
        storage_dir: String,
        relay_url: Option<String>,
        disable_relay: bool,
    ) -> Result<Arc<Self>, KeelMobileError> {
        let dir = PathBuf::from(&storage_dir);
        let secret_key = load_or_create_secret_key(&dir)?;
        let endpoint = bind_client_endpoint(secret_key, relay_url.as_deref(), disable_relay).await?;
        let endpoint_id_str = endpoint.id().to_string();
        Ok(Arc::new(Self {
            endpoint,
            endpoint_id_str,
            hosts: Arc::new(Mutex::new(HashMap::new())),
        }))
    }

    pub fn endpoint_id(&self) -> String {
        self.endpoint_id_str.clone()
    }

    pub fn is_connected(&self, host_id: String) -> bool {
        let guard = self.hosts.lock().unwrap();
        guard
            .get(&host_id)
            .map(|h| h.conn.close_reason().is_none())
            .unwrap_or(false)
    }

    pub async fn pair_with_ticket(
        &self,
        uri: String,
        device_name: String,
        platform: String,
    ) -> Result<PairedHostInfo, KeelMobileError> {
        let ticket = PairingTicket::from_uri(&uri).map_err(|e| KeelMobileError::InvalidTicket {
            message: e.to_string(),
        })?;
        let requested_scopes = if ticket.default_scopes.is_empty() {
            vec![
                "read".to_string(),
                "chat".to_string(),
                "approve".to_string(),
                "write".to_string(),
            ]
        } else {
            ticket.default_scopes.clone()
        };

        let conn = self
            .endpoint
            .connect(ticket.endpoint_addr.clone(), KEEL_SYNC_ALPN)
            .await
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("拨号宿主机 {} 失败：{e}", ticket.host_name),
            })?;

        let (mut send, mut recv) =
            conn.open_bi()
                .await
                .map_err(|e| KeelMobileError::ConnectionFailed {
                    message: format!("打开配对流失败：{e}"),
                })?;

        write_frame(
            &mut send,
            &ClientFrame::Pair {
                token: ticket.token,
                device_name,
                platform,
                requested_scopes,
            },
        )
        .await
        .map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("发送配对请求失败：{e}"),
        })?;
        send.finish().map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("结束配对发送流失败：{e}"),
        })?;

        let resp: ServerFrame = read_frame(&mut recv)
            .await
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("读取配对响应失败：{e}"),
            })?
            .ok_or_else(|| KeelMobileError::ConnectionFailed {
                message: "配对握手提前关闭".to_string(),
            })?;

        match resp {
            ServerFrame::PairResult {
                ok: true,
                host_id,
                host_name,
                granted_scopes,
                latest_seq,
                ..
            } => {
                let resolved_id =
                    host_id.unwrap_or_else(|| ticket.endpoint_addr.id.to_string());
                let resolved_name = host_name.unwrap_or(ticket.host_name);
                let addr_json = serde_json::to_string(&ticket.endpoint_addr).map_err(|e| {
                    KeelMobileError::Io {
                        message: format!("序列化节点地址失败：{e}"),
                    }
                })?;
                self.store_connection(resolved_id.clone(), conn);
                Ok(PairedHostInfo {
                    host_id: resolved_id,
                    host_name: resolved_name,
                    endpoint_addr_json: addr_json,
                    granted_scopes,
                    latest_seq,
                })
            }
            ServerFrame::PairResult {
                ok: false, error, ..
            } => {
                conn.close(1u32.into(), b"pair_rejected");
                Err(KeelMobileError::PairingRejected {
                    message: error.unwrap_or_else(|| "配对被宿主机拒绝".to_string()),
                })
            }
            ServerFrame::Error { code, message } => {
                conn.close(1u32.into(), b"pair_error");
                Err(KeelMobileError::PairingRejected {
                    message: format!("{code}: {message}"),
                })
            }
            other => {
                conn.close(1u32.into(), b"protocol_error");
                Err(KeelMobileError::ConnectionFailed {
                    message: format!("意外的配对响应：{other:?}"),
                })
            }
        }
    }

    pub async fn connect_host(
        &self,
        host_id: String,
        endpoint_addr_json: String,
    ) -> Result<u64, KeelMobileError> {
        let addr: EndpointAddr =
            serde_json::from_str(&endpoint_addr_json).map_err(|e| {
                KeelMobileError::InvalidTicket {
                    message: format!("解析宿主机地址失败：{e}"),
                }
            })?;
        let conn = self
            .endpoint
            .connect(addr, KEEL_SYNC_ALPN)
            .await
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("连接宿主机 {host_id} 失败：{e}"),
            })?;

        let latest_seq = ping_connection(&conn).await?;
        self.store_connection(host_id, conn);
        Ok(latest_seq)
    }

    pub async fn ping_host(&self, host_id: String) -> Result<u64, KeelMobileError> {
        let conn = self.get_connection(&host_id)?;
        ping_connection(&conn).await
    }

    pub async fn call_rpc(
        &self,
        host_id: String,
        method: String,
        params_json: String,
    ) -> Result<String, KeelMobileError> {
        let conn = self.get_connection(&host_id)?;
        let params: Value = if params_json.trim().is_empty() {
            Value::Object(Default::default())
        } else {
            serde_json::from_str(&params_json).map_err(|e| KeelMobileError::RpcError {
                message: format!("RPC 参数 JSON 格式无效：{e}"),
            })?
        };

        let (mut send, mut recv) =
            conn.open_bi()
                .await
                .map_err(|e| KeelMobileError::ConnectionFailed {
                    message: format!("打开 RPC 流失败：{e}"),
                })?;

        let id = uuid::Uuid::new_v4().to_string();
        write_frame(
            &mut send,
            &ClientFrame::Rpc {
                id,
                method: method.clone(),
                params,
            },
        )
        .await
        .map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("发送 RPC '{method}' 失败：{e}"),
        })?;
        send.finish().map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("关闭 RPC 发送流失败：{e}"),
        })?;

        match read_frame::<_, ServerFrame>(&mut recv)
            .await
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("读取 RPC '{method}' 响应失败：{e}"),
            })? {
            Some(ServerFrame::RpcResult {
                ok: true, result, ..
            }) => serde_json::to_string(&result.unwrap_or(Value::Null)).map_err(|e| {
                KeelMobileError::RpcError {
                    message: format!("序列化 RPC 结果失败：{e}"),
                }
            }),
            Some(ServerFrame::RpcResult {
                ok: false, error, ..
            }) => Err(KeelMobileError::RpcError {
                message: error.unwrap_or_else(|| format!("远端 RPC '{method}' 执行失败")),
            }),
            Some(ServerFrame::Error { code, message }) => Err(KeelMobileError::RpcError {
                message: format!("{code}: {message}"),
            }),
            other => Err(KeelMobileError::RpcError {
                message: format!("意外的 RPC 响应：{other:?}"),
            }),
        }
    }

    pub async fn start_event_stream(
        &self,
        host_id: String,
        since_seq: u64,
        callback: Arc<dyn MobileEventCallback>,
    ) -> Result<(), KeelMobileError> {
        let conn = self.get_connection(&host_id)?;
        let (mut send, mut recv) =
            conn.open_bi()
                .await
                .map_err(|e| KeelMobileError::ConnectionFailed {
                    message: format!("打开事件订阅流失败：{e}"),
                })?;

        write_frame(&mut send, &ClientFrame::SubscribeEvents { since_seq })
            .await
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("发送事件订阅请求失败：{e}"),
            })?;
        send.finish().map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("关闭订阅发送流失败：{e}"),
        })?;

        callback.on_status_changed(host_id.clone(), true, None);

        let task_host_id = host_id.clone();
        let hosts_map = self.hosts.clone();
        let handle = tokio::spawn(async move {
            // Keep send half alive until stream closes.
            let _keep_send = send;
            let disconnect_detail: Option<String>;
            loop {
                match read_frame::<_, ServerFrame>(&mut recv).await {
                    Ok(Some(ServerFrame::Event(ev))) => {
                        let payload_json =
                            serde_json::to_string(&ev.payload).unwrap_or_else(|_| "{}".to_string());
                        callback.on_event(
                            task_host_id.clone(),
                            ev.seq,
                            ev.timestamp,
                            ev.event,
                            payload_json,
                        );
                    }
                    Ok(Some(ServerFrame::ReplayGap {
                        oldest_available_seq,
                        latest_seq,
                    })) => {
                        callback.on_replay_gap(
                            task_host_id.clone(),
                            oldest_available_seq,
                            latest_seq,
                        );
                    }
                    Ok(Some(ServerFrame::Error { code, message })) => {
                        disconnect_detail = Some(format!("{code}: {message}"));
                        break;
                    }
                    Ok(Some(_)) => continue,
                    Ok(None) => {
                        disconnect_detail = Some("远端连接已关闭".to_string());
                        break;
                    }
                    Err(err) => {
                        disconnect_detail = Some(err.to_string());
                        break;
                    }
                }
            }

            if let Ok(mut guard) = hosts_map.lock() {
                if let Some(entry) = guard.get_mut(&task_host_id) {
                    if entry.conn.close_reason().is_some() {
                        guard.remove(&task_host_id);
                    }
                }
            }
            callback.on_status_changed(task_host_id, false, disconnect_detail);
        });

        let mut guard = self.hosts.lock().unwrap();
        if let Some(entry) = guard.get_mut(&host_id) {
            if let Some(prev) = entry.stream_task.replace(handle) {
                prev.abort();
            }
        }
        Ok(())
    }

    pub fn stop_event_stream(&self, host_id: String) {
        let mut guard = self.hosts.lock().unwrap();
        if let Some(entry) = guard.get_mut(&host_id) {
            if let Some(prev) = entry.stream_task.take() {
                prev.abort();
            }
        }
    }

    pub fn disconnect_host(&self, host_id: String) {
        let mut guard = self.hosts.lock().unwrap();
        if let Some(entry) = guard.remove(&host_id) {
            if let Some(prev) = entry.stream_task {
                prev.abort();
            }
            entry.conn.close(0u32.into(), b"mobile_disconnect");
        }
    }

    pub async fn shutdown(&self) {
        let entries: Vec<ActiveHostState> = {
            let mut guard = self.hosts.lock().unwrap();
            guard.drain().map(|(_, v)| v).collect()
        };
        for entry in entries {
            if let Some(task) = entry.stream_task {
                task.abort();
            }
            entry.conn.close(0u32.into(), b"mobile_shutdown");
        }
        self.endpoint.close().await;
    }
}

impl KeelMobileClient {
    fn store_connection(&self, host_id: String, conn: Connection) {
        let mut guard = self.hosts.lock().unwrap();
        if let Some(old) = guard.insert(
            host_id,
            ActiveHostState {
                conn,
                stream_task: None,
            },
        ) {
            if let Some(task) = old.stream_task {
                task.abort();
            }
            old.conn.close(0u32.into(), b"replaced");
        }
    }

    fn get_connection(&self, host_id: &str) -> Result<Connection, KeelMobileError> {
        let guard = self.hosts.lock().unwrap();
        let entry = guard.get(host_id).ok_or_else(|| KeelMobileError::NotConnected {
            host_id: host_id.to_string(),
        })?;
        if entry.conn.close_reason().is_some() {
            return Err(KeelMobileError::NotConnected {
                host_id: host_id.to_string(),
            });
        }
        Ok(entry.conn.clone())
    }
}

async fn ping_connection(conn: &Connection) -> Result<u64, KeelMobileError> {
    let (mut send, mut recv) =
        conn.open_bi()
            .await
            .map_err(|e| KeelMobileError::ConnectionFailed {
                message: format!("打开 Ping 流失败：{e}"),
            })?;
    write_frame(&mut send, &ClientFrame::Ping { nonce: 42 })
        .await
        .map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("发送 Ping 失败：{e}"),
        })?;
    send.finish().map_err(|e| KeelMobileError::ConnectionFailed {
        message: format!("关闭 Ping 发送流失败：{e}"),
    })?;
    match read_frame::<_, ServerFrame>(&mut recv)
        .await
        .map_err(|e| KeelMobileError::ConnectionFailed {
            message: format!("读取 Pong 失败：{e}"),
        })? {
        Some(ServerFrame::Pong { latest_seq, .. }) => Ok(latest_seq),
        Some(ServerFrame::Error { code, message }) => Err(KeelMobileError::RpcError {
            message: format!("{code}: {message}"),
        }),
        other => Err(KeelMobileError::ConnectionFailed {
            message: format!("意外的 Pong 响应：{other:?}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SeqEvent;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    struct RecordingCallback {
        events: Arc<Mutex<Vec<(String, u64, String, String)>>>,
        gaps: Arc<Mutex<Vec<(String, u64, u64)>>>,
        statuses: Arc<Mutex<Vec<(String, bool)>>>,
        notify: Arc<Notify>,
        expected_events: usize,
        seen: AtomicUsize,
    }

    impl MobileEventCallback for RecordingCallback {
        fn on_event(
            &self,
            host_id: String,
            seq: u64,
            _timestamp: String,
            event: String,
            payload_json: String,
        ) {
            self.events
                .lock()
                .unwrap()
                .push((host_id, seq, event, payload_json));
            if self.seen.fetch_add(1, Ordering::SeqCst) + 1 >= self.expected_events {
                self.notify.notify_waiters();
            }
        }

        fn on_replay_gap(&self, host_id: String, oldest_available_seq: u64, latest_seq: u64) {
            self.gaps
                .lock()
                .unwrap()
                .push((host_id, oldest_available_seq, latest_seq));
        }

        fn on_status_changed(&self, host_id: String, connected: bool, _detail: Option<String>) {
            self.statuses.lock().unwrap().push((host_id, connected));
        }
    }

    #[tokio::test]
    async fn test_mobile_ffi_pair_rpc_event_stream_and_reconnect() {
        let server_ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .alpns(vec![KEEL_SYNC_ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let server_addr = server_ep.addr();
        let server_id = server_ep.id().to_string();

        let ticket = PairingTicket {
            v: 1,
            host_name: "SG-Oracle-Test".to_string(),
            endpoint_addr: server_addr.clone(),
            token: "one-time-ios-token".to_string(),
            expires_at: "2099-01-01T00:00:00Z".to_string(),
            default_scopes: vec!["read".into(), "chat".into(), "approve".into()],
        };
        let uri = ticket.to_uri().unwrap();

        // Preview parsing works offline before dialing
        let preview = parse_pairing_ticket(uri.clone()).unwrap();
        assert_eq!(preview.host_name, "SG-Oracle-Test");
        assert_eq!(preview.host_id, server_id);
        assert_eq!(preview.default_scopes, vec!["read", "chat", "approve"]);

        // Spawn lightweight mock keel-server speaking exact keel/sync/1 protocol
        let server_id_clone = server_id.clone();
        let server_task = tokio::spawn(async move {
            while let Some(incoming) = server_ep.accept().await {
                let sid = server_id_clone.clone();
                tokio::spawn(async move {
                    let Ok(conn) = incoming.await else { return };
                    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                        let Ok(Some(frame)) = read_frame::<_, ClientFrame>(&mut recv).await else {
                            break;
                        };
                        match frame {
                            ClientFrame::Pair { token, .. } => {
                                let ok = token == "one-time-ios-token";
                                let _ = write_frame(
                                    &mut send,
                                    &ServerFrame::PairResult {
                                        ok,
                                        host_id: Some(sid.clone()),
                                        host_name: Some("SG-Oracle-Test".into()),
                                        granted_scopes: vec!["read".into(), "chat".into(), "approve".into()],
                                        latest_seq: 10,
                                        error: if ok { None } else { Some("bad token".into()) },
                                    },
                                )
                                .await;
                                let _ = send.finish();
                            }
                            ClientFrame::Ping { nonce } => {
                                let _ = write_frame(
                                    &mut send,
                                    &ServerFrame::Pong {
                                        nonce,
                                        latest_seq: 12,
                                    },
                                )
                                .await;
                                let _ = send.finish();
                            }
                            ClientFrame::Rpc { id, method, params } => {
                                let _ = write_frame(
                                    &mut send,
                                    &ServerFrame::RpcResult {
                                        id,
                                        ok: true,
                                        result: Some(json!({
                                            "echoMethod": method,
                                            "params": params,
                                        })),
                                        error: None,
                                    },
                                )
                                .await;
                                let _ = send.finish();
                            }
                            ClientFrame::SubscribeEvents { since_seq } => {
                                if since_seq == 0 {
                                    let _ = write_frame(
                                        &mut send,
                                        &ServerFrame::ReplayGap {
                                            oldest_available_seq: 5,
                                            latest_seq: 10,
                                        },
                                    )
                                    .await;
                                }
                                let _ = write_frame(
                                    &mut send,
                                    &ServerFrame::Event(SeqEvent {
                                        seq: 11,
                                        timestamp: "2026-12-11T10:00:00Z".into(),
                                        event: "acp:stream_chunk".into(),
                                        payload: json!({"threadId": "t-1", "delta": "hello iPhone"}),
                                    }),
                                )
                                .await;
                                let _ = send.finish();
                            }
                        }
                    }
                });
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let client = KeelMobileClient::new_with_options(
            tmp.path().to_string_lossy().to_string(),
            None,
            true,
        )
        .await
        .unwrap();
        assert!(!client.endpoint_id().is_empty());

        // 1. Pair with ticket
        let paired = client
            .pair_with_ticket(uri, "My iPhone".into(), "ios".into())
            .await
            .unwrap();
        assert_eq!(paired.host_id, server_id);
        assert_eq!(paired.host_name, "SG-Oracle-Test");
        assert_eq!(paired.latest_seq, 10);
        assert!(client.is_connected(paired.host_id.clone()));

        // 2. Call RPC
        let rpc_out = client
            .call_rpc(
                paired.host_id.clone(),
                "bootstrap_state".into(),
                json!({"lite": true}).to_string(),
            )
            .await
            .unwrap();
        let rpc_val: Value = serde_json::from_str(&rpc_out).unwrap();
        assert_eq!(rpc_val["echoMethod"], "bootstrap_state");
        assert_eq!(rpc_val["params"]["lite"], true);

        // 3. Subscribe events & receive ReplayGap + Event via foreign callback
        let events = Arc::new(Mutex::new(Vec::new()));
        let gaps = Arc::new(Mutex::new(Vec::new()));
        let statuses = Arc::new(Mutex::new(Vec::new()));
        let notify = Arc::new(Notify::new());
        let cb = RecordingCallback {
            events: events.clone(),
            gaps: gaps.clone(),
            statuses: statuses.clone(),
            notify: notify.clone(),
            expected_events: 1,
            seen: AtomicUsize::new(0),
        };
        client
            .start_event_stream(paired.host_id.clone(), 0, Arc::new(cb))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), notify.notified())
            .await
            .expect("expected streamed event");

        assert_eq!(gaps.lock().unwrap().len(), 1);
        assert_eq!(gaps.lock().unwrap()[0].1, 5);
        assert_eq!(events.lock().unwrap().len(), 1);
        assert_eq!(events.lock().unwrap()[0].2, "acp:stream_chunk");

        // 4. Disconnect & reconnect using persisted endpoint_addr_json
        client.disconnect_host(paired.host_id.clone());
        assert!(!client.is_connected(paired.host_id.clone()));

        let seq = client
            .connect_host(paired.host_id.clone(), paired.endpoint_addr_json.clone())
            .await
            .unwrap();
        assert_eq!(seq, 12);
        assert!(client.is_connected(paired.host_id.clone()));

        client.shutdown().await;
        server_task.abort();
    }
}

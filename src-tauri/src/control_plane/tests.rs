use crate::control_plane::dispatcher::{
    ControlPlaneRpc, CONTROL_PLANE_METHODS, REMOTE_LOCAL_ONLY_METHODS,
};
use crate::control_plane::envelope::{
    RpcRequestEnvelope, RpcResponseEnvelope, WsClientFrame, WsServerFrame,
    CONTROL_PLANE_PROTOCOL_VERSION,
};
use crate::control_plane::http_ws::{
    bind_loopback_listener, build_control_plane_router, ControlPlaneHttpConfig,
    ControlPlaneHttpState, HEADER_IDEMPOTENCY_KEY, WS_CLOSE_CODE_SLOW_CONSUMER,
};
use crate::control_plane::idempotency::{IdempotencyAcquire, InFlightIdempotencyMap};
use crate::control_plane::pending_approvals::PendingApprovalsRegistry;
use crate::diagnostics::LogRingBuffer;
use crate::remote::event_bus::ReplayOutcome;
use crate::remote::rpc::{KernelRpc, KernelServices};
use crate::store::Store;
use crate::traits::EventSink;
use crate::types::{
    AcpPermissionOption, AcpPermissionRequestEvent, CreateThreadRequest, DeviceScope, EngineId,
};
use base64::Engine as _;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/* ── Minimal Deterministic RFC 6455 Test Client over Raw TcpStream ── */

enum RawWsFrame {
    Text(String),
    Close(Option<u16>, String),
    Ping(Vec<u8>),
    Pong,
}

struct TestWsClient {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl TestWsClient {
    async fn connect(
        addr: SocketAddr,
        path_and_query: &str,
        host_header: Option<&str>,
        origin_header: Option<&str>,
    ) -> std::result::Result<Self, (u16, String)> {
        let mut stream = TcpStream::connect(addr)
            .await
            .map_err(|e| (0u16, format!("connect failed: {e}")))?;
        let key = base64::engine::general_purpose::STANDARD.encode(uuid::Uuid::new_v4().as_bytes());
        let host = host_header.unwrap_or("127.0.0.1");
        let mut req = format!(
            "GET {path_and_query} HTTP/1.1\r\n\
             Host: {host}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        if let Some(origin) = origin_header {
            req.push_str(&format!("Origin: {origin}\r\n"));
        }
        req.push_str("\r\n");
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| (0u16, format!("write upgrade failed: {e}")))?;

        let mut buf = Vec::with_capacity(4096);
        let mut tmp = [0u8; 2048];
        let header_end = loop {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| (0u16, format!("read upgrade failed: {e}")))?;
            if n == 0 {
                return Err((0, "EOF during WS handshake".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let status_code = header_str
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let remaining = buf.split_off(header_end);
        if status_code != 101 {
            return Err((status_code, header_str));
        }
        Ok(Self {
            stream,
            buf: remaining,
        })
    }

    async fn send_text(&mut self, text: &str) {
        self.send_masked_frame(0x1, text.as_bytes()).await;
    }

    async fn send_masked_frame(&mut self, opcode: u8, payload: &[u8]) {
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream
            .write_all(&frame)
            .await
            .expect("send masked ws frame");
    }

    async fn read_exact_bytes(&mut self, n: usize) -> Option<Vec<u8>> {
        while self.buf.len() < n {
            let mut chunk = vec![0u8; 64 * 1024];
            match self.stream.read(&mut chunk).await {
                Ok(0) => return None,
                Ok(read_n) => self.buf.extend_from_slice(&chunk[..read_n]),
                Err(_) => return None,
            }
        }
        let rest = self.buf.split_off(n);
        let out = std::mem::replace(&mut self.buf, rest);
        Some(out)
    }

    async fn next_frame(&mut self) -> Option<RawWsFrame> {
        let hdr = self.read_exact_bytes(2).await?;
        let opcode = hdr[0] & 0x0f;
        let masked = (hdr[1] & 0x80) != 0;
        let len_code = (hdr[1] & 0x7f) as usize;
        let payload_len = match len_code {
            0..=125 => len_code,
            126 => {
                let ext = self.read_exact_bytes(2).await?;
                u16::from_be_bytes([ext[0], ext[1]]) as usize
            }
            127 => {
                let ext = self.read_exact_bytes(8).await?;
                u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]) as usize
            }
            _ => unreachable!(),
        };
        let mask_key = if masked {
            let m = self.read_exact_bytes(4).await?;
            Some([m[0], m[1], m[2], m[3]])
        } else {
            None
        };
        let mut payload = self.read_exact_bytes(payload_len).await?;
        if let Some(m) = mask_key {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        match opcode {
            0x1 => Some(RawWsFrame::Text(
                String::from_utf8_lossy(&payload).into_owned(),
            )),
            0x8 => {
                let (code, reason) = if payload.len() >= 2 {
                    let c = u16::from_be_bytes([payload[0], payload[1]]);
                    let r = String::from_utf8_lossy(&payload[2..]).into_owned();
                    (Some(c), r)
                } else {
                    (None, String::new())
                };
                Some(RawWsFrame::Close(code, reason))
            }
            0x9 => Some(RawWsFrame::Ping(payload)),
            0xa => Some(RawWsFrame::Pong),
            _ => None,
        }
    }

    async fn next_json_frame(&mut self) -> Option<Value> {
        loop {
            match self.next_frame().await? {
                RawWsFrame::Text(s) => return serde_json::from_str(&s).ok(),
                RawWsFrame::Ping(p) => {
                    self.send_masked_frame(0xa, &p).await;
                }
                RawWsFrame::Pong => continue,
                RawWsFrame::Close(_, _) => return None,
            }
        }
    }
}

async fn raw_http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.expect("tcp connect");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\n\
         Host: {host}\r\n\
         Connection: close\r\n\
         Content-Length: {}\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).await.expect("write http");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read http");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body_part) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    (status, body_part.to_string())
}

async fn spawn_test_server(
    kernel: Arc<KernelServices>,
    config: ControlPlaneHttpConfig,
) -> (SocketAddr, Arc<ControlPlaneHttpState>, tokio::task::JoinHandle<()>) {
    let state = ControlPlaneHttpState::new(kernel, config);
    let router = build_control_plane_router(state.clone());
    let listener = bind_loopback_listener("127.0.0.1:0".parse().unwrap())
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, state, handle)
}

async fn mint_ticket(addr: SocketAddr, token: &str) -> String {
    let (status, body) = raw_http_request(
        addr,
        "POST",
        "/api/v1/ws-ticket",
        &format!("127.0.0.1:{}", addr.port()),
        &[("Authorization", &format!("Bearer {token}"))],
        "",
    )
    .await;
    assert_eq!(status, 200, "mint ticket failed: {body}");
    let v: Value = serde_json::from_str(&body).expect("ticket json");
    v["ticket"].as_str().expect("ticket str").to_string()
}

struct RecordingEventSink {
    events: StdMutex<Vec<(String, Value)>>,
}

impl RecordingEventSink {
    fn new() -> Self {
        Self {
            events: StdMutex::new(Vec::new()),
        }
    }

    fn count_event(&self, name: &str) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(ev, _)| ev == name)
            .count()
    }
}

impl EventSink for RecordingEventSink {
    fn emit_json(&self, event: &str, payload: Value) {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
    }
}

/* ── Test 1: Envelope Alignment, AC-1.1 Registry Integrity & Remote Security Boundaries ── */

#[tokio::test]
async fn test_envelope_alignment_and_ac1_1_registry_and_remote_firewall_isolation() {
    // 1. Verify frame serialization matches `daemonHttpWsTransport.ts` byte-for-byte
    let client_ping: WsClientFrame =
        serde_json::from_str(r#"{"type":"ping","ts":1234,"reason":"heartbeat"}"#).unwrap();
    assert!(matches!(client_ping, WsClientFrame::Ping { ts: Some(1234), .. }));

    let client_watch: WsClientFrame =
        serde_json::from_str(r#"{"type":"pty.watch","sessionKey":"t-1:main","watch":true}"#)
            .unwrap();
    assert!(matches!(
        client_watch,
        WsClientFrame::PtyWatch { ref session_key, watch: true } if session_key == "t-1:main"
    ));

    let client_cmd: WsClientFrame = serde_json::from_str(
        r#"{"type":"cmd","id":"c1","method":"ping","params":{},"idempotencyKey":"abcd"}"#,
    )
    .unwrap();
    assert!(matches!(
        client_cmd,
        WsClientFrame::Cmd { id: Some(ref id), ref method, idempotency_key: Some(ref k), .. }
        if id == "c1" && method == "ping" && k == "abcd"
    ));

    let req_env: RpcRequestEnvelope = serde_json::from_str(
        r#"{"id":"r1","method":"list_threads","params":{},"idempotencyKey":"k1"}"#,
    )
    .unwrap();
    assert_eq!(req_env.method, "list_threads");
    assert_eq!(req_env.idempotency_key.as_deref(), Some("k1"));

    let resp_env = RpcResponseEnvelope::ok(Some("r1".into()), json!([]));
    let resp_json = serde_json::to_value(&resp_env).unwrap();
    let allowed_keys: HashSet<&str> = ["ok", "result", "error", "code", "id"].into_iter().collect();
    for key in resp_json.as_object().unwrap().keys() {
        assert!(
            allowed_keys.contains(key.as_str()),
            "unexpected RpcResponseEnvelope key '{key}'"
        );
    }

    let lagged_json = serde_json::to_value(WsServerFrame::PtyLagged {
        session_key: "s1".into(),
        dropped_bytes: 2048,
        dropped_frames: 4,
    })
    .unwrap();
    assert_eq!(lagged_json["type"], "pty_lagged");
    assert_eq!(lagged_json["sessionKey"], "s1");
    assert_eq!(lagged_json["droppedBytes"], 2048);
    assert_eq!(lagged_json["droppedFrames"], 4);

    // 2. AC-1.1 Registry uniqueness, >= 260 methods, zero overlap with HOST_ONLY_COMMANDS
    let mut seen = HashSet::new();
    for m in CONTROL_PLANE_METHODS {
        assert!(seen.insert(*m), "duplicate CONTROL_PLANE_METHODS entry: {m}");
    }
    assert!(
        seen.len() >= 260,
        "expected >= 260 ControlPlaneRpc methods, got {}",
        seen.len()
    );
    let host_only = [
        "host_daemon_status",
        "host_daemon_ensure",
        "host_daemon_drain_restart",
        "host_daemon_stop",
        "toggle_devtools",
        "system_relaunch_app",
        "open_in_editor",
        "open_artifact_in_browser",
        "read_clipboard_text",
        "write_clipboard_text",
        "system_setup_probe",
        "system_open_permission_settings",
        "tray_update_summary",
        "tray_notify_thread_event",
        "tray_consume_pending_focus_thread",
        "desktop_send_notification",
        "desktop_set_keep_awake",
        "desktop_notify_status",
        "desktop_set_dock_badge",
        "updater_check",
        "updater_install",
        "updater_relaunch",
        "launch_self_debug_instance",
        "list_self_debug_instances",
        "get_self_debug_logs",
        "stop_self_debug_instance",
    ];
    for h in host_only {
        assert!(
            !seen.contains(h),
            "HOST_ONLY command '{h}' must not be registered in ControlPlaneRpc"
        );
    }
    for local_only in REMOTE_LOCAL_ONLY_METHODS {
        assert!(
            seen.contains(local_only),
            "REMOTE_LOCAL_ONLY_METHODS entry '{local_only}' must exist in CONTROL_PLANE_METHODS"
        );
    }

    // 3. Remote security: local-only high-risk blocklist + firewall:true isolation + response filtering
    let dir = tempfile::tempdir().unwrap();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();

    let safe_dir = dir.path().join("public-repo");
    let secret_dir = dir.path().join("secret-corp-repo");
    std::fs::create_dir_all(&safe_dir).unwrap();
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::write(safe_dir.join("README.md"), "public").unwrap();
    std::fs::write(secret_dir.join("SECRET.txt"), "top-secret").unwrap();

    let safe_repo = kernel
        .store
        .add_repo("public-repo".into(), safe_dir.display().to_string())
        .unwrap();
    let secret_repo = kernel
        .store
        .add_repo("secret-corp".into(), secret_dir.display().to_string())
        .unwrap();
    kernel
        .store
        .set_repo_firewall(&secret_repo.id, true)
        .unwrap();

    let secret_thread = kernel
        .store
        .create_thread(CreateThreadRequest {
            id: Some("t-secret".into()),
            slug: "Secret thread".into(),
            repo: secret_repo.id.clone(),
            title_source: None,
            thread_source: None,
            delegated_agent_handle: None,
        })
        .unwrap();
    let _safe_thread = kernel
        .store
        .create_thread(CreateThreadRequest {
            id: Some("t-public".into()),
            slug: "Public thread".into(),
            repo: safe_repo.id.clone(),
            title_source: None,
            thread_source: None,
            delegated_agent_handle: None,
        })
        .unwrap();

    let owner_scopes = DeviceScope::full_owner_scopes();

    // Remote caller CANNOT disable firewall even with full owner scopes!
    let err_fw_toggle = KernelRpc::dispatch(
        &kernel,
        "set_repo_firewall",
        json!({ "repoId": secret_repo.id, "firewall": false }),
        &owner_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err_fw_toggle.contains("FORBIDDEN_REMOTE_LOCAL_ONLY"),
        "expected FORBIDDEN_REMOTE_LOCAL_ONLY, got: {err_fw_toggle}"
    );

    // Remote caller CANNOT read files inside firewalled repo!
    let err_fw_file = KernelRpc::dispatch(
        &kernel,
        "read_local_file",
        json!({ "path": secret_dir.join("SECRET.txt").display().to_string() }),
        &owner_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err_fw_file.contains("FIREWALL_LOCAL_ONLY"),
        "expected FIREWALL_LOCAL_ONLY, got: {err_fw_file}"
    );

    // Remote caller CANNOT inspect firewalled thread!
    let err_fw_thread = KernelRpc::dispatch(
        &kernel,
        "get_thread",
        json!({ "threadId": secret_thread.id }),
        &owner_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err_fw_thread.contains("FIREWALL_LOCAL_ONLY"),
        "expected FIREWALL_LOCAL_ONLY, got: {err_fw_thread}"
    );

    // Remote bulk `list_repos` & `list_threads` filter out firewalled repo/thread!
    let remote_repos = KernelRpc::dispatch(&kernel, "list_repos", json!({}), &owner_scopes)
        .await
        .unwrap();
    let repo_ids: Vec<&str> = remote_repos
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(repo_ids.contains(&safe_repo.id.as_str()));
    assert!(!repo_ids.contains(&secret_repo.id.as_str()));

    let remote_threads = KernelRpc::dispatch(&kernel, "list_threads", json!({}), &owner_scopes)
        .await
        .unwrap();
    let thread_ids: Vec<&str> = remote_threads
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(thread_ids.contains(&"t-public"));
    assert!(!thread_ids.contains(&"t-secret"));

    // Local caller CAN still access its own firewalled thread!
    let local_thread = ControlPlaneRpc::dispatch_local(
        &kernel,
        "get_thread",
        json!({ "threadId": secret_thread.id }),
    )
    .await
    .unwrap();
    assert_eq!(local_thread["id"], "t-secret");

    // Remote newly-exposed domain RPC (e.g. `list_bot_todos`, `workspace_list_tree` on public repo) WORKS with proper scope!
    let todos = KernelRpc::dispatch(&kernel, "list_bot_todos", json!({}), &[DeviceScope::Read])
        .await
        .unwrap();
    assert!(todos.is_array());
    let tree = KernelRpc::dispatch(
        &kernel,
        "workspace_list_tree",
        json!({ "rootPath": safe_dir.display().to_string() }),
        &[DeviceScope::Read],
    )
    .await
    .unwrap();
    assert!(tree["nodes"].is_array());
}

/* ── Test 2: Pending Approvals Registry Startup Cleanup & WS `hello` Hydration ── */

#[tokio::test]
async fn test_pending_approvals_startup_cleanup_rpc_and_ws_hello_hydration() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());

    // Simulate a leftover stale permission row from a crashed previous process
    {
        let conn = store.lock_conn().unwrap();
        conn.execute(
            "INSERT INTO pending_acp_permissions \
             (request_id, session_id, thread_id, engine, title, description, options_json, created_at) \
             VALUES ('stale-req-1', 'old-sess', 't-old', 'AGY', 'Stale', 'Old', '[]', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }

    // Creating PendingApprovalsRegistry (via KernelServices::from_store) MUST purge stale rows on startup!
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::from_store(store.clone(), logs, None);
    assert_eq!(kernel.pending_approvals.count(), 0);
    {
        let conn = store.lock_conn().unwrap();
        let db_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM pending_acp_permissions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(db_count, 0, "stale pending approvals must be purged on boot");
    }

    // Emit live `acp:permission_request` -> auto-registered in memory + SQLite
    let perm_ev = AcpPermissionRequestEvent {
        request_id: "perm-live-1".into(),
        session_id: "sess-1".into(),
        thread_id: "t-1".into(),
        engine: EngineId::Claude,
        title: "Run cargo test".into(),
        description: "Execute unit tests".into(),
        options: vec![
            AcpPermissionOption {
                id: "allow".into(),
                label: "Allow once".into(),
                kind: Some("allow_once".into()),
            },
            AcpPermissionOption {
                id: "deny".into(),
                label: "Deny".into(),
                kind: Some("reject_once".into()),
            },
        ],
    };
    kernel
        .event_bus
        .publish("acp:permission_request", serde_json::to_value(&perm_ev).unwrap());

    // Exposed via `get_pending_approvals` Control Plane RPC
    let rpc_list = ControlPlaneRpc::dispatch_local(&kernel, "get_pending_approvals", json!({}))
        .await
        .unwrap();
    assert_eq!(rpc_list.as_array().unwrap().len(), 1);
    assert_eq!(rpc_list[0]["requestId"], "perm-live-1");

    // Exposed in WS `hello` frame for newly connecting client
    let token = "test-approval-token-secret";
    let (addr, _state, srv_handle) =
        spawn_test_server(kernel.clone(), ControlPlaneHttpConfig::with_token(token)).await;
    let ticket = mint_ticket(addr, token).await;
    let mut ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={ticket}"),
        Some(&format!("127.0.0.1:{}", addr.port())),
        None,
    )
    .await
    .expect("ws connect");

    let hello = tokio::time::timeout(Duration::from_secs(3), ws.next_json_frame())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["protocolVersion"], CONTROL_PLANE_PROTOCOL_VERSION);
    assert_eq!(hello["pendingApprovals"].as_array().unwrap().len(), 1);
    assert_eq!(hello["pendingApprovals"][0]["requestId"], "perm-live-1");

    // Resolving permission clears both memory and SQLite
    kernel.event_bus.on_permission_resolved("perm-live-1");
    kernel.pending_approvals.flush_persistence();
    assert_eq!(kernel.pending_approvals.count(), 0);
    {
        let conn = store.lock_conn().unwrap();
        let db_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM pending_acp_permissions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(db_count, 0, "resolved pending approval must be deleted from SQLite");
    }
    let after = ControlPlaneRpc::dispatch_local(&kernel, "get_pending_approvals", json!({}))
        .await
        .unwrap();
    assert_eq!(after.as_array().unwrap().len(), 0);

    // Also test direct Registry unit cleanup helper
    let reg2 = PendingApprovalsRegistry::new(store.clone());
    assert_eq!(reg2.count(), 0);

    srv_handle.abort();
}

/* ── Test 3: AC-1.2 — 20 MB/s PTY Burst Physical Ring Isolation & Soft-Drop `pty:lagged` ── */

#[tokio::test]
async fn test_ac1_2_pty_20mbps_burst_emits_pty_lagged_without_disconnect_or_control_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let local_sink = Arc::new(RecordingEventSink::new());
    let kernel = KernelServices::open_in_dir(
        dir.path().to_path_buf(),
        logs,
        Some(local_sink.clone()),
    )
    .unwrap();

    // 1. Seed early `acp:session_update` control events into the 4096 ring
    for i in 1..=25u64 {
        let ev = kernel.event_bus.publish(
            "acp:session_update",
            json!({ "threadId": "t-ctrl", "seqIdx": i, "delta": format!("chunk-{i}") }),
        );
        assert_eq!(ev.seq, i);
    }
    assert_eq!(kernel.event_bus.capacity(), 4096);
    assert_eq!(kernel.event_bus.oldest_available_seq(), Some(1));

    let token = "ac1-2-pty-token";
    let (addr, _state, srv_handle) =
        spawn_test_server(kernel.clone(), ControlPlaneHttpConfig::with_token(token)).await;
    let ticket = mint_ticket(addr, token).await;

    let mut ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={ticket}"),
        Some(&format!("127.0.0.1:{}", addr.port())),
        None,
    )
    .await
    .expect("ws connect");
    let hello = tokio::time::timeout(Duration::from_secs(3), ws.next_json_frame())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hello["type"], "hello");

    // Subscribe to PTY session via `pty.watch`
    ws.send_text(r#"{"type":"pty.watch","sessionKey":"pty-flood-1","watch":true}"#)
        .await;
    // Wait until watcher registration takes effect on PtyStreamHub
    for _ in 0..50 {
        if kernel.pty_stream.watcher_count("pty-flood-1") == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(kernel.pty_stream.watcher_count("pty-flood-1"), 1);

    // 2. Blast >= 20 MiB of PTY output in < 1s (>= 20 MB/s sustained burst) while WS client
    //    intentionally reads slowly (backpressure triggers 1 MiB soft-drop watermark).
    let chunk_64k = "X".repeat(64 * 1024);
    let total_chunks = 350usize; // 350 * 64 KiB = 22.4 MiB
    let flood_start = Instant::now();
    for _ in 0..total_chunks {
        kernel.event_bus.publish(
            "pty:output",
            json!({
                "sessionKey": "pty-flood-1",
                "data": chunk_64k,
            }),
        );
    }
    let flood_elapsed = flood_start.elapsed();
    let throughput_mbps =
        (total_chunks * 64 * 1024) as f64 / (1024.0 * 1024.0) / flood_elapsed.as_secs_f64().max(0.001);
    assert!(
        throughput_mbps >= 20.0,
        "expected >= 20 MB/s burst rate, achieved {throughput_mbps:.1} MB/s"
    );

    // 3. Slow client now drains frames: MUST receive `pty_lagged` AND stay connected!
    let mut saw_lagged = false;
    let mut total_dropped_bytes = 0u64;
    let mut total_dropped_frames = 0u64;
    let drain_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < drain_deadline {
        match tokio::time::timeout(Duration::from_millis(300), ws.next_json_frame()).await {
            Ok(Some(frame)) => {
                if frame["type"] == "pty_lagged" {
                    assert_eq!(frame["sessionKey"], "pty-flood-1");
                    total_dropped_bytes += frame["droppedBytes"].as_u64().unwrap_or(0);
                    total_dropped_frames += frame["droppedFrames"].as_u64().unwrap_or(0);
                    saw_lagged = true;
                    break;
                }
            }
            Ok(None) => panic!("WS control connection closed unexpectedly during PTY flood"),
            Err(_) => break,
        }
    }
    assert!(
        saw_lagged && total_dropped_bytes > 0 && total_dropped_frames > 0,
        "expected slow WS client to receive pty_lagged with dropped stats"
    );

    // 4. Prove control connection is STILL ALIVE after the 22.4 MiB PTY flood via ping -> pong!
    ws.send_text(r#"{"type":"ping","ts":998877}"#).await;
    let mut saw_pong = false;
    let pong_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < pong_deadline {
        match tokio::time::timeout(Duration::from_secs(2), ws.next_json_frame()).await {
            Ok(Some(frame)) => {
                if frame["type"] == "pong" && frame["ts"] == 998877 {
                    saw_pong = true;
                    break;
                }
            }
            Ok(None) => panic!("WS disconnected before pong"),
            Err(_) => break,
        }
    }
    assert!(saw_pong, "control WS must remain open and answer ping/pong after PTY burst");

    // 5. Verify `SeqEventBus` 4096 control ring had ZERO eviction of early `acp:session_update`!
    assert_eq!(kernel.event_bus.latest_seq(), 25);
    assert_eq!(kernel.event_bus.oldest_available_seq(), Some(1));
    assert_eq!(kernel.event_bus.history_len(), 25);
    let (replay, _rx) = kernel.event_bus.subscribe_from(0);
    match replay {
        ReplayOutcome::Events(evs) => {
            assert_eq!(evs.len(), 25);
            assert_eq!(evs[0].event, "acp:session_update");
            assert_eq!(evs[0].seq, 1);
            assert_eq!(evs[24].seq, 25);
        }
        ReplayOutcome::Gap { .. } => {
            panic!("early acp:session_update events must suffer zero eviction during PTY flood")
        }
    }

    // 6. Verify local Desktop Tauri EventSink STILL received every pty:output (zero desktop regression)!
    assert_eq!(local_sink.count_event("pty:output"), total_chunks);

    srv_handle.abort();
}

/* ── Test 4: AC-1.3 — 8 MiB Slow-Consumer `1008` Kick & Healthy Peer Isolation ── */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_ac1_3_slow_consumer_exceeding_8mib_kicked_with_1008_while_healthy_peer_unaffected() {
    let dir = tempfile::tempdir().unwrap();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();

    let token = "ac1-3-slow-token";
    let mut cfg = ControlPlaneHttpConfig::with_token(token);
    cfg.ws_close_write_timeout = Duration::from_secs(2);
    let (addr, state, srv_handle) = spawn_test_server(kernel.clone(), cfg).await;

    // Connect healthy client (reads continuously) and stalled client (stops reading while > 8 MiB piles up)
    let t_healthy = mint_ticket(addr, token).await;
    let t_stalled = mint_ticket(addr, token).await;
    let mut healthy_ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={t_healthy}"),
        Some(&format!("127.0.0.1:{}", addr.port())),
        None,
    )
    .await
    .expect("healthy connect");
    let mut stalled_ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={t_stalled}"),
        Some(&format!("127.0.0.1:{}", addr.port())),
        None,
    )
    .await
    .expect("stalled connect");

    assert_eq!(healthy_ws.next_json_frame().await.unwrap()["type"], "hello");
    assert_eq!(stalled_ws.next_json_frame().await.unwrap()["type"], "hello");
    assert_eq!(state.active_ws_connections(), 2);

    // Spawn healthy reader consuming all 260 control events (~32.5 MiB total) concurrently
    let total_events = 260usize;
    let healthy_reader = tokio::spawn(async move {
        let mut received = 0usize;
        let mut last_seq = 0u64;
        while received < total_events {
            let frame = tokio::time::timeout(Duration::from_secs(10), healthy_ws.next_json_frame())
                .await
                .expect("healthy read timeout")
                .expect("healthy ws closed unexpectedly");
            if frame["type"] == "event" {
                let seq = frame["seq"].as_u64().unwrap();
                assert!(seq > last_seq, "healthy seq must be strictly monotonic");
                last_seq = seq;
                received += 1;
            }
        }
        (received, healthy_ws)
    });

    // Blast 260 * 128 KiB = ~32.5 MiB (well above macOS 4 MiB + 4 MiB autotuned loopback TCP
    // socket buffers + 8 MiB user-space cap) so `healthy_ws` drains cleanly while `stalled_ws`
    // overflows the 8 MiB non-replay control queue and is kicked with WS 1008.
    let big_payload = "A".repeat(128 * 1024);
    for idx in 0..total_events {
        kernel.event_bus.publish(
            "acp:session_update",
            json!({ "idx": idx, "chunk": big_payload }),
        );
        if idx % 8 == 7 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    // 1. Healthy client MUST receive 100% of all 260 events with zero loss!
    let (healthy_count, mut healthy_ws) = healthy_reader.await.expect("healthy join");
    assert_eq!(healthy_count, total_events);

    // Give `stalled_ws`'s event pump a brief moment to push all remaining broadcast events
    // across the 8 MiB threshold (while still within the 2s close-frame grace window).
    tokio::time::sleep(Duration::from_millis(250)).await;

    // 2. Now stalled client drains its kernel buffer -> MUST receive exact WS Close code `1008`!
    let mut close_code: Option<u16> = None;
    let mut close_reason = String::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(2), stalled_ws.next_frame()).await {
            Ok(Some(RawWsFrame::Close(code, reason))) => {
                close_code = code;
                close_reason = reason;
                break;
            }
            Ok(Some(_)) => continue,
            Ok(None) => break,
            Err(_) => break,
        }
    }
    assert_eq!(
        close_code,
        Some(WS_CLOSE_CODE_SLOW_CONSUMER),
        "expected exact WS close code 1008 for > 8 MiB slow consumer, got {close_code:?} ({close_reason})"
    );
    assert!(
        close_reason.contains("slow"),
        "expected slow consumer close reason, got '{close_reason}'"
    );

    // 3. Server reclaims kicked connection while healthy connection remains fully operational
    drop(stalled_ws);
    for _ in 0..40 {
        if state.active_ws_connections() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(state.active_ws_connections(), 1);

    healthy_ws.send_text(r#"{"type":"ping","ts":777}"#).await;
    let pong = tokio::time::timeout(Duration::from_secs(3), healthy_ws.next_json_frame())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pong["type"], "pong");
    assert_eq!(pong["ts"], 777);

    srv_handle.abort();
}

/* ── Test 5: AC-1.3 — Global Write Idempotency (HTTP RPC + WS `cmd` + `enqueue_thread_prompt`) ── */

#[tokio::test]
async fn test_ac1_3_global_write_idempotency_deduplicates_create_thread_and_enqueue_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();

    let token = "ac1-3-idem-token";
    let (addr, _state, srv_handle) =
        spawn_test_server(kernel.clone(), ControlPlaneHttpConfig::with_token(token)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let auth = format!("Bearer {token}");

    // 1. Replay `create_thread` with the SAME `X-Keel-Idempotency-Key` -> strictly 1 thread created
    let body = json!({
        "req": { "slug": "Idempotent Thread", "repo": "global" }
    })
    .to_string();
    let (s1, b1) = raw_http_request(
        addr,
        "POST",
        "/api/v1/rpc/create_thread",
        &host,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            (HEADER_IDEMPOTENCY_KEY, "idem-create-thread-001"),
        ],
        &body,
    )
    .await;
    let (s2, b2) = raw_http_request(
        addr,
        "POST",
        "/api/v1/rpc/create_thread",
        &host,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            (HEADER_IDEMPOTENCY_KEY, "idem-create-thread-001"),
        ],
        &body,
    )
    .await;
    assert_eq!(s1, 200);
    assert_eq!(s2, 200);
    let r1: Value = serde_json::from_str(&b1).unwrap();
    let r2: Value = serde_json::from_str(&b2).unwrap();
    assert_eq!(r1["ok"], true);
    assert_eq!(r1["result"]["id"], r2["result"]["id"]);
    let thread_id = r1["result"]["id"].as_str().unwrap().to_string();

    let matching_threads: Vec<_> = kernel
        .store
        .list_threads()
        .unwrap()
        .into_iter()
        .filter(|t| t.slug == "Idempotent Thread")
        .collect();
    assert_eq!(matching_threads.len(), 1, "duplicate idempotencyKey must create exactly 1 thread");

    // 2. Replay `enqueue_thread_prompt` (with pending structured question so drainer holds card
    //    deterministically without spawning an external CLI) using the SAME `X-Keel-Idempotency-Key`
    //    and NO `clientOperationId` -> strictly 1 queued card / execution!
    let _ = ControlPlaneRpc::dispatch_local(
        &kernel,
        "create_structured_questions",
        json!({
            "req": {
                "threadId": thread_id,
                "title": "Hold queue for deterministic idempotency test",
                "questions": [{
                    "id": "q1",
                    "question": "Proceed?",
                    "options": [{ "id": "yes", "label": "Yes" }]
                }]
            }
        }),
    )
    .await
    .unwrap();

    let enqueue_body = json!({
        "req": {
            "threadId": thread_id,
            "engine": "AGY",
            "text": "Run idempotent prompt once",
            "delivery": "queue_if_active"
        }
    })
    .to_string();
    let (es1, eb1) = raw_http_request(
        addr,
        "POST",
        "/api/v1/rpc/enqueue_thread_prompt",
        &host,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            (HEADER_IDEMPOTENCY_KEY, "idem-enqueue-001"),
        ],
        &enqueue_body,
    )
    .await;
    let (es2, eb2) = raw_http_request(
        addr,
        "POST",
        "/api/v1/rpc/enqueue_thread_prompt",
        &host,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
            (HEADER_IDEMPOTENCY_KEY, "idem-enqueue-001"),
        ],
        &enqueue_body,
    )
    .await;
    assert_eq!(es1, 200, "first enqueue failed: {eb1}");
    assert_eq!(es2, 200, "second enqueue failed: {eb2}");
    let er1: Value = serde_json::from_str(&eb1).unwrap();
    let er2: Value = serde_json::from_str(&eb2).unwrap();
    assert_eq!(er1["ok"], true);
    assert_eq!(er1["result"], er2["result"]);

    let snap = kernel.queue.get_snapshot(&thread_id).await.unwrap();
    assert_eq!(
        snap.cards.len(),
        1,
        "replayed enqueue_thread_prompt must produce strictly 1 queued message"
    );

    // 3. Also verify WS `cmd` idempotency + InFlightIdempotencyMap TTL expiry
    let ticket = mint_ticket(addr, token).await;
    let mut ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={ticket}"),
        Some(&host),
        None,
    )
    .await
    .unwrap();
    let _ = ws.next_json_frame().await.unwrap(); // hello

    for req_id in ["ws-1", "ws-2"] {
        ws.send_text(
            &json!({
                "type": "cmd",
                "id": req_id,
                "method": "create_thread",
                "params": { "req": { "slug": "WS Idem Thread", "repo": "global" } },
                "idempotencyKey": "ws-idem-key-1"
            })
            .to_string(),
        )
        .await;
    }
    let res1 = tokio::time::timeout(Duration::from_secs(3), ws.next_json_frame())
        .await
        .unwrap()
        .unwrap();
    let res2 = tokio::time::timeout(Duration::from_secs(3), ws.next_json_frame())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(res1["type"], "res");
    assert_eq!(res2["type"], "res");
    assert_eq!(res1["result"]["id"], res2["result"]["id"]);
    let ws_threads: Vec<_> = kernel
        .store
        .list_threads()
        .unwrap()
        .into_iter()
        .filter(|t| t.slug == "WS Idem Thread")
        .collect();
    assert_eq!(ws_threads.len(), 1);

    // 4. Verify TTL eviction in InFlightIdempotencyMap
    let short_map = Arc::new(InFlightIdempotencyMap::new(1024, Duration::from_millis(40)));
    match short_map.acquire("k-ttl").await {
        IdempotencyAcquire::Leader(g) => g.complete(json!({ "v": 1 })),
        IdempotencyAcquire::Cached(_) => panic!("expected leader"),
    }
    assert!(matches!(
        short_map.acquire("k-ttl").await,
        IdempotencyAcquire::Cached(_)
    ));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        matches!(short_map.acquire("k-ttl").await, IdempotencyAcquire::Leader(_)),
        "entry must expire after TTL"
    );

    srv_handle.abort();
}

/* ── Test 6: AC-1.3 — Security Hardening (Origin / Host / Auth / Single-Use Ticket / Since-Seq Catch-Up) ── */

#[tokio::test]
async fn test_ac1_3_security_origin_host_auth_ticket_and_since_seq_replay_gap() {
    // 1. Code-level refusal of non-loopback bind (`0.0.0.0`)
    let non_loopback = bind_loopback_listener("0.0.0.0:0".parse().unwrap()).await;
    assert!(
        non_loopback.is_err(),
        "0.0.0.0 bind must be refused at code level"
    );

    let dir = tempfile::tempdir().unwrap();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();

    let token = "super-secret-keeld-token-2026";
    let (addr, _state, srv_handle) =
        spawn_test_server(kernel.clone(), ControlPlaneHttpConfig::with_token(token)).await;
    let good_host = format!("127.0.0.1:{}", addr.port());
    let good_auth = format!("Bearer {token}");

    // 2. Missing token / wrong token -> 401
    let (s_no_tok, _) = raw_http_request(addr, "POST", "/api/v1/ws-ticket", &good_host, &[], "").await;
    assert_eq!(s_no_tok, 401);
    let (s_bad_tok, _) = raw_http_request(
        addr,
        "POST",
        "/api/v1/rpc/ping",
        &good_host,
        &[("Authorization", "Bearer wrong-token")],
        "{}",
    )
    .await;
    assert_eq!(s_bad_tok, 401);

    // 3. Illegal Origin -> 403 across all endpoints
    for (method, path) in [
        ("GET", "/api/v1/healthz"),
        ("POST", "/api/v1/ws-ticket"),
        ("POST", "/api/v1/rpc/ping"),
        ("GET", "/api/v1/ws?ticket=kwt_fake12345678"),
    ] {
        let (st_evil, _) = raw_http_request(
            addr,
            method,
            path,
            &good_host,
            &[
                ("Authorization", &good_auth),
                ("Origin", "https://evil.example"),
            ],
            "",
        )
        .await;
        assert_eq!(st_evil, 403, "{method} {path} must reject evil Origin with 403");

        let (st_null, _) = raw_http_request(
            addr,
            method,
            path,
            &good_host,
            &[("Authorization", &good_auth), ("Origin", "null")],
            "",
        )
        .await;
        assert_eq!(st_null, 403, "{method} {path} must reject null Origin with 403");
    }

    // 4. Forged Host (DNS Rebinding) -> 403 across all endpoints
    for bad_host in ["evil.rebind.test:7890", "127.0.0.1.evil.com:7890", "0.0.0.0:7890"] {
        let (st_rebind, _) = raw_http_request(
            addr,
            "POST",
            "/api/v1/rpc/ping",
            bad_host,
            &[("Authorization", &good_auth)],
            "{}",
        )
        .await;
        assert_eq!(st_rebind, 403, "Host '{bad_host}' must be rejected with 403");
    }

    // 5. Valid loopback Origin (`http://127.0.0.1:1420` & `tauri://localhost`) succeeds
    let (st_ok_origin, body_ok) = raw_http_request(
        addr,
        "POST",
        "/api/v1/rpc/ping",
        &good_host,
        &[
            ("Authorization", &good_auth),
            ("Origin", "tauri://localhost"),
            ("Content-Type", "application/json"),
        ],
        "{}",
    )
    .await;
    assert_eq!(st_ok_origin, 200, "valid tauri origin failed: {body_ok}");
    let ping_env: Value = serde_json::from_str(&body_ok).unwrap();
    assert_eq!(ping_env["ok"], true);
    assert_eq!(ping_env["result"]["ok"], true);

    // 6. WS ticket is strictly single-use (replay -> 401) & `since_seq` catch-up works
    let e1 = kernel.event_bus.publish("test:ev", json!({ "n": 1 }));
    let e2 = kernel.event_bus.publish("test:ev", json!({ "n": 2 }));
    let e3 = kernel.event_bus.publish("test:ev", json!({ "n": 3 }));

    let ticket = mint_ticket(addr, token).await;
    let mut ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={ticket}&since_seq={}", e1.seq),
        Some(&good_host),
        Some("http://127.0.0.1:1420"),
    )
    .await
    .expect("first WS connect with valid ticket");

    let hello = ws.next_json_frame().await.unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["latestSeq"], e3.seq);
    let c2 = ws.next_json_frame().await.unwrap();
    let c3 = ws.next_json_frame().await.unwrap();
    assert_eq!(c2["type"], "event");
    assert_eq!(c2["seq"], e2.seq);
    assert_eq!(c3["type"], "event");
    assert_eq!(c3["seq"], e3.seq);

    // Replaying the same ticket MUST fail with 401!
    let replay_err = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={ticket}"),
        Some(&good_host),
        None,
    )
    .await
    .err()
    .expect("replayed ws ticket must be rejected");
    assert_eq!(replay_err.0, 401);

    // Overfill 4096 ring so `since_seq = 1` triggers `replay_gap`
    for i in 4..=4120u64 {
        kernel.event_bus.publish("test:ev", json!({ "n": i }));
    }
    let gap_ticket = mint_ticket(addr, token).await;
    let mut gap_ws = TestWsClient::connect(
        addr,
        &format!("/api/v1/ws?ticket={gap_ticket}&since_seq=1"),
        Some(&good_host),
        None,
    )
    .await
    .expect("gap ws connect");
    let _gap_hello = gap_ws.next_json_frame().await.unwrap();
    let gap_frame = gap_ws.next_json_frame().await.unwrap();
    assert_eq!(gap_frame["type"], "replay_gap");
    assert_eq!(gap_frame["expectedSeq"], 1);
    assert!(gap_frame["oldestAvailableSeq"].as_u64().unwrap() > 1);

    srv_handle.abort();
}

/* ── Test 7: Round-1 P0 Security Regression — Local-Only Blocklist, Firewall Bypass Closures & Secret Redaction ── */

#[tokio::test]
async fn test_remote_security_local_only_firewall_bypasses_and_secret_redaction() {
    let dir = tempfile::tempdir().unwrap();
    let parent_ws = dir.path().join("workspaces");
    let secret_dir = parent_ws.join("secret-repo");
    let public_dir = parent_ws.join("public-repo");
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::create_dir_all(&public_dir).unwrap();
    let secret_file = secret_dir.join("SECRET.txt");
    let public_file = public_dir.join("README.md");
    std::fs::write(&secret_file, "TOP_SECRET_CREDENTIAL=12345\n").unwrap();
    std::fs::write(&public_file, "# Public Readme\n").unwrap();

    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();

    let secret_repo = kernel
        .store
        .add_repo("secret-repo".into(), secret_dir.display().to_string())
        .unwrap();
    let _public_repo = kernel
        .store
        .add_repo("public-repo".into(), public_dir.display().to_string())
        .unwrap();
    kernel
        .store
        .set_repo_firewall(&secret_repo.id, true)
        .unwrap();

    let secret_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-fw-1",
                "slug": "Secret Thread",
                "repo": "secret-repo",
            }))
            .unwrap(),
        )
        .unwrap();

    // Seed secrets in AppSettings to verify remote redaction
    let mut settings = crate::traits::StoreApi::get_settings(kernel.store.as_ref()).unwrap();
    settings.update_gitea_token = Some("gitea-secret-tok".into());
    settings.push_webhook_url = Some("https://push.example/secret-hook".into());
    kernel.store.update_settings(settings).unwrap();

    // Seed L3 repo-scoped memory referencing secret-repo only via `scope`
    let _ = crate::traits::StoreApi::upsert_memory(
        kernel.store.as_ref(),
        &crate::types::MemoryUpsertRequest {
            id: None,
            agent_id: None,
            tier: crate::types::MemoryTier::L3,
            scope: "repo:secret-repo".into(),
            text: "Secret architectural note".into(),
            tags: vec![],
            source_repo: None,
            target_repo: None,
            enabled: Some(true),
        },
    )
    .unwrap();
    let _ = crate::traits::StoreApi::upsert_memory(
        kernel.store.as_ref(),
        &crate::types::MemoryUpsertRequest {
            id: None,
            agent_id: None,
            tier: crate::types::MemoryTier::L3,
            scope: "repo:public-repo".into(),
            text: "Public architectural note".into(),
            tags: vec![],
            source_repo: Some("public-repo".into()),
            target_repo: None,
            enabled: Some(true),
        },
    )
    .unwrap();

    // Seed pending approval on firewalled thread
    let fw_perm = AcpPermissionRequestEvent {
        request_id: "perm-fw-99".into(),
        session_id: "sess-fw-99".into(),
        thread_id: secret_thread.id.clone(),
        engine: EngineId::Claude,
        title: "Dangerous command".into(),
        description: "desc".into(),
        options: vec![],
    };
    kernel
        .event_bus
        .publish("acp:permission_request", serde_json::to_value(&fw_perm).unwrap());

    let all_scopes = vec![
        DeviceScope::Read,
        DeviceScope::Chat,
        DeviceScope::Approve,
        DeviceScope::Write,
        DeviceScope::Terminal,
        DeviceScope::Admin,
    ];

    // 1. ALL newly hardened high-risk / RCE / secret / host-FS methods MUST be rejected remotely!
    for local_only in [
        "test_acp_engine",
        "update_settings",
        "update_extended_settings",
        "upsert_shared_bot",
        "delete_shared_bot",
        "save_bot_disk_profile",
        "toggle_extension_install",
        "toggle_extension_connect",
        "ext_read_bundle",
        "probe_external_mcp_server",
        "list_external_mcp_servers",
        "account_get_state",
        "account_probe_server",
        "account_refresh",
        "add_repo",
        "remove_repo",
        "init_local_project",
        "inspect_local_paths",
        "save_thread",
        "git_push_current_branch",
        "git_create_pr",
        "git_discard_file",
        "git_discard_hunk",
        "worktree_remove",
        "mesh_open_tunnel",
        "mesh_sync_now",
        "mesh_take_over_thread",
        "clear_runtime_logs",
    ] {
        let err = KernelRpc::dispatch(&kernel, local_only, json!({}), &all_scopes)
            .await
            .expect_err(&format!("{local_only} must be forbidden remotely"))
            .to_string();
        assert!(
            err.contains("FORBIDDEN"),
            "{local_only} expected FORBIDDEN error, got: {err}"
        );
    }

    // 2. `read_local_file` bypass attempts (`file://`, `:1`, `../` + `baseDir`, bare relative) ALL blocked!
    for params in [
        json!({ "path": format!("file://{}", secret_file.display()) }),
        json!({ "path": format!("{}:1", secret_file.display()) }),
        json!({ "path": "../secret-repo/SECRET.txt", "baseDir": public_dir.display().to_string() }),
        json!({ "path": "SECRET.txt" }),
    ] {
        let res = KernelRpc::dispatch(&kernel, "read_local_file", params.clone(), &all_scopes).await;
        assert!(
            res.is_err(),
            "remote read_local_file bypass must fail for params={params}"
        );
    }

    // 3. `workspace_write_file` via `repoRoot` targeting firewalled repo MUST be blocked!
    let write_bypass = KernelRpc::dispatch(
        &kernel,
        "workspace_write_file",
        json!({
            "path": "NEW.txt",
            "content": "pwn",
            "repoRoot": secret_dir.display().to_string()
        }),
        &all_scopes,
    )
    .await;
    assert!(
        write_bypass.is_err(),
        "remote workspace_write_file with firewalled repoRoot must fail"
    );

    // 4. Ancestor directory scan (`parent_ws`) MUST be blocked!
    let ancestor_scan = KernelRpc::dispatch(
        &kernel,
        "workspace_list_tree",
        json!({ "rootPath": parent_ws.display().to_string() }),
        &all_scopes,
    )
    .await;
    assert!(
        ancestor_scan.is_err(),
        "remote ancestor directory scan above firewalled repo must fail"
    );

    // 5. `create_thread` hijacking an existing firewalled thread ID MUST be blocked!
    let hijack = KernelRpc::dispatch(
        &kernel,
        "create_thread",
        json!({ "req": { "id": "thr-fw-1", "slug": "hijacked", "repo": "public-repo" } }),
        &all_scopes,
    )
    .await;
    assert!(
        hijack
            .unwrap_err()
            .to_string()
            .contains("FIREWALL_LOCAL_ONLY"),
        "remote create_thread ID hijack of firewalled thread must be blocked"
    );

    // 6. `send_acp_prompt` attachment pointing inside firewalled repo MUST be blocked!
    let att_bypass = KernelRpc::dispatch(
        &kernel,
        "send_acp_prompt",
        json!({
            "req": {
                "threadId": "nonexistent-public",
                "prompt": "read this",
                "attachments": [{ "path": secret_file.display().to_string() }]
            }
        }),
        &all_scopes,
    )
    .await;
    assert!(
        att_bypass
            .unwrap_err()
            .to_string()
            .contains("FIREWALL_LOCAL_ONLY"),
        "remote prompt attachment referencing firewalled file must be blocked"
    );

    // 7. `query_memories` filters out scope-only L3 firewalled memories!
    let mems = KernelRpc::dispatch(
        &kernel,
        "query_memories",
        json!({ "req": { "limit": 50 } }),
        &all_scopes,
    )
    .await
    .unwrap();
    let mem_texts: Vec<&str> = mems
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["text"].as_str())
        .collect();
    assert!(mem_texts.contains(&"Public architectural note"));
    assert!(!mem_texts.contains(&"Secret architectural note"));

    // 8. `get_settings` and `bootstrap_state` redact secrets for remote callers!
    let remote_settings = KernelRpc::dispatch(&kernel, "get_settings", json!({}), &all_scopes)
        .await
        .unwrap();
    assert!(remote_settings.get("updateGiteaToken").is_none());
    assert!(remote_settings.get("pushWebhookUrl").is_none());

    let remote_boot = KernelRpc::dispatch(&kernel, "bootstrap_state", json!({}), &all_scopes)
        .await
        .unwrap();
    assert!(remote_boot["settings"].get("updateGiteaToken").is_none());
    assert!(remote_boot["settings"].get("pushWebhookUrl").is_none());

    // 9. `get_pending_approvals` filters firewalled thread, and `respond_acp_permission` blocks its `requestId`!
    let remote_approvals =
        KernelRpc::dispatch(&kernel, "get_pending_approvals", json!({}), &all_scopes)
            .await
            .unwrap();
    assert_eq!(remote_approvals.as_array().unwrap().len(), 0);
    let perm_hijack = KernelRpc::dispatch(
        &kernel,
        "respond_acp_permission",
        json!({ "requestId": "perm-fw-99", "optionId": "allow" }),
        &all_scopes,
    )
    .await;
    assert!(
        perm_hijack
            .unwrap_err()
            .to_string()
            .contains("FIREWALL_LOCAL_ONLY"),
        "remote respond_acp_permission on firewalled requestId must fail"
    );

    // 10. `should_suppress_remote_event` drops live events referencing firewalled threads or paths!
    assert!(
        crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "todo:updated",
            &json!({ "todo": { "threadId": "thr-fw-1", "title": "secret" } }),
        )
        .await
    );
    assert!(
        crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "workspace:files_changed",
            &json!({ "repoPath": secret_dir.display().to_string(), "paths": [secret_file.display().to_string()] }),
        )
        .await
    );
    assert!(
        !crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "workspace:files_changed",
            &json!({ "repoPath": public_dir.display().to_string(), "paths": [public_file.display().to_string()] }),
        )
        .await
    );
}

/* ── Test 8: Concurrent SeqEventBus Atomic Monotonic Ordering & Zero-Race Snapshot ── */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_concurrent_event_bus_publish_monotonic_seq_and_atomic_snapshot() {
    let bus = Arc::new(crate::remote::SeqEventBus::new(4096));
    let (initial_latest, _replay, mut rx) = bus.subscribe_from_snapshot(u64::MAX);
    assert_eq!(initial_latest, 0);

    let mut handles = Vec::new();
    for worker in 0..8u64 {
        let bus_c = bus.clone();
        handles.push(tokio::spawn(async move {
            for i in 0..200u64 {
                bus_c.publish("concurrent:test", json!({ "w": worker, "i": i }));
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    let expected_total = 8 * 200u64;
    assert_eq!(bus.latest_seq(), expected_total);

    let mut prev = 0u64;
    for _ in 0..expected_total {
        let ev = rx.recv().await.expect("must receive every published event");
        assert_eq!(
            ev.seq,
            prev + 1,
            "broadcast events must arrive in strictly monotonic order"
        );
        prev = ev.seq;
    }

    // Ring buffer must also be strictly ordered
    let (latest_snap, replay_all, _rx2) = bus.subscribe_from_snapshot(0);
    assert_eq!(latest_snap, expected_total);
    match replay_all {
        crate::remote::event_bus::ReplayOutcome::Events(events) => {
            assert_eq!(events.len(), expected_total as usize);
            for (idx, ev) in events.iter().enumerate() {
                assert_eq!(ev.seq, (idx as u64) + 1);
            }
        }
        other => panic!("expected full replay, got {other:?}"),
    }
}

/* ── Test 9: PtySubscriberQueue Emits Zero Stale Pre-Lag Chunks After pty_lagged ── */

#[tokio::test]
async fn test_pty_stream_zero_stale_chunks_after_lagged() {
    let hub = Arc::new(crate::control_plane::PtyStreamHub::new(4096));
    let sub = hub.watch("pty-stale-check");

    // Push 3 x 1500B = 4500B (> 4096B soft limit): first 2 chunks are queued, 3rd overflows and MUST flush stale chunks!
    let chunk_a = "A".repeat(1500);
    let chunk_b = "B".repeat(1500);
    let chunk_c = "C".repeat(1500);
    hub.publish_output("pty-stale-check", &chunk_a);
    hub.publish_output("pty-stale-check", &chunk_b);
    hub.publish_output("pty-stale-check", &chunk_c);
    // Push fresh post-lag chunk
    let chunk_d = "D_FRESH";
    hub.publish_output("pty-stale-check", chunk_d);

    let first = sub.recv().await.unwrap();
    match first {
        crate::control_plane::PtyStreamEvent::Lagged {
            dropped_bytes,
            dropped_frames,
            ..
        } => {
            assert_eq!(dropped_bytes, 4500);
            assert_eq!(dropped_frames, 3);
        }
        other => panic!("expected Lagged first, got {other:?}"),
    }

    let second = sub.recv().await.unwrap();
    match second {
        crate::control_plane::PtyStreamEvent::Output { data, .. } => {
            assert_eq!(
                &*data, "D_FRESH",
                "no stale pre-lag chunks may arrive after pty_lagged"
            );
        }
        other => panic!("expected fresh post-lag Output, got {other:?}"),
    }
}

/* ── Test 10: Host/Origin Edge Cases + Idempotency Key Cap & Leader-Abort Re-Election ── */

#[tokio::test]
async fn test_host_origin_edge_cases_and_idempotency_leader_abort() {
    use crate::control_plane::{validate_loopback_host, validate_origin};
    use axum::http::{header, HeaderMap, HeaderValue};

    // Valid loopback hosts
    for ok_host in ["127.0.0.1:7890", "LOCALHOST:7890", "[::1]:7890", "[::1]"] {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_str(ok_host).unwrap());
        assert!(
            validate_loopback_host(&h).is_ok(),
            "valid host '{ok_host}' must pass"
        );
    }

    // Malformed / smuggling hosts
    for bad_host in [
        "::1:7890",
        "127.0.0.1:+80",
        "localhost.evil.com:7890",
        "localhost.:7890",
    ] {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_str(bad_host).unwrap());
        assert!(
            validate_loopback_host(&h).is_err(),
            "malformed host '{bad_host}' must be rejected"
        );
    }

    // Duplicate Host / Origin headers MUST be rejected
    let mut dup_host = HeaderMap::new();
    dup_host.append(header::HOST, HeaderValue::from_static("127.0.0.1:7890"));
    dup_host.append(header::HOST, HeaderValue::from_static("evil.example:7890"));
    assert!(validate_loopback_host(&dup_host).is_err());

    let mut dup_origin = HeaderMap::new();
    dup_origin.append(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:1420"));
    dup_origin.append(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
    assert!(validate_origin(&dup_origin, &[]).is_err());

    // Idempotency leader-abort re-election + oversized value skip-cache
    let map = Arc::new(InFlightIdempotencyMap::new(16, Duration::from_secs(60)));
    let leader_guard = match map.acquire("abort-key").await {
        IdempotencyAcquire::Leader(g) => g,
        IdempotencyAcquire::Cached(_) => panic!("expected leader"),
    };
    let map_c = map.clone();
    let follower = tokio::spawn(async move { map_c.acquire("abort-key").await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Drop leader without complete() -> follower MUST be re-elected as Leader!
    drop(leader_guard);
    let elected = follower.await.unwrap();
    match elected {
        IdempotencyAcquire::Leader(g2) => g2.complete(json!({ "recovered": true })),
        IdempotencyAcquire::Cached(_) => panic!("follower must be re-elected after leader abort"),
    }
    match map.acquire("abort-key").await {
        IdempotencyAcquire::Cached(v) => assert_eq!(v["recovered"], true),
        IdempotencyAcquire::Leader(_) => panic!("expected cached recovered result"),
    }

    // Oversized response (> 256 KiB) must NOT stay retained in cache
    let huge = json!({ "blob": "X".repeat(300 * 1024) });
    if let IdempotencyAcquire::Leader(g) = map.acquire("huge-key").await {
        g.complete(huge);
    }
    assert!(
        matches!(map.acquire("huge-key").await, IdempotencyAcquire::Leader(_)),
        "oversized result must not be retained in memory cache"
    );
}

/* ── Test 11: Round-2 P0/P1 Security Regressions (Diagnostics/Prompts Keys, Rules/Bot/TodoRef/RepoPath/MemoryID) ── */

#[tokio::test]
async fn test_round2_p0_remote_firewall_and_confinement_regressions() {
    let dir = tempfile::tempdir().unwrap();
    let secret_dir = dir.path().join("secret-vault-repo");
    let public_dir = dir.path().join("public-repo");
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::create_dir_all(&public_dir).unwrap();

    let logs = Arc::new(LogRingBuffer::default_capacity());
    logs.push(crate::types::DiagnosticLogEntry {
        timestamp: "2026-12-24T00:00:00Z".to_string(),
        level: "INFO".to_string(),
        target: "keel::test".to_string(),
        message: "public diagnostic line".to_string(),
    });
    logs.push(crate::types::DiagnosticLogEntry {
        timestamp: "2026-12-24T00:00:01Z".to_string(),
        level: "INFO".to_string(),
        target: "keel::test".to_string(),
        message: format!("secret-vault-repo leak at {}", secret_dir.display()),
    });
    let kernel = KernelServices::open_in_dir(dir.path().to_path_buf(), logs, None).unwrap();

    let secret_repo = kernel
        .store
        .add_repo("secret-vault-repo".into(), secret_dir.display().to_string())
        .unwrap();
    let _public_repo = kernel
        .store
        .add_repo("public-repo".into(), public_dir.display().to_string())
        .unwrap();
    kernel
        .store
        .set_repo_firewall(&secret_repo.id, true)
        .unwrap();

    let secret_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r2-fw",
                "slug": "Secret R2 Thread",
                "repo": "secret-vault-repo",
            }))
            .unwrap(),
        )
        .unwrap();

    // Seed firewalled bot todo (seq = 1)
    let fw_todo = kernel
        .store
        .bot_todo_create(crate::types::CreateBotTodoParams {
            bot_id: "bot-fw".into(),
            bot_handle: "@secbot".into(),
            bot_name: "SecBot".into(),
            thread_id: secret_thread.id.clone(),
            repo_id: Some(secret_repo.id.clone()),
            title: "Secret Todo Task".into(),
            acceptance_criteria: "secret".into(),
            status: None,
            priority: None,
            created_by: Some("user".into()),
            actor_id: None,
            actor_name: None,
            actor_handle: None,
            initial_body: None,
            child_thread_id: None,
            question_set_id: None,
            client_op_id: None,
            firewall_tainted: true,
        })
        .unwrap();
    assert_eq!(fw_todo.detail.todo.seq, 1);

    // Seed firewalled shared bot and public shared bot
    let _ = kernel
        .store
        .upsert_shared_bot(
            serde_json::from_value(json!({
                "id": "bot-fw-1",
                "name": "Secret Bot",
                "handle": "@secbot",
                "engine": "claude",
                "scopeSummary": "secret-vault-repo",
                "threadId": secret_thread.id,
            }))
            .unwrap(),
        )
        .unwrap();
    let _ = kernel
        .store
        .upsert_shared_bot(
            serde_json::from_value(json!({
                "id": "bot-pub-1",
                "name": "Public Bot",
                "handle": "@pubbot",
                "engine": "claude",
                "scopeSummary": "public-repo",
            }))
            .unwrap(),
        )
        .unwrap();

    // Seed firewalled memory to test `upsert_memory` ID hijack protection
    let fw_mem = crate::traits::StoreApi::upsert_memory(
        kernel.store.as_ref(),
        &crate::types::MemoryUpsertRequest {
            id: None,
            agent_id: None,
            tier: crate::types::MemoryTier::L3,
            scope: "repo:secret-vault-repo".into(),
            text: "Confidential".into(),
            tags: vec![],
            source_repo: Some("secret-vault-repo".into()),
            target_repo: None,
            enabled: Some(true),
        },
    )
    .unwrap();

    let all_scopes = vec![
        DeviceScope::Read,
        DeviceScope::Chat,
        DeviceScope::Approve,
        DeviceScope::Write,
        DeviceScope::Terminal,
        DeviceScope::Admin,
    ];

    // P0-2 / P0-4 / P1-1: Newly locked-down host-local methods rejected remotely
    for m in [
        "list_rules_and_skills",
        "read_rule_or_skill",
        "read_bot_disk_profile",
        "revoke_paired_device",
    ] {
        let err = KernelRpc::dispatch(&kernel, m, json!({}), &all_scopes)
            .await
            .expect_err(&format!("{m} must be forbidden remotely"))
            .to_string();
        assert!(err.contains("FORBIDDEN"), "{m} got: {err}");
    }

    // P0-1: `get_runtime_diagnostics` filters `recentLogs` (real camelCase key!)
    let diag = KernelRpc::dispatch(&kernel, "get_runtime_diagnostics", json!({}), &all_scopes)
        .await
        .unwrap();
    let recent_logs = diag["recentLogs"].as_array().unwrap();
    assert!(
        recent_logs
            .iter()
            .all(|e| !e["message"].as_str().unwrap_or("").contains("secret-vault-repo")),
        "firewalled log line must be stripped from recentLogs"
    );
    assert!(
        recent_logs
            .iter()
            .any(|e| e["message"].as_str() == Some("public diagnostic line")),
        "public diagnostic line should remain"
    );

    // P0-1: `get_starter_prompts` filters `items` (real key!)
    let prompts = KernelRpc::dispatch(
        &kernel,
        "get_starter_prompts",
        json!({ "req": { "repoId": "__global__" } }),
        &all_scopes,
    )
    .await
    .unwrap();
    let items = prompts["items"].as_array().unwrap();
    assert!(
        items.iter().all(|it| {
            it.get("targetRepoId").and_then(Value::as_str) != Some(secret_repo.id.as_str())
                && it.get("targetThreadId").and_then(Value::as_str) != Some("thr-r2-fw")
                && !it["title"]
                    .as_str()
                    .unwrap_or("")
                    .contains("secret-vault-repo")
        }),
        "firewalled starter prompts must be filtered from items"
    );

    // P0-3: Non-canonical `todoRef` (`"01"`, `"# 1"`, `"#01"`) & wildcard `"all"` blocked remotely!
    for bad_ref in ["01", "# 1", "#01", "# 001"] {
        let err = KernelRpc::dispatch(
            &kernel,
            "get_bot_todo_detail",
            json!({ "todoRef": bad_ref }),
            &all_scopes,
        )
        .await
        .expect_err(&format!("todoRef '{bad_ref}' must be blocked remotely"))
        .to_string();
        assert!(err.contains("FIREWALL_LOCAL_ONLY"), "got: {err}");
    }
    let all_err = KernelRpc::dispatch(
        &kernel,
        "mark_bot_todo_deliverable_read",
        json!({ "todoRef": "all" }),
        &all_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(all_err.contains("FIREWALL_LOCAL_ONLY"), "got: {all_err}");

    // P0-4: `list_shared_bots` filters firewalled bot, and bot handle params with/without `@` are blocked!
    let remote_bots = KernelRpc::dispatch(&kernel, "list_shared_bots", json!({}), &all_scopes)
        .await
        .unwrap();
    let bot_ids: Vec<&str> = remote_bots
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    assert!(bot_ids.contains(&"bot-pub-1"));
    assert!(!bot_ids.contains(&"bot-fw-1"));

    for handle_val in ["@secbot", "secbot", "SECBOT"] {
        let err = KernelRpc::dispatch(
            &kernel,
            "handoff_thread",
            json!({ "req": { "sourceThreadId": "pub", "targetBot": handle_val, "summary": "x" } }),
            &all_scopes,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("FIREWALL_LOCAL_ONLY"), "handle={handle_val} got: {err}");
    }

    // P0-5: `delegate_child_task` passing firewalled repo by filesystem path is blocked!
    let repo_path_err = KernelRpc::dispatch(
        &kernel,
        "delegate_child_task",
        json!({
            "req": {
                "parentThreadId": "pub-thread",
                "prompt": "inspect",
                "repo": secret_dir.display().to_string()
            }
        }),
        &all_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(repo_path_err.contains("FIREWALL_LOCAL_ONLY"), "got: {repo_path_err}");

    // P0-5: `upsert_memory` hijacking existing firewalled memory `id` is blocked!
    let mem_hijack = KernelRpc::dispatch(
        &kernel,
        "upsert_memory",
        json!({
            "req": {
                "id": fw_mem.id,
                "tier": "L3",
                "scope": "global",
                "text": "overwritten"
            }
        }),
        &all_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(mem_hijack.contains("FIREWALL_LOCAL_ONLY"), "got: {mem_hijack}");

    // P2-1 & P2-2: Remote `pty_spawn` with empty cwd & wildcard `workspace_watch_stop({})` blocked!
    let pty_empty = KernelRpc::dispatch(
        &kernel,
        "pty_spawn",
        json!({ "req": { "sessionKey": "k-empty", "cwd": "" } }),
        &all_scopes,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(pty_empty.contains("FORBIDDEN"), "got: {pty_empty}");

    let watch_stop_all = KernelRpc::dispatch(&kernel, "workspace_watch_stop", json!({}), &all_scopes)
        .await
        .unwrap_err()
        .to_string();
    assert!(watch_stop_all.contains("FIREWALL_LOCAL_ONLY"), "got: {watch_stop_all}");
}

/* ── Test 12: Round-3 P0/P1 Regressions (Epoch Fail-Closed, Bot Mention/DelegatedHandle, Remote Path Confinement, Null Watch Stop) ── */

#[tokio::test]
async fn test_round3_p0_p1_epoch_bot_mention_confinement_and_watch_regressions() {
    let data_dir = tempfile::tempdir().unwrap();
    let ws_dir = tempfile::tempdir().unwrap();
    let outside_dir = tempfile::tempdir().unwrap();
    let secret_dir = ws_dir.path().join("secret-r3-repo");
    let public_dir = ws_dir.path().join("public-r3-repo");
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::create_dir_all(&public_dir).unwrap();
    std::fs::create_dir_all(data_dir.path().join("bots")).unwrap();

    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(data_dir.path().to_path_buf(), logs, None).unwrap();

    // P0-1: Atomic `firewall_epoch` bumps immediately on repo/thread/taint/bot mutations!
    let e0 = kernel.store.firewall_epoch();
    let secret_repo = kernel
        .store
        .add_repo("secret-r3-repo".into(), secret_dir.display().to_string())
        .unwrap();
    let e1 = kernel.store.firewall_epoch();
    assert!(e1 > e0, "add_repo must bump firewall_epoch");

    let _public_repo = kernel
        .store
        .add_repo("public-r3-repo".into(), public_dir.display().to_string())
        .unwrap();
    kernel
        .store
        .set_repo_firewall(&secret_repo.id, true)
        .unwrap();
    let e2 = kernel.store.firewall_epoch();
    assert!(e2 > e1, "set_repo_firewall must bump firewall_epoch");

    let fw_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r3-fw",
                "slug": "R3 Secret Thread",
                "repo": "secret-r3-repo",
            }))
            .unwrap(),
        )
        .unwrap();
    let e3 = kernel.store.firewall_epoch();
    assert!(e3 > e2, "create_thread must bump firewall_epoch");

    let pub_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r3-pub",
                "slug": "R3 Public Thread",
                "repo": "public-r3-repo",
            }))
            .unwrap(),
        )
        .unwrap();
    kernel
        .store
        .set_thread_firewall_tainted(&pub_thread.id, false)
        .unwrap();
    let e4 = kernel.store.firewall_epoch();
    assert!(e4 > e3, "set_thread_firewall_tainted must bump firewall_epoch");

    // Verify `has_unknown_thread_in_event` catches unseen threads immediately (fail-closed)
    let snap = crate::control_plane::dispatcher::FirewallSnapshot::load_async(&kernel).await;
    assert!(!snap.has_unknown_thread_in_event(&json!({ "threadId": fw_thread.id })));
    assert!(snap.has_unknown_thread_in_event(&json!({ "threadId": "thr-unseen-new" })));

    // P0-2: Mixed-case bot ID + `mention` + `delegatedAgentHandle` blocked remotely!
    let _ = kernel
        .store
        .upsert_shared_bot(
            serde_json::from_value(json!({
                "id": "BotMixedCase-R3",
                "name": "Secret Bot R3",
                "handle": "@r3secbot",
                "engine": "claude",
                "scopeSummary": "secret-r3-repo",
                "threadId": fw_thread.id,
            }))
            .unwrap(),
        )
        .unwrap();

    let all_scopes = vec![
        DeviceScope::Read,
        DeviceScope::Chat,
        DeviceScope::Approve,
        DeviceScope::Write,
        DeviceScope::Terminal,
        DeviceScope::Admin,
    ];

    for (method, params) in [
        (
            "send_acp_prompt",
            json!({ "req": { "threadId": "thr-r3-pub", "engine": "CLAUDE", "text": "hi", "mention": "@r3secbot" } }),
        ),
        (
            "enqueue_thread_prompt",
            json!({ "req": { "threadId": "thr-r3-pub", "engine": "CLAUDE", "text": "hi", "mention": "botmixedcase-r3" } }),
        ),
        (
            "create_thread",
            json!({ "req": { "slug": "trojan", "repo": "global", "delegatedAgentHandle": "@r3secbot" } }),
        ),
        (
            "patch_thread_ui_meta",
            json!({ "threadId": "thr-r3-pub", "patch": { "delegatedAgentHandle": "BOTMIXEDCASE-R3" } }),
        ),
    ] {
        let err = KernelRpc::dispatch(&kernel, method, params, &all_scopes)
            .await
            .expect_err(&format!("{method} with firewalled bot ref must fail"))
            .to_string();
        assert!(err.contains("FIREWALL_LOCAL_ONLY"), "{method} got: {err}");
    }

    // P0-3: Remote `patch_thread_ui_meta(worktreePath)` & `start_acp_session(cwd)` CANNOT poison `allowed_roots` with `data_dir` or outside paths!
    for bad_target in [
        data_dir.path().display().to_string(),
        data_dir.path().join("bots").display().to_string(),
        outside_dir.path().display().to_string(),
    ] {
        let poison_wt = KernelRpc::dispatch(
            &kernel,
            "patch_thread_ui_meta",
            json!({
                "threadId": "thr-r3-pub",
                "patch": { "worktreePath": bad_target }
            }),
            &all_scopes,
        )
        .await
        .expect_err("remote patch_thread_ui_meta targeting unauthorized dir must fail")
        .to_string();
        assert!(poison_wt.contains("FORBIDDEN"), "got: {poison_wt}");
    }

    let poison_acp = KernelRpc::dispatch(
        &kernel,
        "start_acp_session",
        json!({
            "threadId": "thr-r3-pub",
            "engine": "CLAUDE",
            "cwd": data_dir.path().display().to_string()
        }),
        &all_scopes,
    )
    .await
    .expect_err("remote start_acp_session targeting data_dir must fail")
    .to_string();
    assert!(poison_acp.contains("FORBIDDEN"), "got: {poison_acp}");

    let poison_prompt_cwd = KernelRpc::dispatch(
        &kernel,
        "send_acp_prompt",
        json!({
            "req": {
                "threadId": "thr-r3-pub",
                "engine": "CLAUDE",
                "text": "hi",
                "cwd": outside_dir.path().display().to_string()
            }
        }),
        &all_scopes,
    )
    .await
    .expect_err("remote send_acp_prompt with outside cwd must fail")
    .to_string();
    assert!(poison_prompt_cwd.contains("FORBIDDEN"), "got: {poison_prompt_cwd}");

    // P1-1: `workspace_watch_stop` with `params: Value::Null` is blocked when firewalled repos exist!
    let watch_stop_null = KernelRpc::dispatch(&kernel, "workspace_watch_stop", Value::Null, &all_scopes)
        .await
        .expect_err("remote workspace_watch_stop(null) must be blocked")
        .to_string();
    assert!(watch_stop_null.contains("FIREWALL_LOCAL_ONLY"), "got: {watch_stop_null}");

    // P2-1: `should_suppress_remote_event` catches `changedPaths` on `workspace:files_changed`!
    assert!(
        crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "workspace:files_changed",
            &json!({ "changedPaths": [secret_dir.join("a.rs").display().to_string()] }),
        )
        .await
    );
}

/* ── Test 13: Round-4 P0/P1 Regressions (UI `boundRepos` Bots, `list_child_threads`, Epoch Dedup/Bind, Config/Title `cwd`) ── */

#[tokio::test]
async fn test_round4_p0_p1_bound_repos_child_threads_and_acp_cwd_regressions() {
    let data_dir = tempfile::tempdir().unwrap();
    let ws_dir = tempfile::tempdir().unwrap();
    let outside_dir = tempfile::tempdir().unwrap();
    let secret_dir = ws_dir.path().join("secret-r4-repo");
    let public_dir = ws_dir.path().join("public-r4-repo");
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::create_dir_all(&public_dir).unwrap();

    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(data_dir.path().to_path_buf(), logs, None).unwrap();

    let secret_repo = kernel
        .store
        .add_repo("secret-r4-repo".into(), secret_dir.display().to_string())
        .unwrap();
    let _public_repo = kernel
        .store
        .add_repo("public-r4-repo".into(), public_dir.display().to_string())
        .unwrap();
    kernel
        .store
        .set_repo_firewall(&secret_repo.id, true)
        .unwrap();

    // P0-1: UI-created bot stores binding ONLY in `<!--keel-orca-bot:v1:{"boundRepos":[...]}-->`
    // with `scopeSummary: "工作区 1"` and `threadId: None`!
    let ui_desc = format!(
        "Secret auditor\n<!--keel-orca-bot:v1:{{\"boundRepos\":[\"{}\"]}}-->",
        secret_repo.id
    );
    let _ = kernel
        .store
        .upsert_shared_bot(
            serde_json::from_value(json!({
                "id": "bot-ui-fw",
                "name": "UI Firewalled Bot",
                "handle": "@uifwbot",
                "description": ui_desc,
                "engine": "CLAUDE",
                "scopeSummary": "工作区 1",
            }))
            .unwrap(),
        )
        .unwrap();
    let _ = kernel
        .store
        .upsert_shared_bot(
            serde_json::from_value(json!({
                "id": "bot-ui-pub",
                "name": "UI Public Bot",
                "handle": "@uipubbot",
                "description": "Public helper",
                "engine": "CLAUDE",
                "scopeSummary": "工作区 1",
            }))
            .unwrap(),
        )
        .unwrap();

    // P0-2: Public parent thread with one public child thread and one firewalled child thread
    let parent_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r4-parent",
                "slug": "Public Parent",
                "repo": "public-r4-repo",
            }))
            .unwrap(),
        )
        .unwrap();
    let _pub_child = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r4-child-pub",
                "slug": "Public Child",
                "repo": "public-r4-repo",
            }))
            .unwrap(),
        )
        .unwrap();
    let _fw_child = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r4-child-fw",
                "slug": "Firewalled Child",
                "repo": "secret-r4-repo",
            }))
            .unwrap(),
        )
        .unwrap();
    {
        let conn = kernel.store.lock_conn().unwrap();
        conn.execute(
            "UPDATE threads SET parent_thread_id = ?1 WHERE id IN ('thr-r4-child-pub', 'thr-r4-child-fw')",
            rusqlite::params![&parent_thread.id],
        )
        .unwrap();
    }
    kernel.store.bump_firewall_epoch();

    let all_scopes = vec![
        DeviceScope::Read,
        DeviceScope::Chat,
        DeviceScope::Approve,
        DeviceScope::Write,
        DeviceScope::Terminal,
        DeviceScope::Admin,
    ];

    // P0-1a: `list_shared_bots` hides UI-created `boundRepos` firewalled bot
    let bots = KernelRpc::dispatch(&kernel, "list_shared_bots", json!({}), &all_scopes)
        .await
        .unwrap();
    let bot_ids: Vec<&str> = bots
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str())
        .collect();
    assert!(bot_ids.contains(&"bot-ui-pub"));
    assert!(!bot_ids.contains(&"bot-ui-fw"));

    // P0-1b: Remote execution / mention / delegation targeting `@uifwbot` or `bot-ui-fw` is blocked!
    for (method, params) in [
        (
            "send_acp_prompt",
            json!({ "req": { "threadId": "thr-r4-parent", "engine": "CLAUDE", "text": "go", "mention": "@uifwbot" } }),
        ),
        (
            "delegate_child_task",
            json!({ "req": { "parentThreadId": "thr-r4-parent", "prompt": "go", "agentHandle": "@uifwbot" } }),
        ),
        ("run_shared_bot", json!({ "botId": "bot-ui-fw" })),
        ("execute_shared_bot_live", json!({ "botId": "bot-ui-fw" })),
    ] {
        let err = KernelRpc::dispatch(&kernel, method, params, &all_scopes)
            .await
            .expect_err(&format!("{method} on boundRepos firewalled bot must fail"))
            .to_string();
        assert!(err.contains("FIREWALL_LOCAL_ONLY"), "{method} got: {err}");
    }

    // P0-2: Local `list_child_threads` sees both children; remote filters out firewalled child!
    let local_children = ControlPlaneRpc::dispatch_local(
        &kernel,
        "list_child_threads",
        json!({ "parentThreadId": parent_thread.id }),
    )
    .await
    .unwrap();
    assert_eq!(local_children.as_array().unwrap().len(), 2);

    let children = KernelRpc::dispatch(
        &kernel,
        "list_child_threads",
        json!({ "parentThreadId": parent_thread.id }),
        &[DeviceScope::Read],
    )
    .await
    .unwrap();
    let child_ids: Vec<&str> = children
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert!(child_ids.contains(&"thr-r4-child-pub"));
    assert!(
        !child_ids.contains(&"thr-r4-child-fw"),
        "firewalled child thread must be filtered from list_child_threads"
    );

    // P1-1: `set_shared_bot_thread_id` bumps `firewall_epoch`
    let before_bind = kernel.store.firewall_epoch();
    kernel
        .store
        .set_shared_bot_thread_id("bot-ui-pub", &parent_thread.id)
        .unwrap();
    assert!(
        kernel.store.firewall_epoch() > before_bind,
        "set_shared_bot_thread_id must bump firewall_epoch"
    );

    // P1-2: `get_acp_config_options` & `summarize_thread_title` confine remote `cwd`!
    let cfg_err = KernelRpc::dispatch(
        &kernel,
        "get_acp_config_options",
        json!({ "engine": "CLAUDE", "cwd": data_dir.path().display().to_string(), "refresh": true }),
        &[DeviceScope::Read],
    )
    .await
    .expect_err("remote get_acp_config_options targeting data_dir must fail")
    .to_string();
    assert!(cfg_err.contains("FORBIDDEN"), "got: {cfg_err}");

    let title_err = KernelRpc::dispatch(
        &kernel,
        "summarize_thread_title",
        json!({
            "req": {
                "threadId": "thr-r4-parent",
                "engine": "CLAUDE",
                "userPrompt": "hello",
                "cwd": outside_dir.path().display().to_string()
            }
        }),
        &all_scopes,
    )
    .await
    .expect_err("remote summarize_thread_title targeting outside_dir must fail")
    .to_string();
    assert!(title_err.contains("FORBIDDEN"), "got: {title_err}");
}

/* ── Test 14: Round-5 P0/P1 Regressions (Firewalled Bot Todos, Synthetic Thread Unwrap, Bot Home Thread Propagation, set_acp_config_option Guard) ── */

#[tokio::test]
async fn test_round5_p0_p1_bot_todos_synthetic_threads_and_config_option_regressions() {
    let data_dir = tempfile::tempdir().unwrap();
    let ws_dir = tempfile::tempdir().unwrap();
    let outside_dir = tempfile::tempdir().unwrap();
    let secret_dir = ws_dir.path().join("secret-r5-repo");
    let public_dir = ws_dir.path().join("public-r5-repo");
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::create_dir_all(&public_dir).unwrap();

    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(data_dir.path().to_path_buf(), logs, None).unwrap();

    let secret_repo = kernel
        .store
        .add_repo("secret-r5-repo".into(), secret_dir.display().to_string())
        .unwrap();
    let _public_repo = kernel
        .store
        .add_repo("public-r5-repo".into(), public_dir.display().to_string())
        .unwrap();
    kernel
        .store
        .set_repo_firewall(&secret_repo.id, true)
        .unwrap();

    // P1-3: Global thread bound ONLY via `shared_bots.thread_id` (no `delegated_agent_handle`, repo="global")
    let bot_home_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r5-bot-home",
                "slug": "R5 Bot Home",
                "repo": "global",
            }))
            .unwrap(),
        )
        .unwrap();
    let fw_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r5-secret",
                "slug": "R5 Secret",
                "repo": "secret-r5-repo",
            }))
            .unwrap(),
        )
        .unwrap();
    let pub_thread = kernel
        .store
        .create_thread(
            serde_json::from_value(json!({
                "id": "thr-r5-pub",
                "slug": "R5 Public",
                "repo": "public-r5-repo",
            }))
            .unwrap(),
        )
        .unwrap();

    let ui_desc = format!(
        "Auditor\n<!--keel-orca-bot:v1:{{\"boundRepos\":[\"{}\"]}}-->",
        secret_repo.id
    );
    let _ = kernel
        .store
        .upsert_shared_bot(
            serde_json::from_value(json!({
                "id": "bot-r5-fw",
                "name": "R5 Firewalled Bot",
                "handle": "@r5fwbot",
                "description": ui_desc,
                "engine": "CLAUDE",
                "scopeSummary": "工作区 1",
                "threadId": bot_home_thread.id,
            }))
            .unwrap(),
        )
        .unwrap();

    // P0-1: Create an untainted Bot Board todo for `bot-r5-fw` (`repo_id: None`, `firewall_tainted: false`)
    let todo = kernel
        .store
        .bot_todo_create(crate::types::CreateBotTodoParams {
            bot_id: "bot-r5-fw".into(),
            bot_handle: "@r5fwbot".into(),
            bot_name: "R5 Firewalled Bot".into(),
            thread_id: "bot-board:bot-r5-fw".into(),
            repo_id: None,
            title: "Audit secret repo".into(),
            acceptance_criteria: "none".into(),
            status: None,
            priority: None,
            created_by: Some("user".into()),
            actor_id: None,
            actor_name: None,
            actor_handle: None,
            initial_body: None,
            child_thread_id: None,
            question_set_id: None,
            client_op_id: None,
            firewall_tainted: false,
        })
        .unwrap();
    let seq_ref = format!("#{}", todo.detail.todo.seq);

    let all_scopes = vec![
        DeviceScope::Read,
        DeviceScope::Chat,
        DeviceScope::Approve,
        DeviceScope::Write,
        DeviceScope::Terminal,
        DeviceScope::Admin,
    ];

    // P0-1: Remote `get_bot_todo_detail` & `wake_bot_todo` MUST block firewalled-bot todo!
    for (method, params) in [
        ("get_bot_todo_detail", json!({ "todoRef": seq_ref })),
        ("wake_bot_todo", json!({ "todoRef": seq_ref })),
    ] {
        let err = KernelRpc::dispatch(&kernel, method, params, &all_scopes)
            .await
            .expect_err(&format!("{method} on firewalled-bot todo must fail"))
            .to_string();
        assert!(err.contains("FIREWALL_LOCAL_ONLY"), "{method} got: {err}");
    }

    // P1-3: Bot's home thread (`thr-r5-bot-home`) MUST be protected via `bot_fw -> bot.thread_id` propagation!
    let home_err = KernelRpc::dispatch(
        &kernel,
        "get_thread",
        json!({ "threadId": bot_home_thread.id }),
        &[DeviceScope::Read],
    )
    .await
    .expect_err("firewalled bot home thread must be blocked remotely")
    .to_string();
    assert!(home_err.contains("FIREWALL_LOCAL_ONLY"), "got: {home_err}");

    // P0-2: Synthetic/ephemeral thread IDs (`review::`, `::swarm::`, `::group::`, `side:`, `bot-board:`)
    // MUST be suppressed in live events AND rejected on RPC calls!
    for syn_tid in [
        format!("review::{}::uuid-123", fw_thread.id),
        format!("{}::swarm::worker-1", fw_thread.id),
        format!("{}::group::seat-1", fw_thread.id),
        format!("side:{}", fw_thread.id),
        "bot-board:bot-r5-fw".to_string(),
    ] {
        assert!(
            crate::control_plane::dispatcher::should_suppress_remote_event(
                &kernel,
                "acp:session_update",
                &json!({ "threadId": syn_tid, "delta": "secret code" }),
            )
            .await,
            "synthetic thread event '{syn_tid}' must be suppressed"
        );
        let rpc_err = KernelRpc::dispatch(
            &kernel,
            "get_acp_live_turn_snapshot",
            json!({ "threadId": syn_tid }),
            &[DeviceScope::Read],
        )
        .await
        .expect_err(&format!("RPC on synthetic firewalled thread '{syn_tid}' must fail"))
        .to_string();
        assert!(rpc_err.contains("FIREWALL_LOCAL_ONLY"), "got: {rpc_err}");
    }
    // Public synthetic thread events still flow normally
    assert!(
        !crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "acp:session_update",
            &json!({ "threadId": format!("{}::swarm::worker-1", pub_thread.id), "delta": "ok" }),
        )
        .await
    );

    // P1-1 & P1-2: `set_acp_config_option` blocks missing `threadId` AND outside `cwd` remotely!
    let cfg_no_tid = KernelRpc::dispatch(
        &kernel,
        "set_acp_config_option",
        json!({ "req": { "engine": "CLAUDE", "configId": "model", "value": "sonnet" } }),
        &all_scopes,
    )
    .await
    .expect_err("remote set_acp_config_option without threadId must fail when firewalled repo exists")
    .to_string();
    assert!(cfg_no_tid.contains("FIREWALL_LOCAL_ONLY"), "got: {cfg_no_tid}");

    let cfg_bad_cwd = KernelRpc::dispatch(
        &kernel,
        "set_acp_config_option",
        json!({
            "req": {
                "threadId": pub_thread.id,
                "engine": "CLAUDE",
                "configId": "model",
                "value": "sonnet",
                "cwd": outside_dir.path().display().to_string()
            }
        }),
        &all_scopes,
    )
    .await
    .expect_err("remote set_acp_config_option targeting outside_dir must fail")
    .to_string();
    assert!(cfg_bad_cwd.contains("FORBIDDEN"), "got: {cfg_bad_cwd}");

    // Round-6 P1-1: snake_case `"thread_id"` CANNOT bypass `set_acp_config_option`'s camelCase `threadId` guard!
    let cfg_snake_bypass = KernelRpc::dispatch(
        &kernel,
        "set_acp_config_option",
        json!({
            "req": {
                "thread_id": pub_thread.id,
                "engine": "CLAUDE",
                "configId": "model",
                "value": "sonnet"
            }
        }),
        &all_scopes,
    )
    .await
    .expect_err("snake_case thread_id must not bypass set_acp_config_option guard")
    .to_string();
    assert!(cfg_snake_bypass.contains("FIREWALL_LOCAL_ONLY"), "got: {cfg_snake_bypass}");

    // Round-6 P0-1: `orchestration:handoff_created` (firewalled `sourceThreadId` -> global handoff)
    // and `orchestration:child_update` (public `parentThreadId` + firewalled `childThread`) MUST be suppressed!
    assert!(
        crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "orchestration:handoff_created",
            &json!({
                "sourceThreadId": fw_thread.id,
                "thread": { "id": "thr-new-handoff", "repo": "global", "slug": "Handoff" }
            }),
        )
        .await,
        "orchestration:handoff_created from firewalled sourceThreadId must be suppressed"
    );
    assert!(
        crate::control_plane::dispatcher::should_suppress_remote_event(
            &kernel,
            "orchestration:child_update",
            &json!({
                "parentThreadId": pub_thread.id,
                "childThread": { "id": fw_thread.id, "repo": "global", "slug": "Child" },
                "card": { "summary": "secret result" }
            }),
        )
        .await,
        "orchestration:child_update with firewalled childThread must be suppressed"
    );

    // Round-6 P1-2: `path_guard` excludes synthetic firewalled `active_sessions` (`side:`, `review::`, `::swarm::`, `bot-board:`)
    let synthetic_cwd = outside_dir.path().join("syn-session-dir");
    std::fs::create_dir_all(&synthetic_cwd).unwrap();
    let syn_cwd_str = synthetic_cwd.display().to_string();
    let active_sessions = vec![
        (format!("side:{}", fw_thread.id), syn_cwd_str.clone()),
        (format!("review::{}::abc", fw_thread.id), syn_cwd_str.clone()),
        (format!("{}::swarm::w1", fw_thread.id), syn_cwd_str.clone()),
        ("bot-board:bot-r5-fw".to_string(), syn_cwd_str.clone()),
    ];
    let filtered_roots = crate::workspace::path_guard::collect_store_allowed_roots_for_sessions_ex(
        &kernel.store,
        &active_sessions,
        true,
        false,
    );
    let canon_syn = std::fs::canonicalize(&synthetic_cwd).unwrap_or(synthetic_cwd);
    assert!(
        !filtered_roots.contains(&canon_syn),
        "synthetic firewalled active sessions must not enter remote allowed_roots"
    );
}

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::Utc;
use ed25519_dalek::{Signature, Signer};
use keel_mesh::cert::{
    CertBundle, CertConstraints, CertIssuer, NodeCert, NodeCertPayload, NodePlatform,
    NODE_CERT_VERSION,
};
use keel_mesh::config::PrivacyMode;
use keel_mesh::http_sig::{
    encode_cert_header, sign_http_request, verify_http_response, HEADER_MESH_CERT,
    HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS, HEADER_SERVER_CERT,
    HEADER_SERVER_SIG, HTTP_SIG_MAX_CLOCK_SKEW_MS,
};
use keel_mesh::identity::{csprng_bytes, DeviceKeypair, MeshId, MeshRootKey, NodeId};
use keel_mesh::revocation::{RevocationBundle, RevocationReason, RevocationSet};
use keel_mesh::scope::{MeshScope, NodeRole, ScopeSet};
use keel_server::{
    build_account_router, build_router, compute_mobile_http_request_digest_sha256,
    compute_mobile_http_response_digest_sha256, compute_mobile_pair_csr_message,
    open_mobile_e2ee_envelope, read_bridge_frame, seal_mobile_e2ee_envelope, write_bridge_frame,
    AccountApiState, AccountServerConfig, AccountStore, BlindPushNotifier, BotRunner,
    BridgeDownlinkFrame, BridgeUplinkFrame, HttpApiState, KeelHubStore, MobileEventInnerPayload,
    MobileGatewayState, MobileRpcInnerRequest, MobileRpcInnerResponse, MobileWsDownlinkFrame,
    ServerConfig, SharedBotSpec, SuperNodeMobileEventBus, SuperNodeRuntime, WorkstationBridgeHub,
    HEADER_MESH_HASH, HEADER_SERVER_NODE, MOBILE_E2EE_DIR_C2S, MOBILE_E2EE_DIR_S2C,
    WORKSTATION_BRIDGE_UPGRADE_PROTOCOL,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

// ============================================================================
// Test Harness & Minimal RFC 6455 / HTTP/1.1 Upgrade Helpers
// ============================================================================

struct TestCluster {
    root: MeshRootKey,
    kp_admin: DeviceKeypair,
    admin_cert: CertBundle,
    kp_super: DeviceKeypair,
    super_rt: Arc<SuperNodeRuntime>,
    bridge_hub: Arc<WorkstationBridgeHub>,
    mobile_gw: Arc<MobileGatewayState>,
    hub_store: KeelHubStore,
    ops_addr: SocketAddr,
    pub_addr: SocketAddr,
    _ops_task: tokio::task::JoinHandle<()>,
    _pub_task: tokio::task::JoinHandle<()>,
    _tmp: tempfile::TempDir,
}

impl Drop for TestCluster {
    fn drop(&mut self) {
        self._ops_task.abort();
        self._pub_task.abort();
    }
}

async fn spawn_cluster(
    idle_timeout: Option<Duration>,
    custom_bus: Option<Arc<SuperNodeMobileEventBus>>,
    with_web_dist: bool,
) -> TestCluster {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (root, _) = MeshRootKey::generate("").expect("root key");
    let now = Utc::now().timestamp();

    let kp_admin = DeviceKeypair::generate();
    let admin_cert = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Workstation-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .expect("admin cert");

    let kp_super = DeviceKeypair::generate();
    let super_cert = CertBundle::issue_by_root(
        &root,
        kp_super.node_id(),
        kp_super.enc_pubkey(),
        NodeRole::SuperNode,
        NodePlatform::Linux,
        "hk-supernode",
        NodeRole::SuperNode.default_scopes(),
        now,
        30 * 86_400,
        1,
        CertConstraints::default(),
    )
    .expect("super cert");

    let hub_db_path = tmp.path().join("hub.db");
    let hub_store = KeelHubStore::open_with_quota(&hub_db_path, 16 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("hk-supernode", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));
    let super_cfg = ServerConfig {
        host_name: "hk-supernode".to_string(),
        privacy_mode: PrivacyMode::LanOnly,
        ..ServerConfig::default()
    };

    let super_rt = Arc::new(
        SuperNodeRuntime::start(
            kp_super.clone(),
            super_cert.clone(),
            super_cfg,
            hub_store.clone(),
            bot_runner.clone(),
            Vec::new(),
        )
        .await
        .expect("start SuperNodeRuntime"),
    );

    let ops_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ops_addr = ops_listener.local_addr().unwrap();
    let pub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pub_addr = pub_listener.local_addr().unwrap();
    let public_url = format!("http://{pub_addr}");

    let mut hub = WorkstationBridgeHub::new(public_url.clone());
    if let Some(t) = idle_timeout {
        hub = hub.with_idle_timeout(t);
    }
    let bridge_hub = Arc::new(hub);

    let mut gw = MobileGatewayState::new(
        super_rt.clone(),
        kp_super.clone(),
        bridge_hub.clone(),
        public_url.clone(),
    );
    if let Some(bus) = custom_bus {
        gw = gw.with_event_bus(bus);
    }
    let mobile_gw = Arc::new(gw);

    let ops_router = build_router(HttpApiState {
        api_token: "test-ops-bearer-token".to_string(),
        host_name: "hk-supernode".to_string(),
        store: hub_store.clone(),
        bot_runner,
        runtime: Some(super_rt.clone()),
        bridge_hub: bridge_hub.clone(),
        capabilities: super_rt.capabilities().clone(),
        started_at: Instant::now(),
    });

    let mut acc_cfg = AccountServerConfig {
        listen_addr: pub_addr.to_string(),
        public_url,
        ..AccountServerConfig::default()
    };
    if with_web_dist {
        let dist = tmp.path().join("web_dist");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("index.html"), "<html><body>portal</body></html>").unwrap();
        acc_cfg.web_dist_dir = Some(dist);
    }
    let acc_store = AccountStore::open(tmp.path().join("account.db")).unwrap();
    let acc_state = AccountApiState::new(acc_cfg, acc_store)
        .unwrap()
        .with_mobile_gateway(mobile_gw.clone());
    let pub_router = build_account_router(acc_state);

    let ops_task = tokio::spawn(async move {
        let _ = axum::serve(ops_listener, ops_router).await;
    });
    let pub_task = tokio::spawn(async move {
        let _ = axum::serve(
            pub_listener,
            pub_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    TestCluster {
        root,
        kp_admin,
        admin_cert,
        kp_super,
        super_rt,
        bridge_hub,
        mobile_gw,
        hub_store,
        ops_addr,
        pub_addr,
        _ops_task: ops_task,
        _pub_task: pub_task,
        _tmp: tmp,
    }
}

fn issue_mobile_cert(
    cluster: &TestCluster,
    kp_mobile: &DeviceKeypair,
    scopes: ScopeSet,
    ttl_secs: i64,
    issued_at_override: Option<i64>,
) -> CertBundle {
    let issued_at = issued_at_override.unwrap_or_else(|| Utc::now().timestamp() - 10);
    CertBundle::issue_by_admin(
        &cluster.admin_cert,
        &cluster.kp_admin.signing_key(),
        kp_mobile.node_id(),
        kp_mobile.enc_pubkey(),
        NodeRole::Mobile,
        NodePlatform::Ios,
        "Test-iPhone",
        scopes,
        issued_at,
        ttl_secs,
        1,
        CertConstraints::default(),
    )
    .expect("issue mobile cert")
}

fn build_mobile_sha256_headers(
    kp_mobile: &DeviceKeypair,
    mobile_cert: &CertBundle,
    mesh_id: &MeshId,
    super_node_id: &NodeId,
    method: &str,
    path_and_query: &str,
    body: &[u8],
    ts_ms: i64,
    nonce: [u8; 16],
) -> Vec<(&'static str, String)> {
    let cert_b64 = encode_cert_header(mobile_cert).unwrap();
    let digest = compute_mobile_http_request_digest_sha256(
        mesh_id,
        super_node_id,
        ts_ms,
        &nonce,
        method,
        path_and_query,
        body,
    );
    let sig = kp_mobile.signing_key().sign(&digest);
    vec![
        (HEADER_MESH_CERT, cert_b64),
        (HEADER_MESH_TARGET, super_node_id.to_hex()),
        (HEADER_MESH_TS, ts_ms.to_string()),
        (HEADER_MESH_NONCE, hex::encode(nonce)),
        (HEADER_MESH_HASH, "sha256".to_string()),
        (HEADER_MESH_SIG, URL_SAFE_NO_PAD.encode(sig.to_bytes())),
    ]
}

fn verify_mobile_server_sig(
    headers: &HashMap<String, String>,
    mesh_id: &MeshId,
    super_node_id: &NodeId,
    nonce: &[u8; 16],
    status: u16,
) {
    let node_hdr = headers
        .get(HEADER_SERVER_NODE)
        .expect("missing x-keel-server-node");
    assert_eq!(node_hdr, &super_node_id.to_hex());
    let sig_b64 = headers
        .get(HEADER_SERVER_SIG)
        .expect("missing x-keel-server-sig");
    let sig_raw = URL_SAFE_NO_PAD.decode(sig_b64).unwrap();
    let sig_arr: [u8; 64] = sig_raw.try_into().unwrap();
    let sig = Signature::from_bytes(&sig_arr);
    let digest = compute_mobile_http_response_digest_sha256(mesh_id, super_node_id, nonce, status);
    super_node_id
        .verifying_key()
        .unwrap()
        .verify_strict(&digest, &sig)
        .expect("valid x-keel-server-sig");
}

fn reqwest_headers_map(resp: &reqwest::Response) -> HashMap<String, String> {
    resp.headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_string())))
        .collect()
}

/// Prefixed stream allowing lossless handoff after reading HTTP/1.1 101 headers.
struct PrefixedTcpStream {
    prefix: Vec<u8>,
    pos: usize,
    inner: TcpStream,
}

impl AsyncRead for PrefixedTcpStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.prefix.len() {
            let remaining = &self.prefix[self.pos..];
            let n = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..n]);
            self.pos += n;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixedTcpStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn read_http_response_head(
    stream: &mut TcpStream,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.expect("read HTTP response");
        assert!(n > 0, "unexpected EOF reading HTTP response head");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let leftover = buf[header_end..].to_vec();
    (status, headers, leftover)
}

async fn connect_workstation_bridge(
    ops_addr: SocketAddr,
    kp_ws: &DeviceKeypair,
    ws_cert: &CertBundle,
    mesh_id: &MeshId,
    super_node_id: &NodeId,
) -> (u16, HashMap<String, String>, PrefixedTcpStream) {
    let mut stream = TcpStream::connect(ops_addr).await.unwrap();
    let ts_ms = Utc::now().timestamp_millis();
    let hdrs = sign_http_request(
        kp_ws,
        ws_cert,
        super_node_id,
        "POST",
        "/v1/mesh/workstation-bridge",
        WORKSTATION_BRIDGE_UPGRADE_PROTOCOL.as_bytes(),
        ts_ms,
    )
    .unwrap();
    let req = format!(
        "POST /v1/mesh/workstation-bridge HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Connection: Upgrade\r\n\
         Upgrade: {WORKSTATION_BRIDGE_UPGRADE_PROTOCOL}\r\n\
         Content-Length: 0\r\n\
         {HEADER_MESH_CERT}: {}\r\n\
         {HEADER_MESH_TARGET}: {}\r\n\
         {HEADER_MESH_TS}: {}\r\n\
         {HEADER_MESH_NONCE}: {}\r\n\
         {HEADER_MESH_SIG}: {}\r\n\r\n",
        hdrs.cert_b64, hdrs.target_hex, hdrs.ts_ms, hdrs.nonce_hex, hdrs.sig_b64
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();

    let (status, resp_headers, leftover) = read_http_response_head(&mut stream).await;
    if status == 101 {
        let server_cert = resp_headers.get(HEADER_SERVER_CERT).unwrap();
        let server_sig = resp_headers.get(HEADER_SERVER_SIG).unwrap();
        verify_http_response(
            server_cert,
            server_sig,
            mesh_id,
            super_node_id,
            &RevocationSet::new(),
            &hdrs.nonce,
            101,
            Utc::now().timestamp(),
        )
        .expect("verify 101 mutual server response signature");
    }
    (
        status,
        resp_headers,
        PrefixedTcpStream {
            prefix: leftover,
            pos: 0,
            inner: stream,
        },
    )
}

/// Minimal RFC 6455 client for inspecting raw 101 headers and reading Text/Close/Ping frames.
struct TestWsClient {
    stream: PrefixedTcpStream,
}

#[derive(Debug)]
enum WsFrame {
    Text(String),
    Close(Option<u16>),
    Ping,
    Eof,
}

impl TestWsClient {
    async fn connect(
        pub_addr: SocketAddr,
        path_and_query: &str,
        kp_mobile: &DeviceKeypair,
        mobile_cert: &CertBundle,
        mesh_id: &MeshId,
        super_node_id: &NodeId,
    ) -> (u16, HashMap<String, String>, [u8; 16], Option<Self>) {
        let mut stream = TcpStream::connect(pub_addr).await.unwrap();
        let ts_ms = Utc::now().timestamp_millis();
        let nonce = csprng_bytes::<16>();
        let auth = build_mobile_sha256_headers(
            kp_mobile,
            mobile_cert,
            mesh_id,
            super_node_id,
            "GET",
            path_and_query,
            b"",
            ts_ms,
            nonce,
        );
        let ws_key = STANDARD.encode(csprng_bytes::<16>());
        let mut req = format!(
            "GET {path_and_query} HTTP/1.1\r\n\
             Host: 127.0.0.1\r\n\
             Connection: Upgrade\r\n\
             Upgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n"
        );
        for (k, v) in auth {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();

        let (status, resp_headers, leftover) = read_http_response_head(&mut stream).await;
        if status == 101 {
            (
                status,
                resp_headers,
                nonce,
                Some(Self {
                    stream: PrefixedTcpStream {
                        prefix: leftover,
                        pos: 0,
                        inner: stream,
                    },
                }),
            )
        } else {
            (status, resp_headers, nonce, None)
        }
    }

    async fn next_frame(&mut self) -> WsFrame {
        let mut hdr = [0u8; 2];
        if self.stream.read_exact(&mut hdr).await.is_err() {
            return WsFrame::Eof;
        }
        let opcode = hdr[0] & 0x0f;
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7f) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            if self.stream.read_exact(&mut ext).await.is_err() {
                return WsFrame::Eof;
            }
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            if self.stream.read_exact(&mut ext).await.is_err() {
                return WsFrame::Eof;
            }
            len = u64::from_be_bytes(ext);
        }
        let mut mask_key = [0u8; 4];
        if masked && self.stream.read_exact(&mut mask_key).await.is_err() {
            return WsFrame::Eof;
        }
        let mut payload = vec![0u8; len as usize];
        if self.stream.read_exact(&mut payload).await.is_err() {
            return WsFrame::Eof;
        }
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask_key[i % 4];
            }
        }
        match opcode {
            0x1 => WsFrame::Text(String::from_utf8_lossy(&payload).to_string()),
            0x8 => {
                let code = if payload.len() >= 2 {
                    Some(u16::from_be_bytes([payload[0], payload[1]]))
                } else {
                    None
                };
                WsFrame::Close(code)
            }
            0x9 => WsFrame::Ping,
            _ => WsFrame::Eof,
        }
    }

    async fn next_json_frame(&mut self) -> MobileWsDownlinkFrame {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), self.next_frame())
                .await
                .expect("timed out waiting for WS frame")
            {
                WsFrame::Text(txt) => return serde_json::from_str(&txt).expect("parse WS JSON"),
                WsFrame::Ping => continue,
                other => panic!("expected WS Text frame, got {other:?}"),
            }
        }
    }
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

// ============================================================================
// TEST 1 (AC-M2-1): Dual-Port Physical Isolation & Independent 8 MiB Limit
// ============================================================================

#[tokio::test]
async fn ac_m2_1_dual_port_physical_isolation_and_body_limit() {
    let cluster = spawn_cluster(None, None, true).await;
    let client = no_proxy_client();
    let ops_base = format!("http://{}", cluster.ops_addr);
    let pub_base = format!("http://{}", cluster.pub_addr);

    // Public :8791 MUST return 404 for every internal :8790 route (even with web_dist_dir set!).
    assert_eq!(
        client
            .get(format!("{pub_base}/v1/hub/peers"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NOT_FOUND
    );
    assert_eq!(
        client
            .post(format!("{pub_base}/v1/mesh/rpc"))
            .body("{}")
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NOT_FOUND
    );
    assert_eq!(
        client
            .post(format!("{pub_base}/v1/mesh/workstation-bridge"))
            .body("")
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NOT_FOUND
    );
    assert_eq!(
        client
            .get(format!("{pub_base}/status"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NOT_FOUND
    );

    // Internal :8790 MUST return 404 for every public mobile gateway route.
    for (method, path) in [
        (reqwest::Method::POST, "/api/mobile/v1/rpc"),
        (reqwest::Method::GET, "/api/mobile/v1/mesh-status"),
        (reqwest::Method::POST, "/api/mobile/v1/pair"),
        (reqwest::Method::GET, "/api/mobile/v1/events"),
    ] {
        let resp = client
            .request(method, format!("{ops_base}{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::NOT_FOUND,
            ":8790 must not expose {path}"
        );
    }

    // Verify independent body limits: /api/auth/login rejects >2 MiB with 413, while
    // /api/mobile/v1/rpc allows >2 MiB (e.g. 3 MiB) to reach the handler (401 unauth, NOT 413).
    let three_mib = vec![b'a'; 3 * 1024 * 1024];
    let acc_resp = client
        .post(format!("{pub_base}/api/auth/login"))
        .header("content-type", "application/json")
        .body(three_mib.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(acc_resp.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);

    let mob_resp = client
        .post(format!("{pub_base}/api/mobile/v1/rpc"))
        .header("content-type", "application/json")
        .body(three_mib)
        .send()
        .await
        .unwrap();
    assert_eq!(
        mob_resp.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "mobile gateway must permit 3 MiB payload (8 MiB cap) rather than failing with 413"
    );
}

// ============================================================================
// TEST 2 (AC-M2-2): Outer CertBundle + Ed25519-SHA256 Auth, Replay, Ceiling, Revocation
// ============================================================================

#[tokio::test]
async fn ac_m2_2_outer_auth_sha256_replay_privilege_ceiling_and_ws_revocation_kick() {
    let cluster = spawn_cluster(None, None, false).await;
    let client = no_proxy_client();
    let pub_base = format!("http://{}", cluster.pub_addr);
    let mesh_id = cluster.root.mesh_id();
    let sup_id = cluster.kp_super.node_id();

    let kp_mobile = DeviceKeypair::generate();
    let mobile_scopes = ScopeSet::from_scopes(&[
        MeshScope::Read,
        MeshScope::Interact,
        MeshScope::Approve,
    ]);
    let mobile_cert = issue_mobile_cert(&cluster, &kp_mobile, mobile_scopes, 90 * 86_400, None);

    // 1. Missing headers -> 401 UNAUTHORIZED (replay cache stays empty).
    let unauth = client
        .get(format!("{pub_base}/api/mobile/v1/mesh-status"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(cluster.mobile_gw.replay_cache.is_empty());

    // 2. Tampered 1-byte body -> 401 UNAUTHORIZED & does NOT pollute replay cache!
    let now_ms = Utc::now().timestamp_millis();
    let shared_nonce = csprng_bytes::<16>();
    let valid_body = br#"{"routeNodeId":"00"}"#;
    let mut tampered_body = valid_body.to_vec();
    tampered_body[0] = b' '; // 1-byte tamper
    let hdrs_for_rpc = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "POST",
        "/api/mobile/v1/rpc",
        valid_body,
        now_ms,
        shared_nonce,
    );
    let mut req_tampered = client
        .post(format!("{pub_base}/api/mobile/v1/rpc"))
        .body(tampered_body);
    for (k, v) in &hdrs_for_rpc {
        req_tampered = req_tampered.header(*k, v);
    }
    let tampered_resp = req_tampered.send().await.unwrap();
    assert_eq!(tampered_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(
        cluster.mobile_gw.replay_cache.is_empty(),
        "tampered body must NEVER pollute HttpNonceReplayCache"
    );

    // 3. Clock skew (> ±60s) -> 401 CLOCK_SKEW_EXCEEDED (does NOT pollute replay cache).
    let skewed_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        now_ms - HTTP_SIG_MAX_CLOCK_SKEW_MS - 5_000,
        csprng_bytes::<16>(),
    );
    let mut req_skew = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &skewed_hdrs {
        req_skew = req_skew.header(*k, v);
    }
    let skew_resp = req_skew.send().await.unwrap();
    assert_eq!(skew_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    let skew_json: Value = skew_resp.json().await.unwrap();
    assert_eq!(skew_json["error"]["code"], "CLOCK_SKEW_EXCEEDED");
    assert!(cluster.mobile_gw.replay_cache.is_empty());

    // 4. Valid signed GET /api/mobile/v1/mesh-status -> 200 OK + verified x-keel-server-sig!
    let status_nonce = csprng_bytes::<16>();
    let valid_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        now_ms,
        status_nonce,
    );
    let mut req_ok = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &valid_hdrs {
        req_ok = req_ok.header(*k, v);
    }
    let ok_resp = req_ok.send().await.unwrap();
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    let ok_hdrs = reqwest_headers_map(&ok_resp);
    verify_mobile_server_sig(&ok_hdrs, &mesh_id, &sup_id, &status_nonce, 200);
    let ok_json: Value = ok_resp.json().await.unwrap();
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["superNode"]["nodeId"], sup_id.to_hex());

    // 5. Replay of exact same 16-byte nonce -> 401 REPLAY_DETECTED!
    let mut req_replay = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &valid_hdrs {
        req_replay = req_replay.header(*k, v);
    }
    let replay_resp = req_replay.send().await.unwrap();
    assert_eq!(replay_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    let replay_json: Value = replay_resp.json().await.unwrap();
    assert_eq!(replay_json["error"]["code"], "REPLAY_DETECTED");

    // 6. Expired cert -> 401 CERT_EXPIRED.
    let kp_exp = DeviceKeypair::generate();
    let exp_cert = issue_mobile_cert(
        &cluster,
        &kp_exp,
        mobile_scopes,
        60,
        Some(Utc::now().timestamp() - 3600),
    );
    let exp_hdrs = build_mobile_sha256_headers(
        &kp_exp,
        &exp_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        now_ms,
        csprng_bytes::<16>(),
    );
    let mut req_exp = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &exp_hdrs {
        req_exp = req_exp.header(*k, v);
    }
    let exp_resp = req_exp.send().await.unwrap();
    assert_eq!(exp_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    let exp_json: Value = exp_resp.json().await.unwrap();
    assert_eq!(exp_json["error"]["code"], "CERT_EXPIRED");

    // 7. Privilege ceiling enforcement:
    // 7a. Non-Mobile role (Admin) rejected on /api/mobile/v1/mesh-status with 403 SCOPE_FORBIDDEN.
    let admin_hdrs = build_mobile_sha256_headers(
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        now_ms,
        csprng_bytes::<16>(),
    );
    let mut req_admin = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &admin_hdrs {
        req_admin = req_admin.header(*k, v);
    }
    let admin_resp = req_admin.send().await.unwrap();
    assert_eq!(admin_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert_eq!(
        admin_resp.json::<Value>().await.unwrap()["error"]["code"],
        "SCOPE_FORBIDDEN"
    );

    // 7b. Root-forged Mobile cert carrying Exec / MeshAdmin / DesktopControl -> 403 SCOPE_FORBIDDEN.
    for forbidden in [
        MeshScope::Exec,
        MeshScope::MeshAdmin,
        MeshScope::DesktopControl,
    ] {
        let kp_evil = DeviceKeypair::generate();
        let now_s = Utc::now().timestamp();
        let forged_payload = NodeCertPayload {
            version: NODE_CERT_VERSION,
            cert_id: csprng_bytes::<16>(),
            mesh_id,
            node_id: kp_evil.node_id(),
            enc_pubkey: kp_evil.enc_pubkey(),
            root_recovery_pubkey: cluster.root.recovery_pubkey(),
            issuer: CertIssuer::Root,
            role: NodeRole::Mobile,
            platform: NodePlatform::Ios,
            display_name: "Evil-Mobile".to_string(),
            granted_scopes: mobile_scopes.with(forbidden),
            issued_at: now_s - 5,
            expires_at: now_s + 86_400,
            epoch: 1,
            constraints: CertConstraints::default(),
        };
        let forged_cert = CertBundle {
            leaf: NodeCert::sign_raw(forged_payload, cluster.root.signing_key()).unwrap(),
            issuer_cert: None,
        };
        let evil_hdrs = build_mobile_sha256_headers(
            &kp_evil,
            &forged_cert,
            &mesh_id,
            &sup_id,
            "GET",
            "/api/mobile/v1/mesh-status",
            b"",
            now_ms,
            csprng_bytes::<16>(),
        );
        let mut req_evil = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
        for (k, v) in &evil_hdrs {
            req_evil = req_evil.header(*k, v);
        }
        let evil_resp = req_evil.send().await.unwrap();
        assert_eq!(
            evil_resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "forged mobile cert with {forbidden} must be rejected"
        );
        assert_eq!(
            evil_resp.json::<Value>().await.unwrap()["error"]["code"],
            "SCOPE_FORBIDDEN"
        );
    }

    // 7c. Mobile cert attempting to register as a reverse workstation bridge on :8790 -> 403!
    let (bridge_status, _, _) =
        connect_workstation_bridge(cluster.ops_addr, &kp_mobile, &mobile_cert, &mesh_id, &sup_id)
            .await;
    assert_eq!(bridge_status, 403);

    // 8. Live WSS revocation kick via MeshNode RevocationSet!
    let ws_path = format!("/api/mobile/v1/events?routeNodeId={}&sinceSeq=0", sup_id.to_hex());
    let (ws_status, ws_hdrs, ws_nonce, ws_opt) = TestWsClient::connect(
        cluster.pub_addr,
        &ws_path,
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(ws_status, 101);
    verify_mobile_server_sig(&ws_hdrs, &mesh_id, &sup_id, &ws_nonce, 101);
    let mut ws = ws_opt.expect("connected WS");
    match ws.next_json_frame().await {
        MobileWsDownlinkFrame::Connected {
            route_node_id,
            workstation_online,
            ..
        } => {
            assert_eq!(route_node_id, sup_id.to_hex());
            assert!(workstation_online);
        }
        other => panic!("expected Connected frame, got {other:?}"),
    }

    // Apply signed Root RevocationBundle for kp_mobile on SuperNode MeshNode.
    let now_s = Utc::now().timestamp();
    let rev_bundle = RevocationBundle::issue_by_root(
        &cluster.root,
        2,
        kp_mobile.node_id(),
        mobile_cert.leaf.payload.expires_at,
        now_s,
        RevocationReason::Compromised,
        true,
    )
    .unwrap();
    cluster
        .super_rt
        .mesh_node()
        .apply_revocation(rev_bundle)
        .expect("apply revocation");

    // Active WSS MUST be kicked immediately (Close code 4003 or EOF within 2s)!
    let kicked_frame = tokio::time::timeout(Duration::from_secs(2), ws.next_frame())
        .await
        .expect("revoked WS must be kicked promptly");
    assert!(
        matches!(kicked_frame, WsFrame::Close(Some(4003)) | WsFrame::Eof),
        "expected Close(4003) or EOF after revocation, got {kicked_frame:?}"
    );

    // Subsequent HTTP call from revoked mobile node MUST return 403 NODE_REVOKED!
    let rev_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        Utc::now().timestamp_millis(),
        csprng_bytes::<16>(),
    );
    let mut req_rev = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &rev_hdrs {
        req_rev = req_rev.header(*k, v);
    }
    let rev_resp = req_rev.send().await.unwrap();
    assert_eq!(rev_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert_eq!(
        rev_resp.json::<Value>().await.unwrap()["error"]["code"],
        "NODE_REVOKED"
    );
}

// ============================================================================
// TEST 3 (AC-M2-3): Reverse Bridge Blind Relay, Offline 503 & HK Local Bot Direct
// ============================================================================

#[tokio::test]
async fn ac_m2_3_reverse_bridge_blind_relay_offline_503_and_supernode_local_bot_direct() {
    let cluster = spawn_cluster(None, None, false).await;
    let client = no_proxy_client();
    let pub_base = format!("http://{}", cluster.pub_addr);
    let mesh_id = cluster.root.mesh_id();
    let sup_id = cluster.kp_super.node_id();
    let ws_id = cluster.kp_admin.node_id();

    // Seed a real 7x24 hosted bot `@ops-hk` on SuperNode.
    cluster
        .hub_store
        .upsert_bot(SharedBotSpec {
            id: "bot-ops-hk".to_string(),
            name: "服务器管理员".to_string(),
            handle: "@ops-hk".to_string(),
            description: "HK SuperNode Ops Bot".to_string(),
            host_node_id: sup_id.to_hex(),
            host_node_name: "hk-supernode".to_string(),
            engine: "DIAGNOSTIC".to_string(),
            model_id: None,
            effort: None,
            permission_mode: "auto".to_string(),
            system_prompt: None,
            command: vec!["echo".to_string(), "hk-ops-bot-online-ok".to_string()],
            working_dir: None,
            timeout_secs: 15,
            interval_secs: None,
            schedule_cron: None,
            enabled: true,
            status: "idle".to_string(),
            scope_summary: "read,interact".to_string(),
            thread_id: Some("bot-thread-ops-hk".to_string()),
            notify_on_success: false,
            notify_on_failure: false,
            last_run_at: None,
            last_summary: Some("healthy".to_string()),
            created_at: String::new(),
            updated_at: String::new(),
        })
        .unwrap();

    let kp_mobile = DeviceKeypair::generate();
    let mobile_cert = issue_mobile_cert(
        &cluster,
        &kp_mobile,
        ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]),
        90 * 86_400,
        None,
    );

    // 1. Connect simulated desktop workstation over :8790/v1/mesh/workstation-bridge.
    let (up_status, _, mut ws_bridge) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(up_status, 101);

    // Receive HelloAck & verify SuperNode metadata.
    let hello_ack: BridgeDownlinkFrame = read_bridge_frame(&mut ws_bridge).await.unwrap();
    match hello_ack {
        BridgeDownlinkFrame::HelloAck {
            super_node_id,
            super_node_name,
            super_node_x25519_pub,
            public_url,
            ..
        } => {
            assert_eq!(super_node_id, sup_id.to_hex());
            assert_eq!(super_node_name, "hk-supernode");
            assert_eq!(super_node_x25519_pub, hex::encode(cluster.kp_super.enc_pubkey()));
            assert_eq!(public_url, pub_base);
        }
        other => panic!("expected HelloAck, got {other:?}"),
    }

    // Send Hello + Ping and expect Pong.
    write_bridge_frame(
        &mut ws_bridge,
        &BridgeUplinkFrame::Hello {
            workstation_node_id: ws_id.to_hex(),
            workstation_name: "Workstation-Mac".to_string(),
            platform: "macos".to_string(),
            version: "0.4.20".to_string(),
            x25519_pub: hex::encode(cluster.kp_admin.enc_pubkey()),
        },
    )
    .await
    .unwrap();
    write_bridge_frame(
        &mut ws_bridge,
        &BridgeUplinkFrame::Ping {
            nonce: 42,
            client_time_ms: Utc::now().timestamp_millis() - 5,
        },
    )
    .await
    .unwrap();
    match read_bridge_frame::<_, BridgeDownlinkFrame>(&mut ws_bridge)
        .await
        .unwrap()
    {
        BridgeDownlinkFrame::Pong { nonce, .. } => assert_eq!(nonce, 42),
        other => panic!("expected Pong, got {other:?}"),
    }

    // Spawn mock workstation responder loop for one E2EE RPC roundtrip.
    let kp_ws_clone = cluster.kp_admin.clone();
    let mobile_pub = kp_mobile.enc_pubkey();
    let mobile_id = kp_mobile.node_id();
    let (ws_stop_tx, mut ws_stop_rx) = tokio::sync::oneshot::channel::<()>();
    let ws_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut ws_stop_rx => break,
                res = read_bridge_frame::<_, BridgeDownlinkFrame>(&mut ws_bridge) => {
                    let Ok(frame) = res else { break };
                    if let BridgeDownlinkFrame::MobileRpcRequest { request_id, e2ee, .. } = frame {
                        let pt = open_mobile_e2ee_envelope(
                            &kp_ws_clone.x25519_secret(),
                            &mobile_pub,
                            MOBILE_E2EE_DIR_C2S,
                            &mesh_id,
                            &mobile_id,
                            &ws_id,
                            Utc::now().timestamp_millis(),
                            &e2ee,
                        )
                        .expect("workstation decrypts c2s RPC");
                        let inner: MobileRpcInnerRequest = serde_json::from_slice(&pt).unwrap();
                        assert_eq!(inner.method, "list_workspace_threads");
                        assert_eq!(inner.params["secretMarker"], "TOP_SECRET_ZERO_PLAINTEXT_999");

                        let resp_inner = MobileRpcInnerResponse {
                            id: inner.id,
                            ok: true,
                            latest_seq: 77,
                            result: json!({ "echoMarker": "WORKSTATION_E2EE_REPLY_OK" }),
                            error: None,
                        };
                        let resp_e2ee = seal_mobile_e2ee_envelope(
                            &kp_ws_clone.x25519_secret(),
                            &mobile_pub,
                            MOBILE_E2EE_DIR_S2C,
                            &mesh_id,
                            &ws_id,
                            &mobile_id,
                            Utc::now().timestamp_millis(),
                            &serde_json::to_vec(&resp_inner).unwrap(),
                        )
                        .unwrap();
                        write_bridge_frame(
                            &mut ws_bridge,
                            &BridgeUplinkFrame::MobileRpcResponse {
                                request_id,
                                ok: true,
                                e2ee: Some(resp_e2ee),
                                error: None,
                            },
                        )
                        .await
                        .unwrap();
                    }
                }
            }
        }
        drop(ws_bridge);
    });

    // 2. Call POST /api/mobile/v1/rpc routed to workstationNodeId -> transparent E2EE blind relay!
    let now_ms = Utc::now().timestamp_millis();
    let rpc_plaintext = serde_json::to_vec(&MobileRpcInnerRequest {
        id: "req-ws-1".to_string(),
        method: "list_workspace_threads".to_string(),
        params: json!({ "secretMarker": "TOP_SECRET_ZERO_PLAINTEXT_999" }),
    })
    .unwrap();
    let e2ee_to_ws = seal_mobile_e2ee_envelope(
        &kp_mobile.x25519_secret(),
        &cluster.kp_admin.enc_pubkey(),
        MOBILE_E2EE_DIR_C2S,
        &mesh_id,
        &kp_mobile.node_id(),
        &ws_id,
        now_ms,
        &rpc_plaintext,
    )
    .unwrap();
    let body_bytes = serde_json::to_vec(&json!({
        "routeNodeId": ws_id.to_hex(),
        "e2ee": e2ee_to_ws,
    }))
    .unwrap();
    let rpc_nonce = csprng_bytes::<16>();
    let rpc_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "POST",
        "/api/mobile/v1/rpc",
        &body_bytes,
        now_ms,
        rpc_nonce,
    );
    let mut req = client
        .post(format!("{pub_base}/api/mobile/v1/rpc"))
        .header("content-type", "application/json")
        .body(body_bytes);
    for (k, v) in &rpc_hdrs {
        req = req.header(*k, v);
    }
    let resp = req.send().await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    verify_mobile_server_sig(&reqwest_headers_map(&resp), &mesh_id, &sup_id, &rpc_nonce, 200);
    let resp_json: Value = resp.json().await.unwrap();
    assert_eq!(resp_json["ok"], true);
    let resp_e2ee: keel_server::MobileE2eeEnvelope =
        serde_json::from_value(resp_json["e2ee"].clone()).unwrap();
    let opened = open_mobile_e2ee_envelope(
        &kp_mobile.x25519_secret(),
        &cluster.kp_admin.enc_pubkey(),
        MOBILE_E2EE_DIR_S2C,
        &mesh_id,
        &ws_id,
        &kp_mobile.node_id(),
        Utc::now().timestamp_millis(),
        &resp_e2ee,
    )
    .expect("iPhone decrypts s2c workstation reply");
    let inner_reply: MobileRpcInnerResponse = serde_json::from_slice(&opened).unwrap();
    assert!(inner_reply.ok);
    assert_eq!(inner_reply.result["echoMarker"], "WORKSTATION_E2EE_REPLY_OK");

    // Verify ZERO plaintext persisted in hub.db on SuperNode!
    let db_bytes = std::fs::read(cluster.hub_store.db_path().unwrap()).unwrap();
    assert!(
        !db_bytes
            .windows(b"TOP_SECRET_ZERO_PLAINTEXT_999".len())
            .any(|w| w == b"TOP_SECRET_ZERO_PLAINTEXT_999"),
        "SuperNode SQLite must NEVER contain workstation RPC plaintext"
    );

    // 3. Disconnect workstation bridge -> RPC returns 503 WORKSTATION_OFFLINE immediately!
    let _ = ws_stop_tx.send(());
    let _ = ws_task.await;
    // Wait briefly for server reader task to process EOF.
    for _ in 0..40 {
        if !cluster.bridge_hub.is_workstation_online(&ws_id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(!cluster.bridge_hub.is_workstation_online(&ws_id));

    let t_off = Instant::now();
    let off_nonce = csprng_bytes::<16>();
    let off_now = Utc::now().timestamp_millis();
    let off_e2ee = seal_mobile_e2ee_envelope(
        &kp_mobile.x25519_secret(),
        &cluster.kp_admin.enc_pubkey(),
        MOBILE_E2EE_DIR_C2S,
        &mesh_id,
        &kp_mobile.node_id(),
        &ws_id,
        off_now,
        &rpc_plaintext,
    )
    .unwrap();
    let off_body = serde_json::to_vec(&json!({
        "routeNodeId": ws_id.to_hex(),
        "e2ee": off_e2ee,
    }))
    .unwrap();
    let off_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "POST",
        "/api/mobile/v1/rpc",
        &off_body,
        off_now,
        off_nonce,
    );
    let mut off_req = client
        .post(format!("{pub_base}/api/mobile/v1/rpc"))
        .header("content-type", "application/json")
        .body(off_body);
    for (k, v) in &off_hdrs {
        off_req = off_req.header(*k, v);
    }
    let off_resp = off_req.send().await.unwrap();
    assert_eq!(off_resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        t_off.elapsed() < Duration::from_millis(500),
        "WORKSTATION_OFFLINE must fail fast"
    );
    verify_mobile_server_sig(
        &reqwest_headers_map(&off_resp),
        &mesh_id,
        &sup_id,
        &off_nonce,
        503,
    );
    let off_json: Value = off_resp.json().await.unwrap();
    assert_eq!(off_json["error"]["code"], "WORKSTATION_OFFLINE");
    assert!(off_json["lastSeenMs"].is_i64());

    // 4. GET /api/mobile/v1/mesh-status STILL returns HTTP 200 with workstations[0].online == false!
    let ms_nonce = csprng_bytes::<16>();
    let ms_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        Utc::now().timestamp_millis(),
        ms_nonce,
    );
    let mut ms_req = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &ms_hdrs {
        ms_req = ms_req.header(*k, v);
    }
    let ms_resp = ms_req.send().await.unwrap();
    assert_eq!(ms_resp.status(), reqwest::StatusCode::OK);
    let ms_json: Value = ms_resp.json().await.unwrap();
    assert_eq!(ms_json["workstations"][0]["nodeId"], ws_id.to_hex());
    assert_eq!(ms_json["workstations"][0]["online"], false);
    assert_eq!(ms_json["superNode"]["hostedBots"][0]["handle"], "@ops-hk");

    // 5. SuperNode local hosted bot (`routeNodeId == superNodeId`) works 100% while workstation is offline!
    let call_super_rpc = |method: &str, params: Value, cert: &CertBundle, kp: &DeviceKeypair| {
        let client = client.clone();
        let pub_base = pub_base.clone();
        let cert = cert.clone();
        let kp = kp.clone();
        let super_pub = cluster.kp_super.enc_pubkey();
        let method = method.to_string();
        async move {
            let now = Utc::now().timestamp_millis();
            let pt = serde_json::to_vec(&MobileRpcInnerRequest {
                id: format!("req-{method}"),
                method,
                params,
            })
            .unwrap();
            let env = seal_mobile_e2ee_envelope(
                &kp.x25519_secret(),
                &super_pub,
                MOBILE_E2EE_DIR_C2S,
                &mesh_id,
                &kp.node_id(),
                &sup_id,
                now,
                &pt,
            )
            .unwrap();
            let body = serde_json::to_vec(&json!({
                "routeNodeId": sup_id.to_hex(),
                "e2ee": env,
            }))
            .unwrap();
            let nonce = csprng_bytes::<16>();
            let hdrs = build_mobile_sha256_headers(
                &kp,
                &cert,
                &mesh_id,
                &sup_id,
                "POST",
                "/api/mobile/v1/rpc",
                &body,
                now,
                nonce,
            );
            let mut req = client
                .post(format!("{pub_base}/api/mobile/v1/rpc"))
                .header("content-type", "application/json")
                .body(body);
            for (k, v) in &hdrs {
                req = req.header(*k, v);
            }
            let resp = req.send().await.unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::OK);
            verify_mobile_server_sig(&reqwest_headers_map(&resp), &mesh_id, &sup_id, &nonce, 200);
            let val: Value = resp.json().await.unwrap();
            let e2ee: keel_server::MobileE2eeEnvelope =
                serde_json::from_value(val["e2ee"].clone()).unwrap();
            let dec = open_mobile_e2ee_envelope(
                &kp.x25519_secret(),
                &super_pub,
                MOBILE_E2EE_DIR_S2C,
                &mesh_id,
                &sup_id,
                &kp.node_id(),
                Utc::now().timestamp_millis(),
                &e2ee,
            )
            .unwrap();
            serde_json::from_slice::<MobileRpcInnerResponse>(&dec).unwrap()
        }
    };

    // 5a. list_bots returns `@ops-hk`
    let bots_resp = call_super_rpc("list_bots", json!({}), &mobile_cert, &kp_mobile).await;
    assert!(bots_resp.ok);
    assert_eq!(bots_resp.result["bots"][0]["handle"], "@ops-hk");
    assert_eq!(bots_resp.result["bots"][0]["isRemoteSuperNode"], true);

    // 5b. enqueue_thread_prompt executes `@ops-hk` and streams output into thread stream
    let op_id = "op-idempotent-1";
    let enq = call_super_rpc(
        "enqueue_thread_prompt",
        json!({
            "threadId": "bot-thread-ops-hk",
            "clientOperationId": op_id,
            "text": "check status",
            "agentHandle": "@ops-hk"
        }),
        &mobile_cert,
        &kp_mobile,
    )
    .await;
    assert!(enq.ok);
    assert_eq!(enq.result["status"], "dispatched");
    let turn_id = enq.result["turnId"].as_str().unwrap().to_string();

    // Idempotent retry returns exact same turnId without spawning a second run!
    let enq_dup = call_super_rpc(
        "enqueue_thread_prompt",
        json!({
            "threadId": "bot-thread-ops-hk",
            "clientOperationId": op_id,
            "text": "check status",
            "agentHandle": "@ops-hk"
        }),
        &mobile_cert,
        &kp_mobile,
    )
    .await;
    assert!(enq_dup.ok);
    assert_eq!(enq_dup.result["turnId"], turn_id);

    // Wait briefly for `echo hk-ops-bot-online-ok` to finish and check `load_thread_stream`
    let mut found_reply = false;
    for _ in 0..40 {
        let stream_resp = call_super_rpc(
            "load_thread_stream",
            json!({ "threadId": "bot-thread-ops-hk", "limit": 20 }),
            &mobile_cert,
            &kp_mobile,
        )
        .await;
        assert!(stream_resp.ok);
        if let Some(items) = stream_resp.result["items"].as_array() {
            if items.iter().any(|it| {
                it["item"]["type"] == "assistant"
                    && it["item"]["text"]
                        .as_str()
                        .is_some_and(|t| t.contains("hk-ops-bot-online-ok"))
            }) {
                found_reply = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(found_reply, "expected @ops-hk output in SuperNode thread stream");

    // 5c. Non-whitelisted method (`pty_spawn`) -> MOBILE_METHOD_FORBIDDEN
    let forbidden_resp = call_super_rpc("pty_spawn", json!({}), &mobile_cert, &kp_mobile).await;
    assert!(!forbidden_resp.ok);
    assert_eq!(
        forbidden_resp.error.unwrap().code,
        "MOBILE_METHOD_FORBIDDEN"
    );

    // 5d. Read-only mobile cert calling Interact method -> SCOPE_FORBIDDEN
    let kp_ro = DeviceKeypair::generate();
    let ro_cert = issue_mobile_cert(
        &cluster,
        &kp_ro,
        ScopeSet::from_scope(MeshScope::Read),
        86_400,
        None,
    );
    let ro_resp = call_super_rpc(
        "enqueue_thread_prompt",
        json!({ "threadId": "bot-thread-ops-hk", "text": "hi" }),
        &ro_cert,
        &kp_ro,
    )
    .await;
    assert!(!ro_resp.ok);
    assert_eq!(ro_resp.error.unwrap().code, "SCOPE_FORBIDDEN");
}

// ============================================================================
// TEST 4: Pairing Pre-Registration Edge Gate, CSR Verification & IP Rate Limit
// ============================================================================

#[tokio::test]
async fn pair_edge_preregistration_csr_verify_and_ip_rate_limit() {
    let cluster = spawn_cluster(None, None, false).await;
    let client = no_proxy_client();
    let pub_base = format!("http://{}", cluster.pub_addr);
    let mesh_id = cluster.root.mesh_id();
    let sup_id = cluster.kp_super.node_id();
    let ws_id = cluster.kp_admin.node_id();

    let (up_status, _, mut ws_bridge) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(up_status, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut ws_bridge).await.unwrap(); // HelloAck

    let kp_mobile = DeviceKeypair::generate();
    let token_raw = csprng_bytes::<32>();
    let token_hex = hex::encode(token_raw);
    let token_sha256_arr: [u8; 32] = Sha256::digest(token_raw).into();
    let token_sha256_hex = hex::encode(token_sha256_arr);
    let now_ms = Utc::now().timestamp_millis();

    let make_pair_body = |csr_sig_b64: String| {
        json!({
            "v": 2,
            "meshId": mesh_id.to_hex(),
            "targetNodeId": ws_id.to_hex(),
            "token": token_hex,
            "mobileNodeId": kp_mobile.node_id().to_hex(),
            "mobileX25519Pub": hex::encode(kp_mobile.enc_pubkey()),
            "deviceName": "iPhone-Test",
            "platform": "ios",
            "requestedScopes": ["read", "interact", "approve"],
            "tsMs": now_ms,
            "csrSig": csr_sig_b64,
        })
    };

    let csr_msg = compute_mobile_pair_csr_message(
        &mesh_id,
        &ws_id,
        &token_sha256_arr,
        &kp_mobile.enc_pubkey(),
        now_ms,
        "iPhone-Test",
    );
    let valid_csr_b64 = URL_SAFE_NO_PAD.encode(kp_mobile.signing_key().sign(&csr_msg).to_bytes());

    // 1. Unregistered token rejected at edge with 401 PAIR_TOKEN_INVALID!
    let unreg_resp = client
        .post(format!("{pub_base}/api/mobile/v1/pair"))
        .header("x-forwarded-for", "198.51.100.1")
        .json(&make_pair_body(valid_csr_b64.clone()))
        .send()
        .await
        .unwrap();
    assert_eq!(unreg_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(
        unreg_resp.json::<Value>().await.unwrap()["error"]["code"],
        "PAIR_TOKEN_INVALID"
    );

    // 2. Register token hash over reverse bridge.
    write_bridge_frame(
        &mut ws_bridge,
        &BridgeUplinkFrame::RegisterPairToken {
            token_sha256: token_sha256_hex,
            expires_at: Utc::now().timestamp() + 300,
        },
    )
    .await
    .unwrap();
    // Wait briefly until bridge hub processes RegisterPairToken.
    for _ in 0..40 {
        if cluster.bridge_hub.validate_registered_pair_token(
            &token_sha256_arr,
            &ws_id,
            Utc::now().timestamp(),
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // 3. Invalid CSR signature rejected at edge with 401 UNAUTHORIZED!
    let bad_csr = URL_SAFE_NO_PAD.encode([0x55u8; 64]);
    let bad_csr_resp = client
        .post(format!("{pub_base}/api/mobile/v1/pair"))
        .header("x-forwarded-for", "198.51.100.2")
        .json(&make_pair_body(bad_csr))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_csr_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 4. Valid pair request forwards to workstation, issues real Mobile CertBundle, and consumes token.
    let issued_cert = issue_mobile_cert(
        &cluster,
        &kp_mobile,
        ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact, MeshScope::Approve]),
        90 * 86_400,
        None,
    );
    let cert_b64 = encode_cert_header(&issued_cert).unwrap();
    let cert_b64_clone = cert_b64.clone();
    let pair_responder = tokio::spawn(async move {
        match read_bridge_frame::<_, BridgeDownlinkFrame>(&mut ws_bridge)
            .await
            .unwrap()
        {
            BridgeDownlinkFrame::PairRequest { request_id, .. } => {
                write_bridge_frame(
                    &mut ws_bridge,
                    &BridgeUplinkFrame::PairResponse {
                        request_id,
                        status: 200,
                        body: json!({
                            "ok": true,
                            "certBundleB64": cert_b64_clone,
                        }),
                    },
                )
                .await
                .unwrap();
            }
            other => panic!("expected PairRequest, got {other:?}"),
        }
        ws_bridge
    });

    let ok_pair = client
        .post(format!("{pub_base}/api/mobile/v1/pair"))
        .header("x-forwarded-for", "198.51.100.3")
        .json(&make_pair_body(valid_csr_b64.clone()))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_pair.status(), reqwest::StatusCode::OK);
    let pair_json: Value = ok_pair.json().await.unwrap();
    assert_eq!(pair_json["ok"], true);
    assert_eq!(pair_json["certBundleB64"], cert_b64);
    let _ws_bridge = pair_responder.await.unwrap();

    // 5. Reusing the consumed token immediately fails with 401 PAIR_TOKEN_INVALID.
    let reuse = client
        .post(format!("{pub_base}/api/mobile/v1/pair"))
        .header("x-forwarded-for", "198.51.100.4")
        .json(&make_pair_body(valid_csr_b64))
        .send()
        .await
        .unwrap();
    assert_eq!(reuse.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(
        reuse.json::<Value>().await.unwrap()["error"]["code"],
        "PAIR_TOKEN_INVALID"
    );

    // 6. Per-IP rate limit (10 req / 60s -> 11th returns 429 RATE_LIMITED).
    for i in 0..11 {
        let r = client
            .post(format!("{pub_base}/api/mobile/v1/pair"))
            .header("x-forwarded-for", "203.0.113.77")
            .body("{}")
            .header("content-type", "application/json")
            .send()
            .await
            .unwrap();
        if i < 10 {
            assert_eq!(r.status(), reqwest::StatusCode::BAD_REQUEST);
        } else {
            assert_eq!(r.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(r.json::<Value>().await.unwrap()["error"]["code"], "RATE_LIMITED");
        }
    }
}

// ============================================================================
// TEST 5: WS Events since_seq Replay, Workstation Offline/Reconnect Push & ReplayGap
// ============================================================================

#[tokio::test]
async fn ws_events_workstation_relay_since_seq_and_supernode_replay_gap() {
    let custom_bus = Arc::new(SuperNodeMobileEventBus::new(8));
    let cluster = spawn_cluster(None, Some(custom_bus.clone()), false).await;
    let mesh_id = cluster.root.mesh_id();
    let sup_id = cluster.kp_super.node_id();
    let ws_id = cluster.kp_admin.node_id();

    let kp_mobile = DeviceKeypair::generate();
    let mobile_cert = issue_mobile_cert(
        &cluster,
        &kp_mobile,
        ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact]),
        90 * 86_400,
        None,
    );

    // --- Part A: Workstation WS subscription, since_seq forwarding, offline & revoke push ---
    let (up_status, _, mut ws_bridge) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(up_status, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut ws_bridge).await.unwrap();

    let ws_path = format!(
        "/api/mobile/v1/events?routeNodeId={}&sinceSeq=4820",
        ws_id.to_hex()
    );
    let (s, _, _, ws_opt) = TestWsClient::connect(
        cluster.pub_addr,
        &ws_path,
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(s, 101);
    let mut mobile_ws = ws_opt.unwrap();

    match mobile_ws.next_json_frame().await {
        MobileWsDownlinkFrame::Connected {
            route_node_id,
            workstation_online,
            ..
        } => {
            assert_eq!(route_node_id, ws_id.to_hex());
            assert!(workstation_online);
        }
        other => panic!("expected Connected, got {other:?}"),
    }

    // Workstation receives SubscribeEvents with exact sinceSeq=4820.
    let sub_id = match read_bridge_frame::<_, BridgeDownlinkFrame>(&mut ws_bridge)
        .await
        .unwrap()
    {
        BridgeDownlinkFrame::SubscribeEvents {
            subscription_id,
            mobile_node_id,
            since_seq,
            ..
        } => {
            assert_eq!(mobile_node_id, kp_mobile.node_id().to_hex());
            assert_eq!(since_seq, 4820);
            subscription_id
        }
        other => panic!("expected SubscribeEvents, got {other:?}"),
    };

    // Workstation pushes an encrypted MobileEvent (seq=4821) -> mobile WS receives & decrypts it.
    let inner_ev = MobileEventInnerPayload::Event {
        seq: 4821,
        timestamp: Utc::now().to_rfc3339(),
        event: "acp:session_update".to_string(),
        payload: json!({ "delta": "stream-chunk-1" }),
    };
    let e2ee_ev = seal_mobile_e2ee_envelope(
        &cluster.kp_admin.x25519_secret(),
        &kp_mobile.enc_pubkey(),
        MOBILE_E2EE_DIR_S2C,
        &mesh_id,
        &ws_id,
        &kp_mobile.node_id(),
        Utc::now().timestamp_millis(),
        &serde_json::to_vec(&inner_ev).unwrap(),
    )
    .unwrap();
    write_bridge_frame(
        &mut ws_bridge,
        &BridgeUplinkFrame::MobileEvent {
            subscription_id: sub_id,
            mobile_node_id: kp_mobile.node_id().to_hex(),
            seq: 4821,
            e2ee: e2ee_ev,
        },
    )
    .await
    .unwrap();

    match mobile_ws.next_json_frame().await {
        MobileWsDownlinkFrame::E2eeEvent {
            route_node_id,
            seq,
            e2ee,
        } => {
            assert_eq!(route_node_id, ws_id.to_hex());
            assert_eq!(seq, 4821);
            let dec = open_mobile_e2ee_envelope(
                &kp_mobile.x25519_secret(),
                &cluster.kp_admin.enc_pubkey(),
                MOBILE_E2EE_DIR_S2C,
                &mesh_id,
                &ws_id,
                &kp_mobile.node_id(),
                Utc::now().timestamp_millis(),
                &e2ee,
            )
            .unwrap();
            let parsed: MobileEventInnerPayload = serde_json::from_slice(&dec).unwrap();
            match parsed {
                MobileEventInnerPayload::Event {
                    seq: iseq,
                    event,
                    payload,
                    ..
                } => {
                    assert_eq!(iseq, 4821);
                    assert_eq!(event, "acp:session_update");
                    assert_eq!(payload["delta"], "stream-chunk-1");
                }
                other => panic!("expected Event, got {other:?}"),
            }
        }
        other => panic!("expected E2eeEvent, got {other:?}"),
    }

    // Drop workstation bridge -> mobile WS immediately receives workstation_status(online=false)!
    drop(ws_bridge);
    match mobile_ws.next_json_frame().await {
        MobileWsDownlinkFrame::WorkstationStatus {
            route_node_id,
            online,
            ..
        } => {
            assert_eq!(route_node_id, ws_id.to_hex());
            assert!(!online);
        }
        other => panic!("expected WorkstationStatus(offline), got {other:?}"),
    }

    // Reconnect workstation -> mobile WS receives online=true AND workstation gets auto-resubscribe with sinceSeq=4821!
    let (up2, _, mut ws_bridge2) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(up2, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut ws_bridge2).await.unwrap(); // HelloAck
    match read_bridge_frame::<_, BridgeDownlinkFrame>(&mut ws_bridge2)
        .await
        .unwrap()
    {
        BridgeDownlinkFrame::SubscribeEvents { since_seq, .. } => assert_eq!(since_seq, 4821),
        other => panic!("expected re-SubscribeEvents with sinceSeq=4821, got {other:?}"),
    }
    match mobile_ws.next_json_frame().await {
        MobileWsDownlinkFrame::WorkstationStatus { online, .. } => assert!(online),
        other => panic!("expected WorkstationStatus(online), got {other:?}"),
    }

    // Workstation sends RevokeMobileNode -> mobile WS kicked immediately!
    write_bridge_frame(
        &mut ws_bridge2,
        &BridgeUplinkFrame::RevokeMobileNode {
            mobile_node_id: kp_mobile.node_id().to_hex(),
        },
    )
    .await
    .unwrap();
    let kicked = tokio::time::timeout(Duration::from_secs(2), mobile_ws.next_frame())
        .await
        .expect("RevokeMobileNode must kick WS");
    assert!(matches!(
        kicked,
        WsFrame::Close(Some(4003)) | WsFrame::Eof
    ));

    // --- Part B: SuperNode event bus since_seq replay & ReplayGap detection ---
    let kp_mobile2 = DeviceKeypair::generate();
    let mobile_cert2 = issue_mobile_cert(
        &cluster,
        &kp_mobile2,
        ScopeSet::from_scope(MeshScope::Read),
        90 * 86_400,
        None,
    );
    for i in 1..=10u64 {
        custom_bus.publish("acp:session_update", json!({ "n": i }));
    }

    // Connect with sinceSeq=8 -> replays 9, 10, then receives live 11!
    let path_catchup = format!(
        "/api/mobile/v1/events?routeNodeId={}&sinceSeq=8",
        sup_id.to_hex()
    );
    let (s2, _, _, ws2_opt) = TestWsClient::connect(
        cluster.pub_addr,
        &path_catchup,
        &kp_mobile2,
        &mobile_cert2,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(s2, 101);
    let mut ws2 = ws2_opt.unwrap();
    assert!(matches!(
        ws2.next_json_frame().await,
        MobileWsDownlinkFrame::Connected { .. }
    ));
    for expected_seq in [9u64, 10u64] {
        match ws2.next_json_frame().await {
            MobileWsDownlinkFrame::E2eeEvent { seq, e2ee, .. } => {
                assert_eq!(seq, expected_seq);
                let dec = open_mobile_e2ee_envelope(
                    &kp_mobile2.x25519_secret(),
                    &cluster.kp_super.enc_pubkey(),
                    MOBILE_E2EE_DIR_S2C,
                    &mesh_id,
                    &sup_id,
                    &kp_mobile2.node_id(),
                    Utc::now().timestamp_millis(),
                    &e2ee,
                )
                .unwrap();
                let payload: MobileEventInnerPayload = serde_json::from_slice(&dec).unwrap();
                match payload {
                    MobileEventInnerPayload::Event { seq: s, .. } => assert_eq!(s, expected_seq),
                    other => panic!("expected Event, got {other:?}"),
                }
            }
            other => panic!("expected E2eeEvent, got {other:?}"),
        }
    }
    // Live event seq=11
    custom_bus.publish("acp:turn_finished", json!({ "n": 11 }));
    match ws2.next_json_frame().await {
        MobileWsDownlinkFrame::E2eeEvent { seq, .. } => assert_eq!(seq, 11),
        other => panic!("expected live E2eeEvent seq=11, got {other:?}"),
    }

    // Connect with stale sinceSeq=1 (oldest available in 8-slot ring is 4) -> receives ReplayGap!
    let path_gap = format!(
        "/api/mobile/v1/events?routeNodeId={}&sinceSeq=1",
        sup_id.to_hex()
    );
    let (s3, _, _, ws3_opt) = TestWsClient::connect(
        cluster.pub_addr,
        &path_gap,
        &kp_mobile2,
        &mobile_cert2,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(s3, 101);
    let mut ws3 = ws3_opt.unwrap();
    assert!(matches!(
        ws3.next_json_frame().await,
        MobileWsDownlinkFrame::Connected { .. }
    ));
    match ws3.next_json_frame().await {
        MobileWsDownlinkFrame::E2eeEvent { e2ee, .. } => {
            let dec = open_mobile_e2ee_envelope(
                &kp_mobile2.x25519_secret(),
                &cluster.kp_super.enc_pubkey(),
                MOBILE_E2EE_DIR_S2C,
                &mesh_id,
                &sup_id,
                &kp_mobile2.node_id(),
                Utc::now().timestamp_millis(),
                &e2ee,
            )
            .unwrap();
            let payload: MobileEventInnerPayload = serde_json::from_slice(&dec).unwrap();
            match payload {
                MobileEventInnerPayload::ReplayGap {
                    oldest_available_seq,
                    latest_seq,
                } => {
                    assert_eq!(oldest_available_seq, 4);
                    assert_eq!(latest_seq, 11);
                }
                other => panic!("expected ReplayGap, got {other:?}"),
            }
        }
        other => panic!("expected E2eeEvent carrying ReplayGap, got {other:?}"),
    }
}

// ============================================================================
// TEST 6: Bridge Idle Timeout Eviction & Same-Node Connection Preemption
// ============================================================================

#[tokio::test]
async fn bridge_idle_timeout_eviction_and_same_node_preemption() {
    let cluster = spawn_cluster(Some(Duration::from_millis(250)), None, false).await;
    let mesh_id = cluster.root.mesh_id();
    let sup_id = cluster.kp_super.node_id();
    let ws_id = cluster.kp_admin.node_id();

    // 1. Connect and keep alive with Pings every 90ms; verify it stays online > 350ms.
    let (s1, _, mut conn1) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(s1, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut conn1).await.unwrap();

    for n in 1..=4u64 {
        tokio::time::sleep(Duration::from_millis(90)).await;
        write_bridge_frame(
            &mut conn1,
            &BridgeUplinkFrame::Ping {
                nonce: n,
                client_time_ms: Utc::now().timestamp_millis(),
            },
        )
        .await
        .unwrap();
        let pong: BridgeDownlinkFrame = read_bridge_frame(&mut conn1).await.unwrap();
        assert!(matches!(pong, BridgeDownlinkFrame::Pong { nonce, .. } if nonce == n));
        assert!(cluster.bridge_hub.is_workstation_online(&ws_id));
    }

    // 2. Stop heartbeating -> must be evicted after idle_timeout (250ms).
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert!(
        !cluster.bridge_hub.is_workstation_online(&ws_id),
        "silent workstation must be evicted after idle timeout"
    );

    // 3. Same-node preemption: connect conn_a, then conn_b -> conn_a closed, conn_b stays online!
    let (sa, _, mut conn_a) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(sa, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut conn_a).await.unwrap();
    assert!(cluster.bridge_hub.is_workstation_online(&ws_id));

    let (sb, _, mut conn_b) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(sb, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut conn_b).await.unwrap();

    // Old conn_a should see EOF promptly while conn_b remains active and responds to Ping.
    let old_read = tokio::time::timeout(
        Duration::from_secs(1),
        read_bridge_frame::<_, BridgeDownlinkFrame>(&mut conn_a),
    )
    .await
    .expect("preempted old bridge must close promptly");
    assert!(old_read.is_err());

    assert!(cluster.bridge_hub.is_workstation_online(&ws_id));
    write_bridge_frame(
        &mut conn_b,
        &BridgeUplinkFrame::Ping {
            nonce: 99,
            client_time_ms: Utc::now().timestamp_millis(),
        },
    )
    .await
    .unwrap();
    match read_bridge_frame::<_, BridgeDownlinkFrame>(&mut conn_b)
        .await
        .unwrap()
    {
        BridgeDownlinkFrame::Pong { nonce, .. } => assert_eq!(nonce, 99),
        other => panic!("expected Pong on preempting conn_b, got {other:?}"),
    }
}

// ============================================================================
// TEST 7: Regression Suite for P0/P1 Review Findings
// - Pending RPC timeout guard cleans up map (zero leak)
// - Slow consumer WS receives 4008 SLOW_CONSUMER (never 4003 NODE_REVOKED)
// - Admin cascade revocation kicks active mobile WS with 4003 NODE_REVOKED
// - /pair enforces 16 KiB cap & rightmost X-Forwarded-For anti-spoofing
// - SuperNode sinceSeq > latestSeq (post-restart) emits ReplayGap
// ============================================================================

#[tokio::test]
async fn review_regressions_timeout_cleanup_slow_consumer_cascade_and_pair_hardening() {
    let cluster = spawn_cluster(None, None, false).await;
    let client = no_proxy_client();
    let pub_base = format!("http://{}", cluster.pub_addr);
    let mesh_id = cluster.root.mesh_id();
    let sup_id = cluster.kp_super.node_id();
    let ws_id = cluster.kp_admin.node_id();

    // 1. /pair body cap (16 KiB) rejects 20 KiB payload with 413 PAYLOAD_TOO_LARGE
    let oversized_pair = vec![b'x'; 20 * 1024];
    let pair_413 = client
        .post(format!("{pub_base}/api/mobile/v1/pair"))
        .header("content-type", "application/json")
        .body(oversized_pair)
        .send()
        .await
        .unwrap();
    assert_eq!(pair_413.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);

    // 2. /pair rate limit ignores spoofed leftmost X-Forwarded-For & X-Real-IP when rightmost IP is constant
    for i in 0..11 {
        let spoof_left = format!("10.0.0.{i}, 198.51.100.200");
        let spoof_real = format!("172.16.0.{i}");
        let r = client
            .post(format!("{pub_base}/api/mobile/v1/pair"))
            .header("x-forwarded-for", spoof_left)
            .header("x-real-ip", spoof_real)
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        if i < 10 {
            assert_eq!(r.status(), reqwest::StatusCode::BAD_REQUEST);
        } else {
            assert_eq!(r.status(), reqwest::StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(
                r.json::<Value>().await.unwrap()["error"]["code"],
                "RATE_LIMITED"
            );
        }
    }

    // 3. Pending RPC timeout cleans up `pending_rpc` map (zero leak!)
    let (up_s, _, mut ws_bridge) = connect_workstation_bridge(
        cluster.ops_addr,
        &cluster.kp_admin,
        &cluster.admin_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(up_s, 101);
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut ws_bridge).await.unwrap();

    let kp_mobile = DeviceKeypair::generate();
    let mobile_cert = issue_mobile_cert(
        &cluster,
        &kp_mobile,
        ScopeSet::from_scopes(&[MeshScope::Read, MeshScope::Interact]),
        90 * 86_400,
        None,
    );
    let now_ms = Utc::now().timestamp_millis();
    let dummy_e2ee = seal_mobile_e2ee_envelope(
        &kp_mobile.x25519_secret(),
        &cluster.kp_admin.enc_pubkey(),
        MOBILE_E2EE_DIR_C2S,
        &mesh_id,
        &kp_mobile.node_id(),
        &ws_id,
        now_ms,
        br#"{"id":"t1","method":"list_bots","params":{}}"#,
    )
    .unwrap();
    let timeout_body = serde_json::to_vec(&json!({
        "routeNodeId": ws_id.to_hex(),
        "e2ee": dummy_e2ee,
        "timeoutMs": 150,
    }))
    .unwrap();
    let t_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
        "POST",
        "/api/mobile/v1/rpc",
        &timeout_body,
        now_ms,
        csprng_bytes::<16>(),
    );
    let mut t_req = client
        .post(format!("{pub_base}/api/mobile/v1/rpc"))
        .header("content-type", "application/json")
        .body(timeout_body);
    for (k, v) in &t_hdrs {
        t_req = t_req.header(*k, v);
    }
    let t_resp = t_req.send().await.unwrap();
    assert_eq!(t_resp.status(), reqwest::StatusCode::GATEWAY_TIMEOUT);
    // Drain the forwarded request from workstation side so stream stays healthy
    let _: BridgeDownlinkFrame = read_bridge_frame(&mut ws_bridge).await.unwrap();
    assert_eq!(
        cluster.bridge_hub.pending_counts(),
        (0, 0),
        "timed-out RPC must be removed from pending_rpc map by Drop guard"
    );

    // 4. SuperNode sinceSeq > latestSeq (post-restart client) receives ReplayGap cleanly
    let path_restart = format!(
        "/api/mobile/v1/events?routeNodeId={}&sinceSeq=5000",
        sup_id.to_hex()
    );
    let (sr, _, _, wsr_opt) = TestWsClient::connect(
        cluster.pub_addr,
        &path_restart,
        &kp_mobile,
        &mobile_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(sr, 101);
    let mut wsr = wsr_opt.unwrap();
    assert!(matches!(
        wsr.next_json_frame().await,
        MobileWsDownlinkFrame::Connected { .. }
    ));
    match wsr.next_json_frame().await {
        MobileWsDownlinkFrame::E2eeEvent { e2ee, .. } => {
            let dec = open_mobile_e2ee_envelope(
                &kp_mobile.x25519_secret(),
                &cluster.kp_super.enc_pubkey(),
                MOBILE_E2EE_DIR_S2C,
                &mesh_id,
                &sup_id,
                &kp_mobile.node_id(),
                Utc::now().timestamp_millis(),
                &e2ee,
            )
            .unwrap();
            let parsed: MobileEventInnerPayload = serde_json::from_slice(&dec).unwrap();
            assert!(matches!(
                parsed,
                MobileEventInnerPayload::ReplayGap { latest_seq: 0, .. }
            ));
        }
        other => panic!("expected ReplayGap on sinceSeq > latestSeq, got {other:?}"),
    }

    // 5. Issuing Admin cascade revocation (`cascade_issued_certs: true`) kicks active mobile WS with 4003!
    let cascade_rev = RevocationBundle::issue_by_root(
        &cluster.root,
        3,
        cluster.kp_admin.node_id(),
        cluster.admin_cert.leaf.payload.expires_at,
        Utc::now().timestamp(),
        RevocationReason::Compromised,
        true,
    )
    .unwrap();
    cluster
        .super_rt
        .mesh_node()
        .apply_revocation(cascade_rev)
        .expect("apply admin cascade revocation");
    let kicked = tokio::time::timeout(Duration::from_secs(2), wsr.next_frame())
        .await
        .expect("admin cascade revocation must kick delegated mobile WS");
    assert!(
        matches!(kicked, WsFrame::Close(Some(4003)) | WsFrame::Eof),
        "expected Close(4003) on admin cascade revocation, got {kicked:?}"
    );

    // 6. Anti-oracle: explicitly directly revoke kp_mobile in BOTH bridge_hub and RevocationSet,
    // then present a cert with the REAL cluster mesh_id + kp_mobile.node_id() signed by a bogus CA.
    // Must return 401 UNAUTHORIZED (NOT 403 NODE_REVOKED), proving CA verify runs before revocation lookup!
    cluster.bridge_hub.revoke_mobile_node(kp_mobile.node_id());
    let direct_rev = RevocationBundle::issue_by_root(
        &cluster.root,
        4,
        kp_mobile.node_id(),
        mobile_cert.leaf.payload.expires_at,
        Utc::now().timestamp(),
        RevocationReason::Compromised,
        false,
    )
    .unwrap();
    cluster
        .super_rt
        .mesh_node()
        .apply_revocation(direct_rev)
        .expect("apply direct mobile revocation");

    let (other_root, _) = MeshRootKey::generate("").unwrap();
    let now_s = Utc::now().timestamp();
    let forged_payload = NodeCertPayload {
        version: NODE_CERT_VERSION,
        cert_id: csprng_bytes::<16>(),
        mesh_id, // REAL cluster mesh_id so verification reaches CA signature check!
        node_id: kp_mobile.node_id(),
        enc_pubkey: kp_mobile.enc_pubkey(),
        root_recovery_pubkey: cluster.root.recovery_pubkey(),
        issuer: CertIssuer::Root,
        role: NodeRole::Mobile,
        platform: NodePlatform::Ios,
        display_name: "Forged-Mobile".to_string(),
        granted_scopes: ScopeSet::from_scope(MeshScope::Read),
        issued_at: now_s - 5,
        expires_at: now_s + 86_400,
        epoch: 1,
        constraints: CertConstraints::default(),
    };
    let forged_revoked_cert = CertBundle {
        leaf: NodeCert::sign_raw(forged_payload, other_root.signing_key()).unwrap(),
        issuer_cert: None,
    };
    let forged_hdrs = build_mobile_sha256_headers(
        &kp_mobile,
        &forged_revoked_cert,
        &mesh_id,
        &sup_id,
        "GET",
        "/api/mobile/v1/mesh-status",
        b"",
        Utc::now().timestamp_millis(),
        csprng_bytes::<16>(),
    );
    let mut forged_req = client.get(format!("{pub_base}/api/mobile/v1/mesh-status"));
    for (k, v) in &forged_hdrs {
        forged_req = forged_req.header(*k, v);
    }
    let forged_resp = forged_req.send().await.unwrap();
    assert_eq!(forged_resp.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(
        forged_resp.json::<Value>().await.unwrap()["error"]["code"],
        "UNAUTHORIZED"
    );

    // 7. Slow consumer mobile WS strictly receives Close(4008) SLOW_CONSUMER (NEVER 4003 NODE_REVOKED)!
    let kp_slow = DeviceKeypair::generate();
    let slow_cert = CertBundle::issue_by_root(
        &cluster.root,
        kp_slow.node_id(),
        kp_slow.enc_pubkey(),
        NodeRole::Mobile,
        NodePlatform::Ios,
        "Slow-iPhone",
        ScopeSet::from_scope(MeshScope::Read),
        Utc::now().timestamp() - 5,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let slow_path = format!(
        "/api/mobile/v1/events?routeNodeId={}&sinceSeq=0",
        ws_id.to_hex()
    );
    let (ss, _, _, slow_ws_opt) = TestWsClient::connect(
        cluster.pub_addr,
        &slow_path,
        &kp_slow,
        &slow_cert,
        &mesh_id,
        &sup_id,
    )
    .await;
    assert_eq!(ss, 101);
    let mut slow_ws = slow_ws_opt.unwrap();
    let sub_id = match read_bridge_frame::<_, BridgeDownlinkFrame>(&mut ws_bridge)
        .await
        .unwrap()
    {
        BridgeDownlinkFrame::SubscribeEvents {
            subscription_id, ..
        } => subscription_id,
        other => panic!("expected SubscribeEvents, got {other:?}"),
    };
    // Burst 64 KiB events while slow_ws does NOT read until server sends UnsubscribeEvents (confirming kick)!
    let big_payload = "A".repeat(64 * 1024);
    let burst_e2ee = seal_mobile_e2ee_envelope(
        &cluster.kp_admin.x25519_secret(),
        &kp_slow.enc_pubkey(),
        MOBILE_E2EE_DIR_S2C,
        &mesh_id,
        &ws_id,
        &kp_slow.node_id(),
        Utc::now().timestamp_millis(),
        big_payload.as_bytes(),
    )
    .unwrap();
    for seq in 1..=512u64 {
        if write_bridge_frame(
            &mut ws_bridge,
            &BridgeUplinkFrame::MobileEvent {
                subscription_id: sub_id.clone(),
                mobile_node_id: kp_slow.node_id().to_hex(),
                seq,
                e2ee: burst_e2ee.clone(),
            },
        )
        .await
        .is_err()
        {
            break;
        }
    }
    // Drain buffered frames until server close frame arrives; MUST receive Close(4008)!
    let mut saw_close_code: Option<u16> = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), slow_ws.next_frame()).await {
            Ok(WsFrame::Close(code)) => {
                saw_close_code = code;
                break;
            }
            Ok(WsFrame::Eof) => break,
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    assert_eq!(
        saw_close_code,
        Some(4008),
        "slow consumer must deterministically receive Close(4008) SLOW_CONSUMER, never 4003"
    );
}

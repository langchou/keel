//! Phase 2 (`#43` M2-A) automated verification suite:
//! - AC-2.1: Detached `keeld` process survives host exit; `/mcp` & `keel-mcp-bridge` self-heal via `keeld.sock` + `keeld.json`.
//! - AC-2.2: `DrainMode` preserves active turns, blocks new turns (`503 ERR_DAEMON_DRAINING`), exits `<1s` once settled,
//!   and `DaemonSupervisor` hot-switches to replacement `keeld` emitting `"host:daemon_state_changed"`.
//! - AC-2.4: Security matrix (illegal Origin, forged Host DNS rebinding, missing/bad Bearer token,
//!   non-loopback bind refusal, `0700 run/` + `0600 keeld.{lock,token,json,sock}` Unix permissions).
//! - AC-2.5: Dual isolated `--data-dir` simultaneous start/stop isolation.
//! - Non-`agy` 600s idle TTL Reaper (exempting `agy`, active turns, and pending approvals).
//! - `AppSettings.embedded_kernel_fallback`, `HostDaemonStatus` DTO redaction/camelCase, and `DaemonPowerGuard`.

use crate::acp::client::AcpLaunchConfig;
use crate::acp::AcpRouter;
use crate::control_plane::http_ws::bind_loopback_listener;
use crate::control_plane::CONTROL_PLANE_PROTOCOL_VERSION;
use crate::daemon::lock_and_discovery::{
    is_pid_alive, read_auth_token, read_discovery, DaemonAlreadyRunningError, DaemonLockGuard,
    DaemonRunPaths,
};
use crate::daemon::reaper_and_power::{DaemonPowerGuard, ReaperAndPowerConfig};
use crate::daemon::{
    should_use_embedded_kernel, shutdown_daemon_in_dir, shutdown_daemon_in_dir_sync, spawn_daemon,
    DaemonHealthz, DaemonRunConfig,
};
use crate::diagnostics::LogRingBuffer;
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPermissionOption, AcpPermissionRequestEvent, AppSettings, EngineId, HostDaemonStatus,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

struct RecordingSink {
    events: Mutex<Vec<(String, Value)>>,
}

impl RecordingSink {
    fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }

    fn snapshot(&self) -> Vec<(String, Value)> {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl EventSink for RecordingSink {
    fn emit_json(&self, event: &str, payload: Value) {
        self.events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((event.to_string(), payload));
    }
}

fn fast_test_daemon_config(data_dir: PathBuf) -> DaemonRunConfig {
    DaemonRunConfig {
        data_dir,
        port: 0,
        start_background_services: false,
        reaper_and_power: ReaperAndPowerConfig {
            non_agy_idle_ttl: Duration::from_secs(600),
            reaper_sweep_interval: Duration::from_secs(60),
            power_check_interval: Duration::from_secs(60),
            power_release_grace: Duration::ZERO,
            enable_power_assertion: false,
        },
        version_override: None,
    }
}

async fn send_raw_http_request(addr: SocketAddr, raw: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.expect("connect loopback");
    stream.write_all(raw.as_bytes()).await.expect("write req");
    stream.flush().await.expect("flush req");

    let mut resp = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut resp)).await;
    let text = String::from_utf8_lossy(&resp).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    (status, text)
}

fn test_http_client() -> reqwest::Client {
    crate::daemon::ensure_rustls_provider();
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn locate_built_bin(name: &str) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let direct = dir.join(&exe_name);
            if direct.is_file() {
                return Some(direct);
            }
            if let Some(parent) = dir.parent() {
                let parent_cand = parent.join(&exe_name);
                if parent_cand.is_file() {
                    return Some(parent_cand);
                }
            }
        }
    }
    if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
        let p = PathBuf::from(target_dir).join("debug").join(&exe_name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/* ── 1. Frozen DTO & Escape Hatch Settings Persistence ── */

#[test]
fn host_daemon_status_dto_camel_case_and_redacts_token_in_debug() {
    let status = HostDaemonStatus {
        mode: "daemon".to_string(),
        running: true,
        pid: Some(4242),
        version: "0.4.28".to_string(),
        protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
        http_base_url: Some("http://127.0.0.1:51234".to_string()),
        ws_url: Some("ws://127.0.0.1:51234/api/v1/ws".to_string()),
        auth_token: Some("kdt_secret_token_never_log".to_string()),
        draining: true,
        pending_upgrade_version: Some("0.4.29".to_string()),
        active_turns: 2,
        active_ptys: 1,
        latest_seq: 99,
        socket_path: Some("/tmp/keel-test/run/keeld.sock".to_string()),
    };

    let debug_str = format!("{status:?}");
    assert!(!debug_str.contains("kdt_secret_token_never_log"));
    assert!(debug_str.contains("[REDACTED]"));

    let v = serde_json::to_value(&status).expect("serialize HostDaemonStatus");
    assert_eq!(v["mode"], "daemon");
    assert_eq!(v["running"], true);
    assert_eq!(v["pid"], 4242);
    assert_eq!(v["version"], "0.4.28");
    assert_eq!(v["protocolVersion"], 1);
    assert_eq!(v["httpBaseUrl"], "http://127.0.0.1:51234");
    assert_eq!(v["wsUrl"], "ws://127.0.0.1:51234/api/v1/ws");
    assert_eq!(v["authToken"], "kdt_secret_token_never_log");
    assert_eq!(v["draining"], true);
    assert_eq!(v["pendingUpgradeVersion"], "0.4.29");
    assert_eq!(v["activeTurns"], 2);
    assert_eq!(v["activePtys"], 1);
    assert_eq!(v["latestSeq"], 99);
    assert_eq!(v["socketPath"], "/tmp/keel-test/run/keeld.sock");
}

#[test]
fn embedded_kernel_fallback_setting_defaults_false_and_persists() {
    let tmp = TempDir::new().expect("temp dir");
    let store = Store::open_in_dir(tmp.path().to_path_buf()).expect("open store");

    let initial = store.get_settings().expect("get initial settings");
    assert!(!initial.embedded_kernel_fallback);
    let initial_json = serde_json::to_value(&initial).expect("serialize AppSettings");
    assert_eq!(initial_json["embeddedKernelFallback"], false);
    assert!(!should_use_embedded_kernel(tmp.path()));

    let mut updated = initial.clone();
    updated.embedded_kernel_fallback = true;
    let saved = store.update_settings(updated).expect("update settings");
    assert!(saved.embedded_kernel_fallback);

    let reloaded = store.get_settings().expect("reload settings");
    assert!(reloaded.embedded_kernel_fallback);
    assert!(should_use_embedded_kernel(tmp.path()));

    // Verify serde default when deserializing legacy JSON without embeddedKernelFallback
    let mut legacy_val = serde_json::to_value(AppSettings::default()).unwrap();
    legacy_val
        .as_object_mut()
        .unwrap()
        .remove("embeddedKernelFallback");
    let legacy_parsed: AppSettings = serde_json::from_value(legacy_val).unwrap();
    assert!(!legacy_parsed.embedded_kernel_fallback);
}

/* ── 2. AC-2.4 Security Matrix & Unix File Permissions ── */

#[tokio::test]
async fn ac_2_4_security_origin_host_auth_and_unix_permissions() {
    // Hard refusal of non-loopback TCP bind (0.0.0.0)
    let non_loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
    let bind_err = bind_loopback_listener(non_loopback)
        .await
        .expect_err("0.0.0.0 bind must be refused");
    assert!(
        bind_err.to_string().contains("ERR_NON_LOOPBACK_BIND"),
        "unexpected error: {bind_err}"
    );

    let tmp = TempDir::new().expect("temp dir");
    let data_dir = tmp.path().to_path_buf();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let daemon = spawn_daemon(fast_test_daemon_config(data_dir.clone()), logs)
        .await
        .expect("spawn daemon");

    let addr: SocketAddr = daemon.discovery.http_addr.parse().expect("parse addr");
    let token = daemon.auth_token.clone();

    // Verify Unix file permissions: run/ = 0700, lock/token/json/sock = 0600
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let run_dir = data_dir.join("run");
        let run_mode = std::fs::metadata(&run_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(run_mode, 0o700, "run dir must be 0700, got {run_mode:o}");

        for p in [
            run_dir.join("keeld.lock"),
            run_dir.join("keeld.token"),
            run_dir.join("keeld.json"),
            PathBuf::from(&daemon.discovery.socket_path),
        ] {
            let mode = std::fs::metadata(&p)
                .unwrap_or_else(|e| panic!("stat {}: {e}", p.display()))
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{} must be 0600, got {mode:o}", p.display());
        }
    }

    // 1. Forged Host (DNS Rebinding) -> 403 across all endpoints
    for (method, path) in [
        ("GET", "/api/v1/healthz"),
        ("POST", "/api/v1/ws-ticket"),
        ("POST", "/api/v1/rpc/list_threads"),
        ("POST", "/api/v1/daemon/drain"),
        ("POST", "/api/v1/daemon/shutdown"),
        ("GET", "/api/v1/ws?ticket=kwt_fake"),
        ("POST", "/mcp"),
    ] {
        let req = format!(
            "{method} {path} HTTP/1.1\r\n\
             Host: evil.rebind.test\r\n\
             Authorization: Bearer {token}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: 2\r\n\
             Connection: close\r\n\r\n{{}}"
        );
        let (status, _) = send_raw_http_request(addr, &req).await;
        assert_eq!(
            status, 403,
            "forged Host must return 403 on {method} {path}, got {status}"
        );
    }

    // 2. Illegal Origin -> 403 across all endpoints
    for (method, path) in [
        ("GET", "/api/v1/healthz"),
        ("POST", "/api/v1/ws-ticket"),
        ("POST", "/api/v1/rpc/list_threads"),
        ("POST", "/api/v1/daemon/drain"),
        ("POST", "/api/v1/daemon/shutdown"),
        ("GET", "/api/v1/ws?ticket=kwt_fake"),
        ("POST", "/mcp"),
    ] {
        let req = format!(
            "{method} {path} HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Origin: https://evil.example\r\n\
             Authorization: Bearer {token}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: 2\r\n\
             Connection: close\r\n\r\n{{}}"
        );
        let (status, _) = send_raw_http_request(addr, &req).await;
        assert_eq!(
            status, 403,
            "illegal Origin must return 403 on {method} {path}, got {status}"
        );
    }

    // 3. Missing / wrong Bearer token -> 401 on authenticated endpoints (including TCP /mcp & /health!)
    for auth_header in ["", "Authorization: Bearer wrong_token_value\r\n"] {
        for (method, path) in [
            ("POST", "/api/v1/ws-ticket"),
            ("POST", "/api/v1/rpc/list_threads"),
            ("POST", "/api/v1/daemon/drain"),
            ("POST", "/api/v1/daemon/shutdown"),
            ("POST", "/mcp"),
            ("GET", "/health"),
        ] {
            let req = format!(
                "{method} {path} HTTP/1.1\r\n\
                 Host: {addr}\r\n\
                 {auth_header}\
                 Content-Type: application/json\r\n\
                 Content-Length: 2\r\n\
                 Connection: close\r\n\r\n{{}}"
            );
            let (status, _) = send_raw_http_request(addr, &req).await;
            assert_eq!(
                status, 401,
                "missing/wrong token must return 401 on {method} {path}, got {status}"
            );
        }
    }

    // 3b. CORS preflight `OPTIONS` + `Access-Control-*` headers for desktop WebView origins,
    //     and `403` with ZERO CORS headers for disallowed origins.
    for allowed_origin in ["tauri://localhost", "http://127.0.0.1:5173", "https://tauri.localhost"] {
        for preflight_path in ["/api/v1/rpc/list_threads", "/api/v1/ws-ticket", "/api/v1/daemon/drain"] {
            let opt_req = format!(
                "OPTIONS {preflight_path} HTTP/1.1\r\n\
                 Host: {addr}\r\n\
                 Origin: {allowed_origin}\r\n\
                 Access-Control-Request-Method: POST\r\n\
                 Access-Control-Request-Headers: Authorization, Content-Type, X-Keel-Idempotency-Key\r\n\
                 Connection: close\r\n\r\n"
            );
            let (st, raw) = send_raw_http_request(addr, &opt_req).await;
            assert_eq!(
                st, 204,
                "CORS preflight OPTIONS {preflight_path} for {allowed_origin} must return 204, got {st}: {raw}"
            );
            let lower = raw.to_ascii_lowercase();
            assert!(
                lower.contains(&format!("access-control-allow-origin: {}", allowed_origin.to_ascii_lowercase())),
                "missing echoed ACAO for {allowed_origin}: {raw}"
            );
            assert!(lower.contains("access-control-allow-credentials: true"), "missing ACAC: {raw}");
            assert!(lower.contains("x-keel-idempotency-key"), "missing idempotency header in ACAH: {raw}");
        }
    }

    let evil_opt_req = format!(
        "OPTIONS /api/v1/rpc/list_threads HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Origin: https://evil.example\r\n\
         Access-Control-Request-Method: POST\r\n\
         Connection: close\r\n\r\n"
    );
    let (evil_opt_st, evil_opt_raw) = send_raw_http_request(addr, &evil_opt_req).await;
    assert_eq!(evil_opt_st, 403);
    assert!(
        !evil_opt_raw.to_ascii_lowercase().contains("access-control-"),
        "disallowed Origin must emit ZERO CORS headers: {evil_opt_raw}"
    );

    // 4. Missing / invalid WS ticket -> 401
    let ws_no_ticket = format!(
        "GET /api/v1/ws HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    );
    let (st_no_ticket, _) = send_raw_http_request(addr, &ws_no_ticket).await;
    assert_eq!(st_no_ticket, 401);

    let ws_bad_ticket = format!(
        "GET /api/v1/ws?ticket=kwt_invalid_ticket_000 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    );
    let (st_bad_ticket, _) = send_raw_http_request(addr, &ws_bad_ticket).await;
    assert_eq!(st_bad_ticket, 401);

    // 5. Valid Bearer token succeeds on RPC (with echoed CORS Origin), ws-ticket, and TCP /mcp
    let client = test_http_client();
    let rpc_ok = client
        .post(format!("{}/api/v1/rpc/list_threads", daemon.discovery.http_base_url))
        .header("Origin", "tauri://localhost")
        .bearer_auth(&token)
        .json(&json!({}))
        .send()
        .await
        .expect("rpc call");
    assert_eq!(rpc_ok.status(), reqwest::StatusCode::OK);
    assert_eq!(
        rpc_ok
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("tauri://localhost")
    );

    let mcp_tcp_ok = client
        .post(format!("{}/mcp", daemon.discovery.http_base_url))
        .bearer_auth(&token)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}))
        .send()
        .await
        .expect("authenticated TCP /mcp call");
    assert_eq!(mcp_tcp_ok.status(), reqwest::StatusCode::OK);

    // 5b. On Unix, private `0600 keeld.sock` allows `/mcp` without Bearer token
    #[cfg(unix)]
    {
        let mut uds = tokio::net::UnixStream::connect(&daemon.discovery.socket_path)
            .await
            .expect("connect keeld.sock");
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#;
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        uds.write_all(req.as_bytes()).await.unwrap();
        uds.flush().await.unwrap();
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(3), uds.read_to_end(&mut raw)).await;
        let text = String::from_utf8_lossy(&raw);
        assert!(
            text.starts_with("HTTP/1.1 200"),
            "private 0600 keeld.sock /mcp must return 200 without Bearer, got: {text}"
        );
    }

    let ticket_resp = client
        .post(format!("{}/api/v1/ws-ticket", daemon.discovery.http_base_url))
        .bearer_auth(&token)
        .send()
        .await
        .expect("ws-ticket call");
    assert_eq!(ticket_resp.status(), reqwest::StatusCode::OK);

    // Daemon must remain alive after all rejected attacks, then shut down cleanly
    assert!(!daemon.control.is_draining());
    daemon.control.request_shutdown();
    let _ = daemon.join_handle.await;
}

/* ── 3. AC-2.5 Dual Independent --data-dir Isolation ── */

#[tokio::test]
async fn ac_2_5_dual_data_dir_isolation_and_lock_exclusivity() {
    let dir_a = TempDir::new().expect("temp dir A");
    let dir_b = TempDir::new().expect("temp dir B");

    let logs_a = Arc::new(LogRingBuffer::default_capacity());
    let logs_b = Arc::new(LogRingBuffer::default_capacity());

    let daemon_a = spawn_daemon(fast_test_daemon_config(dir_a.path().to_path_buf()), logs_a)
        .await
        .expect("spawn daemon A");
    let daemon_b = spawn_daemon(fast_test_daemon_config(dir_b.path().to_path_buf()), logs_b)
        .await
        .expect("spawn daemon B");

    assert_ne!(daemon_a.discovery.http_addr, daemon_b.discovery.http_addr);
    assert_ne!(daemon_a.discovery.socket_path, daemon_b.discovery.socket_path);
    assert_ne!(daemon_a.auth_token, daemon_b.auth_token);

    // Second lock acquisition on dir_a MUST fail with DaemonAlreadyRunningError
    let dup_lock_err = DaemonLockGuard::acquire(DaemonRunPaths::for_data_dir(dir_a.path()))
        .err()
        .expect("second lock on same data_dir must fail");
    assert!(
        dup_lock_err.is::<DaemonAlreadyRunningError>(),
        "expected DaemonAlreadyRunningError, got: {dup_lock_err:#}"
    );

    // Targeted shutdown of daemon B must NOT affect daemon A
    let stopped_b = shutdown_daemon_in_dir(dir_b.path(), true)
        .await
        .expect("shutdown daemon B");
    assert!(stopped_b);
    let _ = tokio::time::timeout(Duration::from_secs(3), daemon_b.join_handle)
        .await
        .expect("daemon B exited promptly");

    // Daemon A remains 100% healthy and responsive
    let client = test_http_client();
    let health_a: DaemonHealthz = client
        .get(format!("{}/api/v1/healthz", daemon_a.discovery.http_base_url))
        .send()
        .await
        .expect("healthz A")
        .json()
        .await
        .expect("parse healthz A");
    assert!(health_a.ok);
    assert!(!health_a.draining);

    // Sync shutdown helper also cleanly stops daemon A
    let dir_a_path = dir_a.path().to_path_buf();
    let stopped_a = tokio::task::spawn_blocking(move || shutdown_daemon_in_dir_sync(&dir_a_path, true))
        .await
        .unwrap();
    assert!(stopped_a);
    let _ = tokio::time::timeout(Duration::from_secs(3), daemon_a.join_handle)
        .await
        .expect("daemon A exited promptly");
}

/* ── 4. AC-2.1 Detached `keeld` Process + `/mcp` + `keel-mcp-bridge` Self-Heal ── */

#[cfg(feature = "desktop-gui")]
#[tokio::test]
async fn ac_2_1_detached_keeld_survives_host_exit_and_bridge_self_heals() {
    let Some(keeld_bin) = locate_built_bin("keeld") else {
        eprintln!("Skipping AC-2.1 binary test: keeld binary not built yet");
        return;
    };
    let Some(bridge_bin) = locate_built_bin("keel-mcp-bridge") else {
        eprintln!("Skipping AC-2.1 binary test: keel-mcp-bridge binary not built yet");
        return;
    };

    let tmp = TempDir::new().expect("temp dir");
    let data_dir = tmp.path().to_path_buf();
    let sink = Arc::new(RecordingSink::new());

    // 1. Supervisor launches detached `keeld` process
    let supervisor = crate::host_shell::daemon_supervisor::DaemonSupervisor::new_daemon(
        data_dir.clone(),
        sink.clone(),
    );
    supervisor.set_keeld_binary_override(Some(keeld_bin.clone()));

    let status1 = supervisor
        .ensure_daemon()
        .await
        .expect("supervisor ensure_daemon");
    assert_eq!(status1.mode, "daemon");
    assert!(status1.running);
    let daemon_pid_1 = status1.pid.expect("daemon pid");
    let mcp_url_1 = format!(
        "{}/mcp",
        status1.http_base_url.as_deref().unwrap().trim_end_matches('/')
    );

    // 2. Drop the host supervisor completely (simulating GUI shell exit/crash)
    drop(supervisor);
    tokio::time::sleep(Duration::from_millis(150)).await;

    // 3. Verify `keeld` PID is STILL ALIVE and healthy after host exited
    assert!(
        is_pid_alive(daemon_pid_1),
        "detached keeld PID {daemon_pid_1} must survive host exit"
    );
    let client = test_http_client();
    let health: DaemonHealthz = client
        .get(format!(
            "{}/api/v1/healthz",
            status1.http_base_url.as_deref().unwrap()
        ))
        .send()
        .await
        .expect("healthz after host drop")
        .json()
        .await
        .expect("parse healthz");
    assert_eq!(health.pid, daemon_pid_1);

    // 4. Launch persistent `keel-mcp-bridge` pointing at KEEL_DATA_DIR (prefers keeld.sock)
    //    plus old KEEL_MCP_URL to prove self-healing across daemon restart!
    let mut bridge = tokio::process::Command::new(&bridge_bin)
        .env("KEEL_DATA_DIR", &data_dir)
        .env("KEEL_MCP_URL", &mcp_url_1)
        .env("KEEL_THREAD_ID", "thread-ac-2-1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn keel-mcp-bridge");

    let mut bridge_in = bridge.stdin.take().unwrap();
    let bridge_out = bridge.stdout.take().unwrap();
    let mut bridge_lines = BufReader::new(bridge_out).lines();

    // First MCP call over keeld.sock succeeds
    bridge_in
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\"}}\n")
        .await
        .unwrap();
    bridge_in.flush().await.unwrap();
    let line1 = tokio::time::timeout(Duration::from_secs(5), bridge_lines.next_line())
        .await
        .expect("bridge init timeout")
        .unwrap()
        .unwrap();
    let msg1: Value = serde_json::from_str(&line1).unwrap();
    assert_eq!(msg1["id"], 1);
    assert_eq!(msg1["result"]["serverInfo"]["name"], "keel-orchestrator-mcp");

    // 5. Simulate `keeld` restart on a fresh PID/port while `keel-mcp-bridge` stays open!
    let sup2 = crate::host_shell::daemon_supervisor::DaemonSupervisor::new_daemon(
        data_dir.clone(),
        Arc::new(RecordingSink::new()),
    );
    sup2.set_keeld_binary_override(Some(keeld_bin));
    let status2 = sup2
        .drain_restart(true)
        .await
        .expect("restart keeld for bridge self-heal check");
    let daemon_pid_2 = status2.pid.expect("new daemon pid");
    assert_ne!(daemon_pid_1, daemon_pid_2);

    // Second MCP call on the SAME long-lived `keel-mcp-bridge` process must auto-rediscover
    // `<data_dir>/run/keeld.json` / `keeld.sock` and succeed with zero error!
    bridge_in
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n")
        .await
        .unwrap();
    bridge_in.flush().await.unwrap();
    let line2 = tokio::time::timeout(Duration::from_secs(5), bridge_lines.next_line())
        .await
        .expect("bridge tools/list timeout after restart")
        .unwrap()
        .unwrap();
    let msg2: Value = serde_json::from_str(&line2).unwrap();
    assert_eq!(msg2["id"], 2);
    assert!(
        msg2["result"]["tools"].as_array().is_some_and(|a| !a.is_empty()),
        "expected valid tools/list after keeld restart self-heal, got: {msg2}"
    );

    drop(bridge_in);
    let _ = bridge.wait().await;
    sup2.stop_daemon(true).await.expect("cleanup keeld");
}

/* ── 5. AC-2.2 DrainMode Zero-Interruption Upgrade Handoff (< 1s) ── */

#[cfg(feature = "desktop-gui")]
#[tokio::test]
async fn ac_2_2_drain_mode_preserves_active_turn_and_hot_switches_under_1s() {
    let Some(keeld_bin) = locate_built_bin("keeld") else {
        eprintln!("Skipping AC-2.2 DrainMode test: keeld binary not built yet");
        return;
    };

    let tmp = TempDir::new().expect("temp dir");
    let data_dir = tmp.path().to_path_buf();

    // 1. Start an in-process "old version" `keeld` with an active synthetic turn.
    let mut old_cfg = fast_test_daemon_config(data_dir.clone());
    old_cfg.version_override = Some("0.4.27-old".to_string());
    let old_daemon = spawn_daemon(old_cfg, Arc::new(LogRingBuffer::default_capacity()))
        .await
        .expect("spawn old keeld");
    let active_turn_lease = old_daemon.control.acquire_synthetic_turn();

    // 2. Supervisor expects current version -> detects mismatch with active_turns == 1 -> DrainMode!
    let sink = Arc::new(RecordingSink::new());
    let supervisor = crate::host_shell::daemon_supervisor::DaemonSupervisor::new_daemon(
        data_dir.clone(),
        sink.clone(),
    );
    supervisor.set_keeld_binary_override(Some(keeld_bin));

    let draining_status = supervisor
        .ensure_daemon()
        .await
        .expect("ensure_daemon into DrainMode");
    assert!(draining_status.running);
    assert!(draining_status.draining, "old keeld must enter DrainMode");
    assert_eq!(draining_status.version, "0.4.27-old");
    assert_eq!(
        draining_status.pending_upgrade_version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(draining_status.active_turns, 1);

    // 3. While draining: new-turn RPC rejected with 503 ERR_DAEMON_DRAINING,
    //    read-only & in-flight RPCs continue working seamlessly!
    let client = test_http_client();
    let blocked_resp = client
        .post(format!(
            "{}/api/v1/rpc/enqueue_thread_prompt",
            old_daemon.discovery.http_base_url
        ))
        .bearer_auth(&old_daemon.auth_token)
        .json(&json!({}))
        .send()
        .await
        .expect("blocked new-turn rpc");
    assert_eq!(blocked_resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let blocked_json: Value = blocked_resp.json().await.unwrap();
    assert_eq!(blocked_json["code"], "ERR_DAEMON_DRAINING");

    let allowed_resp = client
        .post(format!(
            "{}/api/v1/rpc/list_threads",
            old_daemon.discovery.http_base_url
        ))
        .bearer_auth(&old_daemon.auth_token)
        .json(&json!({}))
        .send()
        .await
        .expect("read rpc while draining");
    assert_eq!(allowed_resp.status(), reqwest::StatusCode::OK);

    // 3b. Open a LIVE WebSocket connection to `old_daemon` while draining to prove that active
    //     WS peers receive a clean Close(1001, "daemon_restarting") and NEVER stall shutdown!
    let ws_ticket_val: Value = client
        .post(format!(
            "{}/api/v1/ws-ticket",
            old_daemon.discovery.http_base_url
        ))
        .bearer_auth(&old_daemon.auth_token)
        .send()
        .await
        .expect("mint ws ticket during drain")
        .json()
        .await
        .unwrap();
    let ws_ticket = ws_ticket_val["ticket"].as_str().expect("ws ticket string");
    let old_addr: SocketAddr = old_daemon.discovery.http_addr.parse().unwrap();
    let mut ws_stream = TcpStream::connect(old_addr).await.expect("connect ws");
    let ws_key = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(uuid::Uuid::new_v4().as_bytes())
    };
    let ws_upgrade = format!(
        "GET /api/v1/ws?ticket={ws_ticket} HTTP/1.1\r\n\
         Host: {old_addr}\r\n\
         Origin: tauri://localhost\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {ws_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    ws_stream.write_all(ws_upgrade.as_bytes()).await.unwrap();
    let mut ws_buf = Vec::new();
    let mut tmp_chunk = [0u8; 2048];
    let hdr_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(2), ws_stream.read(&mut tmp_chunk))
            .await
            .expect("ws upgrade timeout")
            .unwrap();
        assert!(n > 0, "ws EOF during handshake");
        ws_buf.extend_from_slice(&tmp_chunk[..n]);
        if let Some(pos) = ws_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    assert!(
        String::from_utf8_lossy(&ws_buf[..hdr_end]).contains("101 Switching Protocols"),
        "expected 101 Switching Protocols"
    );
    let ws_tail = ws_buf.split_off(hdr_end);
    let ws_close_task = tokio::spawn(async move {
        let mut buf = ws_tail;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            while buf.len() < 2 {
                let mut tmp = [0u8; 4096];
                match tokio::time::timeout(Duration::from_millis(500), ws_stream.read(&mut tmp))
                    .await
                {
                    Ok(Ok(0)) | Err(_) => return None,
                    Ok(Ok(n)) => buf.extend_from_slice(&tmp[..n]),
                    Ok(Err(_)) => return None,
                }
            }
            let opcode = buf[0] & 0x0f;
            let len_code = (buf[1] & 0x7f) as usize;
            let (hdr_len, payload_len) = match len_code {
                0..=125 => (2usize, len_code),
                126 => {
                    while buf.len() < 4 {
                        let mut tmp = [0u8; 4096];
                        let n = ws_stream.read(&mut tmp).await.ok()?;
                        if n == 0 {
                            return None;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    (4usize, u16::from_be_bytes([buf[2], buf[3]]) as usize)
                }
                _ => {
                    while buf.len() < 10 {
                        let mut tmp = [0u8; 4096];
                        let n = ws_stream.read(&mut tmp).await.ok()?;
                        if n == 0 {
                            return None;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    (
                        10usize,
                        u64::from_be_bytes([
                            buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9],
                        ]) as usize,
                    )
                }
            };
            while buf.len() < hdr_len + payload_len {
                let mut tmp = [0u8; 4096];
                let n = ws_stream.read(&mut tmp).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let payload: Vec<u8> = buf[hdr_len..hdr_len + payload_len].to_vec();
            buf.drain(0..hdr_len + payload_len);
            if opcode == 0x8 && payload.len() >= 2 {
                let code = u16::from_be_bytes([payload[0], payload[1]]);
                let reason = String::from_utf8_lossy(&payload[2..]).to_string();
                return Some((code, reason));
            }
        }
        None
    });

    // Non-forced stop_daemon must refuse while busy
    let non_forced_stop = supervisor.stop_daemon(false).await;
    assert!(
        non_forced_stop.is_err(),
        "non-forced stop_daemon must reject while active_turns > 0"
    );

    // 4. Release the in-flight turn -> old keeld sends WS Close 1001, exits cleanly,
    //    and supervisor spawns new keeld strictly < 1s!
    let handoff_start = Instant::now();
    drop(active_turn_lease);

    let _ = tokio::time::timeout(Duration::from_secs(2), old_daemon.join_handle)
        .await
        .expect("old keeld must exit promptly once turns reach 0");

    let ws_close = ws_close_task.await.expect("join ws close reader");
    assert_eq!(
        ws_close,
        Some((1001, "daemon_restarting".to_string())),
        "active WS peer must receive clean 1001 Going Away on DrainMode exit"
    );

    // Wait for supervisor watcher to bring up the new keeld version
    let mut upgraded: Option<HostDaemonStatus> = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let st = supervisor.status().await;
        if st.running && st.version == env!("CARGO_PKG_VERSION") && !st.draining {
            upgraded = Some(st);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let elapsed = handoff_start.elapsed();
    let final_status = upgraded.expect("supervisor must hot-switch to new keeld version");
    assert_eq!(final_status.version, env!("CARGO_PKG_VERSION"));
    assert!(!final_status.draining);
    assert_eq!(final_status.pending_upgrade_version, None);
    assert!(
        elapsed < Duration::from_secs(1),
        "DrainMode handoff with live WS took {elapsed:?}, expected < 1s per AC-2.2"
    );

    // Verify `"host:daemon_state_changed"` events emitted for BOTH draining and upgraded states
    let emitted = sink.snapshot();
    let state_events: Vec<&Value> = emitted
        .iter()
        .filter(|(ev, _)| ev == crate::host_shell::HOST_EVENT_DAEMON_STATE_CHANGED)
        .map(|(_, payload)| payload)
        .collect();
    assert!(
        state_events.iter().any(|p| p["draining"] == true),
        "expected host:daemon_state_changed with draining=true"
    );
    assert!(
        state_events
            .iter()
            .any(|p| p["draining"] == false && p["version"] == env!("CARGO_PKG_VERSION")),
        "expected host:daemon_state_changed with upgraded version"
    );

    // Cleanup spawned replacement keeld
    supervisor.stop_daemon(true).await.expect("cleanup upgraded keeld");
}

/* ── 6. Non-`agy` Idle TTL Reaper (With Active Turn & Pending Approval Exemptions) ── */

fn write_mock_acp_script(dir: &Path) -> PathBuf {
    let script_path = dir.join("mock_acp_agent.py");
    let script = r#"#!/usr/bin/env python3
import json, sys, time

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    rid = msg.get("id")
    method = msg.get("method", "")
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": rid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": False},
                "agentInfo": {"name": "mock-reaper-agent", "version": "1.0.0"}
            }
        }
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        resp = {
            "jsonrpc": "2.0",
            "id": rid,
            "result": {"sessionId": "mock-acp-sid-1", "configOptions": []}
        }
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        time.sleep(0.6)
        resp = {"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#;
    std::fs::write(&script_path, script).expect("write mock acp script");
    script_path
}

#[tokio::test]
async fn non_agy_idle_ttl_reaper_exempts_agy_active_turns_and_pending_approvals() {
    let Ok(python_bin) = which::which("python3") else {
        eprintln!("Skipping reaper test: python3 not found");
        return;
    };

    let tmp = TempDir::new().expect("temp dir");
    let script = write_mock_acp_script(tmp.path());
    let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf()).expect("open store"));
    let pending_reg = crate::control_plane::PendingApprovalsRegistry::new(store.clone());
    let sink = Arc::new(RecordingSink::new());
    let store_api: Arc<dyn StoreApi> = store.clone();
    let router = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));

    let mk_cfg = |sid: &str, tid: &str, engine: EngineId| AcpLaunchConfig {
        session_id: sid.to_string(),
        thread_id: tid.to_string(),
        engine,
        binary: python_bin.display().to_string(),
        args: vec![script.display().to_string()],
        env: HashMap::new(),
        cwd: tmp.path().display().to_string(),
        mcp_url: None,
        bridge_binary: None,
        resume_acp_session_id: None,
        handshake_timeout: Duration::from_secs(5),
        initial_config_overrides: Vec::new(),
    };

    // 1. Spawn 4 sessions: idle non-agy (`claude`), busy non-agy (`cursor`), pending-approval non-agy (`cdx`), and `agy`
    let c_idle = crate::acp::client::AcpStdioClient::spawn_and_handshake(
        mk_cfg("sid-claude-idle", "thr-idle", EngineId::Claude),
        store_api.clone(),
        sink.clone(),
        Arc::new(tokio::sync::RwLock::new(HashMap::new())),
    )
    .await
    .expect("spawn claude idle");

    let c_busy = crate::acp::client::AcpStdioClient::spawn_and_handshake(
        mk_cfg("sid-cursor-busy", "thr-busy", EngineId::Cursor),
        store_api.clone(),
        sink.clone(),
        Arc::new(tokio::sync::RwLock::new(HashMap::new())),
    )
    .await
    .expect("spawn cursor busy");

    let c_approval = crate::acp::client::AcpStdioClient::spawn_and_handshake(
        mk_cfg("sid-cdx-approval", "thr-approval", EngineId::Cdx),
        store_api.clone(),
        sink.clone(),
        Arc::new(tokio::sync::RwLock::new(HashMap::new())),
    )
    .await
    .expect("spawn cdx approval");

    let c_agy = crate::acp::client::AcpStdioClient::spawn_and_handshake(
        mk_cfg("sid-agy-exempt", "thr-agy", EngineId::Agy),
        store_api.clone(),
        sink.clone(),
        Arc::new(tokio::sync::RwLock::new(HashMap::new())),
    )
    .await
    .expect("spawn agy exempt");

    router.register_session_for_reaper_test("sid-claude-idle", "claude", "thr-idle", c_idle.clone()).await;
    router.register_session_for_reaper_test("sid-cursor-busy", "cursor", "thr-busy", c_busy.clone()).await;
    router
        .register_session_for_reaper_test("sid-cdx-approval", "cdx", "thr-approval", c_approval.clone())
        .await;
    router.register_session_for_reaper_test("sid-agy-exempt", "agy", "thr-agy", c_agy.clone()).await;

    // Launch a real in-flight prompt on `c_busy` (takes ~600ms) so active-turn exemption is tested live!
    let busy_prompt_handle = {
        let c_busy_bg = c_busy.clone();
        tokio::spawn(async move {
            let _ = c_busy_bg
                .prompt_with_images("long turn", &[], None, Duration::from_secs(5))
                .await;
        })
    };

    // Register a pending approval for `sid-cdx-approval` -> MUST be exempt!
    pending_reg.register(AcpPermissionRequestEvent {
        request_id: "perm-reaper-1".to_string(),
        session_id: "sid-cdx-approval".to_string(),
        thread_id: "thr-approval".to_string(),
        engine: EngineId::Cdx,
        title: "Approve tool".to_string(),
        description: "Confirm test tool call".to_string(),
        options: vec![AcpPermissionOption {
            id: "allow".to_string(),
            label: "Allow".to_string(),
            kind: Some("allow_once".to_string()),
        }],
    });

    // Wait beyond tiny test TTL (`120ms`) while `c_busy` is still mid-turn (~600ms)
    tokio::time::sleep(Duration::from_millis(160)).await;

    let reaped1 = router
        .reap_idle_non_agy_sessions(Duration::from_millis(120), Some(&pending_reg))
        .await;
    assert_eq!(
        reaped1,
        vec!["sid-claude-idle".to_string()],
        "only idle non-agy session without active turn or pending approval should be reaped"
    );
    assert!(c_idle.is_closed());
    assert!(!c_busy.is_closed(), "active-turn non-agy session must be exempt");
    assert!(!c_approval.is_closed(), "pending-approval session must be exempt");
    assert!(!c_agy.is_closed(), "agy session must be exempt");

    // Wait for `c_busy` turn to settle, resolve approval, then wait past TTL -> both reaped!
    let _ = busy_prompt_handle.await;
    pending_reg.resolve("perm-reaper-1");
    tokio::time::sleep(Duration::from_millis(150)).await;
    let mut reaped2 = router
        .reap_idle_non_agy_sessions(Duration::from_millis(120), Some(&pending_reg))
        .await;
    reaped2.sort();
    assert_eq!(
        reaped2,
        vec!["sid-cdx-approval".to_string(), "sid-cursor-busy".to_string()]
    );
    assert!(c_approval.is_closed());
    assert!(c_busy.is_closed());
    assert!(!c_agy.is_closed(), "agy session must remain exempt");

    // Cleanup remaining mock process
    let _ = c_agy.close("test_done").await;
}

/* ── 7. Daemon Autonomous Power Assertion Guard ── */

#[test]
fn daemon_power_guard_enables_on_active_turns_and_releases_cleanly() {
    let mut guard = DaemonPowerGuard::new(Duration::ZERO);
    assert!(!guard.is_assertion_active());

    let enabled = guard.reconcile(1);
    #[cfg(target_os = "macos")]
    {
        if which::which("caffeinate").is_ok() {
            assert!(enabled);
            let pid = guard.assertion_pid().expect("caffeinate pid");
            assert!(is_pid_alive(pid));

            let after_idle = guard.reconcile(0);
            assert!(!after_idle);
            assert!(guard.assertion_pid().is_none());
            // Give OS a brief moment to reap the terminated caffeinate process
            std::thread::sleep(Duration::from_millis(50));
            assert!(!is_pid_alive(pid));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        assert!(enabled);
        assert!(!guard.reconcile(0));
    }
}

#[test]
fn discovery_never_leaks_auth_token_on_disk() {
    let tmp = TempDir::new().expect("temp dir");
    let paths = DaemonRunPaths::for_data_dir(tmp.path());
    let guard = DaemonLockGuard::acquire(paths).expect("acquire lock");
    let token = "kdt_super_secret_do_not_put_in_json";
    guard.write_token(token).expect("write token");
    guard
        .write_discovery(&crate::daemon::lock_and_discovery::KeeldDiscovery {
            pid: std::process::id(),
            version: "0.4.28".to_string(),
            protocol_version: 1,
            http_addr: "127.0.0.1:12345".to_string(),
            http_base_url: "http://127.0.0.1:12345".to_string(),
            ws_url: "ws://127.0.0.1:12345/api/v1/ws".to_string(),
            mcp_url: "http://127.0.0.1:12345/mcp".to_string(),
            socket_path: guard.paths().socket_path.display().to_string(),
            data_dir: tmp.path().display().to_string(),
            started_at: "2026-12-24T00:00:00Z".to_string(),
        })
        .expect("write discovery");

    let json_raw = std::fs::read_to_string(&guard.paths().discovery_path).unwrap();
    assert!(!json_raw.contains(token));
    assert_eq!(read_auth_token(tmp.path()).unwrap().as_deref(), Some(token));
    assert!(read_discovery(tmp.path()).unwrap().is_some());
}

#[test]
fn self_debug_shutdown_guard_fails_closed_on_primary_or_relative_paths() {
    let primary = TempDir::new().expect("primary dir");
    // Relative paths MUST be refused
    assert!(!crate::diagnostics::shutdown_isolated_debug_daemon_for_host(
        Some("relative/path"),
        Some(primary.path()),
    ));
    // Exact primary dir MUST be refused
    assert!(!crate::diagnostics::shutdown_isolated_debug_daemon_for_host(
        Some(&primary.path().display().to_string()),
        Some(primary.path()),
    ));
    // Symlink pointing to primary dir MUST be refused
    #[cfg(unix)]
    {
        let alias_holder = TempDir::new().expect("alias holder");
        let symlink_path = alias_holder.path().join("primary-alias");
        std::os::unix::fs::symlink(primary.path(), &symlink_path).expect("create symlink");
        assert!(!crate::diagnostics::shutdown_isolated_debug_daemon_for_host(
            Some(&symlink_path.display().to_string()),
            Some(primary.path()),
        ));
    }
}

#[test]
fn mcp_runtime_context_injects_http_bearer_and_stdio_data_dir() {
    let mut http_params = crate::acp::protocol::build_session_new_params_ext(
        "/tmp/repo",
        "thr-123",
        Some("http://127.0.0.1:41234/mcp"),
        Some("/usr/local/bin/keel-mcp-bridge"),
        true,
        true,
        None,
        &[],
    );
    crate::acp::protocol::apply_keel_mcp_runtime_context(
        &mut http_params,
        Some("kdt_test_token_abc"),
        Some("/tmp/keel-data"),
    );
    let headers = http_params["mcpServers"][0]["headers"].as_array().unwrap();
    assert!(headers
        .iter()
        .any(|h| h["name"] == "Authorization" && h["value"] == "Bearer kdt_test_token_abc"));

    let mut stdio_params = crate::acp::protocol::build_session_new_params(
        "/tmp/repo",
        "thr-123",
        Some("http://127.0.0.1:41234/mcp"),
        Some("/usr/local/bin/keel-mcp-bridge"),
        false,
    );
    crate::acp::protocol::apply_keel_mcp_runtime_context(
        &mut stdio_params,
        Some("kdt_test_token_abc"),
        Some("/tmp/keel-data"),
    );
    let env_arr = stdio_params["mcpServers"][0]["env"].as_array().unwrap();
    assert_eq!(env_arr[0]["name"], "KEEL_MCP_URL");
    assert_eq!(env_arr[1]["name"], "KEEL_THREAD_ID");
    assert_eq!(env_arr[2]["name"], "KEEL_DATA_DIR");
    assert_eq!(env_arr[2]["value"], "/tmp/keel-data");
}

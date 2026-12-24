//! Independent pure-Rust `keeld` microkernel daemon runtime.
//!
//! Zero Tauri / WebKit / GUI dependencies: owns SQLite WAL pool, 18 ACP engines,
//! warm `agy` pools, lazy PTYs, Orchestrator MCP Hub (`/mcp`), `bot_scheduler`,
//! `WorkstationBridgeClient`, `MeshRuntime`, and `SeqEventBus`.

pub mod axum_server;
pub mod lock_and_discovery;
pub mod reaper_and_power;

#[cfg(test)]
mod tests;

use crate::control_plane::CONTROL_PLANE_PROTOCOL_VERSION;
use crate::daemon::axum_server::{
    bind_daemon_listeners, build_daemon_http_state, build_daemon_router, serve_daemon_listeners,
    DaemonRuntimeControl,
};
use crate::daemon::lock_and_discovery::{
    generate_daemon_auth_token, read_auth_token, read_discovery, DaemonLockGuard, DaemonRunPaths,
    KeeldDiscovery,
};
use crate::daemon::reaper_and_power::{spawn_reaper_and_power_task, ReaperAndPowerConfig};
use crate::diagnostics::LogRingBuffer;
use crate::remote::rpc::KernelServices;
use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

/// Idempotently install the ring rustls CryptoProvider before constructing `reqwest::Client`
/// (required when `reqwest` uses `rustls-no-provider`, e.g., in thin-host `daemon` mode and `keeld`).
#[allow(deprecated)]
pub fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// Environment variable that forces single-process embedded kernel fallback (`1`/`true`).
pub const KEEL_EMBEDDED_KERNEL_ENV: &str = "KEEL_EMBEDDED_KERNEL";

/// Configuration for running an in-process or standalone `keeld` daemon instance.
#[derive(Debug, Clone)]
pub struct DaemonRunConfig {
    pub data_dir: PathBuf,
    pub port: u16,
    pub start_background_services: bool,
    pub reaper_and_power: ReaperAndPowerConfig,
    /// Optional version string override (for `DrainMode` upgrade tests).
    pub version_override: Option<String>,
}

impl DaemonRunConfig {
    pub fn for_data_dir(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            port: 0,
            start_background_services: true,
            reaper_and_power: ReaperAndPowerConfig::default(),
            version_override: None,
        }
    }
}

/// Handle returned when launching a `keeld` instance programmatically (used by integration tests).
pub struct RunningDaemonHandle {
    pub discovery: KeeldDiscovery,
    pub auth_token: String,
    pub kernel: Arc<KernelServices>,
    pub control: Arc<DaemonRuntimeControl>,
    pub join_handle: tokio::task::JoinHandle<Result<()>>,
}

/// Parsed response from `GET /api/v1/healthz`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonHealthz {
    pub ok: bool,
    pub pid: u32,
    pub version: String,
    pub protocol_version: u32,
    #[serde(default)]
    pub draining: bool,
    #[serde(default)]
    pub active_turns: usize,
    #[serde(default)]
    pub active_ptys: usize,
    #[serde(default)]
    pub latest_seq: u64,
    #[serde(default)]
    pub pending_approvals: usize,
    #[serde(default)]
    pub active_ws_connections: usize,
}

/// Determine whether the escape-hatch embedded single-process kernel mode is enabled for `data_dir`
/// without opening a write-locked `Store` or starting `KernelServices`.
///
/// Priority:
/// 1. `KEEL_EMBEDDED_KERNEL` env var (`1`/`true`/`yes` => true, `0`/`false`/`no` => false).
/// 2. `<data_dir>/config.toml` `embedded_kernel_fallback`.
/// 3. Read-only SQLite fallback check on `<data_dir>/keel.db` `settings.embedded_kernel_fallback`.
pub fn should_use_embedded_kernel(data_dir: &Path) -> bool {
    if let Ok(raw) = std::env::var(KEEL_EMBEDDED_KERNEL_ENV) {
        let trimmed = raw.trim().to_ascii_lowercase();
        if matches!(trimmed.as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
        if matches!(trimmed.as_str(), "0" | "false" | "no" | "off") {
            return false;
        }
    }

    if let Ok(Some(settings)) = crate::store::files::read_config_toml(data_dir) {
        return settings.embedded_kernel_fallback;
    }

    let db_path = data_dir.join("keel.db");
    if db_path.is_file() {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if let Ok(conn) = rusqlite::Connection::open_with_flags(&db_path, flags) {
            let _ = conn.busy_timeout(Duration::from_millis(500));
            let val: rusqlite::Result<i64> = conn.query_row(
                "SELECT embedded_kernel_fallback FROM settings WHERE id = 1",
                [],
                |r| r.get(0),
            );
            if let Ok(flag) = val {
                return flag != 0;
            }
        }
    }

    false
}

/// Start a `keeld` runtime on the current Tokio runtime and return once listeners, token,
/// and `keeld.json` discovery file are ready on disk.
pub async fn spawn_daemon(
    config: DaemonRunConfig,
    logs: Arc<LogRingBuffer>,
) -> Result<RunningDaemonHandle> {
    let paths = DaemonRunPaths::for_data_dir(&config.data_dir);
    let lock_guard = DaemonLockGuard::acquire(paths.clone())?;

    let kernel = KernelServices::open_in_dir(config.data_dir.clone(), logs, None)?;
    let listeners = bind_daemon_listeners(&paths, config.port).await?;
    let http_addr = listeners.http_addr;
    let http_base_url = format!("http://{http_addr}");
    let ws_url = format!("ws://{http_addr}/api/v1/ws");
    let mcp_url = format!("{http_base_url}/mcp");

    let auth_token = generate_daemon_auth_token();
    lock_guard.write_token(&auth_token)?;

    let (mcp_router, mcp_info) = kernel
        .attach_mcp_hub_to_daemon(http_addr.port(), mcp_url.clone(), Some(auth_token.clone()))
        .await;
    tracing::info!(
        mcp_url = %mcp_info.url,
        tools = mcp_info.tools.len(),
        "keeld mounted Orchestrator MCP Hub on shared daemon router"
    );

    let (control, shutdown_rx) = DaemonRuntimeControl::new();
    let cp_state = build_daemon_http_state(
        kernel.clone(),
        auth_token.clone(),
        &control,
        config.version_override.clone(),
    );
    let router = build_daemon_router(cp_state.clone(), control.clone(), mcp_router);

    let version = config
        .version_override
        .clone()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());

    let discovery = KeeldDiscovery {
        pid: std::process::id(),
        version: version.clone(),
        protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
        http_addr: http_addr.to_string(),
        http_base_url: http_base_url.clone(),
        ws_url: ws_url.clone(),
        mcp_url: mcp_url.clone(),
        socket_path: listeners.socket_path_display.clone(),
        data_dir: config.data_dir.display().to_string(),
        started_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
    };
    lock_guard.write_discovery(&discovery)?;

    let start_bg = config.start_background_services;
    let reaper_cfg = config.reaper_and_power.clone();
    let kernel_bg = kernel.clone();
    let ctrl_bg = control.clone();
    let reaper_shutdown_rx = shutdown_rx.clone();

    let (ready_tx, ready_rx) = oneshot::channel::<()>();
    let join_handle = tokio::spawn(async move {
        let _lock_guard = lock_guard;

        if start_bg {
            let account_bg = kernel_bg.account.clone();
            tokio::spawn(async move {
                account_bg.refresh_on_startup().await;
            });
            kernel_bg.start_blind_push_observer(None);
            let acp_prewarm = kernel_bg.acp.clone();
            tokio::spawn(async move {
                let _ = tokio::task::spawn_blocking(crate::acp::registry::prewarm_shell_env).await;
                acp_prewarm.prewarm_default_engine().await;
            });
            crate::bot_scheduler::start_desktop_bot_scheduler(
                kernel_bg.store.clone(),
                kernel_bg.acp.clone(),
                kernel_bg.event_bus.clone(),
            );
            let mesh_bg = kernel_bg.mesh_runtime.clone();
            tokio::spawn(async move {
                if mesh_bg.has_persisted_live_state() {
                    if let Err(err) = mesh_bg.ensure_live_mesh_node().await {
                        tracing::warn!(
                            "keeld failed to restore persisted Keel Connect live MeshNode: {err}"
                        );
                    }
                }
            });
        }

        let mut reaper_handle = spawn_reaper_and_power_task(
            kernel_bg.clone(),
            ctrl_bg.extra_active_turns.clone(),
            reaper_cfg,
            reaper_shutdown_rx,
        );

        let _ = ready_tx.send(());

        let serve_res = serve_daemon_listeners(listeners, router, shutdown_rx).await;

        // Allow `reaper_and_power` task to release macOS `caffeinate` cleanly before aborting.
        if tokio::time::timeout(Duration::from_millis(500), &mut reaper_handle)
            .await
            .is_err()
        {
            reaper_handle.abort();
        }
        if start_bg {
            crate::bot_scheduler::stop_desktop_bot_scheduler();
        }
        crate::workspace::watcher::stop_all_workspace_watchers();
        kernel_bg.acp.shutdown_all_sessions().await;
        kernel_bg.workspace.pty_kill_all();
        kernel_bg.mesh_runtime.shutdown_all_ssh_tunnels_sync();
        kernel_bg.account.shutdown_sync();
        kernel_bg.mcp_hub.stop().await;

        // `_lock_guard` drops here: cleans up keeld.json / keeld.sock and releases flock.
        serve_res
    });

    let _ = ready_rx.await;

    Ok(RunningDaemonHandle {
        discovery,
        auth_token,
        kernel,
        control,
        join_handle,
    })
}

/// Run `keeld` in the foreground until receiving SIGTERM / SIGINT or an authenticated
/// `/api/v1/daemon/{drain,shutdown}` request.
pub async fn run_daemon_until_signal(
    config: DaemonRunConfig,
    logs: Arc<LogRingBuffer>,
) -> Result<()> {
    let handle = spawn_daemon(config, logs).await?;
    tracing::info!(
        pid = handle.discovery.pid,
        version = %handle.discovery.version,
        http = %handle.discovery.http_base_url,
        socket = %handle.discovery.socket_path,
        data_dir = %handle.discovery.data_dir,
        "keeld microkernel daemon ready"
    );

    let ctrl_for_sig = handle.control.clone();
    let mut sig_shutdown_rx = handle.control.subscribe_shutdown();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm = signal(SignalKind::terminate()).ok();
            let mut sigint = signal(SignalKind::interrupt()).ok();
            tokio::select! {
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        let _ = s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    tracing::info!("keeld received SIGTERM; shutting down gracefully");
                    ctrl_for_sig.request_shutdown();
                }
                _ = async {
                    if let Some(ref mut s) = sigint {
                        let _ = s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    tracing::info!("keeld received SIGINT; shutting down gracefully");
                    ctrl_for_sig.request_shutdown();
                }
                _ = sig_shutdown_rx.wait_for(|v| *v) => {}
            }
        }
        #[cfg(not(unix))]
        {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("keeld received Ctrl-C; shutting down gracefully");
                    ctrl_for_sig.request_shutdown();
                }
                _ = sig_shutdown_rx.wait_for(|v| *v) => {}
            }
        }
    });

    handle.join_handle.await?
}

/// Send an authenticated `POST /api/v1/daemon/shutdown` request to the `keeld` instance owning
/// `target_data_dir` (used by `SelfDebugManager` teardown to stop only the isolated debug daemon).
pub async fn shutdown_daemon_in_dir(target_data_dir: &Path, force: bool) -> Result<bool> {
    let Some(discovery) = read_discovery(target_data_dir)? else {
        return Ok(false);
    };
    let Some(token) = read_auth_token(target_data_dir)? else {
        return Ok(false);
    };

    ensure_rustls_provider();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    let url = format!("{}/api/v1/daemon/shutdown", discovery.http_base_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .bearer_auth(token)
        .json(&json!({ "force": force }))
        .send()
        .await;

    match resp {
        Ok(r) if r.status().is_success() => Ok(true),
        Ok(_) | Err(_) => Ok(false),
    }
}

/// Synchronous best-effort helper for `SelfDebugManager::stop_instance` / `Drop` (raw loopback TCP,
/// never relies on a running Tokio runtime).
pub fn shutdown_daemon_in_dir_sync(target_data_dir: &Path, force: bool) -> bool {
    let Ok(Some(discovery)) = read_discovery(target_data_dir) else {
        return false;
    };
    let Ok(Some(token)) = read_auth_token(target_data_dir) else {
        return false;
    };
    let addr = discovery.http_addr.trim();
    if addr.is_empty() {
        return false;
    }
    let body = format!(r#"{{"force":{}}}"#, if force { "true" } else { "false" });
    let req = format!(
        "POST /api/v1/daemon/shutdown HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(
        &match addr.parse::<std::net::SocketAddr>() {
            Ok(sa) if sa.ip().is_loopback() => sa,
            _ => return false,
        },
        Duration::from_millis(800),
    ) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    use std::io::{Read, Write};
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut resp_buf = [0u8; 256];
    let n = stream.read(&mut resp_buf).unwrap_or(0);
    let head = String::from_utf8_lossy(&resp_buf[..n]);
    head.contains("200 OK")
}

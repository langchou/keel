//! Dual-transport (`127.0.0.1:<port>` + `0600 keeld.sock` / Windows Named Pipe) Axum server
//! for `keeld`, unifying:
//! - Phase 1 Control Plane v1 (`/api/v1/healthz`, `/api/v1/ws-ticket`, `/api/v1/ws`, `/api/v1/rpc/{method}`)
//! - Daemon lifecycle control (`/api/v1/daemon/drain`, `/api/v1/daemon/shutdown`)
//! - Embedded Orchestrator MCP Hub (`/mcp`, `/health`) on the same constant daemon endpoint.

use crate::control_plane::http_ws::{
    bind_loopback_listener, build_control_plane_router, check_host_and_origin,
    cors_and_host_origin_middleware, ControlPlaneHttpConfig, ControlPlaneHttpState,
};
use crate::control_plane::RpcResponseEnvelope;
#[cfg(unix)]
use crate::daemon::lock_and_discovery::{ensure_private_dir, set_private_file_permissions};
use crate::daemon::lock_and_discovery::DaemonRunPaths;
use crate::remote::rpc::KernelServices;
use crate::traits::EventSink;
#[cfg(unix)]
use anyhow::Context;
use anyhow::Result;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Shared lifecycle controller for a running `keeld` instance (`DrainMode` & graceful shutdown).
pub struct DaemonRuntimeControl {
    pub draining: Arc<AtomicBool>,
    pub extra_active_turns: Arc<AtomicUsize>,
    drain_watcher_started: AtomicBool,
    shutdown_tx: watch::Sender<bool>,
}

impl DaemonRuntimeControl {
    pub fn new() -> (Arc<Self>, watch::Receiver<bool>) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ctrl = Arc::new(Self {
            draining: Arc::new(AtomicBool::new(false)),
            extra_active_turns: Arc::new(AtomicUsize::new(0)),
            drain_watcher_started: AtomicBool::new(false),
            shutdown_tx,
        });
        (ctrl, shutdown_rx)
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// Acquire a scoped synthetic active-turn lease (useful for integration tests validating
    /// `DrainMode` handoff without spawning an external LLM binary).
    pub fn acquire_synthetic_turn(self: &Arc<Self>) -> SyntheticTurnGuard {
        self.extra_active_turns.fetch_add(1, Ordering::AcqRel);
        SyntheticTurnGuard {
            counter: self.extra_active_turns.clone(),
        }
    }
}

pub struct SyntheticTurnGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for SyntheticTurnGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
struct DaemonLifecycleState {
    cp: Arc<ControlPlaneHttpState>,
    control: Arc<DaemonRuntimeControl>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifecycleBody {
    #[serde(default)]
    force: bool,
}

fn lifecycle_err(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (status, Json(RpcResponseEnvelope::err(None, code, message))).into_response()
}

fn parse_lifecycle_body(body: &Bytes) -> Result<LifecycleBody, Response> {
    if body.is_empty() {
        return Ok(LifecycleBody::default());
    }
    serde_json::from_slice::<LifecycleBody>(body).map_err(|err| {
        lifecycle_err(
            StatusCode::BAD_REQUEST,
            "ERR_INVALID_JSON",
            format!("Invalid JSON body: {err}"),
        )
    })
}

async fn handle_daemon_drain(
    State(state): State<DaemonLifecycleState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state.cp, &headers) {
        return resp;
    }
    if !state.cp.verify_bearer(&headers) {
        return lifecycle_err(
            StatusCode::UNAUTHORIZED,
            "ERR_UNAUTHORIZED",
            "Missing or invalid Bearer token",
        );
    }
    let req = match parse_lifecycle_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    let newly_draining = !state.control.draining.swap(true, Ordering::AcqRel);
    let active_turns = state.cp.active_turns().await;
    let active_ptys = state.cp.active_ptys();

    if newly_draining {
        // Pause scheduled bot runs immediately so no new background turn starts during drain.
        crate::bot_scheduler::stop_desktop_bot_scheduler();
        state.cp.kernel.event_bus.emit_json(
            "daemon:draining",
            json!({
                "pid": std::process::id(),
                "version": state.cp.reported_version(),
                "activeTurns": active_turns,
                "activePtys": active_ptys,
            }),
        );
        tracing::info!(
            pid = std::process::id(),
            active_turns,
            active_ptys,
            force = req.force,
            "keeld entered DrainMode"
        );
    }

    let exiting_immediately = req.force || (active_turns == 0 && active_ptys == 0);
    if exiting_immediately {
        let ctrl = state.control.clone();
        tokio::spawn(async move {
            // Brief flush window so the HTTP 200 response reaches the supervisor cleanly.
            tokio::time::sleep(Duration::from_millis(25)).await;
            ctrl.request_shutdown();
        });
    } else if !state
        .control
        .drain_watcher_started
        .swap(true, Ordering::AcqRel)
    {
        let cp = state.cp.clone();
        let ctrl = state.control.clone();
        let mut shutdown_rx = ctrl.subscribe_shutdown();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(30));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = interval.tick() => {
                        let turns = cp.active_turns().await;
                        let ptys = cp.active_ptys();
                        if turns == 0 && ptys == 0 {
                            tracing::info!(
                                pid = std::process::id(),
                                "keeld DrainMode settled (activeTurns=0, activePtys=0); exiting cleanly for hot upgrade"
                            );
                            ctrl.request_shutdown();
                            break;
                        }
                    }
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "pid": std::process::id(),
            "version": state.cp.reported_version(),
            "draining": true,
            "activeTurns": active_turns,
            "activePtys": active_ptys,
            "exitingImmediately": exiting_immediately,
        })),
    )
        .into_response()
}

async fn handle_daemon_shutdown(
    State(state): State<DaemonLifecycleState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = check_host_and_origin(&state.cp, &headers) {
        return resp;
    }
    if !state.cp.verify_bearer(&headers) {
        return lifecycle_err(
            StatusCode::UNAUTHORIZED,
            "ERR_UNAUTHORIZED",
            "Missing or invalid Bearer token",
        );
    }
    let req = match parse_lifecycle_body(&body) {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    let active_turns = state.cp.active_turns().await;
    let active_ptys = state.cp.active_ptys();

    if !req.force && (active_turns > 0 || active_ptys > 0) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "code": "ERR_DAEMON_BUSY",
                "error": format!(
                    "keeld has active workload (activeTurns={active_turns}, activePtys={active_ptys}); pass force=true to terminate"
                ),
                "activeTurns": active_turns,
                "activePtys": active_ptys,
            })),
        )
            .into_response();
    }

    state.control.draining.store(true, Ordering::Release);
    tracing::info!(
        pid = std::process::id(),
        force = req.force,
        active_turns,
        active_ptys,
        "keeld received authenticated shutdown request"
    );
    let ctrl = state.control.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(25)).await;
        ctrl.request_shutdown();
    });

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "shuttingDown": true,
            "pid": std::process::id(),
        })),
    )
        .into_response()
}

/// Listener-level trust classification injected into Axum request extensions by
/// `serve_daemon_listeners`. Defaults to fail-closed (`is_private_ipc = false`) when absent.
#[derive(Debug, Clone, Copy)]
struct TransportTrust {
    is_private_ipc: bool,
}

async fn mcp_host_origin_guard(
    State(cp_state): State<Arc<ControlPlaneHttpState>>,
    req: Request,
    next: Next,
) -> Response {
    if let Err(resp) = check_host_and_origin(&cp_state, req.headers()) {
        return resp;
    }
    let is_private_ipc = req
        .extensions()
        .get::<TransportTrust>()
        .map(|t| t.is_private_ipc)
        .unwrap_or(false);
    // Loopback TCP `/mcp` and `/health` MUST authenticate with the `0600 keeld.token` Bearer
    // secret so other local OS users on multi-user hosts cannot invoke orchestrator tools.
    // Private IPC (`0600 keeld.sock` / local-only Windows Named Pipe) is already OS-ACLed.
    if !is_private_ipc && !cp_state.verify_bearer(req.headers()) {
        return lifecycle_err(
            StatusCode::UNAUTHORIZED,
            "ERR_UNAUTHORIZED",
            "Missing or invalid Bearer token",
        );
    }
    next.run(req).await
}

/// Build the unified `keeld` Axum router combining Control Plane v1, Daemon Lifecycle, and `/mcp`.
pub fn build_daemon_router(
    cp_state: Arc<ControlPlaneHttpState>,
    control: Arc<DaemonRuntimeControl>,
    mcp_router: Router,
) -> Router {
    let guarded_mcp = mcp_router.layer(middleware::from_fn_with_state(
        cp_state.clone(),
        mcp_host_origin_guard,
    ));

    let lifecycle_router = Router::new()
        .route("/api/v1/daemon/drain", post(handle_daemon_drain))
        .route("/api/v1/daemon/shutdown", post(handle_daemon_shutdown))
        .layer(middleware::from_fn_with_state(
            cp_state.clone(),
            cors_and_host_origin_middleware,
        ))
        .with_state(DaemonLifecycleState {
            cp: cp_state.clone(),
            control,
        });

    build_control_plane_router(cp_state)
        .merge(lifecycle_router)
        .merge(guarded_mcp)
}

pub struct BoundDaemonListeners {
    pub tcp_listener: TcpListener,
    pub http_addr: SocketAddr,
    #[cfg(unix)]
    pub unix_listener: tokio::net::UnixListener,
    #[cfg(windows)]
    pub pipe_name: String,
    pub socket_path_display: String,
}

/// Bind BOTH the strictly-loopback TCP listener (`127.0.0.1:<port>`, rejecting `0.0.0.0`)
/// and the local private IPC socket (`0600 keeld.sock` on Unix / Named Pipe on Windows).
pub async fn bind_daemon_listeners(
    paths: &DaemonRunPaths,
    requested_port: u16,
) -> Result<BoundDaemonListeners> {
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), requested_port);
    let tcp_listener = bind_loopback_listener(bind_addr).await?;
    let http_addr = tcp_listener.local_addr()?;

    #[cfg(unix)]
    {
        if let Some(parent) = paths.socket_path.parent() {
            ensure_private_dir(parent)?;
        }
        // Use `symlink_metadata` so even dangling symlinks at the socket path are detected and removed.
        if std::fs::symlink_metadata(&paths.socket_path).is_ok() {
            std::fs::remove_file(&paths.socket_path).with_context(|| {
                format!(
                    "remove stale keeld socket entry {}",
                    paths.socket_path.display()
                )
            })?;
        }
        let unix_listener = tokio::net::UnixListener::bind(&paths.socket_path).with_context(|| {
            format!(
                "bind keeld Unix Domain Socket at {}",
                paths.socket_path.display()
            )
        })?;
        set_private_file_permissions(&paths.socket_path)?;
        let socket_path_display = paths.socket_path.display().to_string();
        Ok(BoundDaemonListeners {
            tcp_listener,
            http_addr,
            unix_listener,
            socket_path_display,
        })
    }

    #[cfg(windows)]
    {
        let pipe_name = paths.socket_path.display().to_string();
        Ok(BoundDaemonListeners {
            tcp_listener,
            http_addr,
            pipe_name: pipe_name.clone(),
            socket_path_display: pipe_name,
        })
    }
}

#[cfg(windows)]
struct WindowsNamedPipeListener {
    pipe_name: String,
    next_server: Option<tokio::net::windows::named_pipe::NamedPipeServer>,
}

#[cfg(windows)]
impl WindowsNamedPipeListener {
    fn new(pipe_name: String) -> std::io::Result<Self> {
        let next_server = tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&pipe_name)?;
        Ok(Self {
            pipe_name,
            next_server: Some(next_server),
        })
    }
}

#[cfg(windows)]
impl axum::serve::Listener for WindowsNamedPipeListener {
    type Io = tokio::net::windows::named_pipe::NamedPipeServer;
    type Addr = ();

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if self.next_server.is_none() {
                match tokio::net::windows::named_pipe::ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&self.pipe_name)
                {
                    Ok(server) => self.next_server = Some(server),
                    Err(err) => {
                        tracing::warn!(%err, "failed to create next Windows named pipe instance");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                }
            }
            let connect_res = self.next_server.as_mut().unwrap().connect().await;
            match connect_res {
                Ok(()) => {
                    let connected = self.next_server.take().unwrap();
                    match tokio::net::windows::named_pipe::ServerOptions::new()
                        .reject_remote_clients(true)
                        .create(&self.pipe_name)
                    {
                        Ok(replacement) => self.next_server = Some(replacement),
                        Err(err) => {
                            tracing::warn!(%err, "deferred creating replacement Windows named pipe instance");
                        }
                    }
                    return (connected, ());
                }
                Err(err) => {
                    tracing::warn!(%err, "Windows named pipe accept error");
                    self.next_server = None;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(())
    }
}

/// Serve `router` concurrently on both `127.0.0.1:<port>` and the private IPC socket until
/// `shutdown_rx` signals `true`.
pub async fn serve_daemon_listeners(
    listeners: BoundDaemonListeners,
    router: Router,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<()> {
    let mut tcp_rx = shutdown_rx.clone();
    let tcp_router = router
        .clone()
        .layer(Extension(TransportTrust {
            is_private_ipc: false,
        }));
    let mut tcp_task = tokio::spawn(async move {
        let server = axum::serve(listeners.tcp_listener, tcp_router).with_graceful_shutdown(
            async move {
                let _ = tcp_rx.wait_for(|v| *v).await;
            },
        );
        if let Err(err) = server.await {
            tracing::warn!("keeld TCP loopback server exited with error: {err}");
        }
    });

    let ipc_router = router.layer(Extension(TransportTrust {
        is_private_ipc: true,
    }));

    #[cfg(unix)]
    let mut ipc_task = {
        let mut uds_rx = shutdown_rx;
        tokio::spawn(async move {
            let server = axum::serve(listeners.unix_listener, ipc_router).with_graceful_shutdown(
                async move {
                    let _ = uds_rx.wait_for(|v| *v).await;
                },
            );
            if let Err(err) = server.await {
                tracing::warn!("keeld Unix Domain Socket server exited with error: {err}");
            }
        })
    };

    #[cfg(windows)]
    let mut ipc_task = {
        let mut pipe_rx = shutdown_rx;
        let pipe_name = listeners.pipe_name;
        tokio::spawn(async move {
            match WindowsNamedPipeListener::new(pipe_name) {
                Ok(pipe_listener) => {
                    let server = axum::serve(pipe_listener, ipc_router).with_graceful_shutdown(
                        async move {
                            let _ = pipe_rx.wait_for(|v| *v).await;
                        },
                    );
                    if let Err(err) = server.await {
                        tracing::warn!("keeld Windows Named Pipe server exited with error: {err}");
                    }
                }
                Err(err) => {
                    tracing::warn!("failed to bind keeld Windows Named Pipe (TCP loopback still active): {err}");
                }
            }
        })
    };

    // Wait for graceful drain, explicitly aborting both server tasks if any peer stalls beyond 3s.
    if tokio::time::timeout(Duration::from_secs(3), async {
        let _ = tokio::join!(&mut tcp_task, &mut ipc_task);
    })
    .await
    .is_err()
    {
        tracing::warn!(
            "keeld HTTP/WS graceful shutdown exceeded 3s; aborting lingering server tasks"
        );
        tcp_task.abort();
        ipc_task.abort();
    }

    Ok(())
}

/// Convenience helper for initializing `ControlPlaneHttpState` with `keeld` runtime controls.
pub fn build_daemon_http_state(
    kernel: Arc<KernelServices>,
    auth_token: String,
    control: &Arc<DaemonRuntimeControl>,
    version_override: Option<String>,
) -> Arc<ControlPlaneHttpState> {
    let config = ControlPlaneHttpConfig::with_token(auth_token);
    ControlPlaneHttpState::new_with_daemon_controls(
        kernel,
        config,
        control.draining.clone(),
        control.extra_active_turns.clone(),
        version_override,
        Some(control.subscribe_shutdown()),
    )
}

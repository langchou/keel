//! Tauri thin-host shell modules (`desktop-gui` feature only):
//! - `daemon_supervisor`: detached `keeld` process supervision, `DrainMode` upgrade handoff,
//!   and headless tray/notification sync when `"main"` WebView is destroyed.
//! - `window_lifecycle`: main WebView creation/destruction on close (reclaiming ~800MB WebKit RAM),
//!   Dock/tray reopen hydration, and two-tier quit confirmation when background turns are active.

pub mod daemon_supervisor;
pub mod window_lifecycle;

use crate::state::AppState;
use crate::types::HostDaemonStatus;
use tauri::State;

/// Event emitted to desktop WebViews whenever `keeld` runtime state changes
/// (startup ready, `DrainMode` upgrade started/completed, restart, stop).
pub const HOST_EVENT_DAEMON_STATE_CHANGED: &str = "host:daemon_state_changed";

#[tauri::command]
pub async fn host_daemon_status(
    state: State<'_, AppState>,
) -> Result<HostDaemonStatus, String> {
    Ok(state.daemon_supervisor.status().await)
}

#[tauri::command]
pub async fn host_daemon_ensure(
    state: State<'_, AppState>,
) -> Result<HostDaemonStatus, String> {
    state
        .daemon_supervisor
        .ensure_daemon()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn host_daemon_drain_restart(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<HostDaemonStatus, String> {
    state
        .daemon_supervisor
        .drain_restart(force.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn host_daemon_stop(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<(), String> {
    state
        .daemon_supervisor
        .stop_daemon(force.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

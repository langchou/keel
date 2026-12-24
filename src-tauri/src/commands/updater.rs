use crate::state::AppState;
use crate::traits::EventSink;
use crate::types::{
    AppSettings, PushWebhookTestResult, UpdateCheckRequest, UpdateCheckResult,
    UpdateInstallRequest, UpdateInstallResult, UpdateRelaunchRequest, UpdateRelaunchResult,
    UpdaterStateSnapshot,
};
use crate::updater;
use std::sync::Arc;
use tauri::State;

async fn load_host_updater_settings(state: &AppState) -> Result<AppSettings, String> {
    state.load_host_settings().await
}

#[tauri::command]
pub async fn updater_check(
    state: State<'_, AppState>,
    req: Option<UpdateCheckRequest>,
) -> Result<UpdateCheckResult, String> {
    let settings = load_host_updater_settings(&state).await?;
    Ok(updater::check_for_updates(&settings, env!("CARGO_PKG_VERSION"), req).await)
}

#[tauri::command]
pub async fn updater_install(
    state: State<'_, AppState>,
    req: Option<UpdateInstallRequest>,
) -> Result<UpdateInstallResult, String> {
    let settings = load_host_updater_settings(&state).await?;
    let data_dir = state.data_dir.clone();
    let events: Arc<dyn EventSink> = state.events.clone();
    // Two-stage updater contract: `updater_install` ONLY downloads, verifies, stages, and
    // persists metadata. It NEVER exits or relaunches the running app automatically.
    updater::install_update(&settings, &data_dir, env!("CARGO_PKG_VERSION"), req, events)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn updater_get_state(state: State<'_, AppState>) -> Result<UpdaterStateSnapshot, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::updater_get_state_cmd(kernel)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn updater_mark_version_seen(
    state: State<'_, AppState>,
    version: Option<String>,
) -> Result<UpdaterStateSnapshot, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::updater_mark_version_seen_cmd(
        kernel,
        version,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn updater_relaunch(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    req: Option<UpdateRelaunchRequest>,
) -> Result<UpdateRelaunchResult, String> {
    let data_dir = state.data_dir.clone();
    let events: Arc<dyn EventSink> = state.events.clone();
    let embedded_mode = state.is_embedded_mode();
    // Offload synchronous filesystem swap / cross-volume cp / xattr work off the Tokio runtime.
    let outcome = tokio::task::spawn_blocking(move || {
        updater::apply_staged_update_and_prepare_relaunch(
            &data_dir,
            env!("CARGO_PKG_VERSION"),
            req,
            events,
        )
    })
    .await
    .map_err(|e| format!("应用更新任务异常中断: {e}"))?
    .map_err(|e| e.to_string())?;

    if outcome.result.relaunch_triggered {
        let app_handle = app.clone();
        let op_guard = outcome.op_guard;
        // Phase 2 zero-interruption upgrade contract: ONLY relaunch the thin desktop GUI shell.
        // NEVER invoke `shutdown_daemons_sync()` or stop detached `keeld`; the new GUI shell's
        // `DaemonSupervisor` handles `DrainMode` handoff once in-flight turns settle.
        crate::host_shell::window_lifecycle::mark_explicit_quit();
        tauri::async_runtime::spawn(async move {
            // Keep concurrency guard held through the brief grace window until process exit.
            let _hold_guard = op_guard;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            if embedded_mode {
                crate::bot_scheduler::stop_desktop_bot_scheduler();
                crate::workspace::watcher::stop_all_workspace_watchers();
            }
            crate::tray_notify::release_global_keep_awake();
            // Safety fallback in case macOS event-loop exit stalls during WebView teardown.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                std::process::exit(0);
            });
            app_handle.exit(0);
        });
    }

    Ok(outcome.result)
}

#[tauri::command]
pub async fn updater_test_push_webhook(
    state: State<'_, AppState>,
    webhook_url: String,
) -> Result<PushWebhookTestResult, String> {
    let kernel = state.embedded_kernel()?;
    Ok(
        crate::control_plane::dispatch_store_workspace::updater_test_push_webhook_cmd(
            kernel,
            webhook_url,
        )
        .await,
    )
}

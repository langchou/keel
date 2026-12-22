use crate::remote::push;
use crate::state::AppState;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    PushWebhookTestResult, UpdateCheckRequest, UpdateCheckResult, UpdateInstallRequest,
    UpdateInstallResult, UpdateRelaunchRequest, UpdateRelaunchResult, UpdaterStateSnapshot,
};
use crate::updater;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn updater_check(
    state: State<'_, AppState>,
    req: Option<UpdateCheckRequest>,
) -> Result<UpdateCheckResult, String> {
    let settings = state.store.get_settings().map_err(|e| e.to_string())?;
    Ok(updater::check_for_updates(&settings, env!("CARGO_PKG_VERSION"), req).await)
}

#[tauri::command]
pub async fn updater_install(
    state: State<'_, AppState>,
    req: Option<UpdateInstallRequest>,
) -> Result<UpdateInstallResult, String> {
    let settings = state.store.get_settings().map_err(|e| e.to_string())?;
    let data_dir = state.store.data_dir().to_path_buf();
    let events: Arc<dyn EventSink> = state.events.clone();
    // Two-stage updater contract: `updater_install` ONLY downloads, verifies, stages, and
    // persists metadata. It NEVER exits or relaunches the running app automatically.
    updater::install_update(&settings, &data_dir, env!("CARGO_PKG_VERSION"), req, events)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn updater_get_state(state: State<'_, AppState>) -> Result<UpdaterStateSnapshot, String> {
    let data_dir = state.store.data_dir().to_path_buf();
    tokio::task::spawn_blocking(move || {
        updater::read_updater_state_snapshot(&data_dir, env!("CARGO_PKG_VERSION"))
    })
    .await
    .map_err(|e| format!("读取更新状态失败: {e}"))
}

#[tauri::command]
pub async fn updater_mark_version_seen(
    state: State<'_, AppState>,
    version: Option<String>,
) -> Result<UpdaterStateSnapshot, String> {
    let data_dir = state.store.data_dir().to_path_buf();
    let target = version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"))
        .to_string();
    tokio::task::spawn_blocking(move || {
        updater::mark_version_seen(&data_dir, env!("CARGO_PKG_VERSION"), &target)
    })
    .await
    .map_err(|e| format!("更新版本已读状态失败: {e}"))?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn updater_relaunch(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    req: Option<UpdateRelaunchRequest>,
) -> Result<UpdateRelaunchResult, String> {
    let data_dir = state.store.data_dir().to_path_buf();
    let events: Arc<dyn EventSink> = state.events.clone();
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
        tauri::async_runtime::spawn(async move {
            // Keep concurrency guard held through the brief grace window until process exit.
            let _hold_guard = op_guard;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            crate::bot_scheduler::stop_desktop_bot_scheduler();
            crate::tray_notify::release_global_keep_awake();
            crate::workspace::watcher::stop_all_workspace_watchers();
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
    let host_name = {
        let guard = state.p2p_server.read().await;
        guard
            .as_ref()
            .map(|srv| srv.status().host_name)
            .unwrap_or_else(push::default_host_name)
    };
    Ok(push::send_test_push_webhook(&webhook_url, &host_name).await)
}

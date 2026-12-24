//! Main `WebviewWindow` lifecycle management for the Phase 2 Tauri thin host:
//! - Default window close destroys `"main"` `WebviewWindow` (reclaiming ~800MB WebKit memory)
//!   while keeping the tray icon and pure-Rust `keeld` daemon running 7x24 in the background.
//! - Clicking Dock (`RunEvent::Reopen`) or tray menu rebuilds `"main"` `WebviewWindow` on demand.
//! - Explicit "完全退出 Keel" prompts for confirmation when `activeTurns > 0` or `activePtys > 0`
//!   before calling `/api/v1/daemon/shutdown` and exiting the host process.

use crate::diagnostics;
use crate::state::AppState;
use crate::types::ThemeId;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

static EXPLICIT_APP_QUIT: AtomicBool = AtomicBool::new(false);
static FULL_QUIT_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// Mark that the next `RunEvent::ExitRequested` comes from an intentional full exit or relaunch
/// (such as `updater_relaunch`, `system_relaunch_app`, or tray "完全退出 Keel").
pub fn mark_explicit_quit() {
    EXPLICIT_APP_QUIT.store(true, Ordering::SeqCst);
}

pub fn is_explicit_quit() -> bool {
    EXPLICIT_APP_QUIT.load(Ordering::SeqCst)
}

#[cfg(test)]
pub fn reset_explicit_quit_for_test() {
    EXPLICIT_APP_QUIT.store(false, Ordering::SeqCst);
}

fn resolve_initial_theme(app: &tauri::AppHandle) -> ThemeId {
    if let Some(state) = app.try_state::<AppState>() {
        if let Some(ref kernel) = state.embedded_kernel {
            if let Ok(settings) = crate::traits::StoreApi::get_settings(kernel.store.as_ref()) {
                return settings.theme;
            }
        }
        if let Ok(Some(settings)) = crate::store::files::read_config_toml(&state.data_dir) {
            return settings.theme;
        }
    }
    ThemeId::Geist
}

/// Ensure the `"main"` `WebviewWindow` exists, recreating it cleanly after a previous close-to-tray
/// WebView destruction, and bring it to focus.
pub fn ensure_or_create_main_window(
    app: &tauri::AppHandle,
) -> Result<tauri::WebviewWindow, String> {
    if let Some(existing) = app.get_webview_window("main") {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(existing);
    }

    let initial_theme = resolve_initial_theme(app);
    let (native_theme, initial_bg) = match initial_theme {
        ThemeId::Linear => (
            tauri::Theme::Dark,
            tauri::window::Color(0x0B, 0x0C, 0x0E, 0xFF),
        ),
        ThemeId::Vesper => (
            tauri::Theme::Dark,
            tauri::window::Color(0x0A, 0x0A, 0x0A, 0xFF),
        ),
        ThemeId::Flexoki => (
            tauri::Theme::Dark,
            tauri::window::Color(0x10, 0x0F, 0x0F, 0xFF),
        ),
        ThemeId::Geist => (
            tauri::Theme::Light,
            tauri::window::Color(0xF3, 0xF3, 0xF5, 0xFF),
        ),
    };

    let window_title = diagnostics::window_title();
    let mut win_builder = tauri::WebviewWindowBuilder::new(
        app,
        "main",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title(&window_title)
    .inner_size(1440.0, 900.0)
    .min_inner_size(960.0, 640.0)
    .resizable(true)
    .shadow(true)
    .theme(Some(native_theme))
    .background_color(initial_bg);

    #[cfg(target_os = "macos")]
    {
        win_builder = win_builder
            .decorations(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(14.0, 22.0))
            .accept_first_mouse(true);
    }

    #[cfg(target_os = "windows")]
    {
        win_builder = win_builder.decorations(false);
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        win_builder = win_builder.decorations(true);
    }

    let window = win_builder
        .build()
        .map_err(|e| format!("failed to build main WebviewWindow: {e}"))?;

    window.on_window_event(|event| {
        if let WindowEvent::CloseRequested { .. } = event {
            if !is_explicit_quit() {
                tracing::info!(
                    "Main WebviewWindow close requested; destroying WebView to reclaim memory while keeping tray and keeld daemon active"
                );
            }
        }
    });

    let _ = window.show();
    let _ = window.set_focus();
    Ok(window)
}

/// Destroy the `"main"` `WebviewWindow` immediately to release WebKit memory while keeping
/// the system tray and background `keeld` daemon alive.
pub fn close_main_window_keep_background(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        tracing::info!("Closing main WebviewWindow (background tray + keeld remain active)");
        let _ = win.destroy();
    }
}

/// Handle `tauri::RunEvent::ExitRequested`: prevent process termination when the last window
/// closes (normal close-to-tray WebView destruction), allowing exit only on explicit quit/relaunch.
pub fn handle_exit_requested(api: &tauri::ExitRequestApi, code: Option<i32>) {
    if code.is_none() && !is_explicit_quit() {
        api.prevent_exit();
    }
}

/// Execute explicit "完全退出 Keel（停止后台守护进程）" from the tray menu:
/// - Checks live `active_turns` / `active_ptys`.
/// - Prompts for explicit native confirmation if any background workload is running.
/// - Calls `/api/v1/daemon/shutdown` (with `force = true` after confirmation) before exiting.
pub fn request_full_quit_from_tray(app: tauri::AppHandle) {
    if FULL_QUIT_IN_PROGRESS
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    tauri::async_runtime::spawn(async move {
        struct QuitLatchReset;
        impl Drop for QuitLatchReset {
            fn drop(&mut self) {
                FULL_QUIT_IN_PROGRESS.store(false, Ordering::Release);
            }
        }
        let _reset = QuitLatchReset;

        let Some(state) = app.try_state::<AppState>() else {
            mark_explicit_quit();
            app.exit(0);
            return;
        };

        let status = state.daemon_supervisor.status().await;
        if status.active_turns > 0 || status.active_ptys > 0 {
            let prompt = format!(
                "当前仍有 {} 个在途任务、{} 个活跃终端正在后台运行。\n\n完全退出将停止后台守护进程并中断这些任务，是否确认退出？",
                status.active_turns, status.active_ptys
            );
            let app_for_dialog = app.clone();
            let confirmed = tokio::task::spawn_blocking(move || {
                app_for_dialog
                    .dialog()
                    .message(prompt)
                    .title("确认完全退出 Keel")
                    .kind(MessageDialogKind::Warning)
                    .buttons(MessageDialogButtons::OkCancelCustom(
                        "仍要完全退出".to_string(),
                        "取消（后台继续运行）".to_string(),
                    ))
                    .blocking_show()
            })
            .await
            .unwrap_or(false);

            if !confirmed {
                tracing::info!("User cancelled full quit; keeping keeld active in background");
                return;
            }
        }

        if let Err(err) = state.daemon_supervisor.stop_daemon(true).await {
            tracing::warn!("Failed to gracefully stop keeld during full quit: {err:#}");
        }

        if state.is_embedded_mode() {
            crate::bot_scheduler::stop_desktop_bot_scheduler();
            crate::workspace::watcher::stop_all_workspace_watchers();
        }
        crate::tray_notify::release_global_keep_awake();
        mark_explicit_quit();
        app.exit(0);
    });
}

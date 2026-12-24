use crate::tray_notify::{
    current_notification_backend, sanitize_notification_text, send_os_notification,
    DesktopNotificationResult, OsNotificationReport,
};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem};
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager};

/// Stable Tauri TrayIcon identifier for Keel's persistent menu bar / system tray icon.
pub const TRAY_ID: &str = "keel-main-tray";

/// Frontend event emitted when a user selects a thread from the tray menu or deep-link.
pub const TRAY_EVENT_FOCUS_THREAD: &str = "tray:focus_thread";

/// Frontend event emitted when a user clicks "新建对话" in the tray menu.
pub const TRAY_EVENT_NEW_THREAD: &str = "tray:new_thread";

/// Frontend event emitted when a user clicks "检查更新" in the tray menu.
pub const TRAY_EVENT_CHECK_UPDATE: &str = "tray:check_update";

/// Helper state event emitted when a thread notification records a pending focus target.
pub const TRAY_EVENT_PENDING_FOCUS: &str = "tray:pending_focus";

const TRAY_TOOLTIP_DEFAULT: &str = "Keel — 个人 ADE";
const TRAY_AUTOSAVE_NAME: &str = "dev.keel.ade.tray";
const MAX_TRAY_THREAD_ITEMS: usize = 8;
const MAX_TRAY_TITLE_CHARS: usize = 40;
const MAX_TRAY_REPO_CHARS: usize = 18;
const MAX_NOTIF_TITLE_CHARS: usize = 160;
const MAX_NOTIF_BODY_CHARS: usize = 512;

/// Summary of an active or noteworthy thread rendered as a quick-jump entry in the tray menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayThreadSummary {
    pub thread_id: String,
    pub title: String,
    #[serde(default)]
    pub repo: String,
    /// `"running"` | `"approval"` | `"done"` | `"error"`
    pub status: String,
}

/// Snapshot of system tray availability, active counters, and last notified thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraySummaryStatus {
    pub available: bool,
    pub running_count: u32,
    pub pending_approval_count: u32,
    pub last_notified_thread_id: Option<String>,
}

/// Event payload emitted on `"tray:focus_thread"` and `"tray:pending_focus"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayFocusThreadPayload {
    pub thread_id: String,
}

/// Parsed action dispatched from a tray menu item identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayMenuAction {
    FocusThread(String),
    ShowMain,
    NewThread,
    CheckUpdate,
    CloseWindow,
    Quit,
}

#[derive(Debug, Default)]
struct TrayRuntimeState {
    available: bool,
    running_count: u32,
    pending_approval_count: u32,
    last_notified_thread_id: Option<String>,
    pending_focus_thread_id: Option<String>,
}

static TRAY_STATE: OnceLock<Mutex<TrayRuntimeState>> = OnceLock::new();

fn tray_state() -> &'static Mutex<TrayRuntimeState> {
    TRAY_STATE.get_or_init(|| Mutex::new(TrayRuntimeState::default()))
}

/* ── 1. Pure Formatting, Parsing & Safe Arg Builders ── */

/// Formats the non-interactive tray status header (`空闲` or `运行中 N · 待审批 M`).
pub fn format_tray_status_header(running_count: u32, pending_approval_count: u32) -> String {
    if running_count == 0 && pending_approval_count == 0 {
        "空闲".to_string()
    } else {
        format!("运行中 {running_count} · 待审批 {pending_approval_count}")
    }
}

/// Formats the compact macOS menu bar title shown beside the tray icon:
/// - Empty string when idle (`running == 0 && pending == 0`)
/// - `"! M"` when approvals are waiting and nothing is running
/// - `"· N"` when threads are running and no approvals are pending
/// - `"! M · N"` when both approvals and running threads are active
pub fn format_tray_title(running_count: u32, pending_approval_count: u32) -> String {
    match (running_count, pending_approval_count) {
        (0, 0) => String::new(),
        (0, pending) => format!("! {pending}"),
        (running, 0) => format!("· {running}"),
        (running, pending) => format!("! {pending} · {running}"),
    }
}

/// Formats the cross-platform hover tooltip for the tray icon.
pub fn format_tray_tooltip(running_count: u32, pending_approval_count: u32) -> String {
    if running_count == 0 && pending_approval_count == 0 {
        TRAY_TOOLTIP_DEFAULT.to_string()
    } else {
        format!(
            "Keel — 运行中 {running_count} · 待审批 {pending_approval_count}"
        )
    }
}

/// Truncates `text` cleanly to at most `max_chars` Unicode scalar values, appending `…` if cut.
fn truncate_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

/// Formats a single dynamic thread quick-jump label for the tray menu.
pub fn format_tray_thread_label(item: &TrayThreadSummary) -> String {
    let prefix = match item.status.trim().to_ascii_lowercase().as_str() {
        "approval" => "!",
        "running" => "●",
        "done" => "✓",
        "error" => "✕",
        _ => "·",
    };

    let clean_title = sanitize_notification_text(&item.title, MAX_TRAY_TITLE_CHARS + 8);
    let display_title = if clean_title.is_empty() {
        "未命名对话".to_string()
    } else {
        truncate_ellipsis(&clean_title, MAX_TRAY_TITLE_CHARS)
    };

    let clean_repo = sanitize_notification_text(&item.repo, MAX_TRAY_REPO_CHARS + 4);
    if clean_repo.is_empty() {
        format!("{prefix} {display_title}")
    } else {
        let short_repo = truncate_ellipsis(&clean_repo, MAX_TRAY_REPO_CHARS);
        format!("{prefix} {display_title} [{short_repo}]")
    }
}

/// Parses a Tauri tray menu item ID into a typed [`TrayMenuAction`].
pub fn parse_tray_menu_action(menu_id: &str) -> Option<TrayMenuAction> {
    if let Some(tid) = menu_id.strip_prefix("thread::") {
        let clean = tid.trim();
        if !clean.is_empty() {
            return Some(TrayMenuAction::FocusThread(clean.to_string()));
        }
        return None;
    }

    match menu_id {
        "show_main" => Some(TrayMenuAction::ShowMain),
        "new_thread" => Some(TrayMenuAction::NewThread),
        "check_update" => Some(TrayMenuAction::CheckUpdate),
        "close_window" => Some(TrayMenuAction::CloseWindow),
        "quit" | "quit_full" => Some(TrayMenuAction::Quit),
        _ => None,
    }
}

/// Percent-encodes an arbitrary thread ID into a safe `keel://thread/<id>` deep link.
pub fn encode_thread_deep_link(thread_id: &str) -> String {
    let clean = sanitize_notification_text(thread_id, 128);
    let mut encoded = String::with_capacity(clean.len() + 16);
    for b in clean.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(*b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("keel://thread/{encoded}")
}

/// Extracts a decoded thread ID from a `keel://thread/<id>` deep link URL.
pub fn parse_keel_thread_deep_link(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    if !parsed.scheme().eq_ignore_ascii_case("keel") {
        return None;
    }
    if parsed.host_str().map(|h| h.eq_ignore_ascii_case("thread")) != Some(true) {
        return None;
    }
    let raw_seg = parsed.path().trim_matches('/');
    if raw_seg.is_empty() || raw_seg.contains('/') {
        return None;
    }
    let decoded = percent_decode_utf8(raw_seg)?;
    let clean = sanitize_notification_text(&decoded, 128);
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Guards a `terminal-notifier` value against `NSUserDefaults` leading-dash flag confusion.
fn guard_terminal_notifier_value(clean: &str) -> String {
    if clean.starts_with('-') || clean.starts_with('[') {
        format!(" {clean}")
    } else {
        clean.to_string()
    }
}

/// Builds safe argv-only arguments for macOS `terminal-notifier` (never passed through a shell).
pub fn build_terminal_notifier_args(
    thread_id: &str,
    title: &str,
    body: &str,
    subtitle: Option<&str>,
) -> Vec<String> {
    let safe_title = {
        let t = sanitize_notification_text(title, MAX_NOTIF_TITLE_CHARS);
        if t.is_empty() {
            "Keel".to_string()
        } else {
            guard_terminal_notifier_value(&t)
        }
    };
    let safe_body = {
        let b = sanitize_notification_text(body, MAX_NOTIF_BODY_CHARS);
        if b.is_empty() {
            "任务状态已更新".to_string()
        } else {
            guard_terminal_notifier_value(&b)
        }
    };

    let mut args = vec![
        "-title".to_string(),
        safe_title,
        "-message".to_string(),
        safe_body,
    ];

    if let Some(sub) = subtitle
        .map(|s| sanitize_notification_text(s, MAX_NOTIF_TITLE_CHARS))
        .filter(|s| !s.is_empty())
    {
        args.push("-subtitle".to_string());
        args.push(guard_terminal_notifier_value(&sub));
    }

    let clean_tid = sanitize_notification_text(thread_id, 128);
    if !clean_tid.is_empty() {
        let group_token: String = clean_tid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .take(64)
            .collect();
        if !group_token.is_empty() {
            args.push("-group".to_string());
            args.push(format!("keel-thread-{group_token}"));
        }
        args.push("-open".to_string());
        args.push(encode_thread_deep_link(&clean_tid));
    }

    args
}

/* ── 2. Shared In-Memory State Helpers ── */

/// Records a notified thread ID as both `last_notified_thread_id` and the pending click-to-focus target.
pub fn record_pending_focus_thread(thread_id: &str) -> Option<String> {
    let clean = sanitize_notification_text(thread_id, 128);
    if clean.is_empty() {
        return None;
    }
    if let Ok(mut guard) = tray_state().lock() {
        guard.last_notified_thread_id = Some(clean.clone());
        guard.pending_focus_thread_id = Some(clean.clone());
    }
    Some(clean)
}

/// Consumes and clears the pending focus thread ID (leaving `last_notified_thread_id` intact for status).
pub fn take_pending_focus_thread() -> Option<String> {
    tray_state()
        .lock()
        .ok()
        .and_then(|mut guard| guard.pending_focus_thread_id.take())
}

/// Returns the current [`TraySummaryStatus`] snapshot.
pub fn current_tray_summary_status() -> TraySummaryStatus {
    if let Ok(guard) = tray_state().lock() {
        TraySummaryStatus {
            available: guard.available,
            running_count: guard.running_count,
            pending_approval_count: guard.pending_approval_count,
            last_notified_thread_id: guard.last_notified_thread_id.clone(),
        }
    } else {
        TraySummaryStatus {
            available: false,
            running_count: 0,
            pending_approval_count: 0,
            last_notified_thread_id: None,
        }
    }
}

/* ── 3. Native Tauri v2 System Tray & Menu Builder ── */

fn build_tray_menu<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    running_count: u32,
    pending_approval_count: u32,
    items: &[TrayThreadSummary],
) -> Result<Menu<R>, String> {
    let mut builder = MenuBuilder::new(app);

    let status_header = MenuItemBuilder::with_id(
        "status_header",
        format_tray_status_header(running_count, pending_approval_count),
    )
    .enabled(false)
    .build(app)
    .map_err(|e| format!("failed to build tray status header: {e}"))?;

    let top_sep = PredefinedMenuItem::separator(app)
        .map_err(|e| format!("failed to build tray top separator: {e}"))?;

    builder = builder.item(&status_header).item(&top_sep);

    let mut added_threads = 0usize;
    for item in items.iter().take(MAX_TRAY_THREAD_ITEMS) {
        let tid = item.thread_id.trim();
        if tid.is_empty() {
            continue;
        }
        let entry = MenuItemBuilder::with_id(
            format!("thread::{tid}"),
            format_tray_thread_label(item),
        )
        .build(app)
        .map_err(|e| format!("failed to build tray thread entry: {e}"))?;
        builder = builder.item(&entry);
        added_threads += 1;
    }

    if added_threads > 0 {
        let thread_sep = PredefinedMenuItem::separator(app)
            .map_err(|e| format!("failed to build tray thread separator: {e}"))?;
        builder = builder.item(&thread_sep);
    }

    let show_main = MenuItemBuilder::with_id("show_main", "打开 Keel")
        .build(app)
        .map_err(|e| format!("failed to build show_main item: {e}"))?;
    let new_thread = MenuItemBuilder::with_id("new_thread", "新建对话")
        .build(app)
        .map_err(|e| format!("failed to build new_thread item: {e}"))?;
    let check_update = MenuItemBuilder::with_id("check_update", "检查更新")
        .build(app)
        .map_err(|e| format!("failed to build check_update item: {e}"))?;
    let quit_sep = PredefinedMenuItem::separator(app)
        .map_err(|e| format!("failed to build tray quit separator: {e}"))?;
    let close_window = MenuItemBuilder::with_id("close_window", "关闭窗口（后台继续运行）")
        .build(app)
        .map_err(|e| format!("failed to build close_window item: {e}"))?;
    let quit = MenuItemBuilder::with_id("quit_full", "完全退出 Keel（停止后台守护进程）")
        .build(app)
        .map_err(|e| format!("failed to build quit item: {e}"))?;

    builder
        .item(&show_main)
        .item(&new_thread)
        .item(&check_update)
        .item(&quit_sep)
        .item(&close_window)
        .item(&quit)
        .build()
        .map_err(|e| format!("failed to assemble tray menu: {e}"))
}

/// Restores, unminimizes, shows, and focuses the `"main"` webview window.
/// If `"main"` was destroyed on close to save WebKit memory, recreates it on demand.
pub fn focus_main_window(app: &tauri::AppHandle) {
    if let Err(err) = crate::host_shell::window_lifecycle::ensure_or_create_main_window(app) {
        tracing::warn!("Failed to focus or recreate main window: {err}");
    }
}

/// Focuses (or recreates) the `"main"` window and emits `"tray:focus_thread"` (`{ threadId }`).
pub fn emit_focus_thread(app: &tauri::AppHandle, thread_id: &str) {
    let clean = sanitize_notification_text(thread_id, 128);
    if clean.is_empty() {
        return;
    }
    let _ = record_pending_focus_thread(&clean);
    focus_main_window(app);
    let _ = app.emit(
        TRAY_EVENT_FOCUS_THREAD,
        TrayFocusThreadPayload { thread_id: clean },
    );
}

/// Handles an incoming `keel://thread/<id>` deep link by focusing Keel and emitting `"tray:focus_thread"`.
pub fn handle_thread_deep_link(app: &tauri::AppHandle, url: &str) -> bool {
    let Some(thread_id) = parse_keel_thread_deep_link(url) else {
        return false;
    };
    let _ = take_pending_focus_thread();
    emit_focus_thread(app, &thread_id);
    true
}

/// Handles any incoming `keel://` deep link, routing `keel://auth/callback?...` into `AccountManager`
/// (both in embedded escape-hatch mode and over detached `keeld` loopback RPC) and
/// `keel://thread/<id>` into the thread focus handler.
pub fn handle_keel_deep_link(app: &tauri::AppHandle, url: &str) -> bool {
    if crate::account::parse_keel_auth_deep_link(url).is_some() {
        focus_main_window(app);
        if let Some(state) = app.try_state::<crate::state::AppState>() {
            let raw_url = url.to_string();
            if let Some(ref kernel) = state.embedded_kernel {
                let account = kernel.account.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = account.handle_auth_deep_link(&raw_url).await {
                        tracing::warn!("Failed to process keel://auth/callback deep link: {err}");
                    }
                });
                return true;
            }
            let supervisor = state.daemon_supervisor.clone();
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = supervisor
                    .call_rpc(
                        "account_handle_auth_deep_link",
                        serde_json::json!({ "url": raw_url }),
                    )
                    .await
                {
                    tracing::warn!(
                        "Failed to forward keel://auth/callback deep link to keeld: {err:#}"
                    );
                }
                let _ = app_clone.emit("keel:auth_deep_link", serde_json::json!({ "url": raw_url }));
            });
            return true;
        }
    }
    handle_thread_deep_link(app, url)
}

fn dispatch_tray_menu_action(app: &tauri::AppHandle, menu_id: &str) {
    let Some(action) = parse_tray_menu_action(menu_id) else {
        return;
    };
    match action {
        TrayMenuAction::FocusThread(thread_id) => {
            let _ = take_pending_focus_thread();
            emit_focus_thread(app, &thread_id);
        }
        TrayMenuAction::ShowMain => {
            focus_main_window(app);
        }
        TrayMenuAction::NewThread => {
            focus_main_window(app);
            let _ = app.emit(TRAY_EVENT_NEW_THREAD, serde_json::json!({}));
        }
        TrayMenuAction::CheckUpdate => {
            focus_main_window(app);
            let _ = app.emit(TRAY_EVENT_CHECK_UPDATE, serde_json::json!({}));
        }
        TrayMenuAction::CloseWindow => {
            crate::host_shell::window_lifecycle::close_main_window_keep_background(app);
        }
        TrayMenuAction::Quit => {
            crate::host_shell::window_lifecycle::request_full_quit_from_tray(app.clone());
        }
    }
}

/// Initializes the persistent Keel menu bar / system tray icon (`"keel-main-tray"`).
/// Idempotent: returns `Ok(())` if the tray icon is already registered.
pub fn setup_system_tray(app: &tauri::AppHandle) -> Result<(), String> {
    if app.tray_by_id(TRAY_ID).is_some() {
        if let Ok(mut guard) = tray_state().lock() {
            guard.available = true;
        }
        return Ok(());
    }

    let menu = build_tray_menu(app, 0, 0, &[])?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(TRAY_TOOLTIP_DEFAULT)
        .autosave_name(TRAY_AUTOSAVE_NAME);

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    #[cfg(target_os = "macos")]
    {
        builder = builder.title("").show_menu_on_left_click(true);
    }

    #[cfg(not(target_os = "macos"))]
    {
        builder = builder
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    focus_main_window(tray.app_handle());
                }
            });
    }

    builder
        .on_menu_event(|app_handle, event| {
            dispatch_tray_menu_action(app_handle, event.id().as_ref());
        })
        .build(app)
        .map_err(|e| format!("failed to build system tray icon: {e}"))?;

    if let Ok(mut guard) = tray_state().lock() {
        guard.available = true;
    }

    Ok(())
}

/* ── 4. Click-to-Thread OS Notification Dispatcher ── */

fn send_thread_os_notification(
    thread_id: &str,
    title: &str,
    body: &str,
    subtitle: Option<&str>,
) -> Result<OsNotificationReport, String> {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};

        if let Ok(bin) = which::which("terminal-notifier") {
            let args = build_terminal_notifier_args(thread_id, title, body, subtitle);
            match Command::new(bin)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
            {
                Ok(output) if output.status.success() => {
                    return Ok(OsNotificationReport {
                        delivered: true,
                        backend: "terminal-notifier".to_string(),
                        detail: None,
                    });
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    tracing::debug!(
                        "terminal-notifier failed ({}); falling back to osascript: {}",
                        output.status,
                        stderr
                    );
                }
                Err(err) => {
                    tracing::debug!(
                        "terminal-notifier spawn failed ({err}); falling back to osascript"
                    );
                }
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    let _ = thread_id;

    send_os_notification(title, body, subtitle).map_err(|e| e.to_string())
}

/// Send a clickable thread-linked native OS notification from background headless loops
/// (e.g., `daemon_supervisor` when `"main"` WebView is destroyed) so clicking jumps right back
/// to the thread via `keel://thread/<tid>` on macOS `terminal-notifier` or records pending focus.
pub async fn notify_thread_background(
    thread_id: &str,
    title: &str,
    body: &str,
    subtitle: Option<&str>,
) {
    let recorded_tid = record_pending_focus_thread(thread_id).unwrap_or_default();
    let title_owned = title.to_string();
    let body_owned = body.to_string();
    let subtitle_owned = subtitle.map(str::to_string);
    let _ = tokio::task::spawn_blocking(move || {
        let _ = send_thread_os_notification(
            &recorded_tid,
            &title_owned,
            &body_owned,
            subtitle_owned.as_deref(),
        );
    })
    .await;
}

fn is_main_window_focused(app: &tauri::AppHandle) -> Option<bool> {
    app.get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
}

/* ── 5. Tauri Commands ── */

/// Apply a live summary update to the native tray menu, tooltip, and macOS menu bar title.
/// Shared by both the `tray_update_summary` Tauri command and the headless `daemon_supervisor`
/// background sync loop when `"main"` WebView is destroyed.
pub fn apply_tray_summary(
    app: &tauri::AppHandle,
    running_count: u32,
    pending_approval_count: u32,
    items: &[TrayThreadSummary],
) -> Result<TraySummaryStatus, String> {
    let tray_present = if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let menu = build_tray_menu(app, running_count, pending_approval_count, items)?;
        tray.set_menu(Some(menu))
            .map_err(|e| format!("failed to update tray menu: {e}"))?;

        let tooltip = format_tray_tooltip(running_count, pending_approval_count);
        let _ = tray.set_tooltip(Some(tooltip));

        #[cfg(target_os = "macos")]
        {
            let title = format_tray_title(running_count, pending_approval_count);
            let title_opt = if title.is_empty() {
                None
            } else {
                Some(title)
            };
            let _ = tray.set_title(title_opt);
        }

        true
    } else {
        false
    };

    let status = {
        let mut guard = tray_state()
            .lock()
            .map_err(|_| "tray state mutex poisoned".to_string())?;
        guard.available = tray_present;
        guard.running_count = running_count;
        guard.pending_approval_count = pending_approval_count;
        TraySummaryStatus {
            available: guard.available,
            running_count: guard.running_count,
            pending_approval_count: guard.pending_approval_count,
            last_notified_thread_id: guard.last_notified_thread_id.clone(),
        }
    };

    Ok(status)
}

#[tauri::command]
pub async fn tray_update_summary(
    app: tauri::AppHandle,
    running_count: u32,
    pending_approval_count: u32,
    items: Vec<TrayThreadSummary>,
) -> Result<TraySummaryStatus, String> {
    apply_tray_summary(&app, running_count, pending_approval_count, &items)
}

#[tauri::command]
pub async fn tray_notify_thread_event(
    app: tauri::AppHandle,
    thread_id: String,
    title: String,
    body: String,
    subtitle: Option<String>,
    only_when_unfocused: Option<bool>,
) -> Result<DesktopNotificationResult, String> {
    if only_when_unfocused.unwrap_or(false) && is_main_window_focused(&app) == Some(true) {
        return Ok(DesktopNotificationResult {
            sent: false,
            skipped_focused: true,
            backend: current_notification_backend().to_string(),
            detail: Some("skipped because main window is focused".to_string()),
        });
    }

    let recorded_tid = record_pending_focus_thread(&thread_id);
    if let Some(ref tid) = recorded_tid {
        let _ = app.emit(
            TRAY_EVENT_PENDING_FOCUS,
            TrayFocusThreadPayload {
                thread_id: tid.clone(),
            },
        );
    }

    let tid_for_worker = recorded_tid.unwrap_or_default();
    let report = tokio::task::spawn_blocking(move || {
        send_thread_os_notification(&tid_for_worker, &title, &body, subtitle.as_deref())
    })
    .await
    .map_err(|e| format!("failed to join thread notification worker: {e}"))??;

    Ok(DesktopNotificationResult {
        sent: report.delivered,
        skipped_focused: false,
        backend: report.backend,
        detail: report.detail,
    })
}

#[tauri::command]
pub async fn tray_consume_pending_focus_thread() -> Result<Option<String>, String> {
    Ok(take_pending_focus_thread())
}

/* ── 6. Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_title_and_status_header_formatting() {
        assert_eq!(format_tray_status_header(0, 0), "空闲");
        assert_eq!(format_tray_status_header(2, 0), "运行中 2 · 待审批 0");
        assert_eq!(format_tray_status_header(1, 3), "运行中 1 · 待审批 3");

        assert_eq!(format_tray_title(0, 0), "");
        assert_eq!(format_tray_title(2, 0), "· 2");
        assert_eq!(format_tray_title(0, 1), "! 1");
        assert_eq!(format_tray_title(2, 1), "! 1 · 2");

        assert_eq!(format_tray_tooltip(0, 0), "Keel — 个人 ADE");
        assert_eq!(format_tray_tooltip(3, 1), "Keel — 运行中 3 · 待审批 1");
    }

    #[test]
    fn tray_thread_label_and_menu_action_parsing() {
        let approval = TrayThreadSummary {
            thread_id: "thr-101".to_string(),
            title: "需要审批运行迁移脚本\n第二行".to_string(),
            repo: "keel-core".to_string(),
            status: "approval".to_string(),
        };
        assert_eq!(
            format_tray_thread_label(&approval),
            "! 需要审批运行迁移脚本 第二行 [keel-core]"
        );

        let running = TrayThreadSummary {
            thread_id: "thr-102".to_string(),
            title: "重构工作区文件监听器".to_string(),
            repo: String::new(),
            status: "running".to_string(),
        };
        assert_eq!(format_tray_thread_label(&running), "● 重构工作区文件监听器");

        let done = TrayThreadSummary {
            thread_id: "thr-103".to_string(),
            title: "完成单测".to_string(),
            repo: "keel".to_string(),
            status: "done".to_string(),
        };
        assert_eq!(format_tray_thread_label(&done), "✓ 完成单测 [keel]");

        let errored = TrayThreadSummary {
            thread_id: "thr-104".to_string(),
            title: "".to_string(),
            repo: "keel".to_string(),
            status: "error".to_string(),
        };
        assert_eq!(format_tray_thread_label(&errored), "✕ 未命名对话 [keel]");

        assert_eq!(
            parse_tray_menu_action("thread::thr-101"),
            Some(TrayMenuAction::FocusThread("thr-101".to_string()))
        );
        assert_eq!(parse_tray_menu_action("thread::   "), None);
        assert_eq!(
            parse_tray_menu_action("show_main"),
            Some(TrayMenuAction::ShowMain)
        );
        assert_eq!(
            parse_tray_menu_action("new_thread"),
            Some(TrayMenuAction::NewThread)
        );
        assert_eq!(
            parse_tray_menu_action("check_update"),
            Some(TrayMenuAction::CheckUpdate)
        );
        assert_eq!(
            parse_tray_menu_action("close_window"),
            Some(TrayMenuAction::CloseWindow)
        );
        assert_eq!(parse_tray_menu_action("quit"), Some(TrayMenuAction::Quit));
        assert_eq!(
            parse_tray_menu_action("quit_full"),
            Some(TrayMenuAction::Quit)
        );
        assert_eq!(parse_tray_menu_action("status_header"), None);
    }

    #[test]
    fn deep_link_encoding_and_terminal_notifier_args_are_safe() {
        let link = encode_thread_deep_link("thr_abc-123");
        assert_eq!(link, "keel://thread/thr_abc-123");
        assert_eq!(
            parse_keel_thread_deep_link(&link),
            Some("thr_abc-123".to_string())
        );

        let tricky_link = encode_thread_deep_link("thr/evil & $(id)");
        assert!(tricky_link.starts_with("keel://thread/"));
        assert!(!tricky_link.contains(' '));
        assert!(!tricky_link.contains("$("));
        assert_eq!(
            parse_keel_thread_deep_link(&tricky_link),
            Some("thr/evil & $(id)".to_string())
        );
        assert_eq!(parse_keel_thread_deep_link("https://evil.com/thread/1"), None);

        let args = build_terminal_notifier_args(
            "thr-42",
            "-execute rm -rf /",
            "审批完成\n点击跳转",
            Some("-sound default"),
        );
        assert_eq!(args[0], "-title");
        assert!(args[1].starts_with(' '));
        assert_eq!(args[2], "-message");
        assert_eq!(args[3], "审批完成 点击跳转");
        assert_eq!(args[4], "-subtitle");
        assert!(args[5].starts_with(' '));
        assert!(args.contains(&"-open".to_string()));
        assert!(args.contains(&"keel://thread/thr-42".to_string()));

        // Empty thread_id omits -open and -group cleanly.
        let no_tid_args = build_terminal_notifier_args("   ", "", "", None);
        assert_eq!(no_tid_args[0], "-title");
        assert_eq!(no_tid_args[1], "Keel");
        assert!(!no_tid_args.contains(&"-open".to_string()));
        assert!(!no_tid_args.contains(&"-group".to_string()));
    }

    #[test]
    fn pending_focus_thread_records_and_consumes_once() {
        let recorded = record_pending_focus_thread("thr-notify-99").expect("valid thread id");
        assert_eq!(recorded, "thr-notify-99");

        let status_before = current_tray_summary_status();
        assert_eq!(
            status_before.last_notified_thread_id.as_deref(),
            Some("thr-notify-99")
        );

        let consumed = take_pending_focus_thread();
        assert_eq!(consumed.as_deref(), Some("thr-notify-99"));

        // Second consume returns None, while last_notified_thread_id remains visible in status.
        assert_eq!(take_pending_focus_thread(), None);
        let status_after = current_tray_summary_status();
        assert_eq!(
            status_after.last_notified_thread_id.as_deref(),
            Some("thr-notify-99")
        );
    }

    #[test]
    fn tray_dtos_serialize_camel_case() {
        let status = TraySummaryStatus {
            available: true,
            running_count: 2,
            pending_approval_count: 1,
            last_notified_thread_id: Some("thr-1".to_string()),
        };
        let v = serde_json::to_value(&status).unwrap();
        assert_eq!(v["available"], true);
        assert_eq!(v["runningCount"], 2);
        assert_eq!(v["pendingApprovalCount"], 1);
        assert_eq!(v["lastNotifiedThreadId"], "thr-1");

        let item = TrayThreadSummary {
            thread_id: "thr-1".to_string(),
            title: "Build".to_string(),
            repo: "keel".to_string(),
            status: "running".to_string(),
        };
        let iv = serde_json::to_value(&item).unwrap();
        assert_eq!(iv["threadId"], "thr-1");
        assert_eq!(iv["title"], "Build");
        assert_eq!(iv["repo"], "keel");
        assert_eq!(iv["status"], "running");
    }
}

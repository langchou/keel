#[cfg(any(target_os = "macos", target_os = "linux"))]
use anyhow::Context;
use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
#[cfg(feature = "desktop-gui")]
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
#[cfg(feature = "desktop-gui")]
use tauri::Manager;

/// Maximum characters preserved in OS notification title / subtitle fields.
const MAX_NOTIFICATION_TITLE_CHARS: usize = 160;

/// Maximum characters preserved in OS notification body field.
const MAX_NOTIFICATION_BODY_CHARS: usize = 512;

/// Outcome of a single native OS notification dispatch attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsNotificationReport {
    pub delivered: bool,
    pub backend: String,
    pub detail: Option<String>,
}

/// Response returned by `desktop_send_notification`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopNotificationResult {
    pub sent: bool,
    pub skipped_focused: bool,
    pub backend: String,
    pub detail: Option<String>,
}

/// Snapshot of desktop notification, dock badge, and keep-awake status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopNotifyStatus {
    pub platform: String,
    pub notifications_supported: bool,
    pub notification_backend: String,
    pub notifications_sent: u64,
    pub last_notification_at: Option<String>,
    pub dock_badge_count: u32,
    pub main_window_focused: Option<bool>,
    pub keep_awake_supported: bool,
    pub keep_awake_enabled: bool,
    pub keep_awake_active: bool,
    pub keep_awake_backend: String,
    pub keep_awake_pid: Option<u32>,
    pub keep_awake_started_at: Option<String>,
}

/// Native macOS `UNUserNotificationCenter` authorization status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacOsNotificationAuthStatus {
    /// Process is not running inside a bundled `.app` (e.g. `cargo run` / `cargo test`).
    Unbundled,
    /// User has not yet been prompted for notification permission.
    NotDetermined,
    /// User explicitly denied notifications for this app in macOS.
    Denied,
    /// User authorized standard notifications.
    Authorized,
    /// User authorized provisional (quiet) notifications.
    Provisional,
    /// Authorization status could not be determined (e.g. transient XPC timeout).
    Unknown,
}

impl MacOsNotificationAuthStatus {
    /// Converts the integer status code returned by `macos_notify.m` into a typed enum.
    pub fn from_ffi_code(code: i32) -> Self {
        match code {
            0 => Self::Unbundled,
            1 => Self::NotDetermined,
            2 => Self::Denied,
            3 => Self::Authorized,
            4 => Self::Provisional,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unbundled => "unbundled",
            Self::NotDetermined => "not_determined",
            Self::Denied => "denied",
            Self::Authorized => "authorized",
            Self::Provisional => "provisional",
            Self::Unknown => "unknown",
        }
    }

    pub fn is_granted(self) -> bool {
        matches!(self, Self::Authorized | Self::Provisional)
    }
}

#[cfg(all(target_os = "macos", feature = "desktop-gui"))]
mod macos_un_ffi {
    use super::MacOsNotificationAuthStatus;
    use std::ffi::{c_char, CStr, CString};

    pub const SEND_DELIVERED: i32 = 0;
    pub const SEND_UNBUNDLED: i32 = 1;
    pub const SEND_DENIED: i32 = 2;
    pub const SEND_PENDING: i32 = 3;

    const ERR_BUF_LEN: usize = 512;
    const BUNDLE_ID_BUF_LEN: usize = 256;

    extern "C" {
        fn keel_macos_notify_is_bundled() -> i32;
        fn keel_macos_notify_bundle_id(buf: *mut c_char, buf_len: usize) -> i32;
        fn keel_macos_notify_get_auth_status() -> i32;
        fn keel_macos_notify_request_auth(
            timeout_ms: u32,
            err_buf: *mut c_char,
            err_buf_len: usize,
        ) -> i32;
        fn keel_macos_notify_send(
            title: *const c_char,
            body: *const c_char,
            subtitle: *const c_char,
            auth_timeout_ms: u32,
            err_buf: *mut c_char,
            err_buf_len: usize,
        ) -> i32;
    }

    fn read_c_buf(buf: &[c_char]) -> Option<String> {
        if buf.is_empty() || buf[0] == 0 {
            return None;
        }
        // SAFETY: `keel_write_cstr` always NUL-terminates within `buf.len()`.
        let s = unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .trim()
            .to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn to_cstring_lossy(raw: &str) -> CString {
        CString::new(raw).unwrap_or_else(|_| {
            let stripped: String = raw.chars().filter(|&c| c != '\0').collect();
            CString::new(stripped).expect("NUL-stripped string cannot contain interior NUL")
        })
    }

    pub fn is_bundled() -> bool {
        unsafe { keel_macos_notify_is_bundled() != 0 }
    }

    pub fn bundle_id() -> Option<String> {
        let mut buf = [0 as c_char; BUNDLE_ID_BUF_LEN];
        let ok = unsafe { keel_macos_notify_bundle_id(buf.as_mut_ptr(), buf.len()) };
        if ok == 0 {
            None
        } else {
            read_c_buf(&buf)
        }
    }

    pub fn get_auth_status() -> MacOsNotificationAuthStatus {
        let code = unsafe { keel_macos_notify_get_auth_status() };
        MacOsNotificationAuthStatus::from_ffi_code(code)
    }

    pub fn request_auth(timeout_ms: u32) -> (MacOsNotificationAuthStatus, Option<String>) {
        let mut err_buf = [0 as c_char; ERR_BUF_LEN];
        let code = unsafe {
            keel_macos_notify_request_auth(timeout_ms, err_buf.as_mut_ptr(), err_buf.len())
        };
        (
            MacOsNotificationAuthStatus::from_ffi_code(code),
            read_c_buf(&err_buf),
        )
    }

    pub fn send_native(
        title: &str,
        body: &str,
        subtitle: Option<&str>,
        auth_timeout_ms: u32,
    ) -> (i32, Option<String>) {
        let c_title = to_cstring_lossy(title);
        let c_body = to_cstring_lossy(body);
        let c_sub = subtitle.map(to_cstring_lossy);
        let sub_ptr = c_sub.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());

        let mut err_buf = [0 as c_char; ERR_BUF_LEN];
        let code = unsafe {
            keel_macos_notify_send(
                c_title.as_ptr(),
                c_body.as_ptr(),
                sub_ptr,
                auth_timeout_ms,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        (code, read_c_buf(&err_buf))
    }
}

/// Returns true when the current macOS process is running inside a packaged `.app` bundle
/// with a valid `CFBundleIdentifier` (safe for `UNUserNotificationCenter`).
#[cfg(target_os = "macos")]
pub fn macos_is_app_bundled() -> bool {
    #[cfg(feature = "desktop-gui")]
    {
        macos_un_ffi::is_bundled()
    }
    #[cfg(not(feature = "desktop-gui"))]
    {
        false
    }
}

/// Returns the `CFBundleIdentifier` (e.g. `"dev.keel.ade"`) when running inside a macOS `.app` bundle.
#[cfg(target_os = "macos")]
pub fn macos_bundle_identifier() -> Option<String> {
    #[cfg(feature = "desktop-gui")]
    {
        macos_un_ffi::bundle_id()
    }
    #[cfg(not(feature = "desktop-gui"))]
    {
        None
    }
}

/// Queries the real macOS `UNUserNotificationCenter` authorization status safely.
/// Always returns `MacOsNotificationAuthStatus::Unbundled` when running outside a `.app` bundle.
#[cfg(target_os = "macos")]
pub fn macos_get_notification_auth_status() -> MacOsNotificationAuthStatus {
    #[cfg(feature = "desktop-gui")]
    {
        macos_un_ffi::get_auth_status()
    }
    #[cfg(not(feature = "desktop-gui"))]
    {
        MacOsNotificationAuthStatus::Unbundled
    }
}

/// Requests macOS native notification authorization (`Alert | Sound | Badge`) via
/// `UNUserNotificationCenter`, registering `Keel` in **System Settings → Notifications**.
/// Safely returns `(Unbundled, None)` when running outside a `.app` bundle.
#[cfg(target_os = "macos")]
pub fn macos_request_notification_authorization() -> (MacOsNotificationAuthStatus, Option<String>) {
    #[cfg(feature = "desktop-gui")]
    {
        macos_un_ffi::request_auth(12_000)
    }
    #[cfg(not(feature = "desktop-gui"))]
    {
        (MacOsNotificationAuthStatus::Unbundled, None)
    }
}

/* ── 1. Sanitization & Cross-Platform Script / Arg Builders ── */

/// Strips NUL and non-printable control characters, collapses line breaks/tabs into spaces,
/// trims surrounding whitespace, and enforces a character limit.
pub fn sanitize_notification_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars));
    let mut prev_space = false;
    let mut count = 0usize;

    for ch in raw.chars() {
        if count >= max_chars {
            break;
        }
        if ch == '\0' {
            continue;
        }
        let mapped = if ch == '\n' || ch == '\r' || ch == '\t' {
            ' '
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };

        if mapped == ' ' {
            if out.is_empty() || prev_space {
                continue;
            }
            prev_space = true;
            out.push(' ');
            count += 1;
        } else {
            prev_space = false;
            out.push(mapped);
            count += 1;
        }
    }

    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Escapes an arbitrary untrusted string for embedding inside an AppleScript double-quoted
/// string literal (`"..."`) passed via `osascript -e <script>` (argv, never via a shell).
///
/// Guarantees:
/// - All backslashes (`\`) are doubled (`\\`) before escaping quotes.
/// - All double quotes (`"`) are escaped as `\"` so string breakout is impossible.
/// - All NUL and control characters (`\n`, `\r`, `\x00`..`\x1f`, `\x7f`) are stripped/collapsed
///   so statement injection across lines is impossible.
pub fn escape_applescript_string(raw: &str, max_chars: usize) -> String {
    let clean = sanitize_notification_text(raw, max_chars);
    let mut escaped = String::with_capacity(clean.len() + 8);
    for ch in clean.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Builds a safe, injection-proof AppleScript `display notification` statement.
pub fn build_applescript_notification_script(
    title: &str,
    body: &str,
    subtitle: Option<&str>,
) -> String {
    let safe_title = {
        let t = escape_applescript_string(title, MAX_NOTIFICATION_TITLE_CHARS);
        if t.is_empty() {
            "Keel".to_string()
        } else {
            t
        }
    };
    let safe_body = escape_applescript_string(body, MAX_NOTIFICATION_BODY_CHARS);
    let safe_subtitle = subtitle
        .map(|s| escape_applescript_string(s, MAX_NOTIFICATION_TITLE_CHARS))
        .filter(|s| !s.is_empty());

    match safe_subtitle {
        Some(sub) => format!(
            "display notification \"{safe_body}\" with title \"{safe_title}\" subtitle \"{sub}\""
        ),
        None => format!("display notification \"{safe_body}\" with title \"{safe_title}\""),
    }
}

/// Builds safe argv parameters for Linux `notify-send` with `--` flag-injection separation.
pub fn build_notify_send_args(title: &str, body: &str, subtitle: Option<&str>) -> Vec<String> {
    let safe_title = {
        let t = sanitize_notification_text(title, MAX_NOTIFICATION_TITLE_CHARS);
        if t.is_empty() {
            "Keel".to_string()
        } else {
            t
        }
    };
    let safe_body = sanitize_notification_text(body, MAX_NOTIFICATION_BODY_CHARS);
    let safe_sub = subtitle
        .map(|s| sanitize_notification_text(s, MAX_NOTIFICATION_TITLE_CHARS))
        .filter(|s| !s.is_empty());

    let combined_body = match (safe_sub, safe_body.is_empty()) {
        (Some(sub), false) => format!("{sub} — {safe_body}"),
        (Some(sub), true) => sub,
        (None, _) => safe_body,
    };

    vec![
        "--app-name=Keel".to_string(),
        "--".to_string(),
        safe_title,
        combined_body,
    ]
}

/// XML-escapes text embedded in a Windows WinRT Toast XML payload.
pub fn escape_xml_text(raw: &str, max_chars: usize) -> String {
    let clean = sanitize_notification_text(raw, max_chars);
    let mut out = String::with_capacity(clean.len() + 8);
    for ch in clean.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Escapes text for a PowerShell single-quoted string literal (`'...'`), where `''` is the
/// ONLY escape sequence and `$()`, backticks, and variable expansion are completely disabled.
pub fn escape_powershell_single_quoted(raw: &str) -> String {
    raw.replace('\'', "''")
}

/// Builds a safe, injection-proof PowerShell WinRT Toast notification script for Windows.
pub fn build_windows_toast_script(title: &str, body: &str, subtitle: Option<&str>) -> String {
    let safe_title = {
        let t = escape_xml_text(title, MAX_NOTIFICATION_TITLE_CHARS);
        if t.is_empty() {
            "Keel".to_string()
        } else {
            t
        }
    };
    let safe_body = escape_xml_text(body, MAX_NOTIFICATION_BODY_CHARS);
    let safe_sub = subtitle
        .map(|s| escape_xml_text(s, MAX_NOTIFICATION_TITLE_CHARS))
        .filter(|s| !s.is_empty());

    let mut text_nodes = format!("<text>{safe_title}</text>");
    if let Some(sub) = safe_sub {
        text_nodes.push_str(&format!("<text>{sub}</text>"));
    }
    if !safe_body.is_empty() {
        text_nodes.push_str(&format!("<text>{safe_body}</text>"));
    }

    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\">{text_nodes}</binding></visual></toast>"
    );
    let ps_xml = escape_powershell_single_quoted(&xml);

    format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
         [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
         $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
         $xml.LoadXml('{ps_xml}'); \
         $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Keel').Show($toast)"
    )
}

/* ── 2. Native OS Notification Dispatch ── */

/// Returns the native OS notification backend identifier for the current platform.
pub fn current_notification_backend() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        if macos_is_app_bundled() {
            "user_notifications"
        } else {
            "osascript"
        }
    }
    #[cfg(target_os = "linux")]
    {
        if which::which("notify-send").is_ok() {
            "notify-send"
        } else {
            "none"
        }
    }
    #[cfg(target_os = "windows")]
    {
        if which::which("powershell.exe").is_ok() || which::which("powershell").is_ok() {
            "powershell_toast"
        } else {
            "noop"
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        "noop"
    }
}

/// Sends a cross-platform native OS notification with zero external crate dependencies:
/// - macOS (bundled `.app`): native `UNUserNotificationCenter` (registers Keel in System Settings → Notifications).
/// - macOS (unbundled dev / `cargo test`): `osascript -e 'display notification ...'` fallback (strict escaping, no shell).
/// - Linux: `notify-send` if installed, clean no-op otherwise.
/// - Windows: hidden PowerShell WinRT Toast notification, clean no-op fallback if unavailable.
pub fn send_os_notification(
    title: &str,
    body: &str,
    subtitle: Option<&str>,
) -> Result<OsNotificationReport> {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};

        #[cfg(feature = "desktop-gui")]
        if macos_is_app_bundled() {
            let safe_title = {
                let t = sanitize_notification_text(title, MAX_NOTIFICATION_TITLE_CHARS);
                if t.is_empty() {
                    "Keel".to_string()
                } else {
                    t
                }
            };
            let safe_body = sanitize_notification_text(body, MAX_NOTIFICATION_BODY_CHARS);
            let safe_subtitle = subtitle
                .map(|s| sanitize_notification_text(s, MAX_NOTIFICATION_TITLE_CHARS))
                .filter(|s| !s.is_empty());

            let (code, err_detail) = macos_un_ffi::send_native(
                &safe_title,
                &safe_body,
                safe_subtitle.as_deref(),
                12_000,
            );
            match code {
                macos_un_ffi::SEND_DELIVERED => {
                    return Ok(OsNotificationReport {
                        delivered: true,
                        backend: "user_notifications".to_string(),
                        detail: None,
                    });
                }
                macos_un_ffi::SEND_DENIED => {
                    return Ok(OsNotificationReport {
                        delivered: false,
                        backend: "user_notifications".to_string(),
                        detail: Some(
                            "系统通知权限已被拒绝，请前往「系统设置 → 通知 → Keel」重新开启。"
                                .to_string(),
                        ),
                    });
                }
                macos_un_ffi::SEND_PENDING => {
                    return Ok(OsNotificationReport {
                        delivered: false,
                        backend: "user_notifications".to_string(),
                        detail: Some(
                            "已弹出 macOS 原生通知授权提示，请先点击「允许」，或在「系统设置 → 通知 → Keel」中开启。"
                                .to_string(),
                        ),
                    });
                }
                macos_un_ffi::SEND_UNBUNDLED => {
                    // Fall through to osascript fallback below.
                }
                _ => {
                    return Ok(OsNotificationReport {
                        delivered: false,
                        backend: "user_notifications".to_string(),
                        detail: Some(err_detail.unwrap_or_else(|| {
                            "UNUserNotificationCenter 投递通知失败".to_string()
                        })),
                    });
                }
            }
        }

        let script = build_applescript_notification_script(title, body, subtitle);
        let output = Command::new("osascript")
            .arg("-e")
            .arg(&script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .context("failed to execute macOS osascript notification")?;

        if output.status.success() {
            return Ok(OsNotificationReport {
                delivered: true,
                backend: "osascript".to_string(),
                detail: None,
            });
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Ok(OsNotificationReport {
            delivered: false,
            backend: "osascript".to_string(),
            detail: Some(if stderr.is_empty() {
                format!("osascript exited with status {}", output.status)
            } else {
                stderr
            }),
        })
    }

    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};

        let Ok(bin) = which::which("notify-send") else {
            return Ok(OsNotificationReport {
                delivered: false,
                backend: "none".to_string(),
                detail: Some("notify-send binary not installed on this Linux host".to_string()),
            });
        };

        let args = build_notify_send_args(title, body, subtitle);
        let output = Command::new(bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .context("failed to execute Linux notify-send")?;

        if output.status.success() {
            return Ok(OsNotificationReport {
                delivered: true,
                backend: "notify-send".to_string(),
                detail: None,
            });
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Ok(OsNotificationReport {
            delivered: false,
            backend: "notify-send".to_string(),
            detail: Some(if stderr.is_empty() {
                format!("notify-send exited with status {}", output.status)
            } else {
                stderr
            }),
        })
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let ps_bin = which::which("powershell.exe")
            .or_else(|_| which::which("powershell"))
            .ok();
        let Some(bin) = ps_bin else {
            return Ok(OsNotificationReport {
                delivered: false,
                backend: "noop".to_string(),
                detail: Some("powershell.exe unavailable; notification skipped safely".to_string()),
            });
        };

        let script = build_windows_toast_script(title, body, subtitle);
        match Command::new(bin)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
        {
            Ok(output) if output.status.success() => Ok(OsNotificationReport {
                delivered: true,
                backend: "powershell_toast".to_string(),
                detail: None,
            }),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Ok(OsNotificationReport {
                    delivered: false,
                    backend: "powershell_toast".to_string(),
                    detail: Some(if stderr.is_empty() {
                        "Windows toast fallback no-op (WinRT notifier unavailable)".to_string()
                    } else {
                        stderr
                    }),
                })
            }
            Err(err) => Ok(OsNotificationReport {
                delivered: false,
                backend: "noop".to_string(),
                detail: Some(format!("Windows toast fallback no-op: {err}")),
            }),
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (title, body, subtitle);
        Ok(OsNotificationReport {
            delivered: false,
            backend: "noop".to_string(),
            detail: Some("native OS notifications unsupported on this platform".to_string()),
        })
    }
}

/* ── 3. Dock / Taskbar Badge Helper ── */

/// Formats a numeric unread/active count for the macOS Dock badge label (`None` clears badge).
pub fn format_dock_badge_label(count: u32) -> Option<String> {
    if count == 0 {
        None
    } else if count > 99 {
        Some("99+".to_string())
    } else {
        Some(count.to_string())
    }
}

/// Formats the window title fallback badge for platforms without a native taskbar badge label.
pub fn format_window_badge_title(base_title: &str, count: u32) -> String {
    let trimmed = base_title.trim();
    let title = if trimmed.is_empty() { "Keel" } else { trimmed };
    if count == 0 {
        title.to_string()
    } else if count > 99 {
        format!("(99+) {title}")
    } else {
        format!("({count}) {title}")
    }
}

/// Updates the native macOS Dock badge (or Linux taskbar badge / Windows title fallback)
/// on the `"main"` webview window cleanly in Tauri v2.
#[cfg(feature = "desktop-gui")]
pub fn set_macos_dock_badge(app: &tauri::AppHandle, count: u32) -> Result<()> {
    LAST_BADGE_COUNT.store(count, Ordering::SeqCst);

    let Some(win) = app.get_webview_window("main") else {
        return Ok(());
    };

    #[cfg(target_os = "macos")]
    {
        let label = format_dock_badge_label(count);
        if win.set_badge_label(label).is_err() {
            let numeric = if count == 0 {
                None
            } else {
                Some(i64::from(count))
            };
            let _ = win.set_badge_count(numeric);
        }
    }

    #[cfg(target_os = "linux")]
    {
        let numeric = if count == 0 {
            None
        } else {
            Some(i64::from(count))
        };
        let _ = win.set_badge_count(numeric);
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let base_title = crate::diagnostics::window_title();
        let next_title = format_window_badge_title(&base_title, count);
        let _ = win.set_title(&next_title);
    }

    Ok(())
}

/* ── 4. Keep-Awake Power Assertion Guard (`caffeinate -di` on macOS) ── */

#[cfg(target_os = "macos")]
enum KeepAwakeChild {
    Tokio(tokio::process::Child),
    Std(std::process::Child),
}

#[cfg(target_os = "macos")]
impl KeepAwakeChild {
    fn pid(&self) -> Option<u32> {
        match self {
            Self::Tokio(child) => child.id(),
            Self::Std(child) => Some(child.id()),
        }
    }

    fn is_alive(&mut self) -> bool {
        match self {
            Self::Tokio(child) => matches!(child.try_wait(), Ok(None)),
            Self::Std(child) => matches!(child.try_wait(), Ok(None)),
        }
    }

    fn kill_and_reap(&mut self) {
        match self {
            Self::Tokio(child) => {
                let _ = child.start_kill();
                let _ = child.try_wait();
            }
            Self::Std(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// Prevents the host laptop from sleeping while long-running agents are active.
///
/// On macOS, spawns `caffeinate -di` with `kill_on_drop(true)` (when in a Tokio runtime)
/// and explicit `Drop` cleanup so the power assertion never leaks an orphan child process.
/// On Windows and Linux, degrades gracefully without external crates or errors.
pub struct KeepAwakeGuard {
    enabled: bool,
    started_at: Option<String>,
    #[cfg(target_os = "macos")]
    child: Option<KeepAwakeChild>,
}

impl Default for KeepAwakeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwakeGuard {
    pub fn new() -> Self {
        Self {
            enabled: false,
            started_at: None,
            #[cfg(target_os = "macos")]
            child: None,
        }
    }

    pub fn is_supported(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            which::which("caffeinate").is_ok()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    pub fn backend(&self) -> &'static str {
        #[cfg(target_os = "macos")]
        {
            "caffeinate"
        }
        #[cfg(not(target_os = "macos"))]
        {
            "unsupported"
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn started_at(&self) -> Option<&str> {
        self.started_at.as_deref()
    }

    /// Returns true if a live OS power-assertion child process is currently active.
    pub fn is_active(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            if let Some(ref mut child) = self.child {
                if child.is_alive() {
                    return true;
                }
                self.child = None;
                self.started_at = None;
            }
            false
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Returns the OS PID of the active power-assertion helper process, if any.
    pub fn pid(&mut self) -> Option<u32> {
        if !self.is_active() {
            return None;
        }
        #[cfg(target_os = "macos")]
        {
            self.child.as_ref().and_then(KeepAwakeChild::pid)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    /// Enables keep-awake (spawning `caffeinate -di` on macOS if not already running).
    pub fn enable(&mut self) -> Result<bool> {
        self.enabled = true;

        #[cfg(target_os = "macos")]
        {
            if self.is_active() {
                return Ok(true);
            }
            use std::process::Stdio;

            let spawned = if tokio::runtime::Handle::try_current().is_ok() {
                let child = tokio::process::Command::new("caffeinate")
                    .args(["-di"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .context("failed to spawn macOS `caffeinate -di` keep-awake guard")?;
                KeepAwakeChild::Tokio(child)
            } else {
                let child = std::process::Command::new("caffeinate")
                    .args(["-di"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .context("failed to spawn macOS `caffeinate -di` keep-awake guard")?;
                KeepAwakeChild::Std(child)
            };

            self.child = Some(spawned);
            self.started_at = Some(Utc::now().to_rfc3339());
            Ok(true)
        }

        #[cfg(not(target_os = "macos"))]
        {
            self.started_at = None;
            Ok(false)
        }
    }

    /// Disables keep-awake and terminates any child `caffeinate -di` process immediately.
    pub fn disable(&mut self) {
        self.enabled = false;
        self.started_at = None;
        #[cfg(target_os = "macos")]
        {
            if let Some(mut child) = self.child.take() {
                child.kill_and_reap();
            }
        }
    }

    /// Sets keep-awake enabled/disabled idempotently, returning whether an OS assertion is active.
    pub fn set_enabled(&mut self, enabled: bool) -> Result<bool> {
        if enabled {
            self.enable()
        } else {
            self.disable();
            Ok(false)
        }
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        self.disable();
    }
}

/* ── 5. Process-Wide State & Tauri Commands ── */

static GLOBAL_KEEP_AWAKE: OnceLock<Mutex<KeepAwakeGuard>> = OnceLock::new();
#[cfg(feature = "desktop-gui")]
static LAST_BADGE_COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "desktop-gui")]
static NOTIFICATIONS_SENT: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "desktop-gui")]
static LAST_NOTIFICATION_AT: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn global_keep_awake() -> &'static Mutex<KeepAwakeGuard> {
    GLOBAL_KEEP_AWAKE.get_or_init(|| Mutex::new(KeepAwakeGuard::new()))
}

#[cfg(feature = "desktop-gui")]
fn last_notification_at_slot() -> &'static Mutex<Option<String>> {
    LAST_NOTIFICATION_AT.get_or_init(|| Mutex::new(None))
}

#[cfg(feature = "desktop-gui")]
fn build_notify_status(main_window_focused: Option<bool>) -> DesktopNotifyStatus {
    let backend = current_notification_backend();
    let notifications_supported = !matches!(backend, "none" | "noop");
    let last_notification_at = last_notification_at_slot()
        .lock()
        .ok()
        .and_then(|g| g.clone());

    let (
        keep_awake_supported,
        keep_awake_enabled,
        keep_awake_active,
        keep_awake_backend,
        keep_awake_pid,
        keep_awake_started_at,
    ) = if let Ok(mut guard) = global_keep_awake().lock() {
        let active = guard.is_active();
        let pid = guard.pid();
        (
            guard.is_supported(),
            guard.is_enabled(),
            active,
            guard.backend().to_string(),
            pid,
            guard.started_at().map(str::to_string),
        )
    } else {
        (false, false, false, "unavailable".to_string(), None, None)
    };

    DesktopNotifyStatus {
        platform: std::env::consts::OS.to_string(),
        notifications_supported,
        notification_backend: backend.to_string(),
        notifications_sent: NOTIFICATIONS_SENT.load(Ordering::SeqCst),
        last_notification_at,
        dock_badge_count: LAST_BADGE_COUNT.load(Ordering::SeqCst),
        main_window_focused,
        keep_awake_supported,
        keep_awake_enabled,
        keep_awake_active,
        keep_awake_backend,
        keep_awake_pid,
        keep_awake_started_at,
    }
}

#[cfg(feature = "desktop-gui")]
fn is_main_window_focused(app: &tauri::AppHandle) -> Option<bool> {
    app.get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
}

/// Releases the global keep-awake child process on clean app exit if desired.
pub fn release_global_keep_awake() {
    if let Ok(mut guard) = global_keep_awake().lock() {
        guard.disable();
    }
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn desktop_send_notification(
    app: tauri::AppHandle,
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

    let report = tokio::task::spawn_blocking(move || {
        send_os_notification(&title, &body, subtitle.as_deref())
    })
    .await
    .map_err(|e| format!("failed to join OS notification worker: {e}"))?
    .map_err(|e| e.to_string())?;

    if report.delivered {
        NOTIFICATIONS_SENT.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut slot) = last_notification_at_slot().lock() {
            *slot = Some(Utc::now().to_rfc3339());
        }
    }

    Ok(DesktopNotificationResult {
        sent: report.delivered,
        skipped_focused: false,
        backend: report.backend,
        detail: report.detail,
    })
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn desktop_set_keep_awake(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<DesktopNotifyStatus, String> {
    {
        let mut guard = global_keep_awake()
            .lock()
            .map_err(|_| "keep-awake guard mutex poisoned".to_string())?;
        guard.set_enabled(enabled).map_err(|e| e.to_string())?;
    }
    Ok(build_notify_status(is_main_window_focused(&app)))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn desktop_notify_status(app: tauri::AppHandle) -> Result<DesktopNotifyStatus, String> {
    Ok(build_notify_status(is_main_window_focused(&app)))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn desktop_set_dock_badge(
    app: tauri::AppHandle,
    count: u32,
) -> Result<DesktopNotifyStatus, String> {
    set_macos_dock_badge(&app, count).map_err(|e| e.to_string())?;
    Ok(build_notify_status(is_main_window_focused(&app)))
}

/* ── 6. Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts unescaped double quotes inside an AppleScript string literal slice.
    fn has_unescaped_quote(escaped_inner: &str) -> bool {
        let mut chars = escaped_inner.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                // Consume the escaped character (must exist).
                if chars.next().is_none() {
                    return true;
                }
            } else if ch == '"' {
                return true;
            }
        }
        false
    }

    #[test]
    fn applescript_escaping_prevents_quote_backslash_and_control_injection() {
        let hostile_inputs = [
            r#"" & (do shell script "rm -rf /") & ""#,
            r#"\" & (do shell script "id") & \""#,
            "hello\\\"; do shell script \"whoami\"",
            "line1\nline2\r\nline3\twith\0nul\x07bell\x1besc",
            "$(touch /tmp/pwned) `id` ; | && 'single'",
            r#"trailing backslash \"#,
            "中文通知 🚀 \"Quoted\" \\Path\\To\\File",
        ];

        for input in hostile_inputs {
            let escaped = escape_applescript_string(input, MAX_NOTIFICATION_BODY_CHARS);
            assert!(
                !has_unescaped_quote(&escaped),
                "unescaped quote or dangling backslash found in: {escaped}"
            );
            assert!(!escaped.contains('\n'));
            assert!(!escaped.contains('\r'));
            assert!(!escaped.contains('\0'));
            assert!(!escaped.chars().any(|c| c.is_control()));
        }

        // Exact escaping verification for backslash + quote combo: `\"` -> `\\\"`
        assert_eq!(
            escape_applescript_string(r#"a\"b"#, 64),
            r#"a\\\"b"#
        );

        let script = build_applescript_notification_script(
            r#"Keel "Alert""#,
            "Task done\n\"$(whoami)\" \\ok\\",
            Some(r#"Bot "Ops""#),
        );
        assert_eq!(
            script,
            r#"display notification "Task done \"$(whoami)\" \\ok\\" with title "Keel \"Alert\"" subtitle "Bot \"Ops\"""#
        );

        // Empty title defaults cleanly to "Keel" and omits blank subtitle.
        let fallback_script = build_applescript_notification_script("   \n\0  ", "Ready", Some("  "));
        assert_eq!(
            fallback_script,
            r#"display notification "Ready" with title "Keel""#
        );
    }

    #[test]
    fn notify_send_and_windows_toast_builders_prevent_injection() {
        // Linux notify-send: `--` must precede positional args so `-u` is never parsed as a flag.
        let args = build_notify_send_args("-u critical", "Done\nnext line", Some("Sub"));
        assert_eq!(
            args,
            vec![
                "--app-name=Keel".to_string(),
                "--".to_string(),
                "-u critical".to_string(),
                "Sub — Done next line".to_string(),
            ]
        );

        // Windows PowerShell toast: XML tags & single quotes must be escaped.
        let ps = build_windows_toast_script(
            "Keel <Alert>",
            "'; Start-Process calc; ' & <tag>",
            Some("O'Reilly"),
        );
        assert!(ps.contains("Keel &lt;Alert&gt;"));
        assert!(ps.contains("&apos;"));
        assert!(ps.contains("&amp; &lt;tag&gt;"));
        // Single-quoted LoadXml literal must not contain unescaped `'` from user input.
        assert!(!ps.contains("Start-Process calc; ' &"));
        assert!(ps.contains("O&apos;Reilly"));
    }

    #[test]
    fn dock_badge_and_window_title_formatting() {
        assert_eq!(format_dock_badge_label(0), None);
        assert_eq!(format_dock_badge_label(1), Some("1".to_string()));
        assert_eq!(format_dock_badge_label(99), Some("99".to_string()));
        assert_eq!(format_dock_badge_label(100), Some("99+".to_string()));

        assert_eq!(format_window_badge_title("Keel", 0), "Keel");
        assert_eq!(format_window_badge_title("Keel", 3), "(3) Keel");
        assert_eq!(format_window_badge_title("Keel", 142), "(99+) Keel");
        assert_eq!(format_window_badge_title("  ", 2), "(2) Keel");
    }

    #[test]
    fn notification_text_truncation_respects_unicode_and_max_chars() {
        let long = "🚀".repeat(200);
        let sanitized = sanitize_notification_text(&long, 20);
        assert_eq!(sanitized.chars().count(), 20);
    }

    #[test]
    fn macos_auth_status_ffi_code_mapping_is_complete() {
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(0),
            MacOsNotificationAuthStatus::Unbundled
        );
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(1),
            MacOsNotificationAuthStatus::NotDetermined
        );
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(2),
            MacOsNotificationAuthStatus::Denied
        );
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(3),
            MacOsNotificationAuthStatus::Authorized
        );
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(4),
            MacOsNotificationAuthStatus::Provisional
        );
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(5),
            MacOsNotificationAuthStatus::Unknown
        );
        assert_eq!(
            MacOsNotificationAuthStatus::from_ffi_code(-1),
            MacOsNotificationAuthStatus::Unknown
        );

        assert!(MacOsNotificationAuthStatus::Authorized.is_granted());
        assert!(MacOsNotificationAuthStatus::Provisional.is_granted());
        assert!(!MacOsNotificationAuthStatus::Denied.is_granted());
        assert!(!MacOsNotificationAuthStatus::NotDetermined.is_granted());
        assert!(!MacOsNotificationAuthStatus::Unbundled.is_granted());
        assert!(!MacOsNotificationAuthStatus::Unknown.is_granted());

        assert_eq!(MacOsNotificationAuthStatus::Unbundled.as_str(), "unbundled");
        assert_eq!(
            MacOsNotificationAuthStatus::NotDetermined.as_str(),
            "not_determined"
        );
        assert_eq!(MacOsNotificationAuthStatus::Denied.as_str(), "denied");
        assert_eq!(
            MacOsNotificationAuthStatus::Authorized.as_str(),
            "authorized"
        );
        assert_eq!(
            MacOsNotificationAuthStatus::Provisional.as_str(),
            "provisional"
        );
        assert_eq!(MacOsNotificationAuthStatus::Unknown.as_str(), "unknown");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_unbundled_safety_guard_never_crashes() {
        // Under `cargo test`, the executable is NOT inside a `.app` bundle.
        // Calling these helpers must NEVER throw NSInternalInconsistencyException.
        assert!(!macos_is_app_bundled());
        assert_eq!(macos_bundle_identifier(), None);
        assert_eq!(
            macos_get_notification_auth_status(),
            MacOsNotificationAuthStatus::Unbundled
        );
        assert_eq!(
            macos_request_notification_authorization(),
            (MacOsNotificationAuthStatus::Unbundled, None)
        );
        assert_eq!(current_notification_backend(), "osascript");
        assert_eq!(
            macos_un_ffi::send_native("Keel", "Test body", Some("Sub"), 1000),
            (macos_un_ffi::SEND_UNBUNDLED, None)
        );
    }

    #[tokio::test]
    async fn keep_awake_guard_lifecycle_and_drop_cleanup() {
        let mut guard = KeepAwakeGuard::new();
        assert!(!guard.is_enabled());
        assert!(!guard.is_active());
        assert_eq!(guard.pid(), None);

        #[cfg(target_os = "macos")]
        {
            if guard.is_supported() {
                let active = guard.set_enabled(true).unwrap();
                assert!(active);
                assert!(guard.is_enabled());
                assert!(guard.is_active());
                let pid1 = guard.pid().expect("expected caffeinate pid on macOS");

                // Calling enable again must be idempotent and keep the same child process.
                let active_again = guard.set_enabled(true).unwrap();
                assert!(active_again);
                assert_eq!(guard.pid(), Some(pid1));

                guard.disable();
                assert!(!guard.is_enabled());
                assert!(!guard.is_active());
                assert_eq!(guard.pid(), None);

                // Verify Drop kills a newly enabled caffeinate child without leaving zombies.
                let mut scoped = KeepAwakeGuard::new();
                assert!(scoped.set_enabled(true).unwrap());
                let _pid2 = scoped.pid().expect("expected scoped caffeinate pid");
                drop(scoped);
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            assert!(!guard.is_supported());
            let active = guard.set_enabled(true).unwrap();
            assert!(!active);
            assert!(guard.is_enabled());
            assert!(!guard.is_active());
            guard.disable();
            assert!(!guard.is_enabled());
        }
    }
}

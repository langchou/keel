use crate::acp::registry::{detect_system_proxy, DetectedSystemProxy};
use crate::tray_notify::MacOsNotificationAuthStatus;
use serde::{Deserialize, Serialize};
#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
use std::path::Path;

const DEFAULT_MACOS_BUNDLE_ID: &str = "dev.keel.ade";
const MACOS_NOTIFICATIONS_PREFS_FALLBACK_URL: &str =
    "x-apple.systempreferences:com.apple.preference.notifications";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemPermissionItem {
    pub id: String,
    pub title: String,
    pub description: String,
    /// `"granted"` | `"not_granted"` | `"denied"` | `"not_determined"` | `"unknown"` | `"not_applicable"`
    pub status: String,
    /// `"recommended"` | `"optional"`
    pub level: String,
    pub requires_restart: bool,
    pub can_open_settings: bool,
    pub can_test_action: bool,
    pub detail: Option<String>,
}

/// Maps native macOS `UNAuthorizationStatus` into the user-facing permission status & detail copy.
pub fn map_macos_notification_permission(
    auth_status: MacOsNotificationAuthStatus,
) -> (String, Option<String>) {
    match auth_status {
        MacOsNotificationAuthStatus::Authorized => (
            "granted".to_string(),
            Some("已授权 macOS 原生通知，后台任务完成或等待你确认时会第一时间推送横幅。".to_string()),
        ),
        MacOsNotificationAuthStatus::Provisional => (
            "granted".to_string(),
            Some(
                "已获得静默通知授权；如需弹窗横幅，可在「系统设置 → 通知 → Keel」中调整提醒样式。"
                    .to_string(),
            ),
        ),
        MacOsNotificationAuthStatus::Denied => (
            "denied".to_string(),
            Some(
                "通知权限已被拒绝：点击「前往设置」在「系统设置 → 通知 → Keel」中开启允许通知。"
                    .to_string(),
            ),
        ),
        MacOsNotificationAuthStatus::NotDetermined => (
            "not_determined".to_string(),
            Some(
                "尚未向系统注册通知：点击「请求授权」或「测试通知」将弹出 macOS 原生授权提示，并将 Keel 注册到「系统设置 → 通知」。"
                    .to_string(),
            ),
        ),
        MacOsNotificationAuthStatus::Unbundled => (
            "unknown".to_string(),
            Some(
                "当前为开发模式未打包二进制（如 cargo run），macOS 仅对打包后的 Keel.app 注册「系统设置 → 通知」条目；测试通知将回退到 osascript。"
                    .to_string(),
            ),
        ),
        MacOsNotificationAuthStatus::Unknown => (
            "unknown".to_string(),
            Some("暂未读取到 macOS 通知授权状态，可点击「测试通知」或「前往设置」重试。".to_string()),
        ),
    }
}

/// Builds the primary (Keel-specific) and fallback System Settings URLs for macOS Notifications.
pub fn macos_notifications_settings_urls(bundle_id: Option<&str>) -> (String, &'static str) {
    let resolved_id = bundle_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_MACOS_BUNDLE_ID);
    (
        format!("{MACOS_NOTIFICATIONS_PREFS_FALLBACK_URL}?id={resolved_id}"),
        MACOS_NOTIFICATIONS_PREFS_FALLBACK_URL,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSetupSnapshot {
    pub platform: String,
    pub proxy: DetectedSystemProxy,
    pub permissions: Vec<SystemPermissionItem>,
    pub needs_attention_count: usize,
    pub checked_at: String,
}

#[cfg(target_os = "macos")]
mod macos_native {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    pub fn has_screen_recording() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    pub fn request_screen_recording() -> bool {
        unsafe { CGRequestScreenCaptureAccess() }
    }

    pub fn has_accessibility() -> bool {
        unsafe { AXIsProcessTrusted() }
    }
}

/// Probe macOS Full Disk Access without touching private APIs by attempting a read-only
/// directory listing on standard TCC-protected user Library folders.
#[cfg(target_os = "macos")]
fn probe_macos_full_disk_access() -> (&'static str, Option<String>) {
    let Some(home) = dirs::home_dir() else {
        return ("unknown", None);
    };

    // Only probe pure Full Disk Access (`kTCCServiceSystemPolicyAllFiles`) directories that
    // silently return EPERM without ever triggering interactive macOS TCC privacy prompts.
    let candidates = [
        home.join("Library/Safari"),
        home.join("Library/Messages"),
        home.join("Library/Mail"),
    ];

    let mut saw_denied = false;
    for path in &candidates {
        if !path.exists() {
            continue;
        }
        match std::fs::read_dir(path) {
            Ok(_) => {
                return ("granted", Some("已获得完全磁盘访问权限".to_string()));
            }
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                saw_denied = true;
            }
            Err(_) => {}
        }
    }

    if saw_denied {
        (
            "not_granted",
            Some("尚未开启：打开系统设置勾选 Keel 后，重启即可生效".to_string()),
        )
    } else {
        ("unknown", None)
    }
}

#[cfg(target_os = "macos")]
fn probe_platform_permissions() -> Vec<SystemPermissionItem> {
    let (fda_status, fda_detail) = probe_macos_full_disk_access();
    let notify_auth = crate::tray_notify::macos_get_notification_auth_status();
    let (notify_status, notify_detail) = map_macos_notification_permission(notify_auth);
    let screen_granted = macos_native::has_screen_recording();
    let ax_granted = macos_native::has_accessibility();

    vec![
        SystemPermissionItem {
            id: "full_disk_access".to_string(),
            title: "完全磁盘访问".to_string(),
            description: "让终端和 AI 工具顺畅读写桌面、文稿与项目目录，避免反复弹出系统权限框。"
                .to_string(),
            status: fda_status.to_string(),
            level: "recommended".to_string(),
            requires_restart: true,
            can_open_settings: true,
            can_test_action: false,
            detail: fda_detail,
        },
        SystemPermissionItem {
            id: "notifications".to_string(),
            title: "系统通知".to_string(),
            description: "后台任务完成或等待你确认操作时，通过系统横幅第一时间提醒。".to_string(),
            status: notify_status,
            level: "recommended".to_string(),
            requires_restart: false,
            can_open_settings: true,
            can_test_action: true,
            detail: notify_detail,
        },
        SystemPermissionItem {
            id: "screen_recording".to_string(),
            title: "屏幕录制".to_string(),
            description: "仅在使用远程看屏时需要，不开启不影响日常使用。"
                .to_string(),
            status: if screen_granted {
                "granted".to_string()
            } else {
                "not_granted".to_string()
            },
            level: "optional".to_string(),
            requires_restart: true,
            can_open_settings: true,
            can_test_action: false,
            detail: if screen_granted {
                Some("已授权屏幕录制".to_string())
            } else {
                Some("按需开启，授权后需重启 Keel".to_string())
            },
        },
        SystemPermissionItem {
            id: "accessibility".to_string(),
            title: "辅助功能".to_string(),
            description: "仅在允许其他设备远程操作本机键鼠时需要，日常使用可保持关闭。".to_string(),
            status: if ax_granted {
                "granted".to_string()
            } else {
                "not_granted".to_string()
            },
            level: "optional".to_string(),
            requires_restart: false,
            can_open_settings: true,
            can_test_action: false,
            detail: if ax_granted {
                Some("已授权辅助功能".to_string())
            } else {
                Some("按需开启，无需重启".to_string())
            },
        },
    ]
}

#[cfg(target_os = "windows")]
fn probe_platform_permissions() -> Vec<SystemPermissionItem> {
    let dev_mode_enabled = std::process::Command::new("reg")
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock",
            "/v",
            "AllowDevelopmentWithoutDevLicense",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.contains("0x1"))
        .unwrap_or(false);

    vec![
        SystemPermissionItem {
            id: "developer_mode".to_string(),
            title: "Windows 开发者模式".to_string(),
            description: "支持免管理员权限创建符号链接，让 Git 工作树与共享配置更顺畅。".to_string(),
            status: if dev_mode_enabled {
                "granted".to_string()
            } else {
                "not_granted".to_string()
            },
            level: "recommended".to_string(),
            requires_restart: false,
            can_open_settings: true,
            can_test_action: false,
            detail: if dev_mode_enabled {
                Some("已开启开发者模式".to_string())
            } else {
                Some("可在 Windows 系统设置 → 开发者选项中开启".to_string())
            },
        },
        SystemPermissionItem {
            id: "notifications".to_string(),
            title: "系统通知".to_string(),
            description: "后台任务完成或需要审批时发送 Windows 桌面通知。".to_string(),
            status: "unknown".to_string(),
            level: "recommended".to_string(),
            requires_restart: false,
            can_open_settings: true,
            can_test_action: true,
            detail: Some("点击「测试通知」验证系统横幅提醒".to_string()),
        },
    ]
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn probe_platform_permissions() -> Vec<SystemPermissionItem> {
    let has_bwrap = which::which("bwrap").is_ok() || Path::new("/usr/bin/bwrap").is_file();
    let has_notify = which::which("notify-send").is_ok();

    vec![
        SystemPermissionItem {
            id: "notifications".to_string(),
            title: "桌面通知 (notify-send)".to_string(),
            description: "后台任务完成或需要确认时发送系统桌面提醒。".to_string(),
            status: if has_notify {
                "granted".to_string()
            } else {
                "not_granted".to_string()
            },
            level: "recommended".to_string(),
            requires_restart: false,
            can_open_settings: false,
            can_test_action: has_notify,
            detail: if has_notify {
                Some("已检测到 notify-send".to_string())
            } else {
                Some("可安装 libnotify-bin 以启用系统通知".to_string())
            },
        },
        SystemPermissionItem {
            id: "sandbox_bwrap".to_string(),
            title: "本机沙箱 (Bubblewrap)".to_string(),
            description: "用于在隔离环境中限制 AI 子进程的目录写入范围（可选）。".to_string(),
            status: if has_bwrap {
                "granted".to_string()
            } else {
                "not_granted".to_string()
            },
            level: "optional".to_string(),
            requires_restart: false,
            can_open_settings: false,
            can_test_action: false,
            detail: if has_bwrap {
                Some("已检测到 bwrap".to_string())
            } else {
                Some("可选安装 bubblewrap 开启内核级写隔离".to_string())
            },
        },
    ]
}

/// Build the full OS permission + network proxy preflight snapshot.
pub fn build_system_setup_snapshot() -> SystemSetupSnapshot {
    let platform = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
    .to_string();

    let proxy = detect_system_proxy();
    let permissions = probe_platform_permissions();
    let needs_attention_count = count_permissions_needing_attention(&permissions);

    SystemSetupSnapshot {
        platform,
        proxy,
        permissions,
        needs_attention_count,
        checked_at: chrono::Utc::now().to_rfc3339(),
    }
}

fn count_permissions_needing_attention(permissions: &[SystemPermissionItem]) -> usize {
    permissions
        .iter()
        .filter(|p| {
            p.level == "recommended"
                && matches!(
                    p.status.as_str(),
                    "not_granted" | "denied" | "not_determined"
                )
        })
        .count()
}

#[tauri::command]
pub async fn system_setup_probe() -> Result<SystemSetupSnapshot, String> {
    tokio::task::spawn_blocking(build_system_setup_snapshot)
        .await
        .map_err(|e| format!("系统环境检测失败: {e}"))
}

fn open_permission_settings_blocking(id: &str) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        if id == "notifications" {
            let current = crate::tray_notify::macos_get_notification_auth_status();
            if current == MacOsNotificationAuthStatus::NotDetermined {
                // Trigger native UNUserNotificationCenter authorization FIRST so macOS pops
                // the Allow prompt and registers `Keel` under System Settings -> Notifications.
                let (after, _err) = crate::tray_notify::macos_request_notification_authorization();
                if after.is_granted() || after == MacOsNotificationAuthStatus::Denied {
                    return Ok(true);
                }
            }

            let bundle_id = crate::tray_notify::macos_bundle_identifier();
            let (primary_url, fallback_url) =
                macos_notifications_settings_urls(bundle_id.as_deref());
            match std::process::Command::new("open").arg(&primary_url).status() {
                Ok(status) if status.success() => return Ok(true),
                _ => {
                    let fallback = std::process::Command::new("open")
                        .arg(fallback_url)
                        .status()
                        .map_err(|e| format!("无法打开系统设置: {e}"))?;
                    return Ok(fallback.success());
                }
            }
        }

        if id == "screen_recording" {
            // Register Keel in macOS Screen Recording list before opening System Settings.
            let _ = macos_native::request_screen_recording();
        }
        let target_url = match id {
            "full_disk_access" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
            }
            "files_and_folders" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders"
            }
            "screen_recording" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            "accessibility" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            _ => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        };
        let status = std::process::Command::new("open")
            .arg(target_url)
            .status()
            .map_err(|e| format!("无法打开系统设置: {e}"))?;
        return Ok(status.success());
    }

    #[cfg(target_os = "windows")]
    {
        let uri = match id {
            "notifications" => "ms-settings:notifications",
            "developer_mode" => "ms-settings:developers",
            _ => "ms-settings:privacy",
        };
        let status = std::process::Command::new("cmd")
            .args(["/C", "start", "", uri])
            .status()
            .map_err(|e| format!("无法打开 Windows 设置: {e}"))?;
        return Ok(status.success());
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let _ = id;
        Ok(false)
    }
}

#[tauri::command]
pub async fn system_open_permission_settings(permission_id: String) -> Result<bool, String> {
    let id = permission_id.trim().to_lowercase();
    tokio::task::spawn_blocking(move || open_permission_settings_blocking(&id))
        .await
        .map_err(|e| format!("打开系统设置失败: {e}"))?
}

#[tauri::command]
pub fn system_relaunch_app(app: tauri::AppHandle) -> Result<(), String> {
    crate::host_shell::window_lifecycle::mark_explicit_quit();
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_system_setup_snapshot_is_valid() {
        let snap = build_system_setup_snapshot();
        assert!(!snap.platform.is_empty());
        assert!(!snap.permissions.is_empty());
        assert!(!snap.checked_at.is_empty());
        let json = serde_json::to_value(&snap).expect("serialize snapshot");
        assert!(json.get("platform").is_some());
        assert!(json.get("proxy").is_some());
        assert!(json.get("permissions").is_some());
        assert!(json.get("needsAttentionCount").is_some());

        #[cfg(target_os = "macos")]
        {
            // Under `cargo test` (unbundled binary), notifications probe must NEVER crash
            // and must honestly report `unknown` with packaged Keel.app explanation.
            let notify = snap
                .permissions
                .iter()
                .find(|p| p.id == "notifications")
                .expect("notifications permission item");
            assert_eq!(notify.status, "unknown");
            let detail = notify.detail.as_deref().unwrap_or("");
            assert!(
                detail.contains("Keel.app"),
                "expected honest unbundled detail mentioning Keel.app, got: {detail}"
            );
        }
    }

    #[test]
    fn test_map_macos_notification_permission_all_states() {
        let (s_auth, d_auth) =
            map_macos_notification_permission(MacOsNotificationAuthStatus::Authorized);
        assert_eq!(s_auth, "granted");
        assert!(d_auth.is_some());

        let (s_prov, d_prov) =
            map_macos_notification_permission(MacOsNotificationAuthStatus::Provisional);
        assert_eq!(s_prov, "granted");
        assert!(d_prov.is_some());

        let (s_denied, d_denied) =
            map_macos_notification_permission(MacOsNotificationAuthStatus::Denied);
        assert_eq!(s_denied, "denied");
        assert!(d_denied.as_deref().unwrap_or("").contains("系统设置"));

        let (s_nd, d_nd) =
            map_macos_notification_permission(MacOsNotificationAuthStatus::NotDetermined);
        assert_eq!(s_nd, "not_determined");
        assert!(d_nd.as_deref().unwrap_or("").contains("系统设置"));

        let (s_unbundled, d_unbundled) =
            map_macos_notification_permission(MacOsNotificationAuthStatus::Unbundled);
        assert_eq!(s_unbundled, "unknown");
        assert!(d_unbundled.as_deref().unwrap_or("").contains("Keel.app"));

        let (s_unknown, d_unknown) =
            map_macos_notification_permission(MacOsNotificationAuthStatus::Unknown);
        assert_eq!(s_unknown, "unknown");
        assert!(d_unknown.is_some());
    }

    #[test]
    fn test_macos_notifications_settings_urls() {
        let (primary_default, fallback) = macos_notifications_settings_urls(None);
        assert_eq!(
            primary_default,
            "x-apple.systempreferences:com.apple.preference.notifications?id=dev.keel.ade"
        );
        assert_eq!(
            fallback,
            "x-apple.systempreferences:com.apple.preference.notifications"
        );

        let (primary_blank, _) = macos_notifications_settings_urls(Some("   "));
        assert_eq!(
            primary_blank,
            "x-apple.systempreferences:com.apple.preference.notifications?id=dev.keel.ade"
        );

        let (primary_custom, _) = macos_notifications_settings_urls(Some("dev.keel.ade.beta"));
        assert_eq!(
            primary_custom,
            "x-apple.systempreferences:com.apple.preference.notifications?id=dev.keel.ade.beta"
        );
    }

    #[test]
    fn test_needs_attention_counts_denied_and_not_determined() {
        let mk = |id: &str, level: &str, status: &str| SystemPermissionItem {
            id: id.to_string(),
            title: id.to_string(),
            description: String::new(),
            status: status.to_string(),
            level: level.to_string(),
            requires_restart: false,
            can_open_settings: true,
            can_test_action: false,
            detail: None,
        };

        let items = vec![
            mk("a", "recommended", "granted"),
            mk("b", "recommended", "not_granted"),
            mk("c", "recommended", "denied"),
            mk("d", "recommended", "not_determined"),
            mk("e", "recommended", "unknown"),
            mk("f", "optional", "denied"),
        ];
        assert_eq!(count_permissions_needing_attention(&items), 3);
    }
}

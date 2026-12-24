use crate::diagnostics;
#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
use crate::store::migration;
use crate::traits::StoreApi;
#[cfg(feature = "desktop-gui")]
use crate::types::{
    RuntimeDiagnostics, SelfDebugInstanceInfo, SelfDebugLaunchResult, SelfDebugLogLine,
};
use crate::types::{SelfCheckResult, SelfCheckStepResult};
#[cfg(feature = "desktop-gui")]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;
#[cfg(feature = "desktop-gui")]
use tauri::State;

const SELF_DEBUG_SCRIPT_REL: &str = "scripts/keel-self-debug.mjs";
const MAX_SELF_CHECK_OUTPUT_CHARS: usize = 12_000;

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn get_runtime_diagnostics(
    state: State<'_, AppState>,
) -> Result<RuntimeDiagnostics, String> {
    let kernel = state.embedded_kernel()?;
    kernel
        .runtime_diagnostics(500)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn clear_runtime_logs(state: State<'_, AppState>) -> Result<(), String> {
    state.logs.clear();
    Ok(())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn toggle_devtools(window: tauri::WebviewWindow) -> Result<bool, String> {
    if window.is_devtools_open() {
        window.close_devtools();
        tracing::info!("Closed WebView DevTools");
        Ok(false)
    } else {
        window.open_devtools();
        tracing::info!("Opened WebView DevTools");
        Ok(true)
    }
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn read_clipboard_text() -> Result<String, String> {
    tokio::task::spawn_blocking(read_os_clipboard_text)
        .await
        .map_err(|e| format!("clipboard task failed: {e}"))?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn write_clipboard_text(text: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || write_os_clipboard_text(&text))
        .await
        .map_err(|e| format!("clipboard task failed: {e}"))?
}

#[cfg(feature = "desktop-gui")]
fn read_os_clipboard_text() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/bin/pbpaste")
            .env("LANG", "en_US.UTF-8")
            .env("LC_CTYPE", "UTF-8")
            .output()
            .map_err(|e| format!("failed to run pbpaste: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "pbpaste exited with {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $v = Get-Clipboard -Raw; if ($null -ne $v) { [Console]::Out.Write($v) }",
            ])
            .output()
            .map_err(|e| format!("failed to read Windows clipboard: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "Get-Clipboard failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let candidates: &[(&str, &[&str])] = &[
            ("wl-paste", &["--no-newline"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
        ];
        for (bin, args) in candidates {
            if let Ok(path) = which::which(bin) {
                let out = Command::new(path)
                    .args(*args)
                    .output()
                    .map_err(|e| format!("failed to run {bin}: {e}"))?;
                if out.status.success() {
                    return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
                }
            }
        }
        Err("未找到系统剪贴板读取工具（wl-paste / xclip / xsel）".to_string())
    }
}

#[cfg(feature = "desktop-gui")]
fn write_os_clipboard_text(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut child = Command::new("/usr/bin/pbcopy")
            .env("LANG", "en_US.UTF-8")
            .env("LC_CTYPE", "UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn pbcopy: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("failed to write to pbcopy: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("failed to wait on pbcopy: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "pbcopy exited with {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn Set-Clipboard: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("failed to write to Set-Clipboard: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("failed to wait on Set-Clipboard: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "Set-Clipboard failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        return Ok(());
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let candidates: &[(&str, &[&str])] = &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ];
        for (bin, args) in candidates {
            if let Ok(path) = which::which(bin) {
                let mut child = Command::new(path)
                    .args(*args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("failed to spawn {bin}: {e}"))?;
                if let Some(mut stdin) = child.stdin.take() {
                    stdin
                        .write_all(text.as_bytes())
                        .map_err(|e| format!("failed to write to {bin}: {e}"))?;
                }
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("failed to wait on {bin}: {e}"))?;
                if out.status.success() {
                    return Ok(());
                }
            }
        }
        Err("未找到系统剪贴板写入工具（wl-copy / xclip / xsel）".to_string())
    }
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn launch_self_debug_instance(
    state: State<'_, AppState>,
    repo_path: Option<String>,
    web_only: Option<bool>,
) -> Result<SelfDebugLaunchResult, String> {
    let repo_root = locate_keel_repo_root_for_host(&state, repo_path.as_deref())
        .await
        .ok_or_else(|| {
            format!(
                "未找到 {SELF_DEBUG_SCRIPT_REL}。请在 Keel 源码仓库目录中运行，或在侧边栏添加 Keel 仓库路径。"
            )
        })?;

    let script_path = repo_root.join(SELF_DEBUG_SCRIPT_REL);
    let node_bin = resolve_node_binary();
    let is_web_only = web_only.unwrap_or(false);
    let augmented_path = build_augmented_path();

    let instance = state
        .self_debug
        .launch(&node_bin, &script_path, &repo_root, is_web_only, augmented_path)
        .map_err(|e| e.to_string())?;

    tracing::info!(
        "Launched isolated Keel self-debug instance (id={}, pid={}, mode={}, root={})",
        instance.id,
        instance.pid,
        instance.mode,
        repo_root.display()
    );

    let mode_label = if is_web_only {
        "Web 实时预览"
    } else {
        "隔离桌面沙箱"
    };

    Ok(SelfDebugLaunchResult {
        instance_id: Some(instance.id),
        pid: Some(instance.pid),
        mode: instance.mode,
        message: format!("已启动{mode_label} (PID {})，实时日志已接管", instance.pid),
    })
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn list_self_debug_instances(
    state: State<'_, AppState>,
) -> Result<Vec<SelfDebugInstanceInfo>, String> {
    Ok(state.self_debug.list_instances())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub fn get_self_debug_logs(
    state: State<'_, AppState>,
    instance_id: String,
    limit: Option<usize>,
) -> Result<Vec<SelfDebugLogLine>, String> {
    Ok(state.self_debug.get_logs(&instance_id, limit))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn stop_self_debug_instance(
    state: State<'_, AppState>,
    instance_id: String,
) -> Result<SelfDebugInstanceInfo, String> {
    let mgr = state.self_debug.clone();
    tokio::task::spawn_blocking(move || mgr.stop_instance(&instance_id))
        .await
        .map_err(|e| format!("stop self-debug worker failed: {e}"))?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn run_self_check(
    state: State<'_, AppState>,
    repo_path: Option<String>,
    scope: Option<String>,
) -> Result<SelfCheckResult, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_store_workspace::run_self_check_cmd(
        kernel,
        repo_path,
        scope,
    )
    .await
    .map_err(|e| e.to_string())
}

pub(crate) fn execute_self_check(
    repo_root: &Path,
    scope: &str,
    augmented_path: Option<&str>,
) -> SelfCheckResult {
    let overall_start = Instant::now();
    let mut steps = Vec::new();

    if scope == "frontend" || scope == "all" {
        let pnpm_bin = resolve_binary("pnpm", &["/opt/homebrew/bin/pnpm", "/usr/local/bin/pnpm"]);
        steps.push(run_check_step(
            "TypeScript 类型检查",
            "pnpm typecheck",
            &pnpm_bin,
            &["typecheck"],
            repo_root,
            augmented_path,
            None,
        ));
    }

    if scope == "rust" || scope == "all" {
        let home_cargo = dirs::home_dir()
            .map(|h| h.join(".cargo/bin/cargo").display().to_string())
            .unwrap_or_default();
        let cargo_bin = resolve_binary(
            "cargo",
            &[home_cargo.as_str(), "/opt/homebrew/bin/cargo", "/usr/local/bin/cargo"],
        );
        // Use isolated self-debug target dir so self-check never contends with host cargo lock.
        let target_dir = repo_root.join("src-tauri").join("target-self-debug");
        steps.push(run_check_step(
            "Rust 内核编译检查",
            "cargo check --manifest-path src-tauri/Cargo.toml --lib --bins",
            &cargo_bin,
            &[
                "check",
                "--manifest-path",
                "src-tauri/Cargo.toml",
                "--lib",
                "--bins",
            ],
            repo_root,
            augmented_path,
            Some(("CARGO_TARGET_DIR", target_dir.display().to_string())),
        ));
    }

    let ok = steps.iter().all(|s| s.ok);
    SelfCheckResult {
        ok,
        scope: scope.to_string(),
        duration_ms: overall_start.elapsed().as_millis() as u64,
        finished_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        steps,
    }
}

fn run_check_step(
    name: &str,
    display_cmd: &str,
    program: &Path,
    args: &[&str],
    cwd: &Path,
    augmented_path: Option<&str>,
    extra_env: Option<(&str, String)>,
) -> SelfCheckStepResult {
    let start = Instant::now();
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(p) = augmented_path {
        cmd.env("PATH", p);
    }
    if let Some((k, v)) = extra_env {
        cmd.env(k, v);
    }

    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut combined = String::new();
            if !stdout.trim().is_empty() {
                combined.push_str(stdout.trim());
            }
            if !stderr.trim().is_empty() {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(stderr.trim());
            }
            let cleaned = diagnostics::strip_ansi(&combined);
            let trimmed = tail_chars(&cleaned, MAX_SELF_CHECK_OUTPUT_CHARS);

            SelfCheckStepResult {
                name: name.to_string(),
                command: display_cmd.to_string(),
                ok: out.status.success(),
                exit_code: out.status.code(),
                duration_ms: start.elapsed().as_millis() as u64,
                output: trimmed,
            }
        }
        Err(err) => SelfCheckStepResult {
            name: name.to_string(),
            command: display_cmd.to_string(),
            ok: false,
            exit_code: None,
            duration_ms: start.elapsed().as_millis() as u64,
            output: format!("无法执行命令 ({}): {err}", program.display()),
        },
    }
}

fn tail_chars(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    let skip = count.saturating_sub(max_chars);
    let tail: String = input.chars().skip(skip).collect();
    format!("…(已截断前部输出)\n{tail}")
}

fn find_repo_root_from(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    for _ in 0..8 {
        let dir = cur?;
        if dir.join(SELF_DEBUG_SCRIPT_REL).is_file() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

pub(crate) fn locate_keel_repo_root_in_store(
    store: &crate::store::Store,
    explicit_repo_path: Option<&str>,
) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    // 1. Explicit repo_path parameter
    if let Some(raw) = explicit_repo_path {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let expanded = migration::expand_tilde(trimmed, &home);
            if let Some(found) = find_repo_root_from(&expanded) {
                return Some(found);
            }
        }
    }

    // 2. Registered workspaces in Keel store
    if let Ok(repos) = store.list_repos() {
        for repo in repos {
            let expanded = migration::expand_tilde(&repo.path, &home);
            if let Some(found) = find_repo_root_from(&expanded) {
                return Some(found);
            }
        }
    }

    // 3. Current working directory (e.g. repo root or src-tauri/)
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = find_repo_root_from(&cwd) {
            return Some(found);
        }
    }

    // 4. Current executable ancestors (e.g. src-tauri/target/debug/keel)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            if let Some(found) = find_repo_root_from(parent) {
                return Some(found);
            }
        }
    }

    // 5. Compile-time Cargo manifest parent (local dev checkout)
    if let Some(manifest_parent) = Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
        if let Some(found) = find_repo_root_from(manifest_parent) {
            return Some(found);
        }
    }

    None
}

#[cfg(feature = "desktop-gui")]
async fn locate_keel_repo_root_for_host(
    state: &AppState,
    explicit_repo_path: Option<&str>,
) -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    // 1. Explicit repo_path parameter
    if let Some(raw) = explicit_repo_path {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let expanded = migration::expand_tilde(trimmed, &home);
            if let Some(found) = find_repo_root_from(&expanded) {
                return Some(found);
            }
        }
    }

    // 2. Registered workspaces queried through the ControlPlaneRpc boundary (never direct Store)
    if let Ok(val) = state
        .dispatch_host_rpc("list_repos", serde_json::Value::Object(serde_json::Map::new()))
        .await
    {
        if let Some(arr) = val.as_array() {
            for repo in arr {
                if let Some(p) = repo.get("path").and_then(serde_json::Value::as_str) {
                    let expanded = migration::expand_tilde(p, &home);
                    if let Some(found) = find_repo_root_from(&expanded) {
                        return Some(found);
                    }
                }
            }
        }
    }

    // 3. Current working directory (e.g. repo root or src-tauri/)
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = find_repo_root_from(&cwd) {
            return Some(found);
        }
    }

    // 4. Current executable ancestors (e.g. src-tauri/target/debug/keel)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            if let Some(found) = find_repo_root_from(parent) {
                return Some(found);
            }
        }
    }

    // 5. Compile-time Cargo manifest parent (local dev checkout)
    if let Some(manifest_parent) = Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
        if let Some(found) = find_repo_root_from(manifest_parent) {
            return Some(found);
        }
    }

    None
}

fn resolve_binary(name: &str, fallbacks: &[&str]) -> PathBuf {
    if let Ok(path) = which::which(name) {
        return path;
    }
    #[cfg(unix)]
    {
        for candidate in fallbacks {
            if !candidate.is_empty() {
                let p = PathBuf::from(candidate);
                if p.is_file() {
                    return p;
                }
            }
        }
    }
    let _ = fallbacks;
    PathBuf::from(name)
}

#[cfg(feature = "desktop-gui")]
fn resolve_node_binary() -> PathBuf {
    resolve_binary("node", &["/opt/homebrew/bin/node", "/usr/local/bin/node"])
}

pub(crate) fn build_augmented_path() -> Option<String> {
    #[cfg(unix)]
    {
        let current = std::env::var("PATH").unwrap_or_default();
        let mut parts: Vec<String> = current
            .split(':')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();

        let home_cargo = dirs::home_dir()
            .map(|h| h.join(".cargo/bin").display().to_string())
            .unwrap_or_default();

        for extra in ["/opt/homebrew/bin", "/usr/local/bin", home_cargo.as_str()] {
            if !extra.is_empty() && !parts.iter().any(|p| p == extra) && Path::new(extra).is_dir() {
                parts.push(extra.to_string());
            }
        }

        Some(parts.join(":"))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

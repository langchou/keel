use crate::acp::agy_env;
use crate::acp::engine_catalog::{catalog_entry, ENGINE_CATALOG};
use crate::types::{AcpEngineOverride, AppSettings, CustomAcpAgent, EngineId, EngineInfo};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;
#[cfg(not(test))]
use std::time::Instant;
use tokio::process::Command;
use tokio::task::JoinSet;

/// Cache TTL for OS-level proxy detection (`scutil --proxy` / Windows Registry) to avoid
/// repeatedly spawning OS probe commands on warm ACP daemon fast-paths.
pub const OS_PROXY_CACHE_TTL: Duration = Duration::from_secs(60);

/// Snapshot of system or shell proxy detected for child CLI / AI engine processes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedSystemProxy {
    pub enabled: bool,
    pub http_proxy: Option<String>,
    pub https_proxy: Option<String>,
    pub socks_proxy: Option<String>,
    pub no_proxy: Vec<String>,
    /// `"env"` | `"system"` | `"shell"` | `"none"`
    pub source: String,
}

const INHERITED_SHELL_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "DEEPSEEK_API_KEY",
    "DASHSCOPE_API_KEY",
    "MOONSHOT_API_KEY",
    "OPENROUTER_API_KEY",
    "CURSOR_API_KEY",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "SSL_CERT_FILE",
    "NODE_EXTRA_CA_CERTS",
    "PATH",
];

fn normalize_proxy_url(raw: &str, default_scheme: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        Some(trimmed.to_string())
    } else {
        Some(format!("{default_scheme}://{trimmed}"))
    }
}

/// Parse macOS `scutil --proxy` output into a structured `DetectedSystemProxy`.
pub fn parse_scutil_proxy_output(raw: &str) -> DetectedSystemProxy {
    let mut http_enable = false;
    let mut http_host: Option<String> = None;
    let mut http_port: Option<String> = None;

    let mut https_enable = false;
    let mut https_host: Option<String> = None;
    let mut https_port: Option<String> = None;

    let mut socks_enable = false;
    let mut socks_host: Option<String> = None;
    let mut socks_port: Option<String> = None;

    let mut exceptions: Vec<String> = Vec::new();
    let mut in_exceptions = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("ExceptionsList") && trimmed.contains('<') {
            in_exceptions = true;
            continue;
        }
        if in_exceptions {
            if trimmed == "}" {
                in_exceptions = false;
                continue;
            }
            if let Some((_, val)) = trimmed.split_once(':') {
                let entry = val.trim();
                if !entry.is_empty() && entry != "<local>" {
                    exceptions.push(entry.to_string());
                }
            }
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "HTTPEnable" => http_enable = val == "1",
            "HTTPProxy" if !val.is_empty() => http_host = Some(val.to_string()),
            "HTTPPort" if !val.is_empty() && val != "0" => http_port = Some(val.to_string()),
            "HTTPSEnable" => https_enable = val == "1",
            "HTTPSProxy" if !val.is_empty() => https_host = Some(val.to_string()),
            "HTTPSPort" if !val.is_empty() && val != "0" => https_port = Some(val.to_string()),
            "SOCKSEnable" => socks_enable = val == "1",
            "SOCKSProxy" if !val.is_empty() => socks_host = Some(val.to_string()),
            "SOCKSPort" if !val.is_empty() && val != "0" => socks_port = Some(val.to_string()),
            _ => {}
        }
    }

    let http_proxy = if http_enable {
        match (http_host.as_deref(), http_port.as_deref()) {
            (Some(h), Some(p)) => normalize_proxy_url(&format!("{h}:{p}"), "http"),
            (Some(h), None) => normalize_proxy_url(h, "http"),
            _ => None,
        }
    } else {
        None
    };

    let https_proxy = if https_enable {
        match (https_host.as_deref(), https_port.as_deref()) {
            (Some(h), Some(p)) => normalize_proxy_url(&format!("{h}:{p}"), "http"),
            (Some(h), None) => normalize_proxy_url(h, "http"),
            _ => None,
        }
    } else {
        None
    };

    let socks_proxy = if socks_enable {
        match (socks_host.as_deref(), socks_port.as_deref()) {
            (Some(h), Some(p)) => normalize_proxy_url(&format!("{h}:{p}"), "socks5"),
            (Some(h), None) => normalize_proxy_url(h, "socks5"),
            _ => None,
        }
    } else {
        None
    };

    let enabled = http_proxy.is_some() || https_proxy.is_some() || socks_proxy.is_some();
    DetectedSystemProxy {
        enabled,
        http_proxy,
        https_proxy,
        socks_proxy,
        no_proxy: exceptions,
        source: if enabled {
            "system".to_string()
        } else {
            "none".to_string()
        },
    }
}

/// Parse NUL-separated `env -0` output into a filtered key-value map.
pub fn parse_null_separated_env(bytes: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for entry in bytes.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Ok(s) = std::str::from_utf8(entry) else {
            continue;
        };
        let Some((k, v)) = s.split_once('=') else {
            continue;
        };
        if INHERITED_SHELL_ENV_KEYS.contains(&k) && !v.trim().is_empty() {
            map.insert(k.to_string(), v.to_string());
        }
    }
    map
}

#[cfg(all(unix, not(test)))]
fn load_login_shell_env_once() -> &'static HashMap<String, String> {
    static SHELL_ENV: OnceLock<HashMap<String, String>> = OnceLock::new();
    SHELL_ENV.get_or_init(|| {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/zsh".to_string());
        // Spawn user login shell with a strict wall-clock cap so slow rc files never block startup.
        let mut child = match std::process::Command::new(&shell)
            .args(["-l", "-c", "env -0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return HashMap::new(),
        };

        let deadline = Instant::now() + Duration::from_millis(1600);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    return child
                        .wait_with_output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| parse_null_separated_env(&o.stdout))
                        .unwrap_or_default();
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return HashMap::new();
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return HashMap::new(),
            }
        }
    })
}

#[cfg(any(not(unix), test))]
fn load_login_shell_env_once() -> &'static HashMap<String, String> {
    static EMPTY: OnceLock<HashMap<String, String>> = OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}

#[cfg(all(target_os = "macos", not(test)))]
fn probe_os_system_proxy_live() -> DetectedSystemProxy {
    static CACHE: OnceLock<Mutex<Option<(Instant, DetectedSystemProxy)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, ref snap)) = *guard {
            if at.elapsed() < OS_PROXY_CACHE_TTL {
                return snap.clone();
            }
        }
    }

    let fresh = std::process::Command::new("scutil")
        .arg("--proxy")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| parse_scutil_proxy_output(&s))
        .unwrap_or_else(|| DetectedSystemProxy {
            source: "none".to_string(),
            ..Default::default()
        });

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), fresh.clone()));
    }
    fresh
}

#[cfg(all(target_os = "windows", not(test)))]
fn probe_os_system_proxy_live() -> DetectedSystemProxy {
    static CACHE: OnceLock<Mutex<Option<(Instant, DetectedSystemProxy)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, ref snap)) = *guard {
            if at.elapsed() < OS_PROXY_CACHE_TTL {
                return snap.clone();
            }
        }
    }

    let out = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            "/v",
            "ProxyEnable",
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();
    let enabled = out.contains("0x1");
    let fresh = if enabled {
        let srv = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                "/v",
                "ProxyServer",
            ])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| {
                s.lines()
                    .find(|l| l.contains("ProxyServer"))
                    .and_then(|l| l.split_whitespace().last())
                    .map(str::to_string)
            });
        let http = srv.as_deref().and_then(|s| normalize_proxy_url(s, "http"));
        DetectedSystemProxy {
            enabled: http.is_some(),
            http_proxy: http.clone(),
            https_proxy: http,
            socks_proxy: None,
            no_proxy: Vec::new(),
            source: "system".to_string(),
        }
    } else {
        DetectedSystemProxy {
            source: "none".to_string(),
            ..Default::default()
        }
    };

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), fresh.clone()));
    }
    fresh
}

#[cfg(any(all(not(target_os = "macos"), not(target_os = "windows")), test))]
fn probe_os_system_proxy_live() -> DetectedSystemProxy {
    DetectedSystemProxy {
        source: "none".to_string(),
        ..Default::default()
    }
}

fn read_env_ci(map: Option<&HashMap<String, String>>, upper: &str, lower: &str) -> Option<String> {
    if let Some(m) = map {
        m.get(upper)
            .or_else(|| m.get(lower))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        std::env::var(upper)
            .ok()
            .or_else(|| std::env::var(lower).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

/// Pre-warms the login-shell environment snapshot and OS system proxy cache off the UI/prompt
/// hot path so the first ACP session launch avoids the up-to-1.6s shell probe penalty.
pub fn prewarm_shell_env() {
    let _ = load_login_shell_env_once();
    let _ = probe_os_system_proxy_live();
}

/// Detect effective proxy configuration from process env -> OS system proxy -> login shell env.
pub fn detect_system_proxy() -> DetectedSystemProxy {
    let env_http = read_env_ci(None, "HTTP_PROXY", "http_proxy");
    let env_https = read_env_ci(None, "HTTPS_PROXY", "https_proxy");
    let env_socks = read_env_ci(None, "ALL_PROXY", "all_proxy");
    if env_http.is_some() || env_https.is_some() || env_socks.is_some() {
        let no_proxy = read_env_ci(None, "NO_PROXY", "no_proxy")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        return DetectedSystemProxy {
            enabled: true,
            http_proxy: env_http,
            https_proxy: env_https,
            socks_proxy: env_socks,
            no_proxy,
            source: "env".to_string(),
        };
    }

    let os_proxy = probe_os_system_proxy_live();
    if os_proxy.enabled {
        return os_proxy;
    }

    let shell_env = load_login_shell_env_once();
    let sh_http = read_env_ci(Some(shell_env), "HTTP_PROXY", "http_proxy");
    let sh_https = read_env_ci(Some(shell_env), "HTTPS_PROXY", "https_proxy");
    let sh_socks = read_env_ci(Some(shell_env), "ALL_PROXY", "all_proxy");
    if sh_http.is_some() || sh_https.is_some() || sh_socks.is_some() {
        let no_proxy = read_env_ci(Some(shell_env), "NO_PROXY", "no_proxy")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        return DetectedSystemProxy {
            enabled: true,
            http_proxy: sh_http,
            https_proxy: sh_https,
            socks_proxy: sh_socks,
            no_proxy,
            source: "shell".to_string(),
        };
    }

    DetectedSystemProxy {
        source: "none".to_string(),
        ..Default::default()
    }
}

/// Build effective environment overrides for any spawned ACP/AI CLI child process:
/// 1. Login-shell developer variables (API keys, custom base URLs, CA certs, shell proxy)
/// 2. Live OS system proxy (`scutil --proxy` on macOS, Internet Settings on Windows)
/// 3. Guaranteed loopback bypass in `NO_PROXY` so Keel's local MCP Hub never hits an external proxy
/// 4. Explicit per-engine user `overrides` take highest priority.
pub fn merge_acp_env(overrides: &HashMap<String, String>) -> HashMap<String, String> {
    let mut merged: HashMap<String, String> = HashMap::new();

    // Layer 1: Login shell env (only keys absent from current process env)
    for (k, v) in load_login_shell_env_once() {
        if k == "PATH" {
            continue;
        }
        if std::env::var_os(k).is_none() && !v.trim().is_empty() {
            merged.insert(k.clone(), v.clone());
        }
    }

    // Layer 2: Live OS system proxy (takes precedence over stale shell proxy, yields to process env & user overrides)
    let proxy = detect_system_proxy();
    if proxy.enabled {
        if let Some(ref http) = proxy.http_proxy {
            merged.insert("HTTP_PROXY".to_string(), http.clone());
            merged.insert("http_proxy".to_string(), http.clone());
        }
        if let Some(ref https) = proxy.https_proxy {
            merged.insert("HTTPS_PROXY".to_string(), https.clone());
            merged.insert("https_proxy".to_string(), https.clone());
        } else if let Some(ref http) = proxy.http_proxy {
            merged.insert("HTTPS_PROXY".to_string(), http.clone());
            merged.insert("https_proxy".to_string(), http.clone());
        }
        if let Some(ref socks) = proxy.socks_proxy {
            merged.insert("ALL_PROXY".to_string(), socks.clone());
            merged.insert("all_proxy".to_string(), socks.clone());
        }

        // Always keep localhost / 127.0.0.1 / ::1 out of proxy so local MCP Hub & IPC stay direct
        let mut no_proxy_entries: Vec<String> = vec![
            "127.0.0.1".to_string(),
            "localhost".to_string(),
            "::1".to_string(),
        ];
        for item in &proxy.no_proxy {
            if !no_proxy_entries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(item))
            {
                no_proxy_entries.push(item.clone());
            }
        }
        let no_proxy_val = no_proxy_entries.join(",");
        merged.insert("NO_PROXY".to_string(), no_proxy_val.clone());
        merged.insert("no_proxy".to_string(), no_proxy_val);
    }

    // Layer 3: Explicit user per-engine overrides always win
    for (k, v) in overrides {
        let key = k.trim();
        if !key.is_empty() {
            merged.insert(key.to_string(), v.clone());
        }
    }

    merged
}

/// Resolved launch specification for an ACP engine.
#[derive(Debug, Clone)]
pub struct ResolvedEngine {
    pub info: EngineInfo,
    pub spawn_binary: Option<String>,
    pub spawn_args: Vec<String>,
    pub spawn_env: HashMap<String, String>,
}

pub fn expand_tilde(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if trimmed == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            return meta.permissions().mode() & 0o111 != 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Build an augmented PATH string so GUI-launched Tauri desktop apps inherit standard
/// user/Homebrew/Cargo/npm/bun binary directories even when macOS LaunchServices strips PATH.
pub fn augmented_path_env() -> String {
    let sep = if cfg!(windows) { ";" } else { ":" };
    let current = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<String> = current
        .split(sep)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .collect();

    if let Some(shell_path) = load_login_shell_env_once().get("PATH") {
        for seg in shell_path.split(sep) {
            let trimmed = seg.trim();
            if !trimmed.is_empty() && !parts.iter().any(|p| p == trimmed) {
                parts.push(trimmed.to_string());
            }
        }
    }

    let extra_dirs = [
        "~/.local/bin",
        "~/.opencode/bin",
        "~/.amp/bin",
        "~/.cargo/bin",
        "~/.npm-global/bin",
        "~/.volta/bin",
        "~/.bun/bin",
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
    ];
    for dir in extra_dirs {
        let expanded = expand_tilde(dir);
        if expanded.is_dir() {
            let s = expanded.to_string_lossy().to_string();
            if !parts.iter().any(|p| p == &s) {
                parts.push(s);
            }
        }
    }
    parts.join(sep)
}

pub fn locate_command_path(command: &str) -> Option<String> {
    locate_binary(command, &[])
}

fn locate_binary(command: &str, extra_paths: &[&str]) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    // If an explicit path (absolute, relative, or tilde-prefixed) was given, check it directly.
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.starts_with('~') {
        let expanded = expand_tilde(trimmed);
        if is_executable_file(&expanded) {
            return Some(expanded.to_string_lossy().to_string());
        }
        return None;
    }

    // Check known local installation locations first so GUI-launched Tauri apps find them.
    for candidate in extra_paths {
        let expanded = expand_tilde(candidate);
        let matches_cmd = expanded
            .file_name()
            .and_then(|n| n.to_str())
            .map(|name| name.trim_end_matches(".exe").eq_ignore_ascii_case(trimmed))
            .unwrap_or(false);
        if matches_cmd && is_executable_file(&expanded) {
            return Some(expanded.to_string_lossy().to_string());
        }
    }

    // Also probe standard user/homebrew directories for any command name (including custom ACP binaries).
    for dir in [
        "~/.local/bin",
        "~/.opencode/bin",
        "~/.amp/bin",
        "~/.cargo/bin",
        "~/.npm-global/bin",
        "~/.volta/bin",
        "~/.bun/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
    ] {
        let cand = expand_tilde(dir).join(trimmed);
        if is_executable_file(&cand) {
            return Some(cand.to_string_lossy().to_string());
        }
    }

    if let Ok(found) = which::which(trimmed) {
        return Some(found.to_string_lossy().to_string());
    }

    None
}

fn find_override<'a>(
    settings: &'a AppSettings,
    engine_id: EngineId,
) -> Option<&'a AcpEngineOverride> {
    let upper = engine_id.as_str();
    let lower = upper.to_lowercase();
    settings
        .acp_overrides
        .get(upper)
        .or_else(|| settings.acp_overrides.get(&lower))
        .or_else(|| {
            settings
                .acp_overrides
                .values()
                .find(|ov| ov.engine_id == engine_id)
        })
}

/// Resolve a custom user-configured local ACP agent.
pub fn resolve_custom_agent_sync(
    agent: &CustomAcpAgent,
) -> Option<(String, Vec<String>, HashMap<String, String>)> {
    let resolved = locate_command_path(&agent.command)?;
    Some((resolved, agent.args.clone(), agent.env.clone()))
}

/// Resolve binary path, default args, env, and ACP protocol status for any built-in engine.
pub fn resolve_engine_sync(
    engine: EngineId,
    settings: &AppSettings,
    running_engines: &HashSet<EngineId>,
) -> ResolvedEngine {
    let spec = catalog_entry(engine);
    let is_running = running_engines.contains(&engine);
    let ov = find_override(settings, engine);
    let enabled = ov.map(|o| o.enabled).unwrap_or(true);
    let mut spawn_env = ov.map(|o| o.env.clone()).unwrap_or_default();
    if engine == EngineId::Pi
        && !spawn_env
            .keys()
            .any(|k| k.trim() == "PI_SKIP_VERSION_CHECK")
    {
        // Avoid `pi-acp`'s blocking synchronous `npm view` (~800ms) on every `session/new`
        // and prevent update-nag banner lines from being injected into `startupInfo`.
        spawn_env.insert("PI_SKIP_VERSION_CHECK".to_string(), "1".to_string());
    }

    if let Some(ov) = ov {
        let raw_bin = ov.binary_path.trim();
        if !raw_bin.is_empty() {
            let basename = Path::new(raw_bin)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .trim_end_matches(".exe")
                .to_lowercase();
            let is_primary = spec.is_primary_binary(&basename);
            let hint_paths: &[&str] = if is_primary {
                spec.extra_primary_paths
            } else if spec.is_fallback_binary(&basename) {
                spec.extra_fallback_paths
            } else {
                &[]
            };
            let resolved = locate_binary(raw_bin, hint_paths);

            let mut args: Vec<String> = if !ov.extra_args.is_empty() {
                ov.extra_args.clone()
            } else if is_primary {
                spec.primary_args.iter().map(|s| s.to_string()).collect()
            } else {
                Vec::new()
            };

            let is_plain_fallback_cli =
                ov.extra_args.is_empty() && spec.is_fallback_binary(&basename);

            let protocol = if is_plain_fallback_cli {
                "cli".to_string()
            } else {
                "acp".to_string()
            };

            if engine == EngineId::Agy && protocol == "acp" && is_primary {
                let data_dir = agy_env::resolve_keel_data_dir(settings);
                let agy_dirs =
                    agy_env::compute_agy_app_data_env(&data_dir, agy_env::DEFAULT_AGY_POOL_KEY);
                agy_env::inject_agy_isolated_args(&mut args, &agy_dirs);
            }

            let installed = resolved.is_some();
            let supports_acp = installed && protocol == "acp";
            let adapter_required = installed && is_plain_fallback_cli;
            let status = if !enabled {
                "disabled"
            } else if is_running {
                "running"
            } else if supports_acp {
                "ready"
            } else if adapter_required {
                "adapter_needed"
            } else {
                "missing"
            };

            return ResolvedEngine {
                info: EngineInfo {
                    id: spec.id,
                    name: spec.name.to_string(),
                    vendor: spec.vendor.to_string(),
                    binary: raw_bin.to_string(),
                    resolved_path: resolved.clone(),
                    installed,
                    enabled,
                    supports_acp,
                    adapter_required,
                    install_hint: spec.install_hint.to_string(),
                    version: None,
                    protocol,
                    default_args: args.clone(),
                    status: status.to_string(),
                    description: spec.description.to_string(),
                },
                spawn_binary: resolved,
                spawn_args: args,
                spawn_env,
            };
        }
    }

    // Extra args override applied even when auto-detecting the primary binary
    let override_args = ov.map(|o| o.extra_args.clone()).filter(|a| !a.is_empty());

    // Standard detection: primary ACP binary candidates first, then local CLI (marked adapter_needed).
    for candidate in spec.primary_binaries {
        if let Some(primary_path) = locate_binary(candidate, spec.extra_primary_paths) {
            let mut args: Vec<String> = override_args
                .unwrap_or_else(|| spec.primary_args.iter().map(|s| s.to_string()).collect());
            if engine == EngineId::Agy {
                let data_dir = agy_env::resolve_keel_data_dir(settings);
                let agy_dirs =
                    agy_env::compute_agy_app_data_env(&data_dir, agy_env::DEFAULT_AGY_POOL_KEY);
                agy_env::inject_agy_isolated_args(&mut args, &agy_dirs);
            }
            let status = if !enabled {
                "disabled"
            } else if is_running {
                "running"
            } else {
                "ready"
            };
            return ResolvedEngine {
                info: EngineInfo {
                    id: spec.id,
                    name: spec.name.to_string(),
                    vendor: spec.vendor.to_string(),
                    binary: (*candidate).to_string(),
                    resolved_path: Some(primary_path.clone()),
                    installed: true,
                    enabled,
                    supports_acp: true,
                    adapter_required: false,
                    install_hint: spec.install_hint.to_string(),
                    version: None,
                    protocol: "acp".to_string(),
                    default_args: args.clone(),
                    status: status.to_string(),
                    description: spec.description.to_string(),
                },
                spawn_binary: Some(primary_path),
                spawn_args: args,
                spawn_env,
            };
        }
    }

    for fallback_bin in spec.fallback_binaries {
        if let Some(fallback_path) = locate_binary(fallback_bin, spec.extra_fallback_paths) {
            let args: Vec<String> = spec.fallback_args.iter().map(|s| s.to_string()).collect();
            let status = if !enabled {
                "disabled"
            } else {
                "adapter_needed"
            };
            return ResolvedEngine {
                info: EngineInfo {
                    id: spec.id,
                    name: spec.name.to_string(),
                    vendor: spec.vendor.to_string(),
                    binary: spec.primary_binary().to_string(),
                    resolved_path: Some(fallback_path.clone()),
                    installed: true,
                    enabled,
                    supports_acp: false,
                    adapter_required: true,
                    install_hint: spec.install_hint.to_string(),
                    version: None,
                    protocol: "cli".to_string(),
                    default_args: args.clone(),
                    status: status.to_string(),
                    description: spec.description.to_string(),
                },
                spawn_binary: Some(fallback_path),
                spawn_args: args,
                spawn_env,
            };
        }
    }

    let mut args: Vec<String> = override_args
        .unwrap_or_else(|| spec.primary_args.iter().map(|s| s.to_string()).collect());
    if engine == EngineId::Agy {
        let data_dir = agy_env::resolve_keel_data_dir(settings);
        let agy_dirs =
            agy_env::compute_agy_app_data_env(&data_dir, agy_env::DEFAULT_AGY_POOL_KEY);
        agy_env::inject_agy_isolated_args(&mut args, &agy_dirs);
    }
    ResolvedEngine {
        info: EngineInfo {
            id: spec.id,
            name: spec.name.to_string(),
            vendor: spec.vendor.to_string(),
            binary: spec.primary_binary().to_string(),
            resolved_path: None,
            installed: false,
            enabled,
            supports_acp: false,
            adapter_required: false,
            install_hint: spec.install_hint.to_string(),
            version: None,
            protocol: "acp".to_string(),
            default_args: args.clone(),
            status: if !enabled {
                "disabled".to_string()
            } else {
                "missing".to_string()
            },
            description: spec.description.to_string(),
        },
        spawn_binary: None,
        spawn_args: args,
        spawn_env,
    }
}

async fn probe_version(binary_path: String) -> Option<String> {
    let mut cmd = Command::new(&binary_path);
    cmd.arg("--version")
        .env("PATH", augmented_path_env())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_millis(1800), cmd.output())
        .await
        .ok()?
        .ok()?;

    let raw = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).to_string()
    } else {
        String::from_utf8_lossy(&output.stderr).to_string()
    };

    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            if line.chars().count() > 64 {
                let truncated: String = line.chars().take(63).collect();
                format!("{truncated}…")
            } else {
                line.to_string()
            }
        })
}

/// Probe all 18 Orca-parity engines concurrently and populate detected version strings.
pub async fn probe_all_engines(
    settings: &AppSettings,
    running_engines: &HashSet<EngineId>,
) -> Vec<EngineInfo> {
    let mut infos: Vec<EngineInfo> = ENGINE_CATALOG
        .iter()
        .map(|spec| resolve_engine_sync(spec.id, settings, running_engines).info)
        .collect();

    let mut join_set: JoinSet<(usize, Option<String>)> = JoinSet::new();
    for (idx, info) in infos.iter().enumerate() {
        if let Some(path) = info.resolved_path.clone() {
            join_set.spawn(async move { (idx, probe_version(path).await) });
        }
    }

    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, version)) = joined {
            if let Some(info) = infos.get_mut(idx) {
                info.version = version;
            }
        }
    }

    infos
}

#[cfg(test)]
mod proxy_env_tests {
    use super::*;

    #[test]
    fn test_parse_scutil_proxy_output() {
        let sample = r#"<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
    1 : 192.168.0.0/16
    2 : localhost
    3 : <local>
  }
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 7890
  SOCKSProxy : 127.0.0.1
}"#;
        let parsed = parse_scutil_proxy_output(sample);
        assert!(parsed.enabled);
        assert_eq!(parsed.source, "system");
        assert_eq!(parsed.http_proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(parsed.https_proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(
            parsed.socks_proxy.as_deref(),
            Some("socks5://127.0.0.1:7890")
        );
        assert_eq!(
            parsed.no_proxy,
            vec!["127.0.0.1", "192.168.0.0/16", "localhost"]
        );
    }

    #[test]
    fn test_parse_scutil_proxy_disabled() {
        let sample = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 0\n}";
        let parsed = parse_scutil_proxy_output(sample);
        assert!(!parsed.enabled);
        assert_eq!(parsed.source, "none");
        assert!(parsed.http_proxy.is_none());
    }

    #[test]
    fn test_parse_null_separated_env_filters_known_keys() {
        let raw = b"HTTP_PROXY=http://127.0.0.1:7890\0ANTHROPIC_BASE_URL=https://api.example.com\0UNRELATED_FOO=bar\0EMPTY_VAL=\0";
        let map = parse_null_separated_env(raw);
        assert_eq!(
            map.get("HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            map.get("ANTHROPIC_BASE_URL").map(String::as_str),
            Some("https://api.example.com")
        );
        assert!(!map.contains_key("UNRELATED_FOO"));
    }

    #[test]
    fn test_merge_acp_env_respects_explicit_override() {
        let mut overrides = HashMap::new();
        overrides.insert(
            "HTTPS_PROXY".to_string(),
            "http://127.0.0.1:9999".to_string(),
        );
        let merged = merge_acp_env(&overrides);
        assert_eq!(
            merged.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:9999")
        );
    }
}

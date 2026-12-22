use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[cfg(any(target_os = "linux", all(unix, test)))]
use std::io::Read;
use std::ops::Deref;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", all(unix, test)))]
use std::process::{Command, Stdio};
#[cfg(any(target_os = "linux", all(unix, test)))]
use std::time::{Duration, Instant};

/// Home-relative directories that are strictly denied read & write inside OS sandboxes.
pub const PROTECTED_HOME_SUBPATHS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".keel/mesh-vault",
];

/// macOS TCC privacy/media home subdirectories strictly denied read & write inside Seatbelt
/// profiles so sandboxed commands get immediate kernel `EPERM` without triggering Apple Music
/// (`kTCCServiceMediaLibrary`), Photos (`kTCCServicePhotos`), Calendars, Reminders, or Contacts
/// privacy popups attributed to Keel.
pub const MACOS_TCC_MEDIA_HOME_SUBPATHS: &[&str] = &[
    "Music",
    "Pictures",
    "Movies",
    "Library/Calendars",
    "Library/Reminders",
    "Library/Application Support/AddressBook",
];

/// OS-level sandbox availability detected on the host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxCapabilityStatus {
    pub platform: String,
    /// `"seatbelt"` | `"bubblewrap"` | `"unsupported"`
    pub backend: String,
    pub supported: bool,
    pub binary_path: Option<String>,
    pub detail: String,
}

fn default_true() -> bool {
    true
}

/// Per-repository OS sandbox & destructive-command guard policy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPolicy {
    pub repo_id: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub allow_network: bool,
    #[serde(default)]
    pub extra_writable_dirs: Vec<String>,
    #[serde(default = "default_true")]
    pub hard_block_destructive_in_full_access: bool,
    #[serde(default)]
    pub updated_at: String,
}

impl SandboxPolicy {
    pub fn default_for_repo(repo_id: impl Into<String>) -> Self {
        Self {
            repo_id: repo_id.into(),
            enabled: false,
            allow_network: false,
            extra_writable_dirs: Vec::new(),
            hard_block_destructive_in_full_access: true,
            updated_at: String::new(),
        }
    }
}

/// Concrete command execution plan produced by `prepare_sandboxed_command`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxedCommandPlan {
    pub program: String,
    pub args: Vec<String>,
    pub temp_profile_path: Option<PathBuf>,
    pub sandboxed: bool,
    /// `"seatbelt"` | `"bubblewrap"` | `"unsupported"` | `"disabled"`
    pub backend: String,
    pub warning: Option<String>,
}

impl SandboxedCommandPlan {
    /// Deletes the temporary Seatbelt profile file (if any). Safe to call multiple times.
    pub fn cleanup(&self) {
        if let Some(ref path) = self.temp_profile_path {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Wraps this plan in an RAII guard that removes `temp_profile_path` on drop.
    pub fn into_guard(self) -> SandboxedCommandGuard {
        SandboxedCommandGuard {
            plan: self,
            auto_cleanup: true,
        }
    }

    /// Builds a `std::process::Command` configured from this plan.
    pub fn to_std_command(&self) -> std::process::Command {
        let mut cmd = std::process::Command::new(&self.program);
        cmd.args(&self.args);
        cmd
    }

    /// Builds a `tokio::process::Command` configured from this plan.
    pub fn to_tokio_command(&self) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.args(&self.args);
        cmd
    }

    /// Builds a `portable_pty::CommandBuilder` configured from this plan.
    pub fn to_pty_command(&self) -> portable_pty::CommandBuilder {
        let mut cmd = portable_pty::CommandBuilder::new(&self.program);
        if !self.args.is_empty() {
            cmd.args(&self.args);
        }
        cmd
    }
}

/// RAII handle around [`SandboxedCommandPlan`] that automatically deletes temporary
/// Seatbelt profile files when dropped (unless defused).
#[derive(Debug)]
pub struct SandboxedCommandGuard {
    plan: SandboxedCommandPlan,
    auto_cleanup: bool,
}

impl SandboxedCommandGuard {
    pub fn plan(&self) -> &SandboxedCommandPlan {
        &self.plan
    }

    /// Prevents automatic temp-file removal on drop and returns the underlying plan.
    pub fn defuse(mut self) -> SandboxedCommandPlan {
        self.auto_cleanup = false;
        self.plan.clone()
    }
}

impl Deref for SandboxedCommandGuard {
    type Target = SandboxedCommandPlan;

    fn deref(&self) -> &Self::Target {
        &self.plan
    }
}

impl Drop for SandboxedCommandGuard {
    fn drop(&mut self) {
        if self.auto_cleanup {
            self.plan.cleanup();
        }
    }
}

#[cfg(target_os = "linux")]
const BWRAP_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
#[cfg(any(target_os = "linux", all(unix, test)))]
const BWRAP_PROBE_MAX_STDERR_BYTES: usize = 4096;

#[cfg(any(target_os = "linux", all(unix, test)))]
fn kill_probe_process_tree(child: &mut std::process::Child) {
    let pid = child.id();
    if pid > 1 && pid <= libc::pid_t::MAX as u32 {
        // SAFETY: `cmd.process_group(0)` places the probe in its own process group
        // with pgid == pid, and we call kill before `child.wait()` so the PID cannot
        // be recycled yet. Guarding `pid > 1` prevents signaling self-group or init.
        unsafe {
            let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

/// Runs a lightweight runtime probe against a Bubblewrap binary to verify that the
/// current kernel/container/AppArmor environment actually permits creating user, mount,
/// and network namespaces (rather than merely having `bwrap` installed in PATH).
#[cfg(any(target_os = "linux", all(unix, test)))]
fn verify_bwrap_runtime(bwrap_bin: &Path, timeout: Duration) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    let mut cmd = Command::new(bwrap_bin);
    cmd.args([
        "--die-with-parent",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--unshare-net",
        "--",
        "/bin/sh",
        "-c",
        "true",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn bwrap self-check: {e}"))?;

    let stderr_pipe = child.stderr.take();
    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let Some(mut pipe) = stderr_pipe else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out.len() < BWRAP_PROBE_MAX_STDERR_BYTES {
                        let take = n.min(BWRAP_PROBE_MAX_STDERR_BYTES - out.len());
                        out.extend_from_slice(&buf[..take]);
                    }
                }
                Err(_) => break,
            }
        }
        out
    });

    let start = Instant::now();
    let mut sleep_ms = 2u64;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr_bytes = stderr_handle.join().unwrap_or_default();
                if status.success() {
                    return Ok(());
                }
                let stderr_text = String::from_utf8_lossy(&stderr_bytes);
                let first_line = stderr_text
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("");
                if first_line.is_empty() {
                    return Err(format!("exited with {status}"));
                }
                return Err(format!("exited with {status}: {first_line}"));
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    kill_probe_process_tree(&mut child);
                    let _ = child.wait();
                    let _ = stderr_handle.join();
                    return Err(format!(
                        "self-check timed out after {}ms",
                        timeout.as_millis()
                    ));
                }
                std::thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms * 2).min(20);
            }
            Err(e) => {
                kill_probe_process_tree(&mut child);
                let _ = child.wait();
                let _ = stderr_handle.join();
                return Err(format!("failed to poll bwrap self-check: {e}"));
            }
        }
    }
}

/// Probes host OS sandboxing capabilities:
/// - macOS: `/usr/bin/sandbox-exec` (Seatbelt)
/// - Linux: `bwrap` via `which::which("bwrap")` + cached runtime namespace self-check (Bubblewrap)
/// - Windows / other: graceful `"unsupported"` degradation
pub fn probe_os_sandbox() -> SandboxCapabilityStatus {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let bin = Path::new("/usr/bin/sandbox-exec");
        let is_exec = std::fs::metadata(bin)
            .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
            .unwrap_or(false);
        if is_exec {
            SandboxCapabilityStatus {
                platform: "macos".to_string(),
                backend: "seatbelt".to_string(),
                supported: true,
                binary_path: Some("/usr/bin/sandbox-exec".to_string()),
                detail: "macOS Seatbelt (/usr/bin/sandbox-exec) is available for workspace write confinement and secret-path isolation.".to_string(),
            }
        } else {
            SandboxCapabilityStatus {
                platform: "macos".to_string(),
                backend: "unsupported".to_string(),
                supported: false,
                binary_path: None,
                detail: "/usr/bin/sandbox-exec was not found or is not executable on this macOS host.".to_string(),
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        static LINUX_SANDBOX_CAP: std::sync::OnceLock<SandboxCapabilityStatus> =
            std::sync::OnceLock::new();
        LINUX_SANDBOX_CAP
            .get_or_init(|| match which::which("bwrap") {
                Ok(path) => {
                    let path_str = path.to_string_lossy().to_string();
                    match verify_bwrap_runtime(&path, BWRAP_PROBE_TIMEOUT) {
                        Ok(()) => SandboxCapabilityStatus {
                            platform: "linux".to_string(),
                            backend: "bubblewrap".to_string(),
                            supported: true,
                            binary_path: Some(path_str.clone()),
                            detail: format!(
                                "Linux Bubblewrap ({path_str}) is available for filesystem and network namespace isolation."
                            ),
                        },
                        Err(reason) => SandboxCapabilityStatus {
                            platform: "linux".to_string(),
                            backend: "unsupported".to_string(),
                            supported: false,
                            binary_path: Some(path_str.clone()),
                            detail: format!(
                                "Bubblewrap ({path_str}) is installed but unprivileged namespaces are unavailable in this environment ({reason}); falling back without OS sandbox."
                            ),
                        },
                    }
                }
                Err(_) => SandboxCapabilityStatus {
                    platform: "linux".to_string(),
                    backend: "unsupported".to_string(),
                    supported: false,
                    binary_path: None,
                    detail: "Bubblewrap (`bwrap`) was not found in PATH; install `bubblewrap` to enable OS-level sandboxing.".to_string(),
                },
            })
            .clone()
    }

    #[cfg(target_os = "windows")]
    {
        SandboxCapabilityStatus {
            platform: "windows".to_string(),
            backend: "unsupported".to_string(),
            supported: false,
            binary_path: None,
            detail: "OS-level process sandboxing is not supported on Windows; command risk classification and secret redaction remain active.".to_string(),
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        SandboxCapabilityStatus {
            platform: std::env::consts::OS.to_string(),
            backend: "unsupported".to_string(),
            supported: false,
            binary_path: None,
            detail: format!(
                "OS-level process sandboxing is unsupported on platform '{}'.",
                std::env::consts::OS
            ),
        }
    }
}

/// Escapes a path or string for safe embedding inside a Seatbelt (SBPL / TinyScheme) string literal.
///
/// Prevents quote/backslash breakout, strips NUL bytes, and escapes control characters
/// so arbitrary paths containing spaces, quotes, backslashes, or parentheses cannot
/// inject Seatbelt directives.
pub fn escape_sbpl_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\0' => {}
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn expand_tilde_with_home(raw: &str, home_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "~" {
        return home_dir.map(Path::to_path_buf);
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        return home_dir.map(|h| h.join(rest));
    }
    Some(PathBuf::from(trimmed))
}

fn normalize_path_for_match(path: &Path) -> String {
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn collect_protected_paths_with_extras(
    home_dir: Option<&Path>,
    extra_subpaths: &[&str],
) -> Vec<String> {
    let Some(home) = home_dir else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();

    for sub in PROTECTED_HOME_SUBPATHS.iter().chain(extra_subpaths.iter()) {
        let joined = home.join(sub);
        let raw = normalize_path_for_match(&joined);
        if seen.insert(raw.clone()) {
            out.push(raw);
        }
        if let Ok(canon) = std::fs::canonicalize(&joined) {
            let c = normalize_path_for_match(&canon);
            if seen.insert(c.clone()) {
                out.push(c);
            }
        }
    }

    out
}

fn collect_protected_paths(home_dir: Option<&Path>) -> Vec<String> {
    collect_protected_paths_with_extras(home_dir, &[])
}

fn is_protected_or_inside_protected(
    candidate: &str,
    protected: &[String],
    case_insensitive: bool,
) -> bool {
    let norm = candidate.trim_end_matches(['/', '\\']);
    protected.iter().any(|p| {
        let p_norm = p.trim_end_matches(['/', '\\']);
        if case_insensitive {
            let norm_l = norm.to_ascii_lowercase();
            let p_l = p_norm.to_ascii_lowercase();
            norm_l == p_l
                || norm_l
                    .strip_prefix(&p_l)
                    .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
        } else {
            norm == p_norm
                || norm
                    .strip_prefix(p_norm)
                    .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
        }
    })
}

fn push_unique_path(list: &mut Vec<String>, seen: &mut BTreeSet<String>, path: &Path) {
    let norm = normalize_path_for_match(path);
    if !norm.is_empty() && seen.insert(norm.clone()) {
        list.push(norm);
    }
    if let Ok(canon) = std::fs::canonicalize(path) {
        let c = normalize_path_for_match(&canon);
        if !c.is_empty() && seen.insert(c.clone()) {
            list.push(c);
        }
    }
}

/// Builds a valid macOS Seatbelt `(version 1)` profile string using the host home directory.
pub fn build_seatbelt_profile(workspace_root: &Path, policy: &SandboxPolicy) -> String {
    let home = dirs::home_dir();
    build_seatbelt_profile_with_home(workspace_root, policy, home.as_deref())
}

/// Deterministic Seatbelt profile builder accepting an explicit `home_dir` (ideal for tests).
pub fn build_seatbelt_profile_with_home(
    workspace_root: &Path,
    policy: &SandboxPolicy,
    home_dir: Option<&Path>,
) -> String {
    let protected = collect_protected_paths_with_extras(home_dir, MACOS_TCC_MEDIA_HOME_SUBPATHS);

    let mut writable = Vec::new();
    let mut seen = BTreeSet::new();

    push_unique_path(&mut writable, &mut seen, workspace_root);
    for base in ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"] {
        if seen.insert(base.to_string()) {
            writable.push(base.to_string());
        }
    }

    for extra in &policy.extra_writable_dirs {
        if let Some(expanded) = expand_tilde_with_home(extra, home_dir) {
            let resolved = std::fs::canonicalize(&expanded).unwrap_or_else(|_| expanded.clone());
            let norm_raw = normalize_path_for_match(&expanded);
            let norm_resolved = normalize_path_for_match(&resolved);
            if !is_protected_or_inside_protected(&norm_raw, &protected, true)
                && !is_protected_or_inside_protected(&norm_resolved, &protected, true)
            {
                push_unique_path(&mut writable, &mut seen, &resolved);
            }
        }
    }

    let mut lines = vec![
        "(version 1)".to_string(),
        "(allow default)".to_string(),
        "(deny file-write*)".to_string(),
    ];

    // Permit writing to workspace, temporary directories, and explicitly configured extra dirs.
    lines.push("(allow file-write*".to_string());
    for dir in &writable {
        lines.push(format!("    (subpath \"{}\")", escape_sbpl_string(dir)));
    }
    // Allow standard null/tty character devices so shell redirects and PTYs continue to function.
    lines.push("    (literal \"/dev/null\")".to_string());
    lines.push("    (literal \"/dev/zero\")".to_string());
    lines.push("    (literal \"/dev/tty\")".to_string());
    lines.push("    (subpath \"/dev/fd\")".to_string());
    lines.push("    (regex #\"^/dev/ttys[0-9]+$\")".to_string());
    lines.push(")".to_string());

    // Strictly deny reads and writes to sensitive credential directories (placed AFTER allow
    // so later Seatbelt rules override even if workspace or extra dirs include $HOME).
    if !protected.is_empty() {
        lines.push("(deny file-read*".to_string());
        for dir in &protected {
            lines.push(format!("    (subpath \"{}\")", escape_sbpl_string(dir)));
        }
        lines.push(")".to_string());

        lines.push("(deny file-write*".to_string());
        for dir in &protected {
            lines.push(format!("    (subpath \"{}\")", escape_sbpl_string(dir)));
        }
        lines.push(")".to_string());
    }

    if !policy.allow_network {
        lines.push("(deny network-outbound)".to_string());
    }

    lines.join("\n") + "\n"
}

/// Builds Linux Bubblewrap (`bwrap`) argv for executing `program` with `args` inside a sandbox.
pub fn build_bwrap_args(
    workspace_root: &Path,
    policy: &SandboxPolicy,
    program: &str,
    args: &[String],
) -> Vec<String> {
    let home = dirs::home_dir();
    build_bwrap_args_with_home(workspace_root, policy, home.as_deref(), program, args)
}

/// Deterministic Bubblewrap argv builder accepting an explicit `home_dir`.
pub fn build_bwrap_args_with_home(
    workspace_root: &Path,
    policy: &SandboxPolicy,
    home_dir: Option<&Path>,
    program: &str,
    args: &[String],
) -> Vec<String> {
    let workspace = normalize_path_for_match(workspace_root);
    let protected = collect_protected_paths(home_dir);

    let mut out = vec![
        "--die-with-parent".to_string(),
        "--ro-bind".to_string(),
        "/".to_string(),
        "/".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--tmpfs".to_string(),
        "/tmp".to_string(),
        "--bind".to_string(),
        workspace.clone(),
        workspace.clone(),
    ];

    let mut bound = BTreeSet::new();
    bound.insert(workspace);
    bound.insert("/tmp".to_string());

    for extra in &policy.extra_writable_dirs {
        if let Some(expanded) = expand_tilde_with_home(extra, home_dir) {
            let resolved = std::fs::canonicalize(&expanded).unwrap_or_else(|_| expanded.clone());
            let norm_raw = normalize_path_for_match(&expanded);
            let norm_resolved = normalize_path_for_match(&resolved);
            if !is_protected_or_inside_protected(&norm_raw, &protected, false)
                && !is_protected_or_inside_protected(&norm_resolved, &protected, false)
                && bound.insert(norm_resolved.clone())
            {
                out.push("--bind".to_string());
                out.push(norm_resolved.clone());
                out.push(norm_resolved);
            }
        }
    }

    // Mask sensitive credential paths with empty tmpfs mounts AFTER writable binds.
    // On live hosts where home_dir exists, only mount --tmpfs over existing directories so bwrap
    // does not fail trying to mkdir inside `--ro-bind / /` for absent optional dirs like `~/.kube`.
    let live_home_exists = home_dir.is_some_and(|h| h.exists());
    for secret_dir in &protected {
        if live_home_exists && !Path::new(secret_dir).exists() {
            continue;
        }
        out.push("--tmpfs".to_string());
        out.push(secret_dir.clone());
    }

    if !policy.allow_network {
        out.push("--unshare-net".to_string());
    }

    out.push("--".to_string());
    out.push(program.to_string());
    out.extend(args.iter().cloned());
    out
}

fn write_temp_seatbelt_profile(profile: &str) -> Result<PathBuf, String> {
    let file_name = format!("keel-seatbelt-{}.sb", uuid::Uuid::new_v4());
    let path = std::env::temp_dir().join(file_name);

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("failed to create temp seatbelt profile {}: {e}", path.display()))?;
        f.write_all(profile.as_bytes())
            .map_err(|e| format!("failed to write temp seatbelt profile {}: {e}", path.display()))?;
    }

    #[cfg(not(unix))]
    {
        std::fs::write(&path, profile.as_bytes())
            .map_err(|e| format!("failed to write temp seatbelt profile {}: {e}", path.display()))?;
    }

    Ok(path)
}

/// Prepares a command for execution, wrapping it with Seatbelt (macOS) or Bubblewrap (Linux)
/// when `policy.enabled` is true and the host supports OS sandboxing.
///
/// Degrades gracefully with a populated `warning` when sandboxing is unsupported on the host.
pub fn prepare_sandboxed_command(
    workspace_root: &Path,
    policy: &SandboxPolicy,
    program: &str,
    args: &[String],
) -> Result<SandboxedCommandPlan, String> {
    let trimmed_program = program.trim();
    if trimmed_program.is_empty() {
        return Err("command program cannot be empty".to_string());
    }

    if !policy.enabled {
        return Ok(SandboxedCommandPlan {
            program: trimmed_program.to_string(),
            args: args.to_vec(),
            temp_profile_path: None,
            sandboxed: false,
            backend: "disabled".to_string(),
            warning: None,
        });
    }

    let cap = probe_os_sandbox();
    if !cap.supported {
        return Ok(SandboxedCommandPlan {
            program: trimmed_program.to_string(),
            args: args.to_vec(),
            temp_profile_path: None,
            sandboxed: false,
            backend: "unsupported".to_string(),
            warning: Some(cap.detail),
        });
    }

    match cap.backend.as_str() {
        "seatbelt" => {
            let profile = build_seatbelt_profile(workspace_root, policy);
            let profile_path = write_temp_seatbelt_profile(&profile)?;
            let mut wrapped_args = Vec::with_capacity(args.len() + 3);
            wrapped_args.push("-f".to_string());
            wrapped_args.push(profile_path.to_string_lossy().to_string());
            wrapped_args.push(trimmed_program.to_string());
            wrapped_args.extend(args.iter().cloned());

            Ok(SandboxedCommandPlan {
                program: cap
                    .binary_path
                    .unwrap_or_else(|| "/usr/bin/sandbox-exec".to_string()),
                args: wrapped_args,
                temp_profile_path: Some(profile_path),
                sandboxed: true,
                backend: "seatbelt".to_string(),
                warning: None,
            })
        }
        "bubblewrap" => {
            let wrapped_args = build_bwrap_args(workspace_root, policy, trimmed_program, args);
            Ok(SandboxedCommandPlan {
                program: cap.binary_path.unwrap_or_else(|| "bwrap".to_string()),
                args: wrapped_args,
                temp_profile_path: None,
                sandboxed: true,
                backend: "bubblewrap".to_string(),
                warning: None,
            })
        }
        other => Ok(SandboxedCommandPlan {
            program: trimmed_program.to_string(),
            args: args.to_vec(),
            temp_profile_path: None,
            sandboxed: false,
            backend: other.to_string(),
            warning: Some(cap.detail),
        }),
    }
}

/// Convenience wrapper returning an RAII [`SandboxedCommandGuard`] that cleans up
/// any temporary Seatbelt profile on drop.
pub fn prepare_sandboxed_command_guarded(
    workspace_root: &Path,
    policy: &SandboxPolicy,
    program: &str,
    args: &[String],
) -> Result<SandboxedCommandGuard, String> {
    prepare_sandboxed_command(workspace_root, policy, program, args)
        .map(SandboxedCommandPlan::into_guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_policy(allow_network: bool) -> SandboxPolicy {
        SandboxPolicy {
            repo_id: "repo-keel".to_string(),
            enabled: true,
            allow_network,
            extra_writable_dirs: vec![
                "/Users/dev/custom \"quoted\" dir".to_string(),
                "~/.cache/keel-build".to_string(),
                "~/.ssh".to_string(), // must NOT be added to writable dirs
            ],
            hard_block_destructive_in_full_access: true,
            updated_at: "2026-12-11T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn test_escape_sbpl_string_prevents_injection() {
        let evil = "/tmp/ws\")\n(allow file-write*)\n(\"\\x\0";
        let escaped = escape_sbpl_string(evil);
        assert!(!escaped.contains('\n'));
        assert!(!escaped.contains('\0'));
        assert!(escaped.contains("\\\""));
        assert!(escaped.contains("\\\\"));
        assert!(escaped.contains("\\n"));
    }

    #[test]
    fn test_build_seatbelt_profile_structure_and_escaping() {
        let ws = Path::new("/Users/dev/my \"repo\" \\workspace");
        let home = Path::new("/Users/dev");
        let policy = sample_policy(false);

        let profile = build_seatbelt_profile_with_home(ws, &policy, Some(home));
        assert!(profile.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
        assert!(profile.contains("(subpath \"/Users/dev/my \\\"repo\\\" \\\\workspace\")"));
        assert!(profile.contains("(subpath \"/tmp\")"));
        assert!(profile.contains("(subpath \"/private/tmp\")"));
        assert!(profile.contains("(subpath \"/var/folders\")"));
        assert!(profile.contains("(subpath \"/Users/dev/custom \\\"quoted\\\" dir\")"));
        assert!(profile.contains("(subpath \"/Users/dev/.cache/keel-build\")"));
        assert!(profile.contains("(deny file-read*"));
        assert!(profile.contains("(deny file-write*\n    (subpath \"/Users/dev/.aws\")") || profile.contains("(subpath \"/Users/dev/.ssh\")"));
        assert!(profile.contains("(subpath \"/Users/dev/.aws\")"));
        assert!(profile.contains("(subpath \"/Users/dev/.gnupg\")"));
        assert!(profile.contains("(subpath \"/Users/dev/.kube\")"));
        assert!(profile.contains("(subpath \"/Users/dev/.keel/mesh-vault\")"));
        assert!(profile.contains("(deny network-outbound)"));

        // Verify balanced parentheses in generated SBPL profile
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        for ch in profile.chars() {
            if in_str {
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
            } else {
                match ch {
                    '"' => in_str = true,
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
            }
            assert!(depth >= 0, "unbalanced closing paren in profile:\n{profile}");
        }
        assert_eq!(depth, 0, "unbalanced parens in profile:\n{profile}");
        assert!(!in_str, "unterminated string literal in profile:\n{profile}");

        // Ensure `~/.ssh` was NOT emitted inside the `(allow file-write* ...)` block
        let allow_block = profile
            .split("(allow file-write*")
            .nth(1)
            .and_then(|s| s.split("(deny file-read*").next())
            .expect("allow block");
        assert!(!allow_block.contains(".ssh"));
    }

    #[test]
    fn test_build_seatbelt_profile_allows_network_when_enabled() {
        let ws = Path::new("/tmp/keel-ws");
        let policy = sample_policy(true);
        let profile = build_seatbelt_profile_with_home(ws, &policy, Some(Path::new("/Users/dev")));
        assert!(!profile.contains("(deny network-outbound)"));
    }

    #[test]
    fn test_build_bwrap_args_mounts_network_and_secret_masks() {
        let ws = Path::new("/home/dev/project");
        let home = Path::new("/home/dev");
        let policy = sample_policy(false);
        let args = vec!["-lc".to_string(), "echo hello".to_string()];

        let bwrap = build_bwrap_args_with_home(ws, &policy, Some(home), "/bin/sh", &args);

        let pairs: Vec<(&str, &str)> = bwrap
            .windows(2)
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();
        assert!(bwrap.windows(3).any(|w| w == ["--ro-bind", "/", "/"]));
        assert!(pairs.contains(&("--dev", "/dev")));
        assert!(pairs.contains(&("--proc", "/proc")));
        assert!(pairs.contains(&("--tmpfs", "/tmp")));
        assert!(bwrap
            .windows(3)
            .any(|w| w == ["--bind", "/home/dev/project", "/home/dev/project"]));
        assert!(bwrap.windows(3).any(|w| {
            w == [
                "--bind",
                "/home/dev/.cache/keel-build",
                "/home/dev/.cache/keel-build",
            ]
        }));
        // Secret directories masked with --tmpfs and never --bind
        for secret in [
            "/home/dev/.ssh",
            "/home/dev/.aws",
            "/home/dev/.gnupg",
            "/home/dev/.kube",
            "/home/dev/.keel/mesh-vault",
        ] {
            assert!(pairs.contains(&("--tmpfs", secret)), "missing tmpfs for {secret}");
            assert!(
                !bwrap.windows(3).any(|w| w == ["--bind", secret, secret]),
                "secret {secret} must never be --bind mounted"
            );
        }
        assert!(bwrap.contains(&"--unshare-net".to_string()));
        let sep_idx = bwrap.iter().position(|a| a == "--").expect("separator");
        assert_eq!(&bwrap[sep_idx + 1..], &["/bin/sh", "-lc", "echo hello"]);

        // Network allowed omits --unshare-net
        let net_bwrap =
            build_bwrap_args_with_home(ws, &sample_policy(true), Some(home), "/bin/sh", &args);
        assert!(!net_bwrap.contains(&"--unshare-net".to_string()));
    }

    #[test]
    fn test_prepare_sandboxed_command_disabled_and_guard_cleanup() {
        let ws = tempfile::TempDir::new().expect("tempdir");
        let disabled = SandboxPolicy::default_for_repo("repo-1");
        let plan = prepare_sandboxed_command(ws.path(), &disabled, "echo", &["hi".to_string()])
            .expect("disabled plan");
        assert!(!plan.sandboxed);
        assert_eq!(plan.backend, "disabled");
        assert_eq!(plan.program, "echo");
        assert_eq!(plan.args, vec!["hi"]);

        let enabled = SandboxPolicy {
            enabled: true,
            ..SandboxPolicy::default_for_repo("repo-1")
        };
        let guard = prepare_sandboxed_command_guarded(
            ws.path(),
            &enabled,
            "/bin/echo",
            &["ok".to_string()],
        )
        .expect("guarded plan");
        let maybe_profile = guard.temp_profile_path.clone();

        #[cfg(target_os = "macos")]
        {
            if guard.sandboxed {
                assert_eq!(guard.backend, "seatbelt");
                let profile_path = maybe_profile.as_ref().expect("seatbelt temp profile");
                assert!(profile_path.is_file());

                // Actually execute a harmless command through macOS Seatbelt to verify real syntax!
                let output = guard
                    .to_std_command()
                    .output()
                    .expect("run sandbox-exec");
                assert!(
                    output.status.success(),
                    "sandbox-exec failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
            }
        }

        drop(guard);
        if let Some(p) = maybe_profile {
            assert!(!p.exists(), "RAII guard should remove temp profile on drop");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_macos_seatbelt_actually_blocks_protected_secret_dir() {
        let cap = probe_os_sandbox();
        if !cap.supported {
            return;
        }
        let ws = tempfile::TempDir::new().expect("ws tempdir");
        let fake_home = tempfile::TempDir::new().expect("home tempdir");
        let ssh_dir = fake_home.path().join(".ssh");
        std::fs::create_dir_all(&ssh_dir).expect("mkdir .ssh");
        let secret_file = ssh_dir.join("id_test");
        std::fs::write(&secret_file, "top-secret-key").expect("write secret");

        let policy = SandboxPolicy {
            enabled: true,
            allow_network: false,
            ..SandboxPolicy::default_for_repo("repo-test")
        };
        let profile = build_seatbelt_profile_with_home(ws.path(), &policy, Some(fake_home.path()));
        let profile_path = write_temp_seatbelt_profile(&profile).expect("write temp profile");

        // Attempt to read protected `~/.ssh/id_test` inside Seatbelt -> MUST fail with EPERM!
        let deny_out = std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-f")
            .arg(&profile_path)
            .arg("/bin/cat")
            .arg(&secret_file)
            .output()
            .expect("run sandbox-exec cat");
        assert!(
            !deny_out.status.success(),
            "Seatbelt MUST block reading protected .ssh file, stdout={}",
            String::from_utf8_lossy(&deny_out.stdout)
        );
        assert!(
            !String::from_utf8_lossy(&deny_out.stdout).contains("top-secret-key"),
            "Secret content leaked through Seatbelt!"
        );

        // Attempt to write inside workspace -> MUST succeed!
        let ws_file = ws.path().join("allowed.txt");
        let allow_out = std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-f")
            .arg(&profile_path)
            .arg("/bin/sh")
            .arg("-c")
            .arg(format!("echo ok > '{}'", ws_file.display()))
            .output()
            .expect("run sandbox-exec write");
        assert!(
            allow_out.status.success(),
            "Seatbelt should allow writing inside workspace: {}",
            String::from_utf8_lossy(&allow_out.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&ws_file).expect("read allowed.txt").trim(),
            "ok"
        );

        let _ = std::fs::remove_file(&profile_path);
    }

    #[cfg(unix)]
    fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write test script");
        let mut perms = std::fs::metadata(&path).expect("stat script").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod script");
        path
    }

    #[cfg(unix)]
    #[test]
    fn test_verify_bwrap_runtime_handles_ok_error_and_timeout() {
        let tmp = tempfile::TempDir::new().expect("tempdir");

        // 1. Healthy probe returns Ok(())
        let ok_bin = write_executable_script(tmp.path(), "bwrap-ok.sh", "#!/bin/sh\nexit 0\n");
        assert!(verify_bwrap_runtime(&ok_bin, Duration::from_secs(2)).is_ok());

        // 2. Unprivileged namespace denial returns Err with stderr detail
        let deny_bin = write_executable_script(
            tmp.path(),
            "bwrap-deny.sh",
            "#!/bin/sh\necho 'bwrap: Creating new namespace failed: Operation not permitted' >&2\nexit 1\n",
        );
        let err = verify_bwrap_runtime(&deny_bin, Duration::from_secs(2))
            .expect_err("denied namespace probe must return Err");
        assert!(
            err.contains("Operation not permitted"),
            "expected stderr reason in error, got: {err}"
        );

        // 3. Hanging probe with forked child terminates promptly on timeout
        let hang_bin = write_executable_script(
            tmp.path(),
            "bwrap-hang.sh",
            "#!/bin/sh\n/bin/sleep 5; echo never\n",
        );
        let started = Instant::now();
        let timeout_err = verify_bwrap_runtime(&hang_bin, Duration::from_millis(120))
            .expect_err("hanging probe must time out");
        assert!(
            timeout_err.contains("timed out"),
            "expected timeout error, got: {timeout_err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "timed-out bwrap probe should abort promptly, took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn test_seatbelt_profile_denies_macos_tcc_media_directories() {
        let ws = Path::new("/Users/dev/code/sska");
        let home = Path::new("/Users/dev");
        let mut policy = sample_policy(true);
        policy.extra_writable_dirs.push("~/Music".to_string());
        policy.extra_writable_dirs.push("~/music".to_string());
        policy.extra_writable_dirs.push("~/Pictures".to_string());
        policy.extra_writable_dirs.push("~/Movies".to_string());
        policy
            .extra_writable_dirs
            .push("~/Library/Calendars".to_string());

        let profile = build_seatbelt_profile_with_home(ws, &policy, Some(home));
        assert!(profile.contains("(subpath \"/Users/dev/Music\")"));
        assert!(profile.contains("(subpath \"/Users/dev/Pictures\")"));
        assert!(profile.contains("(subpath \"/Users/dev/Movies\")"));
        assert!(profile.contains("(subpath \"/Users/dev/Library/Calendars\")"));
        assert!(profile.contains("(subpath \"/Users/dev/Library/Reminders\")"));
        assert!(profile.contains("(subpath \"/Users/dev/Library/Application Support/AddressBook\")"));

        // Ensure TCC privacy folders (and case variants on macOS) appear ONLY under deny blocks
        let deny_read_idx = profile.find("(deny file-read*").expect("deny file-read*");
        let allow_section = &profile[..deny_read_idx];
        assert!(!allow_section.to_ascii_lowercase().contains("/users/dev/music"));
        assert!(!allow_section.to_ascii_lowercase().contains("/users/dev/pictures"));
        assert!(!allow_section.to_ascii_lowercase().contains("/users/dev/movies"));
        assert!(!allow_section.to_ascii_lowercase().contains("/users/dev/library/calendars"));
    }
}

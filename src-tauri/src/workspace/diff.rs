use crate::types::{DiffFile, DiffLine, GitDiffResponse};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Git's universal empty tree object ID (SHA-1).
const EMPTY_TREE_OID: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Subprocess execution timeout for `git diff` / `git status` / `git ls-files` (10 seconds).
pub const GIT_CMD_TIMEOUT_SECS: u64 = 10;

/// Maximum changed files returned in a single diff response to protect UI & IPC in monorepos.
pub const MAX_DIFF_FILES: usize = 300;

/// Maximum total diff payload size captured/retained across all files (4 MiB).
pub const MAX_TOTAL_DIFF_BYTES: usize = 4 * 1024 * 1024;

/// Maximum diff bytes retained for a single file (512 KiB).
pub const MAX_PER_FILE_DIFF_BYTES: usize = 512 * 1024;

/// Soft per-file byte threshold for known generated/lock/minified files (64 KiB).
const GENERATED_FILE_SOFT_CAP_BYTES: usize = 64 * 1024;

/// Maximum lines rendered for a single untracked file preview.
const MAX_UNTRACKED_PREVIEW_LINES: usize = 4_000;

/// Maximum stderr bytes retained from a git subprocess.
const MAX_STDERR_BYTES: usize = 64 * 1024;

/// Configurable monorepo safety limits for git diff execution & parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffLimits {
    pub timeout: Duration,
    pub max_files: usize,
    pub max_total_bytes: usize,
    pub max_per_file_bytes: usize,
}

impl Default for DiffLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(GIT_CMD_TIMEOUT_SECS),
            max_files: MAX_DIFF_FILES,
            max_total_bytes: MAX_TOTAL_DIFF_BYTES,
            max_per_file_bytes: MAX_PER_FILE_DIFF_BYTES,
        }
    }
}

/// Exact metadata and ready-to-apply unified patch for a single diff hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunkMeta {
    pub index: usize,
    pub header: String,
    pub old_start: i64,
    pub old_count: i64,
    pub new_start: i64,
    pub new_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub add: i64,
    pub del: i64,
    /// Self-contained unified diff patch (`diff --git ...`, `---`, `+++`, `@@ ... @@`, body)
    /// ready to be passed directly to `stage_hunk`, `unstage_hunk`, or `discard_hunk`.
    pub patch: String,
}

/// Per-file extended metadata accompanying a scoped diff response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedDiffFileMeta {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// `"added" | "modified" | "deleted" | "renamed" | "untracked"`
    pub status: String,
    pub is_untracked: bool,
    pub is_binary: bool,
    #[serde(default)]
    pub is_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub hunks: Vec<DiffHunkMeta>,
}

/// Scoped git diff response that serializes as a backwards-compatible superset of
/// [`GitDiffResponse`] while carrying exact per-file status, per-hunk patch metadata,
/// and monorepo truncation signals.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedGitDiffResponse {
    #[serde(flatten)]
    pub diff: GitDiffResponse,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    pub file_meta: Vec<ScopedDiffFileMeta>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncation_notice: Option<String>,
    #[serde(default)]
    pub omitted_files: usize,
}

/// Result returned by bounded unified diff parsing.
#[derive(Debug, Clone)]
pub struct BoundedDiffParseResult {
    pub items: Vec<(DiffFile, ScopedDiffFileMeta)>,
    pub truncated: bool,
    pub omitted_files: usize,
    pub retained_bytes: usize,
    pub per_file_truncated_count: usize,
    pub total_bytes_cap_hit: bool,
}

struct BoundedCmdOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
}

fn git_cmd(repo_path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_path)
        .args(["-c", "core.quotepath=false"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

/// Terminates a subprocess and, on Unix, its entire process group so shell-spawned
/// descendants (e.g. `dash` -> `sleep`) cannot linger and keep stdout/stderr pipes open.
fn terminate_child_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pid = child.id();
        if pid > 1 && pid <= libc::pid_t::MAX as u32 {
            // SAFETY: `run_command_with_limits` starts the child in its own process group
            // (`process_group(0)`), and this is invoked before `child.wait()` reaps `pid`.
            unsafe {
                let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
}

/// Execute a subprocess with a strict wall-clock timeout and optional stdout byte cap.
/// Prevents `git diff` / `git status` from hanging indefinitely or blowing up memory on giant
/// monorepos.
fn run_command_with_limits(
    cmd: &mut Command,
    timeout: Duration,
    max_stdout_bytes: Option<usize>,
) -> Result<BoundedCmdOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().context("spawn subprocess")?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let truncated_flag = Arc::new(AtomicBool::new(false));

    let trunc_for_reader = truncated_flag.clone();
    let stdout_handle = std::thread::spawn(move || -> Vec<u8> {
        let Some(mut pipe) = stdout_pipe else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Some(cap) = max_stdout_bytes {
                        let remaining = cap.saturating_sub(out.len());
                        if n > remaining {
                            if remaining > 0 {
                                out.extend_from_slice(&buf[..remaining]);
                            }
                            trunc_for_reader.store(true, Ordering::Release);
                            break;
                        }
                    }
                    out.extend_from_slice(&buf[..n]);
                }
                Err(_) => break,
            }
        }
        out
    });

    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let Some(mut pipe) = stderr_pipe else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 8 * 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out.len() < MAX_STDERR_BYTES {
                        let take = n.min(MAX_STDERR_BYTES - out.len());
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
        if truncated_flag.load(Ordering::Acquire) {
            terminate_child_process_tree(&mut child);
            let status = child
                .wait()
                .context("wait for subprocess after stdout byte cap")?;
            let stdout = stdout_handle.join().unwrap_or_default();
            let stderr = stderr_handle.join().unwrap_or_default();
            return Ok(BoundedCmdOutput {
                status,
                stdout,
                stderr,
                stdout_truncated: true,
            });
        }

        if let Some(status) = child.try_wait().context("poll subprocess status")? {
            let stdout = stdout_handle.join().unwrap_or_default();
            let stderr = stderr_handle.join().unwrap_or_default();
            let stdout_truncated = truncated_flag.load(Ordering::Acquire);
            return Ok(BoundedCmdOutput {
                status,
                stdout,
                stderr,
                stdout_truncated,
            });
        }

        if start.elapsed() >= timeout {
            terminate_child_process_tree(&mut child);
            let _ = child.wait();
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            bail!(
                "git 命令执行超时（timed out after {:.1}s），已中止以防止阻塞大仓 Diff",
                timeout.as_secs_f64()
            );
        }

        std::thread::sleep(Duration::from_millis(sleep_ms));
        sleep_ms = (sleep_ms * 2).min(25);
    }
}

fn run_git_bounded(
    repo_path: &Path,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: Option<usize>,
) -> Result<BoundedCmdOutput> {
    let mut cmd = git_cmd(repo_path);
    cmd.args(args);
    run_command_with_limits(&mut cmd, timeout, max_stdout_bytes)
        .with_context(|| format!("run git {} in {}", args.join(" "), repo_path.display()))
}

fn format_bytes_human(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        let mib = bytes as f64 / (1024.0 * 1024.0);
        if (mib - mib.round()).abs() < 0.05 {
            format!("{} MiB", mib.round() as usize)
        } else {
            format!("{mib:.1} MiB")
        }
    } else if bytes >= 1024 {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

fn is_generated_or_lock_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let basename = lower.rsplit('/').next().unwrap_or(&lower);
    if matches!(
        basename,
        "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "cargo.lock"
            | "composer.lock"
            | "poetry.lock"
            | "gemfile.lock"
            | "podfile.lock"
            | "bun.lock"
            | "bun.lockb"
            | "flake.lock"
    ) {
        return true;
    }
    [
        ".min.js",
        ".min.css",
        ".bundle.js",
        ".js.map",
        ".css.map",
        ".pb.go",
        ".generated.ts",
        ".generated.rs",
        ".g.dart",
        ".snap",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
}

/// Backwards-compatible default diff summary (`HEAD` + working tree + untracked files),
/// coalesced across concurrent callers via Singleflight with a 1500ms lightweight cache.
pub fn run_git_diff(repo_path: &Path) -> Result<GitDiffResponse> {
    crate::workspace::git_cache::git_diff_summary_cache()
        .get_or_compute(repo_path, || git_diff_scoped(repo_path, "all", None))
}

/// Alias matching the Tauri command name `git_diff_summary`.
pub fn git_diff_summary(repo_path: &Path) -> Result<GitDiffResponse> {
    run_git_diff(repo_path)
}

/// Computes a scoped git diff returning [`GitDiffResponse`].
///
/// Supported scopes:
/// - `"all"` (default): `HEAD` vs working tree + untracked new files
/// - `"unstaged"`: index vs working tree + untracked new files
/// - `"staged"`: `HEAD` (or empty tree) vs index (`git diff --cached`)
/// - `"branch"`: `<base>...HEAD` (`base_branch` optional; auto-detects `origin/HEAD`, `main`, or `master`)
pub fn git_diff_scoped(
    repo_path: &Path,
    scope: &str,
    base_branch: Option<&str>,
) -> Result<GitDiffResponse> {
    Ok(git_diff_scoped_detailed(repo_path, scope, base_branch)?.diff)
}

/// Computes a scoped git diff with exact per-file status, per-hunk patch metadata, and default
/// monorepo safety limits (10s timeout, 300 files, 4 MiB total, 512 KiB per file).
pub fn git_diff_scoped_detailed(
    repo_path: &Path,
    scope: &str,
    base_branch: Option<&str>,
) -> Result<ScopedGitDiffResponse> {
    git_diff_scoped_detailed_inner(repo_path, scope, base_branch, None, DiffLimits::default())
}

/// Computes a scoped git diff consulting `preferred_default_base` (e.g. from `ExtendedAppSettings`)
/// when `base_branch` is `None` before falling back to `origin/HEAD` / `main` / `master`.
pub fn git_diff_scoped_detailed_with_default(
    repo_path: &Path,
    scope: &str,
    base_branch: Option<&str>,
    preferred_default_base: Option<&str>,
) -> Result<ScopedGitDiffResponse> {
    git_diff_scoped_detailed_inner(
        repo_path,
        scope,
        base_branch,
        preferred_default_base,
        DiffLimits::default(),
    )
}

/// Computes a scoped git diff enforcing explicit [`DiffLimits`] (timeout, max files, total &
/// per-file byte caps).
pub fn git_diff_scoped_detailed_with_limits(
    repo_path: &Path,
    scope: &str,
    base_branch: Option<&str>,
    limits: DiffLimits,
) -> Result<ScopedGitDiffResponse> {
    git_diff_scoped_detailed_inner(repo_path, scope, base_branch, None, limits)
}

fn git_diff_scoped_detailed_inner(
    repo_path: &Path,
    scope: &str,
    base_branch: Option<&str>,
    preferred_default_base: Option<&str>,
    limits: DiffLimits,
) -> Result<ScopedGitDiffResponse> {
    if !repo_path.exists() {
        bail!("repository path does not exist: {}", repo_path.display());
    }

    let normalized_scope = match scope.trim().to_ascii_lowercase().as_str() {
        "" | "all" => "all",
        "unstaged" | "working" | "working_tree" => "unstaged",
        "staged" | "cached" | "index" => "staged",
        "branch" => "branch",
        other => {
            bail!(
                "unsupported diff scope: `{other}` (expected \"all\", \"unstaged\", \"staged\", or \"branch\")"
            );
        }
    };

    let branch = current_branch(repo_path, limits.timeout);
    let has_head = run_git_bounded(
        repo_path,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        limits.timeout,
        Some(4096),
    )
    .map(|o| o.status.success())
    .unwrap_or(false);

    let mut resolved_base: Option<String> = None;

    let (raw_diff, raw_stdout_truncated) = match normalized_scope {
        "all" => {
            if has_head {
                run_diff_cmd_bounded(
                    repo_path,
                    &["diff", "--no-color", "--unified=3", "HEAD"],
                    limits,
                )?
            } else {
                // Repo has no initial commit yet: diff working tree of indexed files against empty
                // tree, falling back to combining --cached and unstaged if needed.
                match run_diff_cmd_bounded(
                    repo_path,
                    &["diff", "--no-color", "--unified=3", EMPTY_TREE_OID],
                    limits,
                ) {
                    Ok(out) => out,
                    Err(_) => combine_unborn_diffs(repo_path, limits)?,
                }
            }
        }
        "unstaged" => run_diff_cmd_bounded(repo_path, &["diff", "--no-color", "--unified=3"], limits)?,
        "staged" => run_diff_cmd_bounded(
            repo_path,
            &["diff", "--no-color", "--unified=3", "--cached"],
            limits,
        )?,
        "branch" => {
            if !has_head {
                (String::new(), false)
            } else {
                let base = resolve_base_branch(
                    repo_path,
                    base_branch,
                    preferred_default_base,
                    limits.timeout,
                )?;
                let range = format!("{base}...HEAD");
                resolved_base = Some(base);
                run_diff_cmd_bounded(
                    repo_path,
                    &["diff", "--no-color", "--unified=3", &range],
                    limits,
                )?
            }
        }
        _ => unreachable!(),
    };

    let parsed = parse_unified_diff_with_limits(&raw_diff, limits, raw_stdout_truncated);
    let mut files = Vec::with_capacity(parsed.items.len());
    let mut file_meta = Vec::with_capacity(parsed.items.len());
    let mut seen_paths: HashSet<String> = HashSet::with_capacity(parsed.items.len());

    let mut overall_truncated = parsed.truncated;
    let mut omitted_files = parsed.omitted_files;
    let mut per_file_truncated_count = parsed.per_file_truncated_count;
    let mut total_bytes_cap_hit = parsed.total_bytes_cap_hit;
    let mut retained_bytes = parsed.retained_bytes;

    for (df, meta) in parsed.items {
        seen_paths.insert(df.path.clone());
        files.push(df);
        file_meta.push(meta);
    }

    // Include untracked new files (`git ls-files --others --exclude-standard`) in `"all"` and `"unstaged"`.
    if normalized_scope == "all" || normalized_scope == "unstaged" {
        let remaining_file_slots = limits.max_files.saturating_sub(files.len());
        let remaining_byte_budget = limits.max_total_bytes.saturating_sub(retained_bytes);
        let untracked = collect_untracked_files(
            repo_path,
            &seen_paths,
            remaining_file_slots,
            remaining_byte_budget,
            limits.max_per_file_bytes,
            limits.timeout,
        )?;
        omitted_files += untracked.omitted_files;
        per_file_truncated_count += untracked.per_file_truncated_count;
        retained_bytes += untracked.retained_bytes;
        if untracked.total_bytes_cap_hit {
            total_bytes_cap_hit = true;
        }
        if untracked.truncated {
            overall_truncated = true;
        }
        for (df, meta) in untracked.items {
            files.push(df);
            file_meta.push(meta);
        }
    }

    let _ = retained_bytes;
    let total_add: i64 = files.iter().map(|f| f.add).sum();
    let total_del: i64 = files.iter().map(|f| f.del).sum();

    let is_dirty = if normalized_scope == "all" {
        if !files.is_empty() || omitted_files > 0 {
            true
        } else {
            run_git_bounded(
                repo_path,
                &["status", "--porcelain"],
                limits.timeout,
                Some(64 * 1024),
            )
            .ok()
            .filter(|o| o.status.success() || o.stdout_truncated)
            .map(|o| o.stdout_truncated || !String::from_utf8_lossy(&o.stdout).trim().is_empty())
            .unwrap_or(false)
        }
    } else {
        !files.is_empty() || omitted_files > 0
    };

    let truncation_notice = if overall_truncated {
        let mut reasons = Vec::new();
        if omitted_files > 0 {
            reasons.push(format!(
                "变更文件超过 {} 个上限，已展示前 {} 个（省略 {} 个）",
                limits.max_files,
                files.len(),
                omitted_files
            ));
        }
        if total_bytes_cap_hit {
            reasons.push(format!(
                "总 Diff 体积超过 {} 上限，尾部内容已截断",
                format_bytes_human(limits.max_total_bytes)
            ));
        }
        if per_file_truncated_count > 0 {
            reasons.push(format!(
                "{} 个大文件或自动生成文件超过单文件 {} 预览上限，已截断",
                per_file_truncated_count,
                format_bytes_human(limits.max_per_file_bytes)
            ));
        }
        if reasons.is_empty() {
            reasons.push("已触发大仓安全保护，部分 Diff 内容已截断".to_string());
        }
        Some(reasons.join("；"))
    } else {
        None
    };

    Ok(ScopedGitDiffResponse {
        diff: GitDiffResponse {
            files,
            total_add,
            total_del,
            branch,
            is_dirty,
            repo_path: repo_path.display().to_string(),
        },
        scope: normalized_scope.to_string(),
        base_branch: resolved_base,
        file_meta,
        truncated: overall_truncated,
        truncation_notice,
        omitted_files,
    })
}

fn run_diff_cmd_bounded(
    repo_path: &Path,
    args: &[&str],
    limits: DiffLimits,
) -> Result<(String, bool)> {
    let out = run_git_bounded(repo_path, args, limits.timeout, Some(limits.max_total_bytes))?;
    if !out.stdout_truncated && !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("git {} failed: {}", args.join(" "), stderr.trim()));
    }
    Ok((
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.stdout_truncated,
    ))
}

fn combine_unborn_diffs(repo_path: &Path, limits: DiffLimits) -> Result<(String, bool)> {
    let cached = run_git_bounded(
        repo_path,
        &["diff", "--no-color", "--unified=3", "--cached"],
        limits.timeout,
        Some(limits.max_total_bytes),
    )?;
    let mut combined = String::new();
    let mut truncated = cached.stdout_truncated;
    if cached.status.success() || cached.stdout_truncated {
        combined.push_str(&String::from_utf8_lossy(&cached.stdout));
    }

    let remaining = limits.max_total_bytes.saturating_sub(combined.len());
    if remaining > 0 && !truncated {
        let unstaged = run_git_bounded(
            repo_path,
            &["diff", "--no-color", "--unified=3"],
            limits.timeout,
            Some(remaining),
        )?;
        if unstaged.stdout_truncated {
            truncated = true;
        }
        if unstaged.status.success() || unstaged.stdout_truncated {
            let u = String::from_utf8_lossy(&unstaged.stdout);
            if !u.is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&u);
            }
        }
    }
    Ok((combined, truncated))
}

fn resolve_base_branch(
    repo_path: &Path,
    explicit: Option<&str>,
    preferred_default: Option<&str>,
    timeout: Duration,
) -> Result<String> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.starts_with('-') || raw.contains('\0') {
            bail!("invalid base branch ref: {raw:?}");
        }
        if git_ref_exists(repo_path, raw, timeout) {
            return Ok(raw.to_string());
        }
        let remote_candidate = format!("origin/{raw}");
        if git_ref_exists(repo_path, &remote_candidate, timeout) {
            return Ok(remote_candidate);
        }
        bail!(
            "base branch ref `{raw}` does not exist in {}",
            repo_path.display()
        );
    }

    let clean_preferred = preferred_default
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('-') && !s.contains('\0'));

    // 0. If the user explicitly configured a non-"main" default base branch in ExtendedAppSettings,
    //    prefer it (if present in this repo) ahead of `origin/HEAD` and `"main"`.
    if let Some(pref) = clean_preferred.filter(|p| *p != "main") {
        if git_ref_exists(repo_path, pref, timeout) {
            return Ok(pref.to_string());
        }
        let remote_pref = format!("origin/{pref}");
        if git_ref_exists(repo_path, &remote_pref, timeout) {
            return Ok(remote_pref);
        }
    }

    // 1. Check `refs/remotes/origin/HEAD`
    if let Ok(out) = run_git_bounded(
        repo_path,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
        timeout,
        Some(4096),
    ) {
        if out.status.success() {
            let full = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Some(short) = full.strip_prefix("refs/remotes/origin/") {
                if !short.is_empty() && git_ref_exists(repo_path, short, timeout) {
                    return Ok(short.to_string());
                }
            }
            if !full.is_empty() && git_ref_exists(repo_path, &full, timeout) {
                return Ok(full);
            }
        }
    }

    // 2. Try configured preferred default (when e.g. `"main"`) then standard default branch candidates
    if let Some(pref) = clean_preferred {
        if git_ref_exists(repo_path, pref, timeout) {
            return Ok(pref.to_string());
        }
        let remote_pref = format!("origin/{pref}");
        if git_ref_exists(repo_path, &remote_pref, timeout) {
            return Ok(remote_pref);
        }
    }
    for candidate in ["main", "master", "origin/main", "origin/master"] {
        if git_ref_exists(repo_path, candidate, timeout) {
            return Ok(candidate.to_string());
        }
    }

    // 3. Fallback to HEAD (produces an empty diff cleanly)
    Ok("HEAD".to_string())
}

fn git_ref_exists(repo_path: &Path, rev: &str, timeout: Duration) -> bool {
    let spec = format!("{rev}^{{commit}}");
    run_git_bounded(
        repo_path,
        &["rev-parse", "--verify", "--quiet", &spec],
        timeout,
        Some(4096),
    )
    .map(|o| o.status.success())
    .unwrap_or(false)
}

struct UntrackedCollectionResult {
    items: Vec<(DiffFile, ScopedDiffFileMeta)>,
    truncated: bool,
    omitted_files: usize,
    retained_bytes: usize,
    per_file_truncated_count: usize,
    total_bytes_cap_hit: bool,
}

fn collect_untracked_files(
    repo_path: &Path,
    seen_paths: &HashSet<String>,
    remaining_file_slots: usize,
    remaining_byte_budget: usize,
    max_per_file_bytes: usize,
    timeout: Duration,
) -> Result<UntrackedCollectionResult> {
    let out = run_git_bounded(
        repo_path,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        timeout,
        Some(2 * 1024 * 1024),
    )?;

    if !out.status.success() && !out.stdout_truncated {
        return Ok(UntrackedCollectionResult {
            items: Vec::new(),
            truncated: false,
            omitted_files: 0,
            retained_bytes: 0,
            per_file_truncated_count: 0,
            total_bytes_cap_hit: false,
        });
    }

    let mut rel_paths: Vec<String> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .filter(|p| {
            !seen_paths.contains(p)
                && !p.starts_with(".git/")
                && p != ".git"
                && !p.starts_with(".keel-worktrees/")
                && p != ".keel-worktrees"
        })
        .collect();
    rel_paths.sort();
    rel_paths.dedup();

    let mut truncated = out.stdout_truncated;
    let mut omitted_files = 0usize;
    if rel_paths.len() > remaining_file_slots {
        omitted_files = rel_paths.len() - remaining_file_slots;
        rel_paths.truncate(remaining_file_slots);
        truncated = true;
    }

    let mut items = Vec::with_capacity(rel_paths.len());
    let mut retained_bytes = 0usize;
    let mut per_file_truncated_count = 0usize;
    let mut total_bytes_cap_hit = false;

    for rel_path in rel_paths {
        let budget_left = remaining_byte_budget.saturating_sub(retained_bytes);
        let soft_cap = if is_generated_or_lock_path(&rel_path) {
            max_per_file_bytes.min(GENERATED_FILE_SOFT_CAP_BYTES)
        } else {
            max_per_file_bytes
        };
        let effective_cap = soft_cap.min(budget_left);

        if let Some((df, meta, used_bytes, hit_total_budget)) =
            build_untracked_diff_entry(repo_path, &rel_path, effective_cap, budget_left == 0)
        {
            retained_bytes += used_bytes;
            if hit_total_budget {
                total_bytes_cap_hit = true;
                truncated = true;
            }
            if meta.is_truncated {
                per_file_truncated_count += 1;
                truncated = true;
            }
            items.push((df, meta));
        }
    }

    Ok(UntrackedCollectionResult {
        items,
        truncated,
        omitted_files,
        retained_bytes,
        per_file_truncated_count,
        total_bytes_cap_hit,
    })
}

fn build_untracked_diff_entry(
    repo_path: &Path,
    rel_path: &str,
    max_preview_bytes: usize,
    total_budget_exhausted: bool,
) -> Option<(DiffFile, ScopedDiffFileMeta, usize, bool)> {
    let full_path = repo_path.join(rel_path);
    let meta = fs::symlink_metadata(&full_path).ok()?;
    if meta.is_dir() {
        return None;
    }

    let short = Path::new(rel_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(rel_path)
        .to_string();

    if meta.file_type().is_symlink() {
        let target = fs::read_link(&full_path)
            .map(|t| t.display().to_string())
            .unwrap_or_default();
        let line_code = format!("+{target}");
        let used = line_code.len();
        let summary = format!("新增未追踪符号链接 {short}");
        let diff_file = DiffFile {
            path: rel_path.to_string(),
            short,
            summary,
            worker_id: String::new(),
            add: 1,
            del: 0,
            lines: vec![DiffLine {
                ln: 1,
                kind: "add".into(),
                code: line_code,
            }],
        };
        let file_meta = ScopedDiffFileMeta {
            path: rel_path.to_string(),
            old_path: None,
            status: "untracked".into(),
            is_untracked: true,
            is_binary: false,
            is_truncated: false,
            notice: None,
            hunks: Vec::new(),
        };
        return Some((diff_file, file_meta, used, false));
    }

    let file_size = meta.len();

    if total_budget_exhausted && file_size > 0 {
        let notice = format!(
            "总 Diff 预览预算已耗尽，已跳过未追踪文件 {short}（{}）内容预览",
            format_bytes_human(file_size as usize)
        );
        let diff_file = DiffFile {
            path: rel_path.to_string(),
            short: short.clone(),
            summary: format!("新增未追踪文件 {short}（{}，已省略预览）", format_bytes_human(file_size as usize)),
            worker_id: String::new(),
            add: 0,
            del: 0,
            lines: Vec::new(),
        };
        let file_meta = ScopedDiffFileMeta {
            path: rel_path.to_string(),
            old_path: None,
            status: "untracked".into(),
            is_untracked: true,
            is_binary: false,
            is_truncated: true,
            notice: Some(notice),
            hunks: Vec::new(),
        };
        return Some((diff_file, file_meta, 0, true));
    }

    let cap = max_preview_bytes.max(1);
    let file = fs::File::open(&full_path).ok()?;
    let mut buf = Vec::with_capacity((file_size as usize).min(cap + 1));
    file.take((cap + 1) as u64).read_to_end(&mut buf).ok()?;

    let truncated_bytes = buf.len() > cap;
    if truncated_bytes {
        buf.truncate(cap);
    }

    let probe_len = buf.len().min(8192);
    let is_binary = buf[..probe_len].contains(&0);

    if is_binary {
        let notice = format!(
            "新增未追踪二进制文件 {short}（{}），已跳过文本预览",
            format_bytes_human(file_size as usize)
        );
        let diff_file = DiffFile {
            path: rel_path.to_string(),
            short: short.clone(),
            summary: format!("新增未追踪二进制文件 {short}（{file_size} B）"),
            worker_id: String::new(),
            add: 0,
            del: 0,
            lines: Vec::new(),
        };
        let file_meta = ScopedDiffFileMeta {
            path: rel_path.to_string(),
            old_path: None,
            status: "untracked".into(),
            is_untracked: true,
            is_binary: true,
            is_truncated: false,
            notice: Some(notice),
            hunks: Vec::new(),
        };
        return Some((diff_file, file_meta, 0, false));
    }

    let text = match std::str::from_utf8(&buf) {
        Ok(valid) => valid.to_string(),
        Err(err) if truncated_bytes && err.valid_up_to() > 0 => {
            String::from_utf8_lossy(&buf[..err.valid_up_to()]).into_owned()
        }
        Err(_) => {
            let notice = format!(
                "新增未追踪二进制文件 {short}（{}），已跳过文本预览",
                format_bytes_human(file_size as usize)
            );
            let diff_file = DiffFile {
                path: rel_path.to_string(),
                short: short.clone(),
                summary: format!("新增未追踪二进制文件 {short}（{file_size} B）"),
                worker_id: String::new(),
                add: 0,
                del: 0,
                lines: Vec::new(),
            };
            let file_meta = ScopedDiffFileMeta {
                path: rel_path.to_string(),
                old_path: None,
                status: "untracked".into(),
                is_untracked: true,
                is_binary: true,
                is_truncated: false,
                notice: Some(notice),
                hunks: Vec::new(),
            };
            return Some((diff_file, file_meta, 0, false));
        }
    };

    let ends_with_newline = text.ends_with('\n');
    let mut lines = Vec::new();
    let mut truncated_lines = false;
    let mut retained_bytes = 0usize;
    for (idx, raw_line) in text.lines().enumerate() {
        if idx >= MAX_UNTRACKED_PREVIEW_LINES {
            truncated_lines = true;
            break;
        }
        let clean = raw_line.trim_end_matches('\r');
        let code = format!("+{clean}");
        retained_bytes += code.len() + 1;
        lines.push(DiffLine {
            ln: (idx as i64) + 1,
            kind: "add".into(),
            code,
        });
    }

    let add = lines.len() as i64;
    let is_truncated = truncated_bytes || truncated_lines;
    let notice = if is_truncated {
        Some(format!(
            "未追踪文件 {short} 体积或行数超出预览上限（{}），已截断显示前 {add} 行",
            format_bytes_human(file_size as usize)
        ))
    } else {
        None
    };

    let summary = if add == 0 {
        format!("新增未追踪文件 {short}（空文件，+0 行）")
    } else if is_truncated {
        format!("新增未追踪文件 {short}（+{add}+ 行，已截断预览）")
    } else {
        format!("新增未追踪文件 {short}（+{add} 行）")
    };

    let mut hunks = Vec::new();
    if add > 0 && !is_truncated {
        let header = format!("@@ -0,0 +1,{add} @@");
        let mut patch = format!(
            "diff --git a/{rel_path} b/{rel_path}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel_path}\n{header}\n"
        );
        for l in &lines {
            patch.push_str(&l.code);
            patch.push('\n');
        }
        if !ends_with_newline {
            patch.push_str("\\ No newline at end of file\n");
        }
        hunks.push(DiffHunkMeta {
            index: 0,
            header,
            old_start: 0,
            old_count: 0,
            new_start: 1,
            new_count: add,
            context: None,
            add,
            del: 0,
            patch,
        });
    }

    let diff_file = DiffFile {
        path: rel_path.to_string(),
        short,
        summary,
        worker_id: String::new(),
        add,
        del: 0,
        lines,
    };
    let file_meta = ScopedDiffFileMeta {
        path: rel_path.to_string(),
        old_path: None,
        status: "untracked".into(),
        is_untracked: true,
        is_binary: false,
        is_truncated,
        notice,
        hunks,
    };
    Some((diff_file, file_meta, retained_bytes, false))
}

fn current_branch(repo_path: &Path, timeout: Duration) -> String {
    if let Ok(out) = run_git_bounded(
        repo_path,
        &["rev-parse", "--abbrev-ref", "HEAD"],
        timeout,
        Some(4096),
    ) {
        if out.status.success() {
            let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !b.is_empty() && b != "HEAD" {
                return b;
            }
        }
    }
    if let Ok(out) = run_git_bounded(
        repo_path,
        &["symbolic-ref", "--short", "HEAD"],
        timeout,
        Some(4096),
    ) {
        if out.status.success() {
            let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !b.is_empty() {
                return b;
            }
        }
    }
    "main".to_string()
}

/// Parse standard `git diff` unified diff output into structured `DiffFile` items
/// with accurate line numbers (`ln`), line kinds (`ctx` / `add` / `del`),
/// per-file addition/deletion counts, and a concise 1-line summary.
pub fn parse_unified_diff(diff_text: &str) -> Vec<DiffFile> {
    parse_unified_diff_with_hunks(diff_text)
        .into_iter()
        .map(|(df, _)| df)
        .collect()
}

/// Parse standard `git diff` unified diff output into both [`DiffFile`] and
/// [`ScopedDiffFileMeta`] (carrying exact hunk headers, line counts, and ready-to-apply patches).
pub fn parse_unified_diff_with_hunks(diff_text: &str) -> Vec<(DiffFile, ScopedDiffFileMeta)> {
    parse_unified_diff_with_limits(diff_text, DiffLimits::default(), false).items
}

/// Parse unified diff text while enforcing file count, per-file byte, and total byte caps.
pub fn parse_unified_diff_with_limits(
    diff_text: &str,
    limits: DiffLimits,
    raw_stdout_truncated: bool,
) -> BoundedDiffParseResult {
    let mut files: Vec<(DiffFile, ScopedDiffFileMeta)> = Vec::new();
    let mut omitted_files = 0usize;
    let mut total_retained_bytes = 0usize;
    let mut per_file_truncated_count = 0usize;
    let mut total_bytes_cap_hit = raw_stdout_truncated;

    struct CurrentHunk {
        index: usize,
        header: String,
        old_start: i64,
        old_count: i64,
        new_start: i64,
        new_count: i64,
        context: Option<String>,
        add: i64,
        del: i64,
        raw_lines: Vec<String>,
    }

    struct CurrentFile {
        header_old: String,
        header_new: String,
        patch_headers: Vec<String>,
        minus_path: Option<String>,
        plus_path: Option<String>,
        rename_from: Option<String>,
        rename_to: Option<String>,
        is_binary: bool,
        is_truncated: bool,
        notice: Option<String>,
        file_bytes: usize,
        per_file_cap: usize,
        is_generated: bool,
        first_hunk_ctx: Option<String>,
        add: i64,
        del: i64,
        lines: Vec<DiffLine>,
        hunks: Vec<DiffHunkMeta>,
        active_hunk: Option<CurrentHunk>,
        in_hunk: bool,
        old_ln: i64,
        new_ln: i64,
    }

    impl CurrentFile {
        fn finish_active_hunk(&mut self) {
            if let Some(hunk) = self.active_hunk.take() {
                let mut patch = String::new();
                for hdr in &self.patch_headers {
                    patch.push_str(hdr);
                    patch.push('\n');
                }
                patch.push_str(&hunk.header);
                patch.push('\n');
                for rl in &hunk.raw_lines {
                    patch.push_str(rl);
                    patch.push('\n');
                }
                self.hunks.push(DiffHunkMeta {
                    index: hunk.index,
                    header: hunk.header,
                    old_start: hunk.old_start,
                    old_count: hunk.old_count,
                    new_start: hunk.new_start,
                    new_count: hunk.new_count,
                    context: hunk.context,
                    add: hunk.add,
                    del: hunk.del,
                    patch,
                });
            }
        }

        fn into_pair(mut self) -> (DiffFile, ScopedDiffFileMeta, bool) {
            if !self.is_truncated {
                self.finish_active_hunk();
            } else {
                // Drop any incomplete active hunk so `git apply` never receives a torn patch.
                self.active_hunk = None;
            }

            let is_new = self.minus_path.as_deref() == Some("/dev/null");
            let is_deleted = self.plus_path.as_deref() == Some("/dev/null");
            let is_renamed = self.rename_from.is_some() && self.rename_to.is_some();

            let path = if let Some(ref rt) = self.rename_to {
                rt.clone()
            } else if !is_deleted {
                self.plus_path
                    .as_deref()
                    .map(strip_git_prefix)
                    .filter(|s| !s.is_empty() && *s != "/dev/null")
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| self.header_new.clone())
            } else {
                self.minus_path
                    .as_deref()
                    .map(strip_git_prefix)
                    .filter(|s| !s.is_empty() && *s != "/dev/null")
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| self.header_old.clone())
            };

            let short = Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&path)
                .to_string();

            let status = if is_renamed {
                "renamed"
            } else if is_new {
                "added"
            } else if is_deleted {
                "deleted"
            } else {
                "modified"
            };

            let notice = if self.notice.is_some() {
                self.notice
            } else if self.is_binary {
                Some(format!("二进制文件（{short}），已跳过逐行 Diff 预览"))
            } else {
                None
            };

            let mut summary = if self.is_binary {
                format!("二进制文件变更 {short}")
            } else if let (Some(rf), Some(rt)) = (&self.rename_from, &self.rename_to) {
                format!("重命名 {rf} → {rt}（+{} / -{}）", self.add, self.del)
            } else if is_new {
                format!("新增文件 {short}（+{} 行）", self.add)
            } else if is_deleted {
                format!("删除文件 {short}（-{} 行）", self.del)
            } else if let Some(ref ctx) = self.first_hunk_ctx {
                format!("修改 {short}（{ctx}，+{} / -{}）", self.add, self.del)
            } else {
                format!("更新 {short}（+{} / -{}）", self.add, self.del)
            };

            if self.is_truncated && !self.is_binary {
                summary.push_str(" · 已截断预览");
            }

            let old_path = if let Some(rf) = self.rename_from {
                Some(rf)
            } else if !self.header_old.is_empty() && self.header_old != path {
                Some(self.header_old)
            } else {
                None
            };

            let was_truncated = self.is_truncated;
            let diff_file = DiffFile {
                path: path.clone(),
                short,
                summary,
                worker_id: String::new(),
                add: self.add,
                del: self.del,
                lines: self.lines,
            };
            let meta = ScopedDiffFileMeta {
                path,
                old_path,
                status: status.to_string(),
                is_untracked: false,
                is_binary: self.is_binary,
                is_truncated: was_truncated,
                notice,
                hunks: self.hunks,
            };

            (diff_file, meta, was_truncated)
        }
    }

    let mut current: Option<CurrentFile> = None;

    for raw_line in diff_text.lines() {
        let line = raw_line.trim_end_matches('\r');

        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(done) = current.take() {
                let (df, meta, was_trunc) = done.into_pair();
                if was_trunc {
                    per_file_truncated_count += 1;
                }
                files.push((df, meta));
            }
            if files.len() >= limits.max_files {
                omitted_files += 1;
                continue;
            }
            let (old_p, new_p) = parse_diff_git_paths(rest);
            let is_gen = is_generated_or_lock_path(&new_p) || is_generated_or_lock_path(&old_p);
            let per_file_cap = if is_gen {
                limits.max_per_file_bytes.min(GENERATED_FILE_SOFT_CAP_BYTES)
            } else {
                limits.max_per_file_bytes
            };
            current = Some(CurrentFile {
                header_old: old_p,
                header_new: new_p,
                patch_headers: vec![line.to_string()],
                minus_path: None,
                plus_path: None,
                rename_from: None,
                rename_to: None,
                is_binary: false,
                is_truncated: false,
                notice: None,
                file_bytes: 0,
                per_file_cap,
                is_generated: is_gen,
                first_hunk_ctx: None,
                add: 0,
                del: 0,
                lines: Vec::new(),
                hunks: Vec::new(),
                active_hunk: None,
                in_hunk: false,
                old_ln: 0,
                new_ln: 0,
            });
            continue;
        }

        let Some(ref mut cur) = current else {
            continue;
        };

        if !cur.in_hunk {
            if let Some(p) = line.strip_prefix("--- ") {
                cur.minus_path = Some(unquote_git_path(p.trim()));
                cur.patch_headers.push(line.to_string());
                continue;
            }
            if let Some(p) = line.strip_prefix("+++ ") {
                cur.plus_path = Some(unquote_git_path(p.trim()));
                cur.patch_headers.push(line.to_string());
                continue;
            }
            if let Some(p) = line.strip_prefix("rename from ") {
                cur.rename_from = Some(unquote_git_path(p.trim()));
                cur.patch_headers.push(line.to_string());
                continue;
            }
            if let Some(p) = line.strip_prefix("rename to ") {
                cur.rename_to = Some(unquote_git_path(p.trim()));
                cur.patch_headers.push(line.to_string());
                continue;
            }
            if line.starts_with("new file mode ")
                || line.starts_with("deleted file mode ")
                || line.starts_with("old mode ")
                || line.starts_with("new mode ")
                || line.starts_with("copy from ")
                || line.starts_with("copy to ")
            {
                cur.patch_headers.push(line.to_string());
                continue;
            }
            if line.starts_with("Binary files ") || line == "GIT binary patch" {
                cur.is_binary = true;
                continue;
            }
        }

        if line.starts_with("@@ ") {
            if let Some((old_start, old_count, new_start, new_count, ctx)) =
                parse_hunk_header_full(line)
            {
                if !cur.is_truncated {
                    cur.finish_active_hunk();
                } else {
                    cur.active_hunk = None;
                }
                cur.in_hunk = true;
                cur.old_ln = old_start;
                cur.new_ln = new_start;
                if cur.first_hunk_ctx.is_none() {
                    if let Some(ref c) = ctx {
                        if !c.is_empty() {
                            cur.first_hunk_ctx = Some(c.clone());
                        }
                    }
                }
                if !cur.is_truncated {
                    let next_idx = cur.hunks.len();
                    cur.active_hunk = Some(CurrentHunk {
                        index: next_idx,
                        header: line.to_string(),
                        old_start,
                        old_count,
                        new_start,
                        new_count,
                        context: ctx,
                        add: 0,
                        del: 0,
                        raw_lines: Vec::new(),
                    });
                }
            }
            continue;
        }

        if !cur.in_hunk {
            continue;
        }

        if line.starts_with('\\') {
            // Preserve "\ No newline at end of file" in the hunk patch so `git apply` succeeds.
            if !cur.is_truncated {
                if let Some(ref mut hunk) = cur.active_hunk {
                    hunk.raw_lines.push(line.to_string());
                }
            }
            continue;
        }

        if let Some(first) = line.chars().next() {
            let line_bytes = line.len() + 1;
            if !cur.is_truncated {
                if cur.file_bytes + line_bytes > cur.per_file_cap {
                    cur.is_truncated = true;
                    cur.active_hunk = None;
                    cur.notice = Some(if cur.is_generated {
                        format!(
                            "检测到大型自动生成/锁文件，已截断预览（超过 {} 上限）",
                            format_bytes_human(cur.per_file_cap)
                        )
                    } else {
                        format!(
                            "单文件 Diff 超过 {} 上限，已截断剩余内容以保持界面流畅",
                            format_bytes_human(cur.per_file_cap)
                        )
                    });
                } else if total_retained_bytes + line_bytes > limits.max_total_bytes {
                    cur.is_truncated = true;
                    cur.active_hunk = None;
                    total_bytes_cap_hit = true;
                    cur.notice = Some(format!(
                        "总 Diff 体积超过 {} 上限，已截断后续行预览",
                        format_bytes_human(limits.max_total_bytes)
                    ));
                }
            }

            match first {
                '+' => {
                    cur.add += 1;
                    if !cur.is_truncated {
                        cur.file_bytes += line_bytes;
                        total_retained_bytes += line_bytes;
                        cur.lines.push(DiffLine {
                            ln: cur.new_ln,
                            kind: "add".into(),
                            code: line.to_string(),
                        });
                        if let Some(ref mut hunk) = cur.active_hunk {
                            hunk.add += 1;
                            hunk.raw_lines.push(line.to_string());
                        }
                    }
                    cur.new_ln += 1;
                }
                '-' => {
                    cur.del += 1;
                    if !cur.is_truncated {
                        cur.file_bytes += line_bytes;
                        total_retained_bytes += line_bytes;
                        cur.lines.push(DiffLine {
                            ln: cur.old_ln,
                            kind: "del".into(),
                            code: line.to_string(),
                        });
                        if let Some(ref mut hunk) = cur.active_hunk {
                            hunk.del += 1;
                            hunk.raw_lines.push(line.to_string());
                        }
                    }
                    cur.old_ln += 1;
                }
                ' ' => {
                    if !cur.is_truncated {
                        cur.file_bytes += line_bytes;
                        total_retained_bytes += line_bytes;
                        cur.lines.push(DiffLine {
                            ln: cur.new_ln,
                            kind: "ctx".into(),
                            code: line[1..].to_string(),
                        });
                        if let Some(ref mut hunk) = cur.active_hunk {
                            hunk.raw_lines.push(line.to_string());
                        }
                    }
                    cur.old_ln += 1;
                    cur.new_ln += 1;
                }
                _ => {}
            }
        }
    }

    if let Some(mut done) = current.take() {
        if raw_stdout_truncated && !done.is_truncated {
            done.is_truncated = true;
            done.active_hunk = None;
            done.notice = Some(format!(
                "总 Diff 体积超过 {} 上限，该文件尾部内容已截断",
                format_bytes_human(limits.max_total_bytes)
            ));
        }
        let (df, meta, was_trunc) = done.into_pair();
        if was_trunc {
            per_file_truncated_count += 1;
        }
        files.push((df, meta));
    }

    let truncated = omitted_files > 0 || total_bytes_cap_hit || per_file_truncated_count > 0;
    BoundedDiffParseResult {
        items: files,
        truncated,
        omitted_files,
        retained_bytes: total_retained_bytes,
        per_file_truncated_count,
        total_bytes_cap_hit,
    }
}

fn parse_diff_git_paths(rest: &str) -> (String, String) {
    // Handles `a/path/one b/path/two` including spaces inside paths when split on ` b/`.
    if let Some(idx) = rest.find(" b/") {
        let old_p = strip_git_prefix(&unquote_git_path(rest[..idx].trim())).to_string();
        let new_p = strip_git_prefix(&unquote_git_path(rest[idx + 1..].trim())).to_string();
        return (old_p, new_p);
    }
    let mut parts = rest.split_whitespace();
    let old_p = parts
        .next()
        .map(|s| strip_git_prefix(&unquote_git_path(s)).to_string())
        .unwrap_or_default();
    let new_p = parts
        .next()
        .map(|s| strip_git_prefix(&unquote_git_path(s)).to_string())
        .unwrap_or_else(|| old_p.clone());
    (old_p, new_p)
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn strip_git_prefix(p: &str) -> &str {
    p.strip_prefix("a/")
        .or_else(|| p.strip_prefix("b/"))
        .unwrap_or(p)
}

/// Parses `@@ -old_start[,old_count] +new_start[,new_count] @@[ optional_context]`
/// returning `(old_start, new_start, optional_context)`.
pub fn parse_hunk_header(line: &str) -> Option<(i64, i64, Option<String>)> {
    let (old_s, _, new_s, _, ctx) = parse_hunk_header_full(line)?;
    Some((old_s, new_s, ctx))
}

/// Parses `@@ -old_start[,old_count] +new_start[,new_count] @@[ optional_context]`
/// returning `(old_start, old_count, new_start, new_count, optional_context)`.
pub fn parse_hunk_header_full(line: &str) -> Option<(i64, i64, i64, i64, Option<String>)> {
    let after_open = line.strip_prefix("@@ ")?;
    let end_idx = after_open.find(" @@")?;
    let range_spec = &after_open[..end_idx];
    let ctx_raw = after_open[end_idx + 3..].trim();

    let mut old_range: Option<(i64, i64)> = None;
    let mut new_range: Option<(i64, i64)> = None;

    for token in range_spec.split_whitespace() {
        if let Some(rest) = token.strip_prefix('-') {
            old_range = parse_hunk_range_pair(rest);
        } else if let Some(rest) = token.strip_prefix('+') {
            new_range = parse_hunk_range_pair(rest);
        }
    }

    let (old_s, old_c) = old_range?;
    let (new_s, new_c) = new_range?;
    let ctx = if ctx_raw.is_empty() {
        None
    } else {
        Some(ctx_raw.chars().take(60).collect())
    };
    Some((old_s, old_c, new_s, new_c, ctx))
}

fn parse_hunk_range_pair(spec: &str) -> Option<(i64, i64)> {
    if let Some((start_s, count_s)) = spec.split_once(',') {
        let start = start_s.parse::<i64>().ok()?;
        let count = count_s.parse::<i64>().ok()?;
        Some((start, count))
    } else {
        let start = spec.parse::<i64>().ok()?;
        let count = if start == 0 { 0 } else { 1 };
        Some((start, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = git_cmd(dir)
            .args(args)
            .output()
            .expect("git failed to spawn");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo_with_commit(dir: &Path) {
        git_ok(dir, &["init", "-b", "main"]);
        git_ok(dir, &["config", "user.name", "Keel Test"]);
        git_ok(dir, &["config", "user.email", "test@keel.local"]);
        fs::write(
            dir.join("app.rs"),
            "fn one() {\n    println!(\"1\");\n}\n\nfn two() {\n    println!(\"2\");\n}\n",
        )
        .unwrap();
        git_ok(dir, &["add", "."]);
        git_ok(dir, &["commit", "-m", "initial"]);
    }

    #[test]
    fn test_untracked_files_included_in_diff_summary_and_scoped_diffs() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        init_repo_with_commit(repo);

        // Create an ignored file and a real untracked file
        fs::write(repo.join(".gitignore"), "ignored.log\n")?;
        git_ok(repo, &["add", ".gitignore"]);
        git_ok(repo, &["commit", "-m", "add gitignore"]);

        fs::write(repo.join("ignored.log"), "should not show\n")?;
        fs::create_dir_all(repo.join("src"))?;
        fs::write(
            repo.join("src/new_helper.rs"),
            "pub fn helper() -> i32 {\n    42\n}\n",
        )?;

        // 1. Default run_git_diff / git_diff_summary includes the untracked file, ignores .gitignore
        let summary = run_git_diff(repo)?;
        assert!(summary.is_dirty);
        assert_eq!(summary.files.len(), 1);
        assert_eq!(summary.files[0].path, "src/new_helper.rs");
        assert_eq!(summary.files[0].add, 3);
        assert_eq!(summary.files[0].del, 0);
        assert!(summary.files[0].summary.starts_with("新增"));
        assert_eq!(summary.files[0].lines[0].code, "+pub fn helper() -> i32 {");
        assert_eq!(summary.total_add, 3);

        // 2. Unstaged scope includes untracked; staged scope does NOT
        let unstaged = git_diff_scoped_detailed(repo, "unstaged", None)?;
        assert!(!unstaged.truncated);
        assert_eq!(unstaged.omitted_files, 0);
        assert_eq!(unstaged.diff.files.len(), 1);
        assert!(unstaged.file_meta[0].is_untracked);
        assert_eq!(unstaged.file_meta[0].status, "untracked");
        assert_eq!(unstaged.file_meta[0].hunks.len(), 1);

        let staged = git_diff_scoped_detailed(repo, "staged", None)?;
        assert!(staged.diff.files.is_empty());
        assert!(!staged.diff.is_dirty);

        // 3. Modify tracked file & stage one file to verify staged vs unstaged separation
        fs::write(
            repo.join("app.rs"),
            "fn one() {\n    println!(\"1-staged\");\n}\n\nfn two() {\n    println!(\"2\");\n}\n",
        )?;
        git_ok(repo, &["add", "app.rs"]);
        fs::write(
            repo.join("app.rs"),
            "fn one() {\n    println!(\"1-staged\");\n}\n\nfn two() {\n    println!(\"2-unstaged\");\n}\n",
        )?;

        let staged2 = git_diff_scoped_detailed(repo, "staged", None)?;
        assert_eq!(staged2.diff.files.len(), 1);
        assert_eq!(staged2.diff.files[0].path, "app.rs");
        assert!(staged2.diff.files[0]
            .lines
            .iter()
            .any(|l| l.kind == "add" && l.code.contains("1-staged")));
        assert!(!staged2.diff.files[0]
            .lines
            .iter()
            .any(|l| l.code.contains("2-unstaged")));

        let unstaged2 = git_diff_scoped_detailed(repo, "unstaged", None)?;
        assert_eq!(unstaged2.diff.files.len(), 2); // app.rs + src/new_helper.rs
        let app_unstaged = unstaged2
            .diff
            .files
            .iter()
            .find(|f| f.path == "app.rs")
            .unwrap();
        assert!(app_unstaged
            .lines
            .iter()
            .any(|l| l.kind == "add" && l.code.contains("2-unstaged")));
        assert!(!app_unstaged
            .lines
            .iter()
            .any(|l| l.kind == "add" && l.code.contains("1-staged")));

        // 4. Branch scope diff (`main...HEAD`)
        git_ok(repo, &["checkout", "-b", "feat/demo"]);
        git_ok(repo, &["add", "."]);
        git_ok(repo, &["commit", "-m", "feat commit"]);

        let branch_diff = git_diff_scoped_detailed(repo, "branch", Some("main"))?;
        assert_eq!(branch_diff.scope, "branch");
        assert_eq!(branch_diff.base_branch.as_deref(), Some("main"));
        assert_eq!(branch_diff.diff.files.len(), 2);
        assert!(branch_diff.diff.files.iter().any(|f| f.path == "app.rs"));
        assert!(branch_diff
            .diff
            .files
            .iter()
            .any(|f| f.path == "src/new_helper.rs"));

        // Verify serde serialization flattens GitDiffResponse fields cleanly
        let json_val = serde_json::to_value(&branch_diff)?;
        assert!(json_val.get("files").is_some());
        assert!(json_val.get("totalAdd").is_some());
        assert!(json_val.get("fileMeta").is_some());
        assert_eq!(json_val.get("scope").and_then(|v| v.as_str()), Some("branch"));
        assert_eq!(json_val.get("truncated").and_then(|v| v.as_bool()), Some(false));

        Ok(())
    }

    #[test]
    fn test_untracked_binary_and_invalid_scope_handling() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        init_repo_with_commit(repo);

        fs::write(repo.join("blob.bin"), [0u8, 159, 146, 150, 0, 42])?;
        let detailed = git_diff_scoped_detailed(repo, "all", None)?;
        assert_eq!(detailed.diff.files.len(), 1);
        assert_eq!(detailed.diff.files[0].path, "blob.bin");
        assert!(detailed.diff.files[0].summary.contains("二进制"));
        assert!(detailed.file_meta[0].is_untracked);
        assert!(detailed.file_meta[0].is_binary);
        assert!(detailed.file_meta[0].notice.is_some());

        let err = git_diff_scoped(repo, "bogus-scope", None)
            .expect_err("unsupported scope must error");
        assert!(err.to_string().contains("unsupported diff scope"));
        Ok(())
    }

    #[test]
    fn test_bounded_diff_enforces_file_cap_per_file_cap_and_total_cap() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        init_repo_with_commit(repo);

        // Create 6 untracked files and enforce a strict max_files = 3 limit
        for i in 0..6 {
            fs::write(repo.join(format!("file_{i}.txt")), format!("line {i}\n"))?;
        }
        let capped = git_diff_scoped_detailed_with_limits(
            repo,
            "all",
            None,
            DiffLimits {
                timeout: Duration::from_secs(5),
                max_files: 3,
                max_total_bytes: 1024 * 1024,
                max_per_file_bytes: 64 * 1024,
            },
        )?;
        assert!(capped.truncated);
        assert_eq!(capped.diff.files.len(), 3);
        assert_eq!(capped.omitted_files, 3);
        assert!(capped
            .truncation_notice
            .as_deref()
            .unwrap_or("")
            .contains("省略 3 个"));

        // Verify tracked per-file byte cap and total byte cap in parser
        let mut huge_diff = String::new();
        huge_diff.push_str(
            "diff --git a/big.rs b/big.rs\n--- a/big.rs\n+++ b/big.rs\n@@ -1,1 +1,50 @@\n",
        );
        for i in 0..50 {
            huge_diff.push_str(&format!("+let line_{i} = \"xxxxxxxxxxxxxxxxxxxxxxxxxxxx\";\n"));
        }
        huge_diff.push_str(
            "diff --git a/small.rs b/small.rs\n--- a/small.rs\n+++ b/small.rs\n@@ -1,1 +1,2 @@\n+let ok = 1;\n",
        );

        let parsed = parse_unified_diff_with_limits(
            &huge_diff,
            DiffLimits {
                timeout: Duration::from_secs(5),
                max_files: 300,
                max_total_bytes: 4096,
                max_per_file_bytes: 256,
            },
            false,
        );
        assert!(parsed.truncated);
        assert_eq!(parsed.items.len(), 2);
        assert!(parsed.items[0].1.is_truncated);
        assert!(parsed.items[0].1.notice.is_some());
        assert_eq!(parsed.items[0].0.add, 50); // line count still accurate
        assert!(parsed.items[0].0.lines.len() < 50); // lines capped
        assert!(!parsed.items[1].1.is_truncated);
        assert_eq!(parsed.items[1].0.path, "small.rs");

        // Verify total byte cap stops retaining across files
        let parsed_total = parse_unified_diff_with_limits(
            &huge_diff,
            DiffLimits {
                timeout: Duration::from_secs(5),
                max_files: 300,
                max_total_bytes: 200,
                max_per_file_bytes: 1024,
            },
            false,
        );
        assert!(parsed_total.truncated);
        assert!(parsed_total.total_bytes_cap_hit);

        Ok(())
    }

    #[test]
    fn test_subprocess_timeout_terminates_hanging_command_cleanly() {
        #[cfg(unix)]
        {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "sleep 5"]);
            let started = Instant::now();
            let err = run_command_with_limits(&mut cmd, Duration::from_millis(120), None)
                .err()
                .expect("hanging command must time out");
            assert!(
                err.to_string().contains("timed out") || err.to_string().contains("超时"),
                "unexpected error: {err}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "timeout should abort promptly"
            );
        }
    }

    #[test]
    fn test_subprocess_timeout_terminates_forked_descendants_cleanly() {
        #[cfg(unix)]
        {
            // Compound shell command prevents /bin/sh exec-optimization on macOS as well as Linux dash,
            // guaranteeing a forked child (`sleep 5`) inherits stdout/stderr pipes.
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "/bin/sleep 5; echo should_not_print"]);
            let started = Instant::now();
            let err = run_command_with_limits(&mut cmd, Duration::from_millis(120), None)
                .err()
                .expect("forked hanging command must time out");
            assert!(
                err.to_string().contains("timed out") || err.to_string().contains("超时"),
                "unexpected error: {err}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "process-group kill should release descendant pipes promptly, took {:?}",
                started.elapsed()
            );
        }
    }

    #[test]
    fn test_subprocess_stdout_cap_truncates_giant_output_cleanly() {
        #[cfg(unix)]
        {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "yes 0123456789abcdef | head -n 5000"]);
            let out = run_command_with_limits(&mut cmd, Duration::from_secs(5), Some(1024))
                .expect("stdout cap should return cleanly instead of failing");
            assert!(out.stdout_truncated);
            assert_eq!(out.stdout.len(), 1024);
        }
    }
}

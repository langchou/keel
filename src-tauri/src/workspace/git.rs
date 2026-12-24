use crate::types::{
    CreatePrRequest, CreatePrResponse, InitLocalProjectRequest, RepoWorkspace, WorktreeInfo,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub const WORKTREE_DIR_NAME: &str = ".keel-worktrees";

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

pub fn safe_branch_dir_name(branch: &str) -> String {
    let mut out = String::with_capacity(branch.len());
    for ch in branch.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let cleaned = out.replace("..", "-").trim_matches(['-', '.']).to_string();
    if cleaned.is_empty() {
        format!("wt-{}", &uuid::Uuid::new_v4().to_string()[..6])
    } else {
        cleaned
    }
}

pub fn init_local_project(req: InitLocalProjectRequest) -> Result<RepoWorkspace> {
    let slug_raw = req.slug.trim();
    if slug_raw.is_empty()
        || slug_raw.contains('/')
        || slug_raw.contains('\\')
        || slug_raw.contains("..")
    {
        bail!("invalid project slug: {:?}", req.slug);
    }

    let parent = match req.parent_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => expand_tilde(dir),
        None => dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("code"),
    };

    let project_dir = parent.join(slug_raw);
    std::fs::create_dir_all(&project_dir)
        .with_context(|| format!("create project directory {}", project_dir.display()))?;

    let should_init_git = req.init_git.unwrap_or(true);
    let mut default_branch = "main".to_string();

    if should_init_git {
        if !project_dir.join(".git").exists() {
            let init_out = Command::new("git")
                .arg("-C")
                .arg(&project_dir)
                .args(["init", "-b", "main"])
                .output()
                .context("failed to execute git init")?;

            if !init_out.status.success() {
                // Fallback for older git versions without `-b`
                let fallback = Command::new("git")
                    .arg("-C")
                    .arg(&project_dir)
                    .arg("init")
                    .output()
                    .context("failed to execute fallback git init")?;
                if !fallback.status.success() {
                    bail!(
                        "git init failed: {}",
                        String::from_utf8_lossy(&fallback.stderr).trim()
                    );
                }
                let _ = Command::new("git")
                    .arg("-C")
                    .arg(&project_dir)
                    .args(["symbolic-ref", "HEAD", "refs/heads/main"])
                    .output();
            }
        }

        let readme_path = project_dir.join("README.md");
        if !readme_path.exists() {
            std::fs::write(
                &readme_path,
                format!(
                    "# {slug_raw}\n\nInitialized by Keel (Lightweight Cross-Platform Personal ADE).\n"
                ),
            )
            .with_context(|| format!("write {}", readme_path.display()))?;
        }

        if let Ok(out) = readonly_git_cmd(&project_dir)
            .args(["symbolic-ref", "--short", "HEAD"])
            .output()
        {
            if out.status.success() {
                let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !b.is_empty() {
                    default_branch = b;
                }
            }
        }
    }

    let canonical = std::fs::canonicalize(&project_dir).unwrap_or(project_dir);
    let id = slug_raw
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string();

    Ok(RepoWorkspace {
        id: if id.is_empty() {
            slug_raw.to_lowercase()
        } else {
            id
        },
        short: slug_raw
            .chars()
            .next()
            .unwrap_or('P')
            .to_uppercase()
            .to_string(),
        name: slug_raw.to_string(),
        path: canonical.display().to_string(),
        accent: "var(--ok-ink)".into(),
        default_branch: Some(default_branch),
        firewall: false,
        created_at: Some(chrono::Utc::now().to_rfc3339()),
    })
}

pub fn list_worktrees(repo_path: &str) -> Result<Vec<WorktreeInfo>> {
    let repo = expand_tilde(repo_path);
    if !repo.exists() {
        bail!("repository path does not exist: {}", repo.display());
    }

    let out = readonly_git_cmd(&repo)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .with_context(|| format!("run git worktree list in {}", repo.display()))?;

    if !out.status.success() {
        bail!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(parse_worktree_porcelain(&stdout))
}

pub fn parse_worktree_porcelain(text: &str) -> Vec<WorktreeInfo> {
    let mut results = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_head = String::new();
    let mut cur_branch = String::new();
    let mut cur_locked = false;

    let flush = |results: &mut Vec<WorktreeInfo>,
                 path_opt: &mut Option<String>,
                 head: &mut String,
                 branch: &mut String,
                 locked: &mut bool| {
        if let Some(p) = path_opt.take() {
            let is_main = results.is_empty();
            let b = if branch.is_empty() {
                "(detached)".to_string()
            } else {
                std::mem::take(branch)
            };
            results.push(WorktreeInfo {
                path: p,
                branch: b,
                head: std::mem::take(head),
                is_main,
                locked: *locked,
            });
            *locked = false;
        }
    };

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            flush(
                &mut results,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_locked,
            );
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            flush(
                &mut results,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_locked,
            );
            cur_path = Some(p.trim().to_string());
        } else if let Some(h) = line.strip_prefix("HEAD ") {
            cur_head = h.trim().to_string();
        } else if let Some(b) = line.strip_prefix("branch ") {
            cur_branch = b
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(b.trim())
                .to_string();
        } else if line == "detached" {
            cur_branch = "(detached)".to_string();
        } else if line == "locked" || line.starts_with("locked ") {
            cur_locked = true;
        }
    }

    flush(
        &mut results,
        &mut cur_path,
        &mut cur_head,
        &mut cur_branch,
        &mut cur_locked,
    );

    results
}

pub fn create_worktree(
    repo_path: &str,
    branch: &str,
    base_ref: Option<&str>,
) -> Result<WorktreeInfo> {
    let repo = expand_tilde(repo_path);
    if !repo.exists() {
        bail!("repository path does not exist: {}", repo.display());
    }
    let clean_branch = branch.trim();
    if clean_branch.is_empty() {
        bail!("branch name cannot be empty");
    }

    let safe_dir = safe_branch_dir_name(clean_branch);
    let wt_root = repo.join(WORKTREE_DIR_NAME);
    let wt_path = wt_root.join(&safe_dir);

    // Ensure `.keel-worktrees/` is locally excluded in `.git/info/exclude` without touching `.gitignore`.
    ensure_local_git_exclude(&repo);

    // Reuse an already-mounted worktree if this path or branch is active.
    let existing = list_worktrees(repo_path).unwrap_or_default();
    let target_canon = std::fs::canonicalize(&wt_path).ok();
    for wt in &existing {
        if wt.branch == clean_branch {
            return Ok(wt.clone());
        }
        let wt_canon = std::fs::canonicalize(&wt.path).ok();
        if let Some(ref tc) = target_canon {
            if wt_canon.as_ref() == Some(tc) {
                return Ok(wt.clone());
            }
        }
    }

    std::fs::create_dir_all(&wt_root)
        .with_context(|| format!("create {}", wt_root.display()))?;

    let branch_exists = readonly_git_cmd(&repo)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{clean_branch}"),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let mut cmd = clean_git_cmd(&repo);
    cmd.args(["worktree", "add"]);
    if branch_exists {
        cmd.arg(&wt_path).arg(clean_branch);
    } else {
        cmd.arg("-b").arg(clean_branch).arg(&wt_path);
        if let Some(base) = base_ref.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg(base);
        }
    }

    let out = cmd
        .output()
        .with_context(|| format!("run git worktree add for branch {clean_branch}"))?;

    if !out.status.success() {
        bail!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let created_canon = std::fs::canonicalize(&wt_path).unwrap_or_else(|_| wt_path.clone());
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    if let Ok(updated) = list_worktrees(repo_path) {
        if let Some(found) = updated.into_iter().find(|wt| {
            wt.branch == clean_branch
                || std::fs::canonicalize(&wt.path).ok().as_deref() == Some(created_canon.as_path())
        }) {
            return Ok(found);
        }
    }

    Ok(WorktreeInfo {
        path: created_canon.display().to_string(),
        branch: clean_branch.to_string(),
        head: String::new(),
        is_main: false,
        locked: false,
    })
}

pub fn remove_worktree(repo_path: &str, worktree_path: &str, force: bool) -> Result<()> {
    let repo = expand_tilde(repo_path);
    if !repo.exists() {
        bail!("repository path does not exist: {}", repo.display());
    }
    let wt = expand_tilde(worktree_path);
    // Resolve canonical worktree path BEFORE deletion so symlinked paths (e.g. `/tmp` ->
    // `/private/tmp`) still match the canonical cache key after `git worktree remove`.
    let wt_canon = crate::workspace::git_cache::canonical_repo_key(&wt);

    let mut cmd = clean_git_cmd(&repo);
    cmd.args(["worktree", "remove"]);
    if force {
        cmd.arg("--force");
    }
    cmd.arg(&wt);

    let out = cmd
        .output()
        .with_context(|| format!("run git worktree remove {}", wt.display()))?;

    let remove_ok = out.status.success();
    let remove_err = String::from_utf8_lossy(&out.stderr).trim().to_string();

    // Always prune stale administrative worktree entries.
    let _ = clean_git_cmd(&repo)
        .args(["worktree", "prune"])
        .output();

    crate::workspace::git_cache::invalidate_git_read_cache(&wt_canon);
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);

    if !remove_ok && wt.exists() {
        return Err(anyhow!("git worktree remove failed: {remove_err}"));
    }

    // If we removed the last worktree inside `.keel-worktrees/`,
    // clean up the now-empty container directory (no-op if any siblings remain).
    if let Some(parent) = wt.parent() {
        let parent_canon = std::fs::canonicalize(parent).ok();
        let candidate = repo.join(WORKTREE_DIR_NAME);
        let same_dir = parent == candidate
            || (parent_canon.is_some() && std::fs::canonicalize(&candidate).ok() == parent_canon);
        if same_dir {
            let _ = std::fs::remove_dir(parent);
        }
    }

    Ok(())
}

pub fn create_pr(req: CreatePrRequest) -> Result<CreatePrResponse> {
    let repo = expand_tilde(&req.repo_path);
    if !repo.exists() {
        bail!("本地项目目录不存在：{}", repo.display());
    }

    let gh_bin = resolve_gh_binary();
    let Some(gh_path) = gh_bin else {
        bail!("未检测到 GitHub CLI (`gh`)。请先安装 `gh` 并执行 `gh auth login` 后再创建 PR。");
    };

    let remotes = readonly_git_cmd(&repo)
        .arg("remote")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    if remotes.is_empty() {
        bail!(
            "仓库 {} 尚未配置 Git 远端（`git remote` 为空），无法创建 PR。",
            repo.display()
        );
    }

    // Non-interactive auth check so we never block on TTY prompts.
    let auth_status = Command::new(&gh_path)
        .args(["auth", "status"])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output();

    let authed = auth_status
        .as_ref()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !authed {
        let auth_msg = auth_status
            .ok()
            .map(|o| {
                let s = String::from_utf8_lossy(&o.stderr).trim().to_string();
                if s.is_empty() {
                    String::from_utf8_lossy(&o.stdout).trim().to_string()
                } else {
                    s
                }
            })
            .unwrap_or_default();
        bail!("GitHub CLI (`gh`) 尚未完成认证，请先运行 `gh auth login`。\n{auth_msg}");
    }

    let mut cmd = Command::new(&gh_path);
    cmd.current_dir(&repo)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["pr", "create", "--title", &req.title, "--body", &req.body]);

    if let Some(base) = req.base_branch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["--base", base]);
    }
    if let Some(head) = req.head_branch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["--head", head]);
    }
    if req.draft.unwrap_or(false) {
        cmd.arg("--draft");
    }

    let out = cmd
        .output()
        .with_context(|| "执行 `gh pr create` 失败".to_string())?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let combined = match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout.clone(),
        (true, false) => stderr.clone(),
        (true, true) => String::new(),
    };

    if out.status.success() {
        let url = extract_pr_url(&combined).unwrap_or_default();
        let pr_number = extract_pr_number(&url);
        Ok(CreatePrResponse {
            pr_number,
            url,
            command_output: combined,
            simulated: false,
        })
    } else {
        bail!("`gh pr create` 执行失败：\n{combined}")
    }
}

fn resolve_gh_binary() -> Option<PathBuf> {
    if let Ok(p) = which::which("gh") {
        return Some(p);
    }
    for candidate in ["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh"] {
        let p = PathBuf::from(candidate);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn extract_pr_url(output: &str) -> Option<String> {
    for token in output.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '<' | '>' | '"' | '\'' | ',' | '.'));
        if (cleaned.starts_with("https://") || cleaned.starts_with("http://"))
            && cleaned.contains("/pull/")
        {
            return Some(cleaned.to_string());
        }
    }
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            return Some(trimmed.to_string());
        }
    }
    None
}

pub fn extract_pr_number(url: &str) -> Option<i64> {
    let idx = url.rfind("/pull/")?;
    let tail = &url[idx + "/pull/".len()..];
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<i64>().ok()
    }
}

fn ensure_local_git_exclude(repo: &Path) {
    let Ok(out) = readonly_git_cmd(repo)
        .args(["rev-parse", "--git-common-dir"])
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        return;
    }
    let common_dir = if Path::new(&raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        repo.join(raw)
    };
    let info_dir = common_dir.join("info");
    let _ = std::fs::create_dir_all(&info_dir);
    let exclude = info_dir.join("exclude");
    let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
    let mut next = existing;
    let mut changed = false;

    let entry = format!("{WORKTREE_DIR_NAME}/");
    if !next.lines().any(|l| l.trim() == entry) {
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(&entry);
        next.push('\n');
        changed = true;
    }

    if changed {
        let _ = std::fs::write(&exclude, next);
    }
}

/* ── Feature B & G: Stage/Unstage/Discard, Commit/Branch/Push, Worktree Status/Merge/Prune ── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitResult {
    pub commit_oid: String,
    pub short_oid: String,
    pub branch: String,
    pub summary: String,
    pub files_changed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchInfo {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    pub head_oid: String,
    pub ahead: i64,
    pub behind: i64,
    pub last_commit_subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushResult {
    pub ok: bool,
    pub remote: String,
    pub branch: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRichStatus {
    pub path: String,
    pub branch: String,
    pub head: String,
    pub is_main: bool,
    pub locked: bool,
    pub prunable: bool,
    pub missing: bool,
    pub dirty_count: usize,
    pub staged_count: usize,
    pub unstaged_count: usize,
    pub untracked_count: usize,
    pub ahead: i64,
    pub behind: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMergeResult {
    pub ok: bool,
    pub source_branch: String,
    pub target_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit_oid: Option<String>,
    pub fast_forward: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePruneResult {
    pub ok: bool,
    pub pruned_count: usize,
    pub pruned_entries: Vec<String>,
    pub output: String,
}

fn clean_git_cmd(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["-c", "core.quotepath=false"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

/// Read-only `git` command helper that disables optional index locking (`GIT_OPTIONAL_LOCKS=0`)
/// and interactive terminal prompts (`GIT_TERMINAL_PROMPT=0`) so background status/diff probes
/// never race with active `git commit` or worktree operations for `.git/index.lock`.
fn readonly_git_cmd(repo: &Path) -> Command {
    let mut cmd = clean_git_cmd(repo);
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd
}

fn run_git_with_stdin(repo: &Path, args: &[&str], stdin_data: &str) -> Result<Output> {
    let mut cmd = clean_git_cmd(repo);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawn git {}", args.join(" ")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(stdin_data.as_bytes())?;
    }
    child
        .wait_with_output()
        .with_context(|| format!("wait for git {}", args.join(" ")))
}

fn validate_repo_dir(repo_path: &str) -> Result<PathBuf> {
    let repo = expand_tilde(repo_path);
    if !repo.exists() {
        bail!("repository path does not exist: {}", repo.display());
    }
    if !repo.is_dir() {
        bail!("repository path is not a directory: {}", repo.display());
    }
    Ok(repo)
}

fn validate_rel_path(rel_path: &str) -> Result<String> {
    if rel_path.trim().is_empty() || rel_path.contains('\0') {
        bail!("file path cannot be empty");
    }
    let normalized = rel_path.replace('\\', "/");
    let p = Path::new(&normalized);
    if p.is_absolute() {
        bail!("file path must be relative to repository root: {rel_path:?}");
    }
    let mut segments = Vec::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s == ".git" {
                    bail!("refusing to operate on internal .git path: {rel_path:?}");
                }
                segments.push(s.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("invalid path traversal outside repository root: {rel_path:?}");
            }
        }
    }
    if segments.is_empty() {
        bail!("file path resolved to repository root: {rel_path:?}");
    }
    Ok(segments.join("/"))
}

fn validate_branch_name(branch: &str) -> Result<String> {
    let clean = branch.trim();
    if clean.is_empty()
        || clean.starts_with('-')
        || clean.starts_with('/')
        || clean.ends_with('/')
        || clean.ends_with('.')
        || clean.ends_with(".lock")
        || clean.contains("..")
        || clean.contains("@{")
        || clean.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
    {
        bail!("invalid git branch name: {branch:?}");
    }
    Ok(clean.to_string())
}

fn normalize_patch_text(patch_text: &str) -> Result<String> {
    if patch_text.trim().is_empty() {
        bail!("patch text cannot be empty");
    }
    let mut normalized = patch_text.replace("\r\n", "\n");
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    Ok(normalized)
}

fn has_head_commit(repo: &Path) -> bool {
    readonly_git_cmd(repo)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn git_ref_exists(repo: &Path, rev: &str) -> bool {
    let spec = format!("{rev}^{{commit}}");
    readonly_git_cmd(repo)
        .args(["rev-parse", "--verify", "--quiet", &spec])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn current_branch_name(repo: &Path) -> String {
    if let Ok(out) = readonly_git_cmd(repo)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
    {
        if out.status.success() {
            let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !b.is_empty() && b != "HEAD" {
                return b;
            }
        }
    }
    if let Ok(out) = readonly_git_cmd(repo)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
    {
        if out.status.success() {
            let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !b.is_empty() {
                return b;
            }
        }
    }
    "(detached)".to_string()
}

/// Stages a single file (added, modified, untracked, or deleted) into the Git index.
pub fn stage_file(repo_path: &str, rel_path: &str) -> Result<()> {
    let repo = validate_repo_dir(repo_path)?;
    let clean_rel = validate_rel_path(rel_path)?;

    let out = clean_git_cmd(&repo)
        .args(["add", "-A", "--", &clean_rel])
        .output()
        .with_context(|| format!("run git add -A -- {clean_rel}"))?;
    if !out.status.success() {
        bail!(
            "git add failed for `{clean_rel}`: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    Ok(())
}

/// Unstages a single file from the Git index while preserving working-tree edits.
pub fn unstage_file(repo_path: &str, rel_path: &str) -> Result<()> {
    let repo = validate_repo_dir(repo_path)?;
    let clean_rel = validate_rel_path(rel_path)?;

    let out = if has_head_commit(&repo) {
        clean_git_cmd(&repo)
            .args(["reset", "-q", "HEAD", "--", &clean_rel])
            .output()
            .with_context(|| format!("run git reset HEAD -- {clean_rel}"))?
    } else {
        clean_git_cmd(&repo)
            .args(["rm", "--cached", "--quiet", "--ignore-unmatch", "--", &clean_rel])
            .output()
            .with_context(|| format!("run git rm --cached -- {clean_rel}"))?
    };

    if !out.status.success() {
        bail!(
            "git unstage failed for `{clean_rel}`: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    Ok(())
}

/// Stages an individual unified diff hunk patch into the index (`git apply --cached`).
pub fn stage_hunk(repo_path: &str, patch_text: &str) -> Result<()> {
    let repo = validate_repo_dir(repo_path)?;
    let patch = normalize_patch_text(patch_text)?;

    let out = run_git_with_stdin(
        &repo,
        &["apply", "--cached", "--recount", "--whitespace=nowarn", "-"],
        &patch,
    )?;
    if !out.status.success() {
        bail!(
            "git stage hunk failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    Ok(())
}

/// Unstages an individual unified diff hunk patch from the index (`git apply --cached --reverse`).
pub fn unstage_hunk(repo_path: &str, patch_text: &str) -> Result<()> {
    let repo = validate_repo_dir(repo_path)?;
    let patch = normalize_patch_text(patch_text)?;

    let out = run_git_with_stdin(
        &repo,
        &[
            "apply",
            "--cached",
            "--reverse",
            "--recount",
            "--whitespace=nowarn",
            "-",
        ],
        &patch,
    )?;
    if !out.status.success() {
        bail!(
            "git unstage hunk failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    Ok(())
}

/// Discards working-tree changes for a single file:
/// - When `is_untracked` is `true`, verifies the file is untracked and deletes it cleanly.
/// - When `is_untracked` is `false`, runs `git checkout -- <path>`.
pub fn discard_file(repo_path: &str, rel_path: &str, is_untracked: bool) -> Result<()> {
    let repo = validate_repo_dir(repo_path)?;
    let clean_rel = validate_rel_path(rel_path)?;

    if is_untracked {
        let tracked = readonly_git_cmd(&repo)
            .args(["ls-files", "--error-unmatch", "--", &clean_rel])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if tracked {
            bail!("refusing to delete tracked file `{clean_rel}` with is_untracked=true");
        }

        let full_path = repo.join(&clean_rel);
        let Ok(meta) = std::fs::symlink_metadata(&full_path) else {
            return Ok(());
        };
        if meta.is_dir() && !meta.file_type().is_symlink() {
            bail!("refusing to recursively delete directory `{clean_rel}`");
        }

        // Verify parent directory resolves inside the repository root (defends against symlink escape).
        let canonical_repo = std::fs::canonicalize(&repo).unwrap_or_else(|_| repo.clone());
        if let Some(parent) = full_path.parent() {
            let canonical_parent = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            if !canonical_parent.starts_with(&canonical_repo) {
                bail!("refusing to delete file outside repository root: `{clean_rel}`");
            }
        }

        std::fs::remove_file(&full_path)
            .with_context(|| format!("delete untracked file `{clean_rel}`"))?;
        prune_empty_dirs(full_path.parent(), &repo);
        crate::workspace::git_cache::invalidate_git_read_cache(&repo);
        return Ok(());
    }

    let out = clean_git_cmd(&repo)
        .args(["checkout", "--", &clean_rel])
        .output()
        .with_context(|| format!("run git checkout -- {clean_rel}"))?;
    if !out.status.success() {
        bail!(
            "git checkout -- `{clean_rel}` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    Ok(())
}

/// Discards a single unified diff hunk from the working tree (`git apply --reverse`).
pub fn discard_hunk(repo_path: &str, patch_text: &str) -> Result<()> {
    let repo = validate_repo_dir(repo_path)?;
    let patch = normalize_patch_text(patch_text)?;

    let out = run_git_with_stdin(
        &repo,
        &["apply", "--reverse", "--recount", "--whitespace=nowarn", "-"],
        &patch,
    )?;
    if !out.status.success() {
        bail!(
            "git discard hunk failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);
    Ok(())
}

/// Commits currently staged changes (optionally running `git add -A` first when `stage_all` is `true`).
pub fn commit_staged(
    repo_path: &str,
    message: &str,
    stage_all: bool,
) -> Result<GitCommitResult> {
    let repo = validate_repo_dir(repo_path)?;
    let clean_msg = message.trim();
    if clean_msg.is_empty() {
        bail!("提交信息不能为空");
    }

    if stage_all {
        let add_out = clean_git_cmd(&repo)
            .args(["add", "-A"])
            .output()
            .context("run git add -A before commit")?;
        if !add_out.status.success() {
            bail!(
                "git add -A failed: {}",
                String::from_utf8_lossy(&add_out.stderr).trim()
            );
        }
    }

    let staged_names_out = readonly_git_cmd(&repo)
        .args(["diff", "--cached", "--name-only", "-z"])
        .output()
        .context("inspect staged files before commit")?;
    let files_changed = if staged_names_out.status.success() {
        staged_names_out
            .stdout
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .count()
    } else {
        0
    };

    if files_changed == 0 {
        bail!("没有可提交的已暂存改动（请先暂存文件或勾选「暂存全部」）");
    }

    let commit_out = clean_git_cmd(&repo)
        .args(["commit", "-m", clean_msg])
        .output()
        .context("run git commit")?;
    if !commit_out.status.success() {
        let stderr = String::from_utf8_lossy(&commit_out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&commit_out.stdout).trim().to_string();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        bail!("git commit 失败：{detail}");
    }

    crate::workspace::git_cache::invalidate_git_read_cache(&repo);

    let commit_oid = readonly_git_cmd(&repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let short_oid = readonly_git_cmd(&repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| commit_oid.chars().take(7).collect());
    let branch = current_branch_name(&repo);
    let summary = clean_msg.lines().next().unwrap_or(clean_msg).to_string();

    Ok(GitCommitResult {
        commit_oid,
        short_oid,
        branch,
        summary,
        files_changed,
    })
}

/// Lists local and remote branches with current marker, upstream, ahead/behind, and last commit subject.
pub fn list_branches(repo_path: &str) -> Result<Vec<GitBranchInfo>> {
    let repo = validate_repo_dir(repo_path)?;

    let out = readonly_git_cmd(&repo)
        .args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(HEAD)%09%(refname:short)%09%(refname)%09%(upstream:short)%09%(objectname:short)%09%(upstream:track,nobracket)%09%(contents:subject)",
            "refs/heads",
            "refs/remotes",
        ])
        .output()
        .with_context(|| format!("run git for-each-ref in {}", repo.display()))?;

    if !out.status.success() {
        bail!(
            "git list branches failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut branches = Vec::new();

    for raw in stdout.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.splitn(7, '\t').collect();
        if cols.len() < 5 {
            continue;
        }
        let is_current = cols[0].trim() == "*";
        let name = cols[1].trim().to_string();
        let full_ref = cols[2].trim();
        if full_ref.ends_with("/HEAD") || name.is_empty() {
            continue;
        }
        let is_remote = full_ref.starts_with("refs/remotes/");
        let upstream = cols
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let head_oid = cols[4].trim().to_string();
        let track = cols.get(5).copied().unwrap_or("");
        let (ahead, behind) = parse_upstream_track(track);
        let last_commit_subject = cols.get(6).copied().unwrap_or("").trim().to_string();

        branches.push(GitBranchInfo {
            name,
            is_current,
            is_remote,
            upstream,
            head_oid,
            ahead,
            behind,
            last_commit_subject,
        });
    }

    // Unborn repository with zero commits: still report the initial branch cleanly.
    if branches.is_empty() {
        let unborn = current_branch_name(&repo);
        if unborn != "(detached)" {
            branches.push(GitBranchInfo {
                name: unborn,
                is_current: true,
                is_remote: false,
                upstream: None,
                head_oid: String::new(),
                ahead: 0,
                behind: 0,
                last_commit_subject: String::new(),
            });
        }
    }

    branches.sort_by(|a, b| {
        b.is_current
            .cmp(&a.is_current)
            .then_with(|| a.is_remote.cmp(&b.is_remote))
    });

    Ok(branches)
}

/// Checks out an existing branch or creates and switches to a new branch (`create_new = true`).
pub fn checkout_branch(
    repo_path: &str,
    branch: &str,
    create_new: bool,
) -> Result<GitBranchInfo> {
    let repo = validate_repo_dir(repo_path)?;
    let clean_branch = validate_branch_name(branch)?;

    let mut cmd = clean_git_cmd(&repo);
    if create_new {
        cmd.args(["checkout", "-b", &clean_branch]);
    } else {
        cmd.args(["checkout", &clean_branch]);
    }

    let out = cmd
        .output()
        .with_context(|| format!("run git checkout for branch {clean_branch}"))?;
    if !out.status.success() {
        bail!(
            "git checkout `{clean_branch}` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    crate::workspace::git_cache::invalidate_git_read_cache(&repo);

    if let Ok(list) = list_branches(repo_path) {
        if let Some(cur) = list.into_iter().find(|b| b.is_current) {
            return Ok(cur);
        }
    }

    Ok(GitBranchInfo {
        name: clean_branch,
        is_current: true,
        is_remote: false,
        upstream: None,
        head_oid: String::new(),
        ahead: 0,
        behind: 0,
        last_commit_subject: String::new(),
    })
}

/// Pushes the current branch to a remote (auto-detecting configured remote or `origin`).
pub fn push_current_branch(
    repo_path: &str,
    remote: Option<&str>,
    set_upstream: bool,
) -> Result<GitPushResult> {
    let repo = validate_repo_dir(repo_path)?;
    let branch = current_branch_name(&repo);
    if branch.is_empty() || branch == "(detached)" {
        bail!("当前处于游离 HEAD 状态，无法推送分支");
    }

    let remote_name = if let Some(explicit) = remote.map(str::trim).filter(|s| !s.is_empty()) {
        if explicit.starts_with('-') || explicit.chars().any(char::is_whitespace) {
            bail!("invalid git remote name: {explicit:?}");
        }
        explicit.to_string()
    } else {
        let configured = readonly_git_cmd(&repo)
            .args(["config", "--get", &format!("branch.{branch}.remote")])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());

        if let Some(cfg) = configured {
            cfg
        } else {
            let remotes_out = readonly_git_cmd(&repo)
                .arg("remote")
                .output()
                .context("list git remotes")?;
            let remotes: Vec<String> = String::from_utf8_lossy(&remotes_out.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if remotes.is_empty() {
                bail!("仓库尚未配置 Git 远端（`git remote` 为空），无法推送");
            }
            if remotes.iter().any(|r| r == "origin") {
                "origin".to_string()
            } else {
                remotes[0].clone()
            }
        }
    };

    let mut cmd = clean_git_cmd(&repo);
    cmd.arg("push");
    if set_upstream {
        cmd.arg("-u");
    }
    cmd.arg(&remote_name).arg(&branch);

    let out = cmd
        .output()
        .with_context(|| format!("run git push {remote_name} {branch}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let combined = match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => String::new(),
    };

    if !out.status.success() {
        bail!("git push 失败：{combined}");
    }

    crate::workspace::git_cache::invalidate_git_read_cache(&repo);

    Ok(GitPushResult {
        ok: true,
        remote: remote_name,
        branch,
        output: combined,
    })
}

/// Returns rich status for every worktree in the repository (dirty counts + ahead/behind),
/// coalesced across concurrent callers via Singleflight with a 1500ms lightweight cache.
pub fn worktree_rich_status(repo_path: &str) -> Result<Vec<WorktreeRichStatus>> {
    let repo = validate_repo_dir(repo_path)?;
    crate::workspace::git_cache::worktree_rich_status_cache()
        .get_or_compute(&repo, || worktree_rich_status_uncached(&repo))
}

fn worktree_rich_status_uncached(repo: &Path) -> Result<Vec<WorktreeRichStatus>> {
    let out = readonly_git_cmd(repo)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .with_context(|| format!("run git worktree list in {}", repo.display()))?;
    if !out.status.success() {
        bail!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let raw_entries = parse_worktree_porcelain_extended(&String::from_utf8_lossy(&out.stdout));
    let main_branch = raw_entries
        .iter()
        .find(|w| w.is_main)
        .map(|w| w.branch.clone())
        .filter(|b| !b.is_empty() && b != "(detached)")
        .unwrap_or_else(|| "main".to_string());

    let mut results = Vec::with_capacity(raw_entries.len());
    for entry in raw_entries {
        let wt_dir = PathBuf::from(&entry.path);
        if !wt_dir.exists() {
            results.push(WorktreeRichStatus {
                path: entry.path,
                branch: entry.branch,
                head: entry.head,
                is_main: entry.is_main,
                locked: entry.locked,
                prunable: true,
                missing: true,
                dirty_count: 0,
                staged_count: 0,
                unstaged_count: 0,
                untracked_count: 0,
                ahead: 0,
                behind: 0,
                upstream: None,
            });
            continue;
        }

        let (dirty_count, staged_count, unstaged_count, untracked_count) =
            inspect_worktree_dirty_counts(&wt_dir);
        let (upstream, ahead, behind) =
            inspect_worktree_ahead_behind(&wt_dir, entry.is_main, &entry.branch, &main_branch);

        results.push(WorktreeRichStatus {
            path: entry.path,
            branch: entry.branch,
            head: entry.head,
            is_main: entry.is_main,
            locked: entry.locked,
            prunable: entry.prunable,
            missing: false,
            dirty_count,
            staged_count,
            unstaged_count,
            untracked_count,
            ahead,
            behind,
            upstream,
        });
    }

    Ok(results)
}

/// Merges a worktree feature `branch` back into `target_branch` (defaulting to the main worktree's branch).
///
/// Safety guards:
/// - Refuses if `branch == target_branch`.
/// - Refuses if the target worktree has uncommitted changes.
/// - Automatically runs `git merge --abort` on merge conflict so the repository is never left half-merged.
pub fn worktree_merge_back(
    repo_path: &str,
    branch: &str,
    target_branch: Option<&str>,
) -> Result<WorktreeMergeResult> {
    worktree_merge_back_with_default(repo_path, branch, target_branch, None)
}

/// Merges a worktree feature `branch` back into `target_branch`, consulting `preferred_default_branch`
/// (e.g. `ExtendedAppSettings.default_base_branch`) when `target_branch` is `None` before falling back
/// to the main worktree's branch / `"main"` / `"master"`.
pub fn worktree_merge_back_with_default(
    repo_path: &str,
    branch: &str,
    target_branch: Option<&str>,
    preferred_default_branch: Option<&str>,
) -> Result<WorktreeMergeResult> {
    let repo = validate_repo_dir(repo_path)?;
    let source_branch = validate_branch_name(branch)?;

    if !git_ref_exists(&repo, &format!("refs/heads/{source_branch}")) {
        bail!("源分支 `{source_branch}` 不存在");
    }

    let worktrees = list_worktrees(repo_path)?;
    let main_wt = worktrees
        .iter()
        .find(|w| w.is_main)
        .map(|w| PathBuf::from(&w.path))
        .unwrap_or_else(|| repo.clone());

    let resolved_target = if let Some(tb) = target_branch.map(str::trim).filter(|s| !s.is_empty()) {
        validate_branch_name(tb)?
    } else if let Some(pref) = preferred_default_branch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| validate_branch_name(raw).ok())
        .filter(|b| *b != source_branch && git_ref_exists(&repo, &format!("refs/heads/{b}")))
    {
        pref
    } else {
        let cur = current_branch_name(&main_wt);
        if cur != "(detached)" && cur != source_branch {
            cur
        } else if git_ref_exists(&repo, "refs/heads/main") {
            "main".to_string()
        } else if git_ref_exists(&repo, "refs/heads/master") {
            "master".to_string()
        } else if cur != "(detached)" {
            cur
        } else {
            bail!("无法自动确定合并目标分支，请显式指定 targetBranch");
        }
    };

    if source_branch == resolved_target {
        bail!("源分支与目标分支相同（`{source_branch}`），无需合并");
    }

    if !git_ref_exists(&repo, &format!("refs/heads/{resolved_target}")) {
        bail!("目标分支 `{resolved_target}` 不存在");
    }

    // Choose the worktree that already has `target_branch` checked out, or switch main worktree cleanly.
    let target_wt_dir = if let Some(existing) = worktrees.iter().find(|w| w.branch == resolved_target) {
        PathBuf::from(&existing.path)
    } else {
        let (dirty, _, _, _) = inspect_worktree_dirty_counts(&main_wt);
        if dirty > 0 {
            bail!("主干工作区存在 {dirty} 处未提交改动，请先提交或暂存后再切换并合并");
        }
        let co = clean_git_cmd(&main_wt)
            .args(["checkout", &resolved_target])
            .output()
            .with_context(|| format!("checkout target branch {resolved_target}"))?;
        if !co.status.success() {
            bail!(
                "切换到目标分支 `{resolved_target}` 失败：{}",
                String::from_utf8_lossy(&co.stderr).trim()
            );
        }
        crate::workspace::git_cache::invalidate_git_read_cache(&main_wt);
        main_wt
    };

    let (target_dirty, _, _, _) = inspect_worktree_dirty_counts(&target_wt_dir);
    if target_dirty > 0 {
        bail!(
            "目标分支 `{resolved_target}` 工作区存在 {target_dirty} 处未提交改动，请先清理后再合并"
        );
    }

    let merge_out = clean_git_cmd(&target_wt_dir)
        .args(["merge", "--no-edit", &source_branch])
        .output()
        .with_context(|| format!("run git merge {source_branch} into {resolved_target}"))?;

    let stdout = String::from_utf8_lossy(&merge_out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&merge_out.stderr).trim().to_string();

    if !merge_out.status.success() {
        // Abort cleanly so we never leave conflict markers behind on failure.
        let _ = clean_git_cmd(&target_wt_dir)
            .args(["merge", "--abort"])
            .output();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        bail!("合并 `{source_branch}` 到 `{resolved_target}` 时发生冲突，已自动中止合并：\n{detail}");
    }

    crate::workspace::git_cache::invalidate_git_read_cache(&target_wt_dir);
    crate::workspace::git_cache::invalidate_git_read_cache(&repo);

    let merge_commit_oid = readonly_git_cmd(&target_wt_dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let fast_forward = stdout.contains("Fast-forward") || stdout.contains("Already up to date");
    let message = if stdout.contains("Already up to date") {
        format!("`{resolved_target}` 已包含 `{source_branch}` 的全部提交")
    } else if fast_forward {
        format!("已通过 Fast-forward 将 `{source_branch}` 合并回 `{resolved_target}`")
    } else {
        format!("已将 `{source_branch}` 合并回 `{resolved_target}`")
    };

    Ok(WorktreeMergeResult {
        ok: true,
        source_branch,
        target_branch: resolved_target,
        merge_commit_oid,
        fast_forward,
        message,
    })
}

/// Prunes stale git worktree administrative metadata (`git worktree prune -v`) and removes
/// an empty `.keel-worktrees/` container directory when no linked worktrees remain.
pub fn worktree_prune(repo_path: &str) -> Result<WorktreePruneResult> {
    let repo = validate_repo_dir(repo_path)?;

    let out = clean_git_cmd(&repo)
        .args(["worktree", "prune", "-v"])
        .output()
        .with_context(|| format!("run git worktree prune in {}", repo.display()))?;

    if !out.status.success() {
        bail!(
            "git worktree prune failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let combined = match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => String::new(),
    };

    let pruned_entries: Vec<String> = combined
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect();

    // Clean up empty `.keel-worktrees/` directory if present and empty.
    let wt_root = repo.join(WORKTREE_DIR_NAME);
    if wt_root.is_dir() {
        let _ = std::fs::remove_dir(&wt_root);
    }

    crate::workspace::git_cache::invalidate_git_read_cache(&repo);

    Ok(WorktreePruneResult {
        ok: true,
        pruned_count: pruned_entries.len(),
        pruned_entries,
        output: combined,
    })
}

/* ── Internal Parsers & Helpers for Feature B & G ── */

struct ExtendedWorktreeEntry {
    path: String,
    branch: String,
    head: String,
    is_main: bool,
    locked: bool,
    prunable: bool,
}

fn parse_worktree_porcelain_extended(text: &str) -> Vec<ExtendedWorktreeEntry> {
    let mut results = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_head = String::new();
    let mut cur_branch = String::new();
    let mut cur_locked = false;
    let mut cur_prunable = false;

    let flush = |results: &mut Vec<ExtendedWorktreeEntry>,
                 path_opt: &mut Option<String>,
                 head: &mut String,
                 branch: &mut String,
                 locked: &mut bool,
                 prunable: &mut bool| {
        if let Some(p) = path_opt.take() {
            let is_main = results.is_empty();
            let b = if branch.is_empty() {
                "(detached)".to_string()
            } else {
                std::mem::take(branch)
            };
            results.push(ExtendedWorktreeEntry {
                path: p,
                branch: b,
                head: std::mem::take(head),
                is_main,
                locked: *locked,
                prunable: *prunable,
            });
            *locked = false;
            *prunable = false;
        }
    };

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            flush(
                &mut results,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_locked,
                &mut cur_prunable,
            );
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            flush(
                &mut results,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_locked,
                &mut cur_prunable,
            );
            cur_path = Some(p.trim().to_string());
        } else if let Some(h) = line.strip_prefix("HEAD ") {
            cur_head = h.trim().to_string();
        } else if let Some(b) = line.strip_prefix("branch ") {
            cur_branch = b
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(b.trim())
                .to_string();
        } else if line == "detached" {
            cur_branch = "(detached)".to_string();
        } else if line == "locked" || line.starts_with("locked ") {
            cur_locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            cur_prunable = true;
        }
    }

    flush(
        &mut results,
        &mut cur_path,
        &mut cur_head,
        &mut cur_branch,
        &mut cur_locked,
        &mut cur_prunable,
    );

    results
}

pub(crate) fn inspect_worktree_dirty_counts(wt_dir: &Path) -> (usize, usize, usize, usize) {
    let Ok(out) = readonly_git_cmd(wt_dir)
        .args(["status", "--porcelain=v1", "-uall"])
        .output()
    else {
        return (0, 0, 0, 0);
    };
    if !out.status.success() {
        return (0, 0, 0, 0);
    }

    let mut dirty = 0usize;
    let mut staged = 0usize;
    let mut unstaged = 0usize;
    let mut untracked = 0usize;

    for raw in String::from_utf8_lossy(&out.stdout).lines() {
        let line = raw.trim_end_matches('\r');
        if line.len() < 2 {
            continue;
        }
        dirty += 1;
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        if x == '?' && y == '?' {
            untracked += 1;
        } else {
            if x != ' ' && x != '?' {
                staged += 1;
            }
            if y != ' ' && y != '?' {
                unstaged += 1;
            }
        }
    }

    (dirty, staged, unstaged, untracked)
}

fn inspect_worktree_ahead_behind(
    wt_dir: &Path,
    is_main: bool,
    branch: &str,
    main_branch: &str,
) -> (Option<String>, i64, i64) {
    // 1. Prefer configured upstream tracking branch (`@{upstream}`) when available.
    if let Ok(up_out) = readonly_git_cmd(wt_dir)
        .args(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"])
        .output()
    {
        if up_out.status.success() {
            let up = String::from_utf8_lossy(&up_out.stdout).trim().to_string();
            if !up.is_empty() {
                let (ahead, behind) = rev_list_ahead_behind(wt_dir, &up);
                return (Some(up), ahead, behind);
            }
        }
    }

    // 2. For linked feature worktrees without a remote upstream, compare against main branch.
    if !is_main
        && !main_branch.is_empty()
        && main_branch != "(detached)"
        && branch != main_branch
        && git_ref_exists(wt_dir, main_branch)
    {
        let (ahead, behind) = rev_list_ahead_behind(wt_dir, main_branch);
        return (None, ahead, behind);
    }

    (None, 0, 0)
}

fn rev_list_ahead_behind(wt_dir: &Path, base_ref: &str) -> (i64, i64) {
    let range = format!("{base_ref}...HEAD");
    let Ok(out) = readonly_git_cmd(wt_dir)
        .args(["rev-list", "--left-right", "--count", &range])
        .output()
    else {
        return (0, 0);
    };
    if !out.status.success() {
        return (0, 0);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split_whitespace();
    let behind = parts.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let ahead = parts.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    (ahead, behind)
}

fn parse_upstream_track(track: &str) -> (i64, i64) {
    let mut ahead = 0i64;
    let mut behind = 0i64;
    for part in track.split(',') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("ahead ") {
            if let Ok(n) = rest.trim().parse::<i64>() {
                ahead = n;
            }
        } else if let Some(rest) = trimmed.strip_prefix("behind ") {
            if let Ok(n) = rest.trim().parse::<i64>() {
                behind = n;
            }
        }
    }
    (ahead, behind)
}

fn prune_empty_dirs(mut dir: Option<&Path>, stop_at: &Path) {
    while let Some(current) = dir {
        if current == stop_at {
            break;
        }
        match std::fs::read_dir(current) {
            Ok(mut iter) => {
                if iter.next().is_some() || std::fs::remove_dir(current).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
        dir = current.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::diff::git_diff_scoped_detailed;
    use tempfile::TempDir;

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = clean_git_cmd(dir)
            .args(args)
            .output()
            .expect("git spawn failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git_ok(dir, &["init", "-b", "main"]);
        git_ok(dir, &["config", "user.name", "Keel Test"]);
        git_ok(dir, &["config", "user.email", "test@keel.local"]);
        std::fs::write(
            dir.join("lib.rs"),
            "pub fn a() -> i32 {\n    1\n}\n\n\n\n\n\npub fn b() -> i32 {\n    2\n}\n",
        )
        .unwrap();
        git_ok(dir, &["add", "."]);
        git_ok(dir, &["commit", "-m", "initial"]);
    }

    #[test]
    fn test_stage_unstage_discard_file_and_hunk_and_commit() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        let repo_str = repo.display().to_string();
        init_repo(repo);

        // 1. Untracked file -> stage -> unstage -> discard_file
        std::fs::write(repo.join("scratch.txt"), "hello\n")?;
        stage_file(&repo_str, "scratch.txt")?;
        let staged = git_diff_scoped_detailed(repo, "staged", None)?;
        assert_eq!(staged.diff.files.len(), 1);
        assert_eq!(staged.diff.files[0].path, "scratch.txt");

        unstage_file(&repo_str, "scratch.txt")?;
        let staged_after = git_diff_scoped_detailed(repo, "staged", None)?;
        assert!(staged_after.diff.files.is_empty());

        discard_file(&repo_str, "scratch.txt", true)?;
        assert!(!repo.join("scratch.txt").exists());

        // 2. Two separated hunks in lib.rs -> stage hunk 0 -> unstage hunk 0 -> discard hunk 1
        std::fs::write(
            repo.join("lib.rs"),
            "pub fn a() -> i32 {\n    10\n}\n\n\n\n\n\npub fn b() -> i32 {\n    20\n}\n",
        )?;
        let unstaged = git_diff_scoped_detailed(repo, "unstaged", None)?;
        assert_eq!(unstaged.file_meta.len(), 1);
        assert_eq!(unstaged.file_meta[0].hunks.len(), 2);

        let hunk0_patch = unstaged.file_meta[0].hunks[0].patch.clone();
        let hunk1_patch = unstaged.file_meta[0].hunks[1].patch.clone();

        stage_hunk(&repo_str, &hunk0_patch)?;
        let staged_hunk = git_diff_scoped_detailed(repo, "staged", None)?;
        assert_eq!(staged_hunk.file_meta[0].hunks.len(), 1);
        assert!(staged_hunk.diff.files[0]
            .lines
            .iter()
            .any(|l| l.code.contains("10")));
        assert!(!staged_hunk.diff.files[0]
            .lines
            .iter()
            .any(|l| l.code.contains("20")));

        // Unstage hunk 0
        unstage_hunk(&repo_str, &staged_hunk.file_meta[0].hunks[0].patch)?;
        assert!(git_diff_scoped_detailed(repo, "staged", None)?.diff.files.is_empty());

        // Discard only hunk 1, keeping hunk 0 edit
        discard_hunk(&repo_str, &hunk1_patch)?;
        let content_after_discard_hunk = std::fs::read_to_string(repo.join("lib.rs"))?;
        assert!(content_after_discard_hunk.contains("10"));
        assert!(content_after_discard_hunk.contains("2\n"));
        assert!(!content_after_discard_hunk.contains("20"));

        // 3. Stage & commit
        stage_file(&repo_str, "lib.rs")?;
        let committed = commit_staged(&repo_str, "feat: update a() to 10", false)?;
        assert_eq!(committed.branch, "main");
        assert_eq!(committed.files_changed, 1);
        assert!(!committed.commit_oid.is_empty());
        assert_eq!(committed.summary, "feat: update a() to 10");

        // 4. Discard tracked modification cleanly
        std::fs::write(repo.join("lib.rs"), "corrupted\n")?;
        discard_file(&repo_str, "lib.rs", false)?;
        assert!(std::fs::read_to_string(repo.join("lib.rs"))?.contains("10"));

        Ok(())
    }

    #[test]
    fn test_branches_push_and_worktree_rich_status_merge_prune() -> Result<()> {
        let tmp = TempDir::new()?;
        let bare_remote = tmp.path().join("remote.git");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&bare_remote)?;
        std::fs::create_dir_all(&repo)?;
        git_ok(&bare_remote, &["init", "--bare"]);
        init_repo(&repo);

        let repo_str = repo.display().to_string();
        git_ok(
            &repo,
            &["remote", "add", "origin", bare_remote.to_str().unwrap()],
        );

        // Push main to local bare remote
        let push_res = push_current_branch(&repo_str, Some("origin"), true)?;
        assert!(push_res.ok);
        assert_eq!(push_res.remote, "origin");
        assert_eq!(push_res.branch, "main");

        // Create & switch branch
        let feat = checkout_branch(&repo_str, "feat/branch-test", true)?;
        assert!(feat.is_current);
        assert_eq!(feat.name, "feat/branch-test");

        let branches = list_branches(&repo_str)?;
        assert!(branches.iter().any(|b| b.name == "feat/branch-test" && b.is_current));
        assert!(branches.iter().any(|b| b.name == "main" && !b.is_current));

        checkout_branch(&repo_str, "main", false)?;

        // Worktree rich status + commit in worktree + merge back + stale prune
        let wt = create_worktree(&repo_str, "wt/feature-g", None)?;
        let wt_dir = Path::new(&wt.path);
        std::fs::write(wt_dir.join("feature_g.rs"), "pub fn g() {}\n")?;

        let statuses_dirty = worktree_rich_status(&repo_str)?;
        let wt_st = statuses_dirty
            .iter()
            .find(|s| s.branch == "wt/feature-g")
            .expect("feature worktree status");
        assert_eq!(wt_st.dirty_count, 1);
        assert_eq!(wt_st.untracked_count, 1);

        commit_staged(&wt.path, "feat: add g", true)?;

        let statuses_ahead = worktree_rich_status(&repo_str)?;
        let wt_st2 = statuses_ahead
            .iter()
            .find(|s| s.branch == "wt/feature-g")
            .expect("feature worktree status after commit");
        assert_eq!(wt_st2.dirty_count, 0);
        assert_eq!(wt_st2.ahead, 1);

        let merge_res = worktree_merge_back(&repo_str, "wt/feature-g", Some("main"))?;
        assert!(merge_res.ok);
        assert!(merge_res.fast_forward);
        assert!(repo.join("feature_g.rs").exists());

        // Simulate stale worktree folder removed on disk, then prune
        std::fs::remove_dir_all(wt_dir)?;
        let prune_res = worktree_prune(&repo_str)?;
        assert!(prune_res.ok);
        assert!(prune_res.pruned_count >= 1);

        Ok(())
    }

    #[test]
    fn test_path_safety_and_worktree_merge_conflict_aborts_cleanly() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        let repo_str = repo.display().to_string();
        init_repo(repo);

        // Path traversal & .git rejection
        assert!(stage_file(&repo_str, "../outside.txt").is_err());
        assert!(discard_file(&repo_str, "../outside.txt", true).is_err());
        assert!(discard_file(&repo_str, ".git/config", true).is_err());
        // Cannot delete tracked file with is_untracked = true
        assert!(discard_file(&repo_str, "lib.rs", true).is_err());

        // Create conflicting commits on main vs worktree branch
        let wt = create_worktree(&repo_str, "wt/conflict", None)?;
        std::fs::write(Path::new(&wt.path).join("lib.rs"), "pub fn a() -> i32 { 999 }\n")?;
        commit_staged(&wt.path, "wt edit", true)?;

        std::fs::write(repo.join("lib.rs"), "pub fn a() -> i32 { 777 }\n")?;
        commit_staged(&repo_str, "main edit", true)?;

        let merge_err = worktree_merge_back(&repo_str, "wt/conflict", Some("main"))
            .expect_err("conflicting merge must fail");
        assert!(merge_err.to_string().contains("冲突"));

        // Verify main repo was aborted cleanly (no MERGE_HEAD, working tree clean)
        assert!(!repo.join(".git/MERGE_HEAD").exists());
        let (dirty, _, _, _) = inspect_worktree_dirty_counts(repo);
        assert_eq!(dirty, 0);
        assert_eq!(
            std::fs::read_to_string(repo.join("lib.rs"))?,
            "pub fn a() -> i32 { 777 }\n"
        );

        remove_worktree(&repo_str, &wt.path, true)?;
        Ok(())
    }
}

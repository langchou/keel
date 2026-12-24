use crate::types::GitDiffResponse;
use crate::workspace::checkpoint::{self, CHECKPOINT_REF_PREFIX};
use crate::workspace::diff::{
    parse_unified_diff_with_limits, DiffLimits, ScopedGitDiffResponse,
};
use crate::workspace::git::expand_tilde;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Default hard timeout for forge CLI commands and HTTP API calls.
const FORGE_IO_TIMEOUT: Duration = Duration::from_secs(12);

/// Shorter timeout for non-interactive `git credential fill`.
const GIT_CREDENTIAL_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum log tail bytes returned from `get_check_log` so agent prompts stay bounded.
const MAX_CHECK_LOG_BYTES: usize = 64 * 1024;

/// Maximum per-file size captured in temporary WIP snapshot for turn-scoped diffs.
const MAX_TURN_FILE_BYTES: u64 = keel_sync::DEFAULT_MAX_FILE_BYTES;

/// Maximum cumulative delta bytes captured in temporary WIP snapshot for turn-scoped diffs.
const MAX_TURN_TOTAL_DELTA_BYTES: u64 = keel_sync::DEFAULT_MAX_TOTAL_DELTA_BYTES;

/* =========================================================================
 * Public DTOs (camelCase JSON)
 * ========================================================================= */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    Github,
    Gitlab,
    Gitea,
    Unknown,
}

impl ForgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ForgeKind::Github => "github",
            ForgeKind::Gitlab => "gitlab",
            ForgeKind::Gitea => "gitea",
            ForgeKind::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepoInfo {
    pub kind: ForgeKind,
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub remote_url: String,
    pub cli_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_name: Option<String>,
    pub auth_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCiCheck {
    pub id: String,
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewComment {
    pub id: String,
    pub author: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub created_at: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgePrStatus {
    pub number: i64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub state: String,
    pub is_draft: bool,
    pub head_branch: String,
    pub base_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mergeable: Option<String>,
    pub checks: Vec<ForgeCiCheck>,
    pub review_comments: Vec<ForgeReviewComment>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeIssueItem {
    pub number: i64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub state: String,
    pub labels: Vec<String>,
    pub author: String,
    pub updated_at: String,
}

/* =========================================================================
 * 1. Remote URL Parsing & Forge Detection
 * ========================================================================= */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRemote {
    pub kind: ForgeKind,
    pub scheme: String,
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub sanitized_url: String,
}

/// Parses a Git remote URL (HTTPS, HTTP, SSH `git@host:org/repo.git`, `ssh://`, `git://`)
/// into forge kind, host, owner (preserving GitLab subgroups), repo, and credential-free URL.
pub fn parse_remote_url(raw_url: &str, forge_override: Option<&str>) -> Result<ParsedRemote> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        bail!("remote origin URL is empty");
    }

    let (scheme, host, path_part, sanitized_url) = if trimmed.contains("://") {
        let parsed =
            url::Url::parse(trimmed).with_context(|| format!("invalid remote URL: {trimmed}"))?;
        let raw_scheme = parsed.scheme().to_ascii_lowercase();
        let host_only = parsed
            .host_str()
            .ok_or_else(|| anyhow!("remote URL missing host: {trimmed}"))?
            .to_ascii_lowercase();

        // Keep explicit HTTP/HTTPS port for API calls; drop SSH/git ports (e.g. 2222).
        let is_http_like = raw_scheme == "http" || raw_scheme == "https";
        let host_with_port = match parsed.port() {
            Some(port) if is_http_like => format!("{host_only}:{port}"),
            _ => host_only.clone(),
        };

        let api_scheme = if raw_scheme == "http" {
            "http".to_string()
        } else {
            "https".to_string()
        };

        let mut clean = parsed.clone();
        let _ = clean.set_username("");
        let _ = clean.set_password(None);

        (
            api_scheme,
            host_with_port,
            parsed.path().to_string(),
            clean.to_string(),
        )
    } else if let Some((left, right)) = trimmed.split_once(':') {
        // SCP-like SSH syntax: `[user@]host:owner/repo.git`
        let host_part = left
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(left)
            .trim()
            .to_ascii_lowercase();
        if host_part.is_empty() {
            bail!("SSH remote URL missing host: {trimmed}");
        }
        let clean_path = right.trim().trim_start_matches('/');
        let sanitized = format!("git@{host_part}:{clean_path}");
        ("https".to_string(), host_part, right.to_string(), sanitized)
    } else {
        bail!("unrecognized git remote URL format: {trimmed}");
    };

    let trimmed_path = path_part.trim().trim_matches('/');
    let without_git = trimmed_path.strip_suffix(".git").unwrap_or(trimmed_path);
    let segments: Vec<&str> = without_git
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    if segments.len() < 2 {
        bail!("cannot extract owner/repo from remote URL: {sanitized_url}");
    }

    let repo = segments[segments.len() - 1].to_string();
    let owner = segments[..segments.len() - 1].join("/");
    let kind = classify_forge_kind(&host, forge_override);

    Ok(ParsedRemote {
        kind,
        scheme,
        host,
        owner,
        repo,
        sanitized_url,
    })
}

fn classify_forge_kind(host_with_port: &str, forge_override: Option<&str>) -> ForgeKind {
    if let Some(ov) = forge_override.map(str::trim).filter(|s| !s.is_empty()) {
        match ov.to_ascii_lowercase().as_str() {
            "github" => return ForgeKind::Github,
            "gitlab" => return ForgeKind::Gitlab,
            "gitea" | "forgejo" => return ForgeKind::Gitea,
            _ => {}
        }
    }

    let host_only = host_with_port
        .split(':')
        .next()
        .unwrap_or(host_with_port)
        .to_ascii_lowercase();

    if host_only == "github.com"
        || host_only.ends_with(".github.com")
        || host_only.contains("github")
    {
        return ForgeKind::Github;
    }

    if host_only == "gitlab.com"
        || host_only.ends_with(".gitlab.com")
        || host_only.contains("gitlab")
    {
        return ForgeKind::Gitlab;
    }

    if host_only == "gitea.com"
        || host_only.ends_with(".gitea.com")
        || host_only == "codeberg.org"
        || host_only.contains("gitea")
        || host_only.contains("forgejo")
    {
        return ForgeKind::Gitea;
    }

    // Match user-configured GITEA_URL / KEEL_GITEA_URL host if present.
    for env_key in ["GITEA_URL", "KEEL_GITEA_URL", "FORGEJO_URL"] {
        if let Ok(configured) = std::env::var(env_key) {
            if let Ok(parsed) = url::Url::parse(configured.trim()) {
                if let Some(cfg_host) = parsed.host_str() {
                    if cfg_host.eq_ignore_ascii_case(&host_only) {
                        return ForgeKind::Gitea;
                    }
                }
            }
        }
    }

    ForgeKind::Unknown
}

fn resolve_cli_binary(name: &str) -> Option<PathBuf> {
    if let Ok(p) = which::which(name) {
        return Some(p);
    }
    for prefix in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let candidate = Path::new(prefix).join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn read_git_origin_url(repo: &Path) -> Result<String> {
    let out = git_cmd(repo)
        .args(["remote", "get-url", "origin"])
        .output()
        .with_context(|| format!("run git remote get-url origin in {}", repo.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("未配置 origin 远程仓库: {}", stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn read_git_forge_override(repo: &Path) -> Option<String> {
    let out = git_cmd(repo)
        .args(["config", "--get", "keel.forge"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

fn read_current_branch(repo: &Path) -> Option<String> {
    let out = git_cmd(repo)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if out.status.success() {
        let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !b.is_empty() && b != "HEAD" {
            return Some(b);
        }
    }
    let sym = git_cmd(repo)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .ok()?;
    if sym.status.success() {
        let b = String::from_utf8_lossy(&sym.stdout).trim().to_string();
        if !b.is_empty() {
            return Some(b);
        }
    }
    None
}

fn has_env_token(keys: &[&str]) -> bool {
    keys.iter().any(|k| {
        std::env::var(k)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    })
}

/// Validates that `repo_path` is non-empty, free of NUL bytes, exists as a directory,
/// and belongs to a valid Git repository/worktree.
pub fn validate_git_repo_path(repo_path: &str) -> Result<PathBuf> {
    if repo_path.contains('\0') {
        bail!("repository path must not contain NUL bytes");
    }
    let trimmed = repo_path.trim();
    if trimmed.is_empty() {
        bail!("repository path cannot be empty");
    }
    let expanded = expand_tilde(trimmed);
    if !expanded.exists() {
        bail!("repository path does not exist: {}", expanded.display());
    }
    if !expanded.is_dir() {
        bail!("repository path is not a directory: {}", expanded.display());
    }
    let out = git_cmd(&expanded)
        .args(["rev-parse", "--git-dir"])
        .output()
        .with_context(|| format!("verify git repository at {}", expanded.display()))?;
    if !out.status.success() {
        bail!("path is not a valid git repository: {}", expanded.display());
    }
    Ok(expanded)
}

/// Detects the Git forge (`github`, `gitlab`, `gitea`, or `unknown`) and CLI/auth availability
/// from `git remote get-url origin`.
pub async fn detect_forge_repo(repo_path: &str) -> Result<ForgeRepoInfo> {
    let raw_repo = repo_path.to_string();
    let (origin_url, forge_override, current_branch) = tokio::task::spawn_blocking(move || {
        let expanded = validate_git_repo_path(&raw_repo)?;
        let url = read_git_origin_url(&expanded)?;
        let ov = read_git_forge_override(&expanded);
        let branch = read_current_branch(&expanded);
        Ok::<_, anyhow::Error>((url, ov, branch))
    })
    .await
    .context("join git origin task")??;

    let parsed = parse_remote_url(&origin_url, forge_override.as_deref())?;

    let (cli_name, cli_available, auth_configured, auth_hint) = match parsed.kind {
        ForgeKind::Github => {
            let has_gh = resolve_cli_binary("gh").is_some();
            let has_gh_config = dirs::config_dir()
                .map(|c| c.join("gh/hosts.yml").is_file())
                .unwrap_or(false)
                || dirs::home_dir()
                    .map(|h| h.join(".config/gh/hosts.yml").is_file())
                    .unwrap_or(false);
            let auth = has_gh && (has_gh_config || has_env_token(&["GH_TOKEN", "GITHUB_TOKEN"]));
            let hint = if !has_gh {
                Some("未检测到 `gh` CLI，请安装 GitHub CLI 并执行 `gh auth login`".to_string())
            } else if !auth {
                Some("请执行 `gh auth login` 或配置 GH_TOKEN 以查询 GitHub PR/CI/Issues".to_string())
            } else {
                None
            };
            (Some("gh".to_string()), has_gh, auth, hint)
        }
        ForgeKind::Gitlab => {
            let has_glab = resolve_cli_binary("glab").is_some();
            let has_glab_config = dirs::config_dir()
                .map(|c| c.join("glab-cli/config.yml").is_file())
                .unwrap_or(false)
                || dirs::home_dir()
                    .map(|h| h.join(".config/glab-cli/config.yml").is_file())
                    .unwrap_or(false);
            let auth =
                has_glab && (has_glab_config || has_env_token(&["GITLAB_TOKEN", "GLAB_TOKEN"]));
            let hint = if !has_glab {
                Some("未检测到 `glab` CLI，请安装 GitLab CLI 并执行 `glab auth login`".to_string())
            } else if !auth {
                Some("请执行 `glab auth login` 或配置 GITLAB_TOKEN 以查询 GitLab MR/CI/Issues".to_string())
            } else {
                None
            };
            (Some("glab".to_string()), has_glab, auth, hint)
        }
        ForgeKind::Gitea => {
            let token = resolve_gitea_token(&parsed.scheme, &parsed.host).await;
            let auth = token.is_some();
            let hint = if auth {
                None
            } else {
                Some("请配置 GITEA_TOKEN 环境变量或 git credential 令牌以访问 Gitea PR/CI/Issues".to_string())
            };
            (Some("reqwest".to_string()), true, auth, hint)
        }
        ForgeKind::Unknown => (
            None,
            false,
            false,
            Some("未能识别当前仓库托管平台；可通过 `git config keel.forge github|gitlab|gitea` 指定".to_string()),
        ),
    };

    Ok(ForgeRepoInfo {
        kind: parsed.kind,
        host: parsed.host,
        owner: parsed.owner,
        repo: parsed.repo,
        remote_url: parsed.sanitized_url,
        cli_available,
        cli_name,
        auth_configured,
        detail: auth_hint,
        current_branch,
    })
}

/* =========================================================================
 * 2. Safe Subprocess & HTTP Primitives (12s timeout, argv-only)
 * ========================================================================= */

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

async fn run_cli_with_timeout(
    program: &Path,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> Result<Output> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .kill_on_drop(true);

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", program.display()))?;

    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(res) => res.with_context(|| format!("failed to wait on {}", program.display())),
        Err(_) => bail!(
            "命令 `{}` 执行超时（超过 {} 秒）",
            program
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("cli"),
            timeout.as_secs()
        ),
    }
}

#[allow(deprecated)]
fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn build_forge_http_client() -> Result<reqwest::Client> {
    ensure_rustls_provider();
    reqwest::Client::builder()
        .user_agent(format!("Keel/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(6))
        .timeout(FORGE_IO_TIMEOUT)
        .build()
        .context("failed to build forge HTTP client")
}

async fn resolve_gitea_token(scheme: &str, host: &str) -> Option<String> {
    for key in ["GITEA_TOKEN", "FORGEJO_TOKEN"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    // Non-interactive fallback via `git credential fill` (never prompts user).
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(["credential", "fill"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);

    let mut child = cmd.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let payload = format!("protocol={scheme}\nhost={host}\n\n");
        let _ = stdin.write_all(payload.as_bytes()).await;
        let _ = stdin.shutdown().await;
    }

    let out = tokio::time::timeout(GIT_CREDENTIAL_TIMEOUT, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pw) = line.strip_prefix("password=") {
            let trimmed = pw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn truncate_log_tail(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_string();
    }
    let mut start = raw.len().saturating_sub(max_bytes);
    while start < raw.len() && !raw.is_char_boundary(start) {
        start += 1;
    }
    format!("...[前部日志已截断，仅保留最后部分]...\n{}", &raw[start..])
}

/* =========================================================================
 * 3. Forge Operations: PR Status, Check Logs, Issues
 * ========================================================================= */

/// Fetches PR / MR status, CI checks, and inline review comments for the current branch.
pub async fn get_pr_status(repo_path: &str) -> Result<Option<ForgePrStatus>> {
    let info = detect_forge_repo(repo_path).await?;
    let expanded = expand_tilde(repo_path.trim());
    let parsed = parse_remote_url(&info.remote_url, Some(info.kind.as_str()))?;

    match info.kind {
        ForgeKind::Github => github_get_pr_status(&expanded, &info).await,
        ForgeKind::Gitlab => gitlab_get_pr_status(&expanded, &info).await,
        ForgeKind::Gitea => gitea_get_pr_status(&parsed, &info).await,
        ForgeKind::Unknown => Ok(None),
    }
}

/// Fetches failed check log text for a given check/job/run ID or URL.
pub async fn get_check_log(repo_path: &str, check_id_or_url: &str) -> Result<String> {
    let raw = check_id_or_url.trim();
    if raw.is_empty() || raw.contains('\0') {
        bail!("check_id_or_url cannot be empty or contain NUL bytes");
    }

    let info = detect_forge_repo(repo_path).await?;
    let expanded = expand_tilde(repo_path.trim());
    let parsed = parse_remote_url(&info.remote_url, Some(info.kind.as_str()))?;

    match info.kind {
        ForgeKind::Github => github_get_check_log(&expanded, raw).await,
        ForgeKind::Gitlab => gitlab_get_check_log(&expanded, raw).await,
        ForgeKind::Gitea => gitea_get_check_log(&parsed, raw).await,
        ForgeKind::Unknown => Ok(format!(
            "当前仓库未识别托管平台，请在浏览器查看检查详情：{raw}"
        )),
    }
}

/// Lists open issues from the detected Git forge.
pub async fn list_issues(repo_path: &str, limit: Option<usize>) -> Result<Vec<ForgeIssueItem>> {
    let capped = limit.unwrap_or(20).clamp(1, 100);
    let info = detect_forge_repo(repo_path).await?;
    let expanded = expand_tilde(repo_path.trim());
    let parsed = parse_remote_url(&info.remote_url, Some(info.kind.as_str()))?;

    match info.kind {
        ForgeKind::Github => github_list_issues(&expanded, capped).await,
        ForgeKind::Gitlab => gitlab_list_issues(&expanded, &info, capped).await,
        ForgeKind::Gitea => gitea_list_issues(&parsed, capped).await,
        ForgeKind::Unknown => Ok(Vec::new()),
    }
}

/* ── GitHub (gh CLI) ── */

async fn github_get_pr_status(repo: &Path, info: &ForgeRepoInfo) -> Result<Option<ForgePrStatus>> {
    let gh = resolve_cli_binary("gh")
        .ok_or_else(|| anyhow!("未检测到 `gh` CLI，无法查询 GitHub PR 状态"))?;

    let args = vec![
        "pr".to_string(),
        "view".to_string(),
        "--json".to_string(),
        "number,title,body,url,state,isDraft,headRefName,baseRefName,mergeable,statusCheckRollup,updatedAt".to_string(),
    ];
    let out = run_cli_with_timeout(&gh, &args, repo, FORGE_IO_TIMEOUT).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("no pull requests found")
            || lower.contains("could not resolve to a pullrequest")
            || lower.contains("not on any branch")
        {
            return Ok(None);
        }
        bail!("`gh pr view` 执行失败: {}", stderr.trim());
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut pr = parse_github_pr_json(&stdout)?;

    // Best-effort fetch of inline PR review comments via `gh api`.
    if !info.owner.is_empty() && !info.repo.is_empty() && pr.number > 0 {
        let endpoint = format!(
            "repos/{}/{}/pulls/{}/comments?per_page=100",
            info.owner, info.repo, pr.number
        );
        let api_args = vec!["api".to_string(), endpoint];
        if let Ok(api_out) = run_cli_with_timeout(&gh, &api_args, repo, FORGE_IO_TIMEOUT).await {
            if api_out.status.success() {
                let raw = String::from_utf8_lossy(&api_out.stdout);
                if let Ok(comments) = parse_github_review_comments_json(&raw) {
                    pr.review_comments = comments;
                }
            }
        }
    }

    Ok(Some(pr))
}

async fn github_get_check_log(repo: &Path, check_id_or_url: &str) -> Result<String> {
    let gh = resolve_cli_binary("gh")
        .ok_or_else(|| anyhow!("未检测到 `gh` CLI，无法获取 GitHub Actions 失败日志"))?;

    let (run_id, job_id) = extract_github_run_and_job_id(check_id_or_url);

    // Prefer exact job log when job_id is present; fall back to run_id failed logs.
    if let Some(ref jid) = job_id {
        let args = vec![
            "run".to_string(),
            "view".to_string(),
            "--job".to_string(),
            jid.clone(),
            "--log-failed".to_string(),
        ];
        if let Ok(out) = run_cli_with_timeout(&gh, &args, repo, FORGE_IO_TIMEOUT).await {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !text.is_empty() {
                    return Ok(truncate_log_tail(&text, MAX_CHECK_LOG_BYTES));
                }
            }
        }
    }

    if let Some(ref rid) = run_id {
        let failed_args = vec![
            "run".to_string(),
            "view".to_string(),
            rid.clone(),
            "--log-failed".to_string(),
        ];
        let out = run_cli_with_timeout(&gh, &failed_args, repo, FORGE_IO_TIMEOUT).await?;
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return Ok(truncate_log_tail(&text, MAX_CHECK_LOG_BYTES));
            }
            // If `--log-failed` returned empty (e.g. cancelled/in-progress), grab summary view.
            let summary_args = vec!["run".to_string(), "view".to_string(), rid.clone()];
            if let Ok(sum_out) =
                run_cli_with_timeout(&gh, &summary_args, repo, FORGE_IO_TIMEOUT).await
            {
                if sum_out.status.success() {
                    let sum_text = String::from_utf8_lossy(&sum_out.stdout).trim().to_string();
                    if !sum_text.is_empty() {
                        return Ok(truncate_log_tail(&sum_text, MAX_CHECK_LOG_BYTES));
                    }
                }
            }
            return Ok(format!("Run #{rid} 暂无失败日志输出。"));
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("`gh run view {rid} --log-failed` 执行失败: {}", stderr.trim());
    }

    Ok(format!(
        "无法从 `{check_id_or_url}` 解析 GitHub Actions Run/Job ID，请直接打开详情链接查看。"
    ))
}

async fn github_list_issues(repo: &Path, limit: usize) -> Result<Vec<ForgeIssueItem>> {
    let gh = resolve_cli_binary("gh")
        .ok_or_else(|| anyhow!("未检测到 `gh` CLI，无法获取 GitHub Issues"))?;

    let args = vec![
        "issue".to_string(),
        "list".to_string(),
        "--limit".to_string(),
        limit.to_string(),
        "--state".to_string(),
        "open".to_string(),
        "--json".to_string(),
        "number,title,body,url,state,labels,author,updatedAt".to_string(),
    ];
    let out = run_cli_with_timeout(&gh, &args, repo, FORGE_IO_TIMEOUT).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("`gh issue list` 执行失败: {}", stderr.trim());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_github_issues_json(&stdout)
}

/* ── GitLab (glab CLI) ── */

fn encode_gitlab_project_path(owner: &str, repo: &str) -> String {
    let full = format!("{owner}/{repo}");
    full.replace('/', "%2F")
}

async fn gitlab_get_pr_status(repo: &Path, info: &ForgeRepoInfo) -> Result<Option<ForgePrStatus>> {
    let glab = resolve_cli_binary("glab")
        .ok_or_else(|| anyhow!("未检测到 `glab` CLI，无法查询 GitLab MR 状态"))?;

    let args = vec![
        "mr".to_string(),
        "view".to_string(),
        "-F".to_string(),
        "json".to_string(),
    ];
    let out = run_cli_with_timeout(&glab, &args, repo, FORGE_IO_TIMEOUT).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("no open merge request")
            || lower.contains("not found")
            || lower.contains("no merge request")
        {
            return Ok(None);
        }
        bail!("`glab mr view` 执行失败: {}", stderr.trim());
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let (mut mr, pipeline_id) = parse_gitlab_mr_json(&stdout)?;
    let encoded_proj = encode_gitlab_project_path(&info.owner, &info.repo);

    // Best-effort fetch pipeline jobs if pipeline_id is present.
    if let Some(pid) = pipeline_id {
        let jobs_ep = format!("projects/{encoded_proj}/pipelines/{pid}/jobs?per_page=100");
        let jobs_args = vec!["api".to_string(), jobs_ep];
        if let Ok(jobs_out) = run_cli_with_timeout(&glab, &jobs_args, repo, FORGE_IO_TIMEOUT).await
        {
            if jobs_out.status.success() {
                let raw = String::from_utf8_lossy(&jobs_out.stdout);
                if let Ok(checks) = parse_gitlab_jobs_json(&raw) {
                    if !checks.is_empty() {
                        mr.checks = checks;
                    }
                }
            }
        }
    }

    // Best-effort fetch MR discussions for inline review comments.
    if mr.number > 0 {
        let disc_ep = format!(
            "projects/{encoded_proj}/merge_requests/{}/discussions?per_page=100",
            mr.number
        );
        let disc_args = vec!["api".to_string(), disc_ep];
        if let Ok(disc_out) = run_cli_with_timeout(&glab, &disc_args, repo, FORGE_IO_TIMEOUT).await
        {
            if disc_out.status.success() {
                let raw = String::from_utf8_lossy(&disc_out.stdout);
                if let Ok(comments) = parse_gitlab_discussions_json(&raw, &mr.url) {
                    mr.review_comments = comments;
                }
            }
        }
    }

    Ok(Some(mr))
}

async fn gitlab_get_check_log(repo: &Path, check_id_or_url: &str) -> Result<String> {
    let glab = resolve_cli_binary("glab")
        .ok_or_else(|| anyhow!("未检测到 `glab` CLI，无法获取 GitLab CI 日志"))?;

    let Some(job_id) = extract_gitlab_job_id(check_id_or_url) else {
        return Ok(format!(
            "无法从 `{check_id_or_url}` 解析 GitLab Job ID，请直接打开详情链接查看。"
        ));
    };

    let args = vec!["ci".to_string(), "trace".to_string(), job_id.clone()];
    let out = run_cli_with_timeout(&glab, &args, repo, FORGE_IO_TIMEOUT).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("`glab ci trace {job_id}` 执行失败: {}", stderr.trim());
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok(truncate_log_tail(&text, MAX_CHECK_LOG_BYTES))
}

async fn gitlab_list_issues(
    repo: &Path,
    info: &ForgeRepoInfo,
    limit: usize,
) -> Result<Vec<ForgeIssueItem>> {
    let glab = resolve_cli_binary("glab")
        .ok_or_else(|| anyhow!("未检测到 `glab` CLI，无法获取 GitLab Issues"))?;

    // Try `glab issue list -F json` first.
    let cli_args = vec![
        "issue".to_string(),
        "list".to_string(),
        "-F".to_string(),
        "json".to_string(),
        "--per-page".to_string(),
        limit.to_string(),
    ];
    if let Ok(out) = run_cli_with_timeout(&glab, &cli_args, repo, FORGE_IO_TIMEOUT).await {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Ok(items) = parse_gitlab_issues_json(&stdout) {
                return Ok(items);
            }
        }
    }

    // Fallback to `glab api` for older `glab` releases that lack `-F json`.
    let encoded_proj = encode_gitlab_project_path(&info.owner, &info.repo);
    let api_args = vec![
        "api".to_string(),
        format!("projects/{encoded_proj}/issues?state=opened&per_page={limit}"),
    ];
    let out = run_cli_with_timeout(&glab, &api_args, repo, FORGE_IO_TIMEOUT).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("`glab issue list` 执行失败: {}", stderr.trim());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_gitlab_issues_json(&stdout)
}

/* ── Gitea / Forgejo (reqwest REST API v1) ── */

fn apply_gitea_headers(
    req: reqwest::RequestBuilder,
    token: Option<&str>,
) -> reqwest::RequestBuilder {
    let req = req.header(reqwest::header::ACCEPT, "application/json");
    if let Some(tok) = token {
        req.header(reqwest::header::AUTHORIZATION, format!("token {tok}"))
    } else {
        req
    }
}

async fn gitea_get_pr_status(
    parsed: &ParsedRemote,
    info: &ForgeRepoInfo,
) -> Result<Option<ForgePrStatus>> {
    let Some(token) = resolve_gitea_token(&parsed.scheme, &parsed.host).await else {
        return Ok(None);
    };

    let client = build_forge_http_client()?;
    let base = format!(
        "{}://{}/api/v1/repos/{}/{}",
        parsed.scheme, parsed.host, parsed.owner, parsed.repo
    );

    let pulls_url = format!("{base}/pulls?state=open&limit=50");
    let resp = apply_gitea_headers(client.get(&pulls_url), Some(&token))
        .send()
        .await
        .with_context(|| format!("请求 Gitea PR 列表失败: {pulls_url}"))?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED
        || resp.status() == reqwest::StatusCode::FORBIDDEN
    {
        bail!("Gitea 认证失败（HTTP {}），请检查 GITEA_TOKEN 权限", resp.status().as_u16());
    }
    if !resp.status().is_success() {
        bail!("Gitea PR API 返回 HTTP {}", resp.status().as_u16());
    }

    let raw = resp.text().await.context("读取 Gitea PR 响应失败")?;
    let branch = info.current_branch.as_deref().unwrap_or("");
    let Some((mut pr, head_sha)) = parse_gitea_pr_list_json(&raw, branch)? else {
        return Ok(None);
    };

    // Fetch commit statuses for CI checks.
    if let Some(sha) = head_sha.filter(|s| !s.is_empty()) {
        let status_url = format!("{base}/commits/{sha}/statuses");
        if let Ok(s_resp) = apply_gitea_headers(client.get(&status_url), Some(&token))
            .send()
            .await
        {
            if s_resp.status().is_success() {
                if let Ok(s_raw) = s_resp.text().await {
                    if let Ok(checks) = parse_gitea_statuses_json(&s_raw) {
                        pr.checks = checks;
                    }
                }
            }
        }
    }

    // Fetch PR comments (best effort).
    let comments_url = format!("{base}/issues/{}/comments", pr.number);
    if let Ok(c_resp) = apply_gitea_headers(client.get(&comments_url), Some(&token))
        .send()
        .await
    {
        if c_resp.status().is_success() {
            if let Ok(c_raw) = c_resp.text().await {
                if let Ok(comments) = parse_gitea_comments_json(&c_raw) {
                    pr.review_comments = comments;
                }
            }
        }
    }

    Ok(Some(pr))
}

async fn gitea_get_check_log(parsed: &ParsedRemote, check_id_or_url: &str) -> Result<String> {
    let Some(token) = resolve_gitea_token(&parsed.scheme, &parsed.host).await else {
        return Ok(
            "未配置 GITEA_TOKEN 或 git credential 令牌，无法获取 Gitea 检查日志。".to_string(),
        );
    };

    if check_id_or_url.starts_with("http://") || check_id_or_url.starts_with("https://") {
        // Strictly require exact (scheme, host, effective_port) origin match before attaching Gitea token
        // to prevent https->http scheme downgrade or cross-port credential exfiltration.
        let expected_origin = format!("{}://{}", parsed.scheme, parsed.host);
        let same_origin = url::Url::parse(&expected_origin)
            .ok()
            .zip(url::Url::parse(check_id_or_url).ok())
            .is_some_and(|(base, target)| {
                base.scheme().eq_ignore_ascii_case(target.scheme())
                    && base
                        .host_str()
                        .zip(target.host_str())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                    && base.port_or_known_default() == target.port_or_known_default()
            });
        if same_origin {
            let client = build_forge_http_client()?;
            let req = apply_gitea_headers(client.get(check_id_or_url), Some(&token));
            if let Ok(resp) = req.send().await {
                if resp.status().is_success() {
                    if let Ok(body) = resp.text().await {
                        let trimmed = body.trim();
                        if !trimmed.is_empty() && !trimmed.starts_with("<!DOCTYPE") && !trimmed.starts_with("<html") {
                            return Ok(truncate_log_tail(trimmed, MAX_CHECK_LOG_BYTES));
                        }
                    }
                }
            }
        }
        return Ok(format!(
            "Gitea 检查详情位于网页链接（无纯文本日志接口）：{check_id_or_url}"
        ));
    }

    Ok(format!(
        "Gitea 检查 ID `{check_id_or_url}` 请前往 {}://{}/{}/{} 查看完整执行日志。",
        parsed.scheme, parsed.host, parsed.owner, parsed.repo
    ))
}

async fn gitea_list_issues(parsed: &ParsedRemote, limit: usize) -> Result<Vec<ForgeIssueItem>> {
    let Some(token) = resolve_gitea_token(&parsed.scheme, &parsed.host).await else {
        return Ok(Vec::new());
    };

    let client = build_forge_http_client()?;
    let url = format!(
        "{}://{}/api/v1/repos/{}/{}/issues?state=open&type=issues&limit={limit}",
        parsed.scheme, parsed.host, parsed.owner, parsed.repo
    );

    let resp = apply_gitea_headers(client.get(&url), Some(&token))
        .send()
        .await
        .with_context(|| format!("请求 Gitea Issues 失败: {url}"))?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED
        || resp.status() == reqwest::StatusCode::FORBIDDEN
    {
        bail!("Gitea 认证失败（HTTP {}），请检查 GITEA_TOKEN 权限", resp.status().as_u16());
    }
    if !resp.status().is_success() {
        bail!("Gitea Issues API 返回 HTTP {}", resp.status().as_u16());
    }

    let raw = resp.text().await.context("读取 Gitea Issues 响应失败")?;
    parse_gitea_issues_json(&raw)
}

/* =========================================================================
 * 4. Forge JSON Parsers & ID Extractors (Pure, Unit-Testable)
 * ========================================================================= */

fn normalize_check_status(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "completed" | "success" | "passed" | "failed" | "failure" | "error" | "canceled"
        | "cancelled" | "skipped" | "neutral" | "timed_out" | "manual" => "completed".to_string(),
        "in_progress" | "running" | "executing" => "in_progress".to_string(),
        "queued" | "waiting" | "created" | "scheduled" => "queued".to_string(),
        "pending" => "pending".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_check_conclusion(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    let normalized = match s.to_ascii_lowercase().as_str() {
        "success" | "passed" | "ok" => "success",
        "failure" | "failed" | "error" | "action_required" | "startup_failure" => "failure",
        "cancelled" | "canceled" => "cancelled",
        "skipped" => "skipped",
        "neutral" => "neutral",
        "timed_out" | "timeout" => "timed_out",
        "pending" | "running" | "queued" | "in_progress" | "created" => "pending",
        other => return Some(other.to_string()),
    };
    Some(normalized.to_string())
}

fn normalize_pr_state(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "open" | "opened" => "open".to_string(),
        "merged" => "merged".to_string(),
        "closed" => "closed".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "open".to_string(),
    }
}

pub fn extract_github_run_and_job_id(input: &str) -> (Option<String>, Option<String>) {
    let trimmed = input.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return (Some(trimmed.to_string()), None);
    }

    let mut run_id: Option<String> = None;
    let mut job_id: Option<String> = None;

    if let Some(idx) = trimmed.find("/actions/runs/") {
        let tail = &trimmed[idx + "/actions/runs/".len()..];
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            run_id = Some(digits);
        }
    }

    for marker in ["/job/", "/jobs/"] {
        if let Some(idx) = trimmed.find(marker) {
            let tail = &trimmed[idx + marker.len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                job_id = Some(digits);
                break;
            }
        }
    }

    if run_id.is_none() && job_id.is_none() {
        if let Some(idx) = trimmed.find("/runs/") {
            let tail = &trimmed[idx + "/runs/".len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                job_id = Some(digits);
            }
        }
    }

    (run_id, job_id)
}

pub fn extract_gitlab_job_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Some(trimmed.to_string());
    }
    if let Some(idx) = trimmed.rfind("/jobs/") {
        let tail = &trimmed[idx + "/jobs/".len()..];
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(digits);
        }
    }
    None
}

pub fn parse_github_pr_json(raw: &str) -> Result<ForgePrStatus> {
    let val: Value = serde_json::from_str(raw).context("解析 GitHub PR JSON 失败")?;
    let number = val.get("number").and_then(Value::as_i64).unwrap_or(0);
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let body = val
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let url = val
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let state = normalize_pr_state(val.get("state").and_then(Value::as_str).unwrap_or("open"));
    let is_draft = val
        .get("isDraft")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let head_branch = val
        .get("headRefName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let base_branch = val
        .get("baseRefName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mergeable = val
        .get("mergeable")
        .and_then(Value::as_str)
        .map(|s| s.to_ascii_lowercase());
    let updated_at = val
        .get("updatedAt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let mut checks = Vec::new();
    if let Some(arr) = val.get("statusCheckRollup").and_then(Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let name = item
                .get("name")
                .or_else(|| item.get("context"))
                .and_then(Value::as_str)
                .unwrap_or("check")
                .to_string();
            let details_url = item
                .get("detailsUrl")
                .or_else(|| item.get("targetUrl"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let raw_status = item
                .get("status")
                .or_else(|| item.get("state"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let raw_conclusion = item
                .get("conclusion")
                .and_then(Value::as_str)
                .or_else(|| item.get("state").and_then(Value::as_str));
            let id = item
                .get("databaseId")
                .and_then(Value::as_i64)
                .map(|n| n.to_string())
                .or_else(|| item.get("id").and_then(Value::as_str).map(str::to_string))
                .or_else(|| {
                    details_url.as_deref().and_then(|u| {
                        let (r, j) = extract_github_run_and_job_id(u);
                        j.or(r)
                    })
                })
                .unwrap_or_else(|| format!("gh-check-{idx}"));
            let started_at = item
                .get("startedAt")
                .and_then(Value::as_str)
                .map(str::to_string);

            checks.push(ForgeCiCheck {
                id,
                name,
                status: normalize_check_status(raw_status),
                conclusion: normalize_check_conclusion(raw_conclusion),
                details_url,
                started_at,
            });
        }
    }

    Ok(ForgePrStatus {
        number,
        title,
        body,
        url,
        state,
        is_draft,
        head_branch,
        base_branch,
        mergeable,
        checks,
        review_comments: Vec::new(),
        updated_at,
    })
}

pub fn parse_github_review_comments_json(raw: &str) -> Result<Vec<ForgeReviewComment>> {
    let arr: Vec<Value> =
        serde_json::from_str(raw).context("解析 GitHub PR review comments JSON 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .or_else(|| item.get("id").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| format!("gh-rc-{idx}"));
        let author = item
            .get("user")
            .and_then(|u| u.get("login"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let line = item
            .get("line")
            .and_then(Value::as_i64)
            .or_else(|| item.get("original_line").and_then(Value::as_i64));
        let body = item
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = item
            .get("html_url")
            .and_then(Value::as_str)
            .map(str::to_string);
        let created_at = item
            .get("created_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let resolved = item
            .get("resolved")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        out.push(ForgeReviewComment {
            id,
            author,
            path,
            line,
            body,
            url,
            created_at,
            resolved,
        });
    }
    Ok(out)
}

pub fn parse_github_issues_json(raw: &str) -> Result<Vec<ForgeIssueItem>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 GitHub Issues JSON 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let number = item.get("number").and_then(Value::as_i64).unwrap_or(0);
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let body = item
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = item
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("open")
            .to_ascii_lowercase();
        let labels = item
            .get("labels")
            .and_then(Value::as_array)
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| {
                        l.get("name")
                            .and_then(Value::as_str)
                            .or_else(|| l.as_str())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let author = item
            .get("author")
            .and_then(|a| a.get("login"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let updated_at = item
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        out.push(ForgeIssueItem {
            number,
            title,
            body,
            url,
            state,
            labels,
            author,
            updated_at,
        });
    }
    Ok(out)
}

pub fn parse_gitlab_mr_json(raw: &str) -> Result<(ForgePrStatus, Option<i64>)> {
    let val: Value = serde_json::from_str(raw).context("解析 GitLab MR JSON 失败")?;
    let number = val
        .get("iid")
        .or_else(|| val.get("id"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let body = val
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let url = val
        .get("web_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let state = normalize_pr_state(val.get("state").and_then(Value::as_str).unwrap_or("opened"));
    let is_draft = val
        .get("draft")
        .or_else(|| val.get("work_in_progress"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let head_branch = val
        .get("source_branch")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let base_branch = val
        .get("target_branch")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mergeable = val
        .get("detailed_merge_status")
        .or_else(|| val.get("merge_status"))
        .and_then(Value::as_str)
        .map(|s| match s {
            "mergeable" | "can_be_merged" => "mergeable".to_string(),
            "conflict" | "cannot_be_merged" => "conflicting".to_string(),
            other => other.to_ascii_lowercase(),
        });
    let updated_at = val
        .get("updated_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let pipeline = val.get("head_pipeline").or_else(|| val.get("pipeline"));
    let pipeline_id = pipeline.and_then(|p| p.get("id")).and_then(Value::as_i64);
    let mut checks = Vec::new();
    if let Some(p) = pipeline {
        let p_status = p
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        checks.push(ForgeCiCheck {
            id: pipeline_id
                .map(|n| n.to_string())
                .unwrap_or_else(|| "gl-pipeline".to_string()),
            name: format!(
                "Pipeline #{}",
                pipeline_id.map(|n| n.to_string()).unwrap_or_default()
            ),
            status: normalize_check_status(p_status),
            conclusion: normalize_check_conclusion(Some(p_status)),
            details_url: p.get("web_url").and_then(Value::as_str).map(str::to_string),
            started_at: p
                .get("started_at")
                .or_else(|| p.get("created_at"))
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }

    Ok((
        ForgePrStatus {
            number,
            title,
            body,
            url,
            state,
            is_draft,
            head_branch,
            base_branch,
            mergeable,
            checks,
            review_comments: Vec::new(),
            updated_at,
        },
        pipeline_id,
    ))
}

pub fn parse_gitlab_jobs_json(raw: &str) -> Result<Vec<ForgeCiCheck>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 GitLab pipeline jobs JSON 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("gl-job-{idx}"));
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("job")
            .to_string();
        let raw_status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        out.push(ForgeCiCheck {
            id,
            name,
            status: normalize_check_status(raw_status),
            conclusion: normalize_check_conclusion(Some(raw_status)),
            details_url: item
                .get("web_url")
                .and_then(Value::as_str)
                .map(str::to_string),
            started_at: item
                .get("started_at")
                .or_else(|| item.get("created_at"))
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    Ok(out)
}

pub fn parse_gitlab_discussions_json(raw: &str, mr_url: &str) -> Result<Vec<ForgeReviewComment>> {
    let arr: Vec<Value> =
        serde_json::from_str(raw).context("解析 GitLab discussions JSON 失败")?;
    let mut out = Vec::new();
    for disc in arr {
        let Some(notes) = disc.get("notes").and_then(Value::as_array) else {
            continue;
        };
        for note in notes {
            if note.get("system").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let id = note
                .get("id")
                .and_then(Value::as_i64)
                .map(|n| n.to_string())
                .unwrap_or_default();
            let author = note
                .get("author")
                .and_then(|a| a.get("username"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let pos = note.get("position");
            let path = pos
                .and_then(|p| p.get("new_path").or_else(|| p.get("old_path")))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let line = pos.and_then(|p| {
                p.get("new_line")
                    .and_then(Value::as_i64)
                    .or_else(|| p.get("old_line").and_then(Value::as_i64))
            });
            let body = note
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let created_at = note
                .get("created_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let resolved = note
                .get("resolved")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let url = if !mr_url.is_empty() && !id.is_empty() {
                Some(format!("{mr_url}#note_{id}"))
            } else {
                None
            };

            out.push(ForgeReviewComment {
                id,
                author,
                path,
                line,
                body,
                url,
                created_at,
                resolved,
            });
        }
    }
    Ok(out)
}

pub fn parse_gitlab_issues_json(raw: &str) -> Result<Vec<ForgeIssueItem>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 GitLab Issues JSON 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let number = item
            .get("iid")
            .or_else(|| item.get("id"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let body = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = item
            .get("web_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = normalize_pr_state(item.get("state").and_then(Value::as_str).unwrap_or("open"));
        let labels = item
            .get("labels")
            .and_then(Value::as_array)
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| l.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let author = item
            .get("author")
            .and_then(|a| a.get("username"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let updated_at = item
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        out.push(ForgeIssueItem {
            number,
            title,
            body,
            url,
            state,
            labels,
            author,
            updated_at,
        });
    }
    Ok(out)
}

pub fn parse_gitea_pr_list_json(
    raw: &str,
    current_branch: &str,
) -> Result<Option<(ForgePrStatus, Option<String>)>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 Gitea PR 列表 JSON 失败")?;
    let matched = arr.into_iter().find(|pr| {
        let head_ref = pr
            .get("head")
            .and_then(|h| h.get("ref"))
            .and_then(Value::as_str)
            .unwrap_or("");
        !current_branch.is_empty() && head_ref == current_branch
    });

    let Some(val) = matched else {
        return Ok(None);
    };

    let number = val.get("number").and_then(Value::as_i64).unwrap_or(0);
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let body = val
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let url = val
        .get("html_url")
        .or_else(|| val.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let merged = val.get("merged").and_then(Value::as_bool).unwrap_or(false);
    let state = if merged {
        "merged".to_string()
    } else {
        normalize_pr_state(val.get("state").and_then(Value::as_str).unwrap_or("open"))
    };
    let is_draft = val
        .get("draft")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| title.starts_with("WIP:") || title.starts_with("[WIP]"));
    let head_branch = val
        .get("head")
        .and_then(|h| h.get("ref"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let head_sha = val
        .get("head")
        .and_then(|h| h.get("sha"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let base_branch = val
        .get("base")
        .and_then(|b| b.get("ref"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mergeable = val
        .get("mergeable")
        .and_then(Value::as_bool)
        .map(|m| if m { "mergeable" } else { "conflicting" }.to_string());
    let updated_at = val
        .get("updated_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    Ok(Some((
        ForgePrStatus {
            number,
            title,
            body,
            url,
            state,
            is_draft,
            head_branch,
            base_branch,
            mergeable,
            checks: Vec::new(),
            review_comments: Vec::new(),
            updated_at,
        },
        head_sha,
    )))
}

pub fn parse_gitea_statuses_json(raw: &str) -> Result<Vec<ForgeCiCheck>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 Gitea commit statuses 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("gt-status-{idx}"));
        let name = item
            .get("context")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| item.get("description").and_then(Value::as_str))
            .unwrap_or("status")
            .to_string();
        let raw_status = item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending");
        out.push(ForgeCiCheck {
            id,
            name,
            status: normalize_check_status(raw_status),
            conclusion: normalize_check_conclusion(Some(raw_status)),
            details_url: item
                .get("target_url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            started_at: item
                .get("created_at")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    Ok(out)
}

pub fn parse_gitea_comments_json(raw: &str) -> Result<Vec<ForgeReviewComment>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 Gitea comments 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("gt-rc-{idx}"));
        let author = item
            .get("user")
            .and_then(|u| u.get("login").or_else(|| u.get("username")))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let body = item
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = item
            .get("html_url")
            .and_then(Value::as_str)
            .map(str::to_string);
        let created_at = item
            .get("created_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(ForgeReviewComment {
            id,
            author,
            path: String::new(),
            line: None,
            body,
            url,
            created_at,
            resolved: false,
        });
    }
    Ok(out)
}

pub fn parse_gitea_issues_json(raw: &str) -> Result<Vec<ForgeIssueItem>> {
    let arr: Vec<Value> = serde_json::from_str(raw).context("解析 Gitea Issues JSON 失败")?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        // Gitea `/issues` may include PRs if server ignores `type=issues`; skip them cleanly.
        if item.get("pull_request").is_some_and(|v| !v.is_null()) {
            continue;
        }
        let number = item.get("number").and_then(Value::as_i64).unwrap_or(0);
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let body = item
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = item
            .get("html_url")
            .or_else(|| item.get("url"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = normalize_pr_state(item.get("state").and_then(Value::as_str).unwrap_or("open"));
        let labels = item
            .get("labels")
            .and_then(Value::as_array)
            .map(|ls| {
                ls.iter()
                    .filter_map(|l| l.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let author = item
            .get("user")
            .and_then(|u| u.get("login").or_else(|| u.get("username")))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let updated_at = item
            .get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        out.push(ForgeIssueItem {
            number,
            title,
            body,
            url,
            state,
            labels,
            author,
            updated_at,
        });
    }
    Ok(out)
}

/* =========================================================================
 * 5. Turn-Scoped Diff Between Checkpoints (or Latest Checkpoint -> Working Tree)
 * ========================================================================= */

struct TempIndexGuard {
    path: PathBuf,
}

impl TempIndexGuard {
    fn new(prefix: &str) -> Self {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let path = std::env::temp_dir().join(format!("keel-{prefix}-{id}.idx"));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let lock = PathBuf::from(format!("{}.lock", self.path.to_string_lossy()));
        let _ = fs::remove_file(lock);
    }
}

fn git_with_index(repo: &Path, temp_index: Option<&Path>, args: &[&str]) -> Result<Output> {
    let mut cmd = git_cmd(repo);
    if let Some(idx) = temp_index {
        cmd.env("GIT_INDEX_FILE", idx);
    }
    cmd.args(args)
        .output()
        .with_context(|| format!("run git {} in {}", args.join(" "), repo.display()))
}

fn git_checked_trim(repo: &Path, temp_index: Option<&Path>, args: &[&str]) -> Result<String> {
    let out = git_with_index(repo, temp_index, args)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn git_checked_raw_string(repo: &Path, temp_index: Option<&Path>, args: &[&str]) -> Result<String> {
    let out = git_with_index(repo, temp_index, args)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn parse_nul_paths(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

fn parse_name_status_z(raw: &[u8]) -> Vec<(char, String)> {
    let tokens: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|s| !s.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        let status_str = String::from_utf8_lossy(tokens[i]);
        let code = status_str.chars().next().unwrap_or('M');
        let path = String::from_utf8_lossy(tokens[i + 1]).into_owned();
        out.push((code, path));
        i += 2;
    }
    out
}

/// Captures the current working tree (staged + unstaged + untracked non-secret files) into
/// a temporary Git tree OID without touching `.git/index`, `HEAD`, or working tree files.
fn capture_current_wip_tree_oid(repo: &Path) -> Result<String> {
    let git_dir = PathBuf::from(git_checked_trim(
        repo,
        None,
        &["rev-parse", "--absolute-git-dir"],
    )?);
    let has_head = git_with_index(repo, None, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .map(|o| o.status.success())
        .unwrap_or(false);

    let temp_idx = TempIndexGuard::new("turn-diff");
    let real_index = git_dir.join("index");
    if real_index.exists() {
        fs::copy(&real_index, temp_idx.path())
            .context("copy git index for turn-scoped diff snapshot")?;
    } else if has_head {
        git_checked_trim(repo, Some(temp_idx.path()), &["read-tree", "HEAD"])?;
    } else {
        git_checked_trim(repo, Some(temp_idx.path()), &["read-tree", "--empty"])?;
    }

    // Remove secret-guarded staged entries from the temporary index so diffs stay consistent
    // with `checkpoint::create_turn_checkpoint` snapshots.
    let staged_out = if has_head {
        git_with_index(
            repo,
            Some(temp_idx.path()),
            &["diff", "--cached", "--no-renames", "--name-status", "-z", "HEAD"],
        )?
    } else {
        git_with_index(repo, Some(temp_idx.path()), &["ls-files", "--cached", "-z"])?
    };
    if staged_out.status.success() {
        let staged_paths: Vec<String> = if has_head {
            parse_name_status_z(&staged_out.stdout)
                .into_iter()
                .filter(|(c, _)| *c != 'D')
                .map(|(_, p)| p)
                .collect()
        } else {
            parse_nul_paths(&staged_out.stdout)
        };
        for rel in staged_paths {
            if keel_sync::is_secret_guarded(&rel) {
                if has_head {
                    let _ = git_with_index(
                        repo,
                        Some(temp_idx.path()),
                        &["reset", "-q", "HEAD", "--", &rel],
                    );
                } else {
                    let _ = git_with_index(
                        repo,
                        Some(temp_idx.path()),
                        &["update-index", "--force-remove", "--", &rel],
                    );
                }
            }
        }
    }

    let wt_diff = git_with_index(
        repo,
        None,
        &["diff", "--no-renames", "--name-status", "-z"],
    )?;
    let untracked = git_with_index(
        repo,
        None,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;

    let mut to_add: BTreeSet<String> = BTreeSet::new();
    let mut to_remove: BTreeSet<String> = BTreeSet::new();

    if wt_diff.status.success() {
        for (status, rel) in parse_name_status_z(&wt_diff.stdout) {
            if status == 'D' {
                to_remove.insert(rel);
            } else {
                to_add.insert(rel);
            }
        }
    }
    if untracked.status.success() {
        for rel in parse_nul_paths(&untracked.stdout) {
            if !rel.starts_with(".keel-worktrees/") && rel != ".keel-worktrees" {
                to_add.insert(rel);
            }
        }
    }

    for rel in to_remove {
        if keel_sync::is_secret_guarded(&rel) {
            continue;
        }
        let _ = git_with_index(
            repo,
            Some(temp_idx.path()),
            &["update-index", "--force-remove", "--", &rel],
        );
    }

    let mut running_bytes = 0u64;
    for rel in to_add {
        if keel_sync::is_secret_guarded(&rel) {
            continue;
        }
        let full = repo.join(&rel);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.is_dir() {
            continue;
        }
        let size = meta.len();
        if size > MAX_TURN_FILE_BYTES
            || running_bytes.saturating_add(size) > MAX_TURN_TOTAL_DELTA_BYTES
        {
            continue;
        }
        running_bytes = running_bytes.saturating_add(size);
        let _ = git_with_index(
            repo,
            Some(temp_idx.path()),
            &["update-index", "--add", "--replace", "--", &rel],
        );
    }

    git_checked_trim(repo, Some(temp_idx.path()), &["write-tree"])
}

fn normalize_checkpoint_ref(checkpoint_ref: &str) -> Result<String> {
    let raw = checkpoint_ref.trim();
    if raw.is_empty() || raw.starts_with('-') || raw.contains("..") || raw.contains('\0') {
        bail!("invalid checkpoint reference: {checkpoint_ref:?}");
    }
    let prefix_slash = format!("{CHECKPOINT_REF_PREFIX}/");
    if raw.starts_with(&prefix_slash) {
        Ok(raw.to_string())
    } else if raw.starts_with("refs/") {
        bail!("refusing to diff non-checkpoint ref `{raw}` (must be under `{CHECKPOINT_REF_PREFIX}/`)");
    } else {
        Ok(format!("{CHECKPOINT_REF_PREFIX}/{raw}"))
    }
}

/// Computes a Turn-Scoped Git diff isolating ONLY the changes introduced during Turn #N:
/// - Resolves the pre-turn checkpoint snapshot ref (`checkpoint_ref`).
/// - If a subsequent non-backup turn checkpoint exists for `thread_id`, diffs
///   `checkpoint_ref^{tree}` -> `next_checkpoint^{tree}`.
/// - Otherwise (latest turn), diffs `checkpoint_ref^{tree}` -> current working tree snapshot
///   (including staged, unstaged, and untracked non-secret files).
pub fn git_diff_turn_checkpoint(
    repo_path: &str,
    thread_id: &str,
    checkpoint_ref: &str,
) -> Result<ScopedGitDiffResponse> {
    let expanded = validate_git_repo_path(repo_path)?;

    let raw_input = checkpoint_ref.trim();
    if raw_input.is_empty()
        || raw_input.starts_with('-')
        || raw_input.contains("..")
        || raw_input.contains('\0')
    {
        bail!("invalid checkpoint reference: {checkpoint_ref:?}");
    }

    // List checkpoints for the thread (newest-first) and reverse to chronological order.
    let mut chronological = checkpoint::list_turn_checkpoints(&expanded, thread_id)?;
    chronological.reverse();

    // Resolve `checkpoint_ref` either by matching a record (ref_name / checkpoint_id / turn_id)
    // or directly via normalized checkpoint ref path.
    let matched_record = chronological
        .iter()
        .find(|r| r.ref_name == raw_input || r.checkpoint_id == raw_input || r.turn_id == raw_input)
        .cloned();

    let start_ref_name = if let Some(ref rec) = matched_record {
        rec.ref_name.clone()
    } else {
        normalize_checkpoint_ref(raw_input)?
    };

    let start_commit_oid = git_checked_trim(
        &expanded,
        None,
        &["rev-parse", "--verify", &format!("{start_ref_name}^{{commit}}")],
    )
    .with_context(|| format!("checkpoint `{start_ref_name}` does not exist"))?;

    let start_tree_oid = git_checked_trim(
        &expanded,
        None,
        &["rev-parse", &format!("{start_commit_oid}^{{tree}}")],
    )?;

    // Filter out auto-backup checkpoints when finding the next chronological turn boundary,
    // unless the requested checkpoint itself is a backup checkpoint.
    let is_self_backup = matched_record
        .as_ref()
        .is_some_and(|r| r.turn_id.starts_with("backup-before-restore-"));
    let turn_sequence: Vec<_> = chronological
        .into_iter()
        .filter(|r| {
            is_self_backup
                || r.ref_name == start_ref_name
                || !r.turn_id.starts_with("backup-before-restore-")
        })
        .collect();

    let next_checkpoint = turn_sequence
        .iter()
        .position(|r| r.ref_name == start_ref_name)
        .and_then(|idx| turn_sequence.get(idx + 1));

    let end_tree_oid = if let Some(next_rec) = next_checkpoint {
        git_checked_trim(
            &expanded,
            None,
            &["rev-parse", &format!("{}^{{tree}}", next_rec.commit_oid)],
        )?
    } else {
        capture_current_wip_tree_oid(&expanded)?
    };

    let raw_diff = git_checked_raw_string(
        &expanded,
        None,
        &[
            "diff",
            "--no-color",
            "--unified=3",
            &start_tree_oid,
            &end_tree_oid,
        ],
    )?;

    let limits = DiffLimits::default();
    let parsed = parse_unified_diff_with_limits(&raw_diff, limits, false);
    let mut files = Vec::with_capacity(parsed.items.len());
    let mut file_meta = Vec::with_capacity(parsed.items.len());
    for (df, meta) in parsed.items {
        files.push(df);
        file_meta.push(meta);
    }

    let truncation_notice = if parsed.truncated {
        let mut reasons = Vec::new();
        if parsed.omitted_files > 0 {
            reasons.push(format!(
                "已省略 {} 个超出单次 {} 文件上限的变更文件",
                parsed.omitted_files, limits.max_files
            ));
        }
        if parsed.total_bytes_cap_hit {
            reasons.push("总 Diff 体积超过安全上限，尾部内容已截断".to_string());
        }
        if parsed.per_file_truncated_count > 0 {
            reasons.push(format!(
                "{} 个大文件或自动生成文件超过单文件预览上限，已截断",
                parsed.per_file_truncated_count
            ));
        }
        if reasons.is_empty() {
            reasons.push("已触发大仓安全保护，部分 Diff 内容已截断".to_string());
        }
        Some(reasons.join("；"))
    } else {
        None
    };

    let total_add: i64 = files.iter().map(|f| f.add).sum();
    let total_del: i64 = files.iter().map(|f| f.del).sum();
    let is_dirty = !files.is_empty();
    let branch = read_current_branch(&expanded).unwrap_or_else(|| "main".to_string());
    let turn_label = matched_record
        .as_ref()
        .map(|r| r.turn_id.as_str())
        .unwrap_or(raw_input);

    Ok(ScopedGitDiffResponse {
        diff: GitDiffResponse {
            files,
            total_add,
            total_del,
            branch,
            is_dirty,
            repo_path: expanded.display().to_string(),
        },
        scope: format!("turn:{turn_label}"),
        base_branch: Some(start_ref_name),
        file_meta,
        truncated: parsed.truncated,
        truncation_notice,
        omitted_files: parsed.omitted_files,
    })
}

/* =========================================================================
 * Unit Tests
 * ========================================================================= */

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use tempfile::TempDir;

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = git_cmd(dir).args(args).output().expect("git spawn failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn test_parse_remote_url_github_gitlab_gitea_and_unknown() {
        // GitHub HTTPS + SSH + credentials redaction
        let gh_https = parse_remote_url("https://github.com/acme/keel.git", None).unwrap();
        assert_eq!(gh_https.kind, ForgeKind::Github);
        assert_eq!(gh_https.host, "github.com");
        assert_eq!(gh_https.owner, "acme");
        assert_eq!(gh_https.repo, "keel");

        let gh_ssh = parse_remote_url("git@github.com:acme/keel.git", None).unwrap();
        assert_eq!(gh_ssh.kind, ForgeKind::Github);
        assert_eq!(gh_ssh.host, "github.com");
        assert_eq!(gh_ssh.owner, "acme");
        assert_eq!(gh_ssh.repo, "keel");

        let fake_gh_token = ["ghp_", "secret"].concat();
        let gh_cred = parse_remote_url(
            &format!("https://x-access-token:{fake_gh_token}@github.com/acme/keel.git"),
            None,
        )
        .unwrap();
        assert!(!gh_cred.sanitized_url.contains(&fake_gh_token));
        assert_eq!(gh_cred.sanitized_url, "https://github.com/acme/keel.git");

        // GitLab nested subgroups
        let gl = parse_remote_url("https://gitlab.com/org/platform/sub/keel-core.git", None)
            .unwrap();
        assert_eq!(gl.kind, ForgeKind::Gitlab);
        assert_eq!(gl.host, "gitlab.com");
        assert_eq!(gl.owner, "org/platform/sub");
        assert_eq!(gl.repo, "keel-core");

        let gl_ssh = parse_remote_url("git@gitlab.corp.example:team/app", None).unwrap();
        assert_eq!(gl_ssh.kind, ForgeKind::Gitlab);
        assert_eq!(gl_ssh.host, "gitlab.corp.example");
        assert_eq!(gl_ssh.owner, "team");
        assert_eq!(gl_ssh.repo, "app");

        // Gitea / Forgejo / Codeberg (including SSH port stripping & HTTP port preservation)
        let gt_ssh =
            parse_remote_url("ssh://git@gitea.example.com:2222/ops/keel.git", None).unwrap();
        assert_eq!(gt_ssh.kind, ForgeKind::Gitea);
        assert_eq!(gt_ssh.host, "gitea.example.com");
        assert_eq!(gt_ssh.owner, "ops");
        assert_eq!(gt_ssh.repo, "keel");

        let gt_http =
            parse_remote_url("http://gitea.local:3000/ops/keel.git", None).unwrap();
        assert_eq!(gt_http.kind, ForgeKind::Gitea);
        assert_eq!(gt_http.scheme, "http");
        assert_eq!(gt_http.host, "gitea.local:3000");

        let cb = parse_remote_url("https://codeberg.org/alice/tool.git", None).unwrap();
        assert_eq!(cb.kind, ForgeKind::Gitea);

        // Unknown host + explicit override
        let unk = parse_remote_url("https://git.internal.corp/team/service.git", None).unwrap();
        assert_eq!(unk.kind, ForgeKind::Unknown);
        assert_eq!(unk.owner, "team");
        assert_eq!(unk.repo, "service");

        let forced =
            parse_remote_url("https://git.internal.corp/team/service.git", Some("gitea")).unwrap();
        assert_eq!(forced.kind, ForgeKind::Gitea);
    }

    #[test]
    fn test_extract_ci_ids_and_forge_json_parsers() {
        assert_eq!(
            extract_github_run_and_job_id(
                "https://github.com/acme/keel/actions/runs/112233/job/445566"
            ),
            (Some("112233".to_string()), Some("445566".to_string()))
        );
        assert_eq!(
            extract_github_run_and_job_id("998877"),
            (Some("998877".to_string()), None)
        );
        assert_eq!(
            extract_gitlab_job_id("https://gitlab.com/acme/keel/-/jobs/778899"),
            Some("778899".to_string())
        );

        let gh_pr = parse_github_pr_json(
            r#"{
                "number": 42,
                "title": "feat: add forge panel",
                "body": "Implements PR banner",
                "url": "https://github.com/acme/keel/pull/42",
                "state": "OPEN",
                "isDraft": false,
                "headRefName": "feat/forge",
                "baseRefName": "main",
                "mergeable": "MERGEABLE",
                "updatedAt": "2026-12-11T10:00:00Z",
                "statusCheckRollup": [
                    {
                        "name": "cargo test",
                        "status": "COMPLETED",
                        "conclusion": "FAILURE",
                        "detailsUrl": "https://github.com/acme/keel/actions/runs/100/job/200",
                        "startedAt": "2026-12-11T09:58:00Z"
                    }
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(gh_pr.number, 42);
        assert_eq!(gh_pr.state, "open");
        assert_eq!(gh_pr.checks.len(), 1);
        assert_eq!(gh_pr.checks[0].id, "200");
        assert_eq!(gh_pr.checks[0].conclusion.as_deref(), Some("failure"));

        let gl_mr = parse_gitlab_mr_json(
            r#"{
                "iid": 17,
                "title": "Draft: GitLab MR",
                "description": "Body",
                "web_url": "https://gitlab.com/acme/keel/-/merge_requests/17",
                "state": "opened",
                "draft": true,
                "source_branch": "feat/gl",
                "target_branch": "main",
                "detailed_merge_status": "mergeable",
                "updated_at": "2026-12-11T10:00:00Z",
                "head_pipeline": { "id": 501, "status": "running", "web_url": "https://gitlab.com/acme/keel/-/pipelines/501" }
            }"#,
        )
        .unwrap();
        assert_eq!(gl_mr.0.number, 17);
        assert!(gl_mr.0.is_draft);
        assert_eq!(gl_mr.1, Some(501));
        assert_eq!(gl_mr.0.checks[0].status, "in_progress");

        let (gt_pr, sha) = parse_gitea_pr_list_json(
            r#"[
                {
                    "number": 9,
                    "title": "Gitea PR",
                    "body": "desc",
                    "html_url": "https://gitea.example.com/ops/keel/pulls/9",
                    "state": "open",
                    "draft": false,
                    "mergeable": true,
                    "head": { "ref": "feat/gitea", "sha": "abc123" },
                    "base": { "ref": "main" },
                    "updated_at": "2026-12-11T10:00:00Z"
                }
            ]"#,
            "feat/gitea",
        )
        .unwrap()
        .unwrap();
        assert_eq!(gt_pr.number, 9);
        assert_eq!(sha.as_deref(), Some("abc123"));
        assert_eq!(gt_pr.mergeable.as_deref(), Some("mergeable"));

        let gt_checks = parse_gitea_statuses_json(
            r#"[{"id": 5, "context": "ci/build", "status": "success", "target_url": "https://ci.example/5", "created_at": "2026-12-11T10:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gt_checks.len(), 1);
        assert_eq!(gt_checks[0].conclusion.as_deref(), Some("success"));

        let gt_issues = parse_gitea_issues_json(
            r#"[
                {"number": 3, "title": "Real issue", "body": "fix bug", "html_url": "https://gitea.example.com/ops/keel/issues/3", "state": "open", "labels": [{"name": "bug"}], "user": {"login": "alice"}, "updated_at": "2026-12-11T10:00:00Z"},
                {"number": 9, "title": "PR disguised as issue", "pull_request": {"merged": false}, "state": "open"}
            ]"#,
        )
        .unwrap();
        assert_eq!(gt_issues.len(), 1);
        assert_eq!(gt_issues[0].number, 3);
        assert_eq!(gt_issues[0].labels, vec!["bug".to_string()]);

        let gh_comments = parse_github_review_comments_json(
            r#"[{"id": 55, "user": {"login": "bob"}, "path": "src/app.rs", "line": 18, "body": "check null", "html_url": "https://github.com/acme/keel/pull/42#discussion_r55", "created_at": "2026-12-11T10:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gh_comments.len(), 1);
        assert_eq!(gh_comments[0].path, "src/app.rs");
        assert_eq!(gh_comments[0].line, Some(18));

        let gh_issues = parse_github_issues_json(
            r#"[{"number": 11, "title": "Crash on empty repo", "body": "details", "url": "https://github.com/acme/keel/issues/11", "state": "OPEN", "labels": [{"name": "P0"}], "author": {"login": "carol"}, "updatedAt": "2026-12-11T10:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gh_issues.len(), 1);
        assert_eq!(gh_issues[0].author, "carol");

        let gl_jobs = parse_gitlab_jobs_json(
            r#"[{"id": 88, "name": "clippy", "status": "failed", "web_url": "https://gitlab.com/acme/keel/-/jobs/88", "started_at": "2026-12-11T10:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gl_jobs[0].conclusion.as_deref(), Some("failure"));

        let gl_disc = parse_gitlab_discussions_json(
            r#"[{"notes": [{"id": 91, "system": false, "author": {"username": "dave"}, "body": "handle timeout", "resolved": true, "created_at": "2026-12-11T10:00:00Z", "position": {"new_path": "src/net.rs", "new_line": 40}}]}]"#,
            "https://gitlab.com/acme/keel/-/merge_requests/17",
        )
        .unwrap();
        assert_eq!(gl_disc.len(), 1);
        assert!(gl_disc[0].resolved);
        assert_eq!(gl_disc[0].line, Some(40));

        let gl_issues = parse_gitlab_issues_json(
            r#"[{"iid": 6, "title": "GitLab bug", "description": "desc", "web_url": "https://gitlab.com/acme/keel/-/issues/6", "state": "opened", "labels": ["backend"], "author": {"username": "eve"}, "updated_at": "2026-12-11T10:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gl_issues[0].number, 6);
        assert_eq!(gl_issues[0].state, "open");

        let gt_comments = parse_gitea_comments_json(
            r#"[{"id": 77, "user": {"login": "frank"}, "body": "LGTM", "html_url": "https://gitea.example.com/ops/keel/pulls/9#issuecomment-77", "created_at": "2026-12-11T10:00:00Z"}]"#,
        )
        .unwrap();
        assert_eq!(gt_comments[0].author, "frank");
    }

    #[test]
    fn test_git_diff_turn_checkpoint_between_turns_and_latest_working_tree() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        let repo_str = repo.display().to_string();

        git_ok(repo, &["init", "-b", "main"]);
        git_ok(repo, &["config", "user.name", "Keel Test"]);
        git_ok(repo, &["config", "user.email", "test@keel.local"]);
        fs::write(repo.join("lib.rs"), "pub fn v() -> i32 { 1 }\n")?;
        fs::write(repo.join(".env"), "SECRET=keep-out\n")?;
        git_ok(repo, &["add", "lib.rs"]);
        git_ok(repo, &["commit", "-m", "initial"]);

        // Pre-Turn 1 checkpoint
        let c1 = checkpoint::create_turn_checkpoint(repo, "thr-q", "turn-1", Some("Before turn 1"))?;
        thread::sleep(Duration::from_millis(20));

        // Turn 1 edits lib.rs and adds turn1.rs
        fs::write(repo.join("lib.rs"), "pub fn v() -> i32 { 2 }\n")?;
        fs::write(repo.join("turn1.rs"), "pub fn from_turn_1() {}\n")?;
        fs::write(repo.join(".env"), "SECRET=mutated-but-excluded\n")?;

        // Pre-Turn 2 checkpoint (marks end of Turn 1 / start of Turn 2)
        let c2 = checkpoint::create_turn_checkpoint(repo, "thr-q", "turn-2", Some("Before turn 2"))?;
        thread::sleep(Duration::from_millis(20));

        // Turn 2 adds turn2.rs (leaving lib.rs and turn1.rs untouched!)
        fs::write(repo.join("turn2.rs"), "pub fn from_turn_2() {}\n")?;

        // 1. Turn 1 diff MUST contain ONLY Turn 1's changes (lib.rs + turn1.rs), NOT turn2.rs or .env!
        let diff_t1 = git_diff_turn_checkpoint(&repo_str, "thr-q", &c1.ref_name)?;
        assert_eq!(diff_t1.scope, "turn:turn-1");
        let t1_paths: Vec<&str> = diff_t1.diff.files.iter().map(|f| f.path.as_str()).collect();
        assert!(t1_paths.contains(&"lib.rs"), "expected lib.rs in turn-1 diff: {t1_paths:?}");
        assert!(
            t1_paths.contains(&"turn1.rs"),
            "expected turn1.rs in turn-1 diff: {t1_paths:?}"
        );
        assert!(
            !t1_paths.contains(&"turn2.rs"),
            "turn2.rs must NOT leak into turn-1 diff: {t1_paths:?}"
        );
        assert!(
            !t1_paths.contains(&".env"),
            ".env must be excluded from turn diff"
        );

        // 2. Turn 2 (latest checkpoint) diff against live working tree MUST contain ONLY turn2.rs!
        let diff_t2 = git_diff_turn_checkpoint(&repo_str, "thr-q", &c2.ref_name)?;
        assert_eq!(diff_t2.scope, "turn:turn-2");
        let t2_paths: Vec<&str> = diff_t2.diff.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(t2_paths, vec!["turn2.rs"]);
        assert_eq!(diff_t2.diff.total_add, 1);

        // 3. Reject non-checkpoint refs cleanly
        let bad = git_diff_turn_checkpoint(&repo_str, "thr-q", "refs/heads/main");
        assert!(bad.is_err());

        Ok(())
    }

    #[tokio::test]
    async fn test_detect_forge_repo_on_real_git_repo() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        git_ok(repo, &["init", "-b", "feat/demo"]);
        git_ok(
            repo,
            &["remote", "add", "origin", "https://github.com/acme/keel.git"],
        );

        let info = detect_forge_repo(&repo.display().to_string()).await?;
        assert_eq!(info.kind, ForgeKind::Github);
        assert_eq!(info.host, "github.com");
        assert_eq!(info.owner, "acme");
        assert_eq!(info.repo, "keel");
        assert_eq!(info.cli_name.as_deref(), Some("gh"));
        assert_eq!(info.current_branch.as_deref(), Some("feat/demo"));

        // Reject NUL bytes and non-git directories cleanly
        assert!(validate_git_repo_path("/tmp/bad\0path").is_err());
        let plain_dir = TempDir::new()?;
        assert!(validate_git_repo_path(&plain_dir.path().display().to_string()).is_err());
        Ok(())
    }
}

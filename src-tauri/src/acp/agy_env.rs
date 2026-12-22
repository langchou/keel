use crate::acp::registry;
use crate::types::{
    AppSettings, NativeSwarmBoardPost, NativeSwarmMember, NativeSwarmScreenshot,
    NativeSwarmSnapshot, NativeSwarmThreadGroup,
};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// Files & directories symlinked (or copied as fallback) from `~/.gemini/antigravity-cli/`
/// into each isolated Keel `agy` session pool so Google auth, MCP configs, OAuth tokens,
/// and plugins are shared while conversation DBs, brain artifacts, logs, and worktrees stay isolated.
pub const SHARED_AGY_LINKS: &[&str] = &[
    "installation_id",
    "antigravity-oauth-token",
    "mcp",
    "mcp_oauth_tokens.json",
    "plugin_data",
];

pub const DEFAULT_AGY_POOL_KEY: &str = "default";
pub const WORKTREE_AGY_POOL_KEY: &str = "worktrees";

/// Return `true` when `path` is or resides inside Keel's isolated worktree container
/// (`.keel-worktrees`), resolving `.` and `..` segments across both Unix `/` and Windows `\`.
pub fn is_worktree_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut stack: Vec<&str> = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            // Preserve Windows drive prefix (e.g. `C:`) if present at index 0.
            let keep_drive = stack.len() == 1
                && stack[0].len() == 2
                && stack[0].as_bytes()[1] == b':';
            if !stack.is_empty() && !keep_drive {
                stack.pop();
            }
            continue;
        }
        stack.push(seg);
    }
    stack
        .iter()
        .any(|seg| *seg == crate::workspace::git::WORKTREE_DIR_NAME)
}

/// Resolve and lexically validate that `worktree_path` is a safe, scoped removal target relative
/// to a non-empty `repo_path`.
///
/// - Rejects empty `repo_path` or `worktree_path`, filesystem roots (no normal path components),
///   `worktree_path == repo_path`, and any ancestor of `repo_path`.
/// - Resolves relative `worktree_path` against `repo_path` (matching `git -C <repo> worktree remove`)
///   rather than the process's current working directory, returning the normalized absolute target.
pub fn resolve_safe_worktree_removal_target(
    repo_path: &str,
    worktree_path: &str,
) -> Option<PathBuf> {
    let repo_trimmed = repo_path.trim();
    let wt_trimmed = worktree_path.trim();
    if repo_trimmed.is_empty() || wt_trimmed.is_empty() {
        return None;
    }

    let repo_norm = normalize_lexical(&registry::expand_tilde(repo_trimmed));
    if !repo_norm
        .components()
        .any(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }

    let wt_expanded = registry::expand_tilde(wt_trimmed);
    let wt_abs = if wt_expanded.is_absolute() {
        wt_expanded
    } else {
        repo_norm.join(wt_expanded)
    };
    let wt_norm = normalize_lexical(&wt_abs);
    if !wt_norm
        .components()
        .any(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }
    if repo_norm == wt_norm || repo_norm.starts_with(&wt_norm) {
        return None;
    }

    Some(wt_norm)
}

/// Async companion to [`resolve_safe_worktree_removal_target`] that additionally checks
/// canonicalized (symlink-resolved) paths via `tokio::fs::canonicalize` so symlinks such as
/// macOS `/tmp` -> `/private/tmp` cannot bypass main-repo / ancestor protection.
pub async fn resolve_safe_worktree_removal_target_async(
    repo_path: &str,
    worktree_path: &str,
) -> Option<PathBuf> {
    let wt_norm = resolve_safe_worktree_removal_target(repo_path, worktree_path)?;
    let repo_norm = normalize_lexical(&registry::expand_tilde(repo_path.trim()));

    let wt_canon = tokio::fs::canonicalize(&wt_norm).await.ok();
    if let Some(ref wc) = wt_canon {
        if !wc.components().any(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
    }
    if let (Some(rc), Some(wc)) = (
        tokio::fs::canonicalize(&repo_norm).await.ok(),
        wt_canon.as_ref(),
    ) {
        if rc == *wc || rc.starts_with(wc) {
            return None;
        }
    }

    Some(wt_norm)
}

/// Pure boolean wrapper over [`resolve_safe_worktree_removal_target`].
pub fn is_safe_worktree_removal_target(repo_path: &str, worktree_path: &str) -> bool {
    resolve_safe_worktree_removal_target(repo_path, worktree_path).is_some()
}

/// Deterministically resolve the persistent `agy acp` daemon pool key for a session.
///
/// Ephemeral worktree sessions (`.keel-worktrees/*` paths or isolated subagent/handoff
/// worktree threads) are routed to [`WORKTREE_AGY_POOL_KEY`] (`"worktrees"`), physically
/// isolating their `Active Workspaces:` list from the primary [`DEFAULT_AGY_POOL_KEY`]
/// (`"default"`) daemon so spawning/removing worktrees never invalidates the main chat's
/// prompt cache prefix, while bounding total resident AGY daemons to at most two.
pub fn resolve_agy_pool_key(cwd: &str, thread: Option<&crate::types::ProjectRun>) -> &'static str {
    if is_worktree_path(cwd) {
        return WORKTREE_AGY_POOL_KEY;
    }
    if let Some(t) = thread {
        if t.worktree_path
            .as_deref()
            .map(str::trim)
            .is_some_and(is_worktree_path)
        {
            return WORKTREE_AGY_POOL_KEY;
        }
        let has_wt = t
            .worktree_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        let has_branch = t
            .branch_name
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        let is_isolated_subthread = t.parent_thread_id.is_some()
            || matches!(t.thread_source.as_deref(), Some("subagent" | "handoff"));
        if is_isolated_subthread && has_wt && has_branch {
            return WORKTREE_AGY_POOL_KEY;
        }
    }
    DEFAULT_AGY_POOL_KEY
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyAppDataEnv {
    pub gemini_dir: PathBuf,
    pub app_data_dir_abs: PathBuf,
    /// Path passed to `agy acp --app-data-dir <arg>` (relative to `gemini_dir` when possible,
    /// matching Orca's `--gemini-dir ~/.gemini --app-data-dir <rel>` convention).
    pub app_data_dir_arg: String,
}

/// Sanitize a pool key into a safe single directory component.
pub fn sanitize_pool_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.trim().chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        DEFAULT_AGY_POOL_KEY.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Resolve the active Keel data directory from `AppSettings`, falling back to `KEEL_DATA_DIR`
/// or `~/.keel`.
pub fn resolve_keel_data_dir(settings: &AppSettings) -> PathBuf {
    let trimmed = settings.data_dir.trim();
    if !trimmed.is_empty() {
        return registry::expand_tilde(trimmed);
    }
    if let Ok(raw) = std::env::var("KEEL_DATA_DIR") {
        let env_trimmed = raw.trim();
        if !env_trimmed.is_empty() {
            return registry::expand_tilde(env_trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".keel")
}

/// Default `~/.gemini` directory used for shared Google OAuth credentials.
pub fn default_gemini_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".gemini")
}

/// Check whether a user's `extraArgs` already explicitly passes `--app-data-dir` or `--gemini-dir`
/// (in either hyphen or underscore spelling).
pub fn has_explicit_agy_dir_args(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let a = arg.trim();
        a == "--app-data-dir"
            || a.starts_with("--app-data-dir=")
            || a == "--app_data_dir"
            || a.starts_with("--app_data_dir=")
            || a == "--gemini-dir"
            || a.starts_with("--gemini-dir=")
            || a == "--gemini_dir"
            || a.starts_with("--gemini_dir=")
    })
}

/// Append `--gemini-dir <gemini_dir> --app-data-dir <app_data_dir_arg>` if not explicitly provided.
pub fn inject_agy_isolated_args(args: &mut Vec<String>, env: &AgyAppDataEnv) -> bool {
    if has_explicit_agy_dir_args(args) {
        return false;
    }
    args.push("--gemini-dir".to_string());
    args.push(env.gemini_dir.to_string_lossy().to_string());
    args.push("--app-data-dir".to_string());
    args.push(env.app_data_dir_arg.clone());
    true
}

/// Rewrite already-injected `--gemini-dir` / `--app-data-dir` arguments to target `env`.
/// Leaves commands without AGY directory flags (e.g. non-primary overrides or test mocks) untouched.
pub fn rewrite_agy_isolated_args(args: &[String], env: &AgyAppDataEnv) -> Vec<String> {
    if !has_explicit_agy_dir_args(args) {
        return args.to_vec();
    }
    let gemini_str = env.gemini_dir.to_string_lossy().to_string();
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0usize;
    while i < args.len() {
        let raw = &args[i];
        let trimmed = raw.trim();
        if trimmed == "--app-data-dir" || trimmed == "--app_data_dir" {
            out.push(raw.clone());
            if i + 1 < args.len() {
                out.push(env.app_data_dir_arg.clone());
                i += 2;
            } else {
                i += 1;
            }
        } else if trimmed.starts_with("--app-data-dir=") {
            out.push(format!("--app-data-dir={}", env.app_data_dir_arg));
            i += 1;
        } else if trimmed.starts_with("--app_data_dir=") {
            out.push(format!("--app_data_dir={}", env.app_data_dir_arg));
            i += 1;
        } else if trimmed == "--gemini-dir" || trimmed == "--gemini_dir" {
            out.push(raw.clone());
            if i + 1 < args.len() {
                out.push(gemini_str.clone());
                i += 2;
            } else {
                i += 1;
            }
        } else if trimmed.starts_with("--gemini-dir=") {
            out.push(format!("--gemini-dir={gemini_str}"));
            i += 1;
        } else if trimmed.starts_with("--gemini_dir=") {
            out.push(format!("--gemini_dir={gemini_str}"));
            i += 1;
        } else {
            out.push(raw.clone());
            i += 1;
        }
    }
    out
}

/// Normalize a path lexically (resolving `.` and `..` without requiring the target to exist).
pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Compute a relative path from `from_dir` to `target` using pure stdlib path components.
/// Returns `None` if the two paths live on incompatible prefixes (e.g. different Windows drives).
pub fn compute_relative_path(from_dir: &Path, target: &Path) -> Option<PathBuf> {
    let from_norm = normalize_lexical(from_dir);
    let target_norm = normalize_lexical(target);

    let from_comps: Vec<Component<'_>> = from_norm.components().collect();
    let target_comps: Vec<Component<'_>> = target_norm.components().collect();

    if from_comps.first() != target_comps.first() {
        return None;
    }

    let mut common = 0usize;
    while common < from_comps.len()
        && common < target_comps.len()
        && from_comps[common] == target_comps[common]
    {
        common += 1;
    }

    let mut rel = PathBuf::new();
    for comp in &from_comps[common..] {
        if matches!(comp, Component::Normal(_)) {
            rel.push("..");
        }
    }
    for comp in &target_comps[common..] {
        rel.push(comp.as_os_str());
    }

    if rel.as_os_str().is_empty() {
        rel.push(".");
    }
    Some(rel)
}

/// Pure (side-effect-free) path computation for an isolated Keel `agy` session pool.
pub fn compute_agy_app_data_env(keel_data_dir: &Path, pool_key: &str) -> AgyAppDataEnv {
    compute_agy_app_data_env_with_gemini_dir(keel_data_dir, &default_gemini_dir(), pool_key)
}

pub fn compute_agy_app_data_env_with_gemini_dir(
    keel_data_dir: &Path,
    gemini_dir: &Path,
    pool_key: &str,
) -> AgyAppDataEnv {
    let gemini_norm = normalize_lexical(gemini_dir);
    let sanitized = sanitize_pool_key(pool_key);
    let app_data_dir_abs = normalize_lexical(&keel_data_dir.join("agy-sessions").join(sanitized));
    let app_data_dir_arg = compute_relative_path(&gemini_norm, &app_data_dir_abs)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| app_data_dir_abs.to_string_lossy().to_string());

    AgyAppDataEnv {
        gemini_dir: gemini_norm,
        app_data_dir_abs,
        app_data_dir_arg,
    }
}

/// Create `<keel_data_dir>/agy-sessions/<sanitized_pool_key>/` and mirror shared
/// `~/.gemini/antigravity-cli/{installation_id, mcp, mcp_oauth_tokens.json, plugin_data}`
/// via symlinks (with copy fallback) plus an isolated copy of `settings.json` if missing.
pub fn prepare_agy_app_data_dir(keel_data_dir: &Path, pool_key: &str) -> Result<AgyAppDataEnv> {
    prepare_agy_app_data_dir_with_gemini_dir(keel_data_dir, &default_gemini_dir(), pool_key)
}

/// Testable entry point allowing callers to specify an explicit `gemini_dir`.
pub fn prepare_agy_app_data_dir_with_gemini_dir(
    keel_data_dir: &Path,
    gemini_dir: &Path,
    pool_key: &str,
) -> Result<AgyAppDataEnv> {
    let env = compute_agy_app_data_env_with_gemini_dir(keel_data_dir, gemini_dir, pool_key);
    std::fs::create_dir_all(&env.app_data_dir_abs).with_context(|| {
        format!(
            "failed to create isolated agy session dir '{}'",
            env.app_data_dir_abs.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            &env.app_data_dir_abs,
            std::fs::Permissions::from_mode(0o700),
        );
    }

    let source_cli_dir = env.gemini_dir.join("antigravity-cli");
    let default_pool_dir =
        compute_agy_app_data_env_with_gemini_dir(keel_data_dir, gemini_dir, DEFAULT_AGY_POOL_KEY)
            .app_data_dir_abs;
    let is_non_default_pool = default_pool_dir != env.app_data_dir_abs;

    if source_cli_dir.is_dir() || is_non_default_pool {
        for name in SHARED_AGY_LINKS {
            let primary_src = source_cli_dir.join(name);
            let src = if primary_src.exists() {
                primary_src
            } else if is_non_default_pool
                && matches!(
                    *name,
                    "antigravity-oauth-token" | "mcp_oauth_tokens.json" | "installation_id"
                )
            {
                let fallback = default_pool_dir.join(name);
                if fallback.exists() {
                    fallback
                } else {
                    continue;
                }
            } else {
                continue;
            };
            let dst = env.app_data_dir_abs.join(name);
            // Skip if destination already exists (including existing symlink)
            if std::fs::symlink_metadata(&dst).is_ok() {
                continue;
            }
            if let Err(err) = link_or_copy(&src, &dst) {
                tracing::debug!(
                    src = %src.display(),
                    dst = %dst.display(),
                    "failed to mirror shared agy entry '{name}': {err}"
                );
            } else {
                #[cfg(unix)]
                if matches!(*name, "antigravity-oauth-token" | "mcp_oauth_tokens.json") {
                    if let Ok(meta) = std::fs::symlink_metadata(&dst) {
                        if meta.file_type().is_file() {
                            use std::os::unix::fs::PermissionsExt;
                            let _ = std::fs::set_permissions(
                                &dst,
                                std::fs::Permissions::from_mode(0o600),
                            );
                        }
                    }
                }
            }
        }

        let src_settings = source_cli_dir.join("settings.json");
        let dst_settings = env.app_data_dir_abs.join("settings.json");
        if src_settings.is_file() && !dst_settings.exists() {
            if let Err(err) = std::fs::copy(&src_settings, &dst_settings) {
                tracing::debug!(
                    src = %src_settings.display(),
                    dst = %dst_settings.display(),
                    "failed to copy agy settings.json: {err}"
                );
            }
        }
    }

    Ok(env)
}

fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        if std::os::unix::fs::symlink(src, dst).is_ok() {
            return Ok(());
        }
    }

    if src.is_dir() {
        copy_dir_recursive(src, dst)?;
    } else if src.is_file() {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Read-only parser for Antigravity native `/swarm` state under
/// `<app_data_dir>/brain/<acp_session_id>/.system_generated/swarm/`.
pub fn read_native_swarm_snapshot_for_session(
    app_data_dir: &Path,
    acp_session_id: &str,
) -> NativeSwarmSnapshot {
    let trimmed = acp_session_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return NativeSwarmSnapshot::default();
    }

    let swarm_dir = app_data_dir
        .join("brain")
        .join(trimmed)
        .join(".system_generated")
        .join("swarm");
    read_native_swarm_snapshot_from_dir(&swarm_dir)
}

pub fn read_native_swarm_snapshot_from_dir(swarm_dir: &Path) -> NativeSwarmSnapshot {
    if !swarm_dir.is_dir() {
        return NativeSwarmSnapshot::default();
    }

    let mut snap = NativeSwarmSnapshot::default();
    let mut found_any = false;

    let plan_path = swarm_dir.join("plan.json");
    if let Ok(raw) = std::fs::read_to_string(&plan_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            found_any = true;
            merge_plan_json(&mut snap, &val);
        }
    }

    // Optional separate roster/members file
    for roster_name in ["roster.json", "members.json", "state.json"] {
        let path = swarm_dir.join(roster_name);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                found_any = true;
                if snap.title.is_none() {
                    snap.title = val
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                let parsed_members = parse_members_value(
                    val.get("members")
                        .or_else(|| val.get("roster"))
                        .unwrap_or(&val),
                );
                if !parsed_members.is_empty() {
                    snap.members = parsed_members;
                }
            }
        }
    }

    // Optional board messages file (JSON or JSONL)
    for board_name in ["board.json", "messages.json", "board.jsonl", "messages.jsonl"] {
        let path = swarm_dir.join(board_name);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            let posts = parse_board_text(&raw);
            if !posts.is_empty() {
                found_any = true;
                snap.board = posts;
                break;
            }
        }
    }

    // Optional screenshots file
    let screenshots_path = swarm_dir.join("screenshots.json");
    if let Ok(raw) = std::fs::read_to_string(&screenshots_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            let parsed = parse_screenshots_value(val.get("screenshots").unwrap_or(&val));
            if !parsed.is_empty() {
                found_any = true;
                snap.screenshots = parsed;
            }
        }
    }

    // Also harvest any `Screenshot: <path> | <caption>` lines flagged on the board (per swarm_pane skill)
    let board_shots = extract_screenshots_from_board(&snap.board);
    if !board_shots.is_empty() {
        merge_screenshots_dedup(&mut snap.screenshots, board_shots);
    }

    snap.active = found_any
        || snap.title.is_some()
        || snap.goal_title.is_some()
        || !snap.threads.is_empty()
        || !snap.members.is_empty()
        || !snap.board.is_empty();
    snap
}

fn merge_plan_json(snap: &mut NativeSwarmSnapshot, val: &Value) {
    snap.title = val
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    snap.goal_title = val
        .get("goalTitle")
        .or_else(|| val.get("goal_title"))
        .or_else(|| val.get("goal").and_then(|g| g.get("title")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    snap.goal_line = val
        .get("goalLine")
        .or_else(|| val.get("goal_line"))
        .or_else(|| val.get("goal").and_then(|g| g.get("line")))
        .or_else(|| val.get("goal").and_then(|g| g.get("summary")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(arr) = val.get("threads").and_then(Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("thread-{}", idx + 1));
            let title = obj
                .get("title")
                .or_else(|| obj.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let goal = obj
                .get("goal")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let tasks = obj
                .get("tasks")
                .and_then(Value::as_array)
                .map(|t_arr| {
                    t_arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            snap.threads.push(NativeSwarmThreadGroup {
                id,
                title,
                goal,
                tasks,
            });
        }
    }

    if let Some(tasks_val) = val.get("tasks") {
        if let Some(obj) = tasks_val.as_object() {
            for (k, v) in obj {
                if let Some(desc) = v.as_str() {
                    snap.tasks.insert(k.clone(), desc.to_string());
                } else if let Some(desc) = v
                    .get("description")
                    .or_else(|| v.get("title"))
                    .or_else(|| v.get("task"))
                    .and_then(Value::as_str)
                {
                    snap.tasks.insert(k.clone(), desc.to_string());
                }
            }
        } else if let Some(arr) = tasks_val.as_array() {
            for item in arr {
                if let (Some(k), Some(v)) = (
                    item.get("name")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str),
                    item.get("description")
                        .or_else(|| item.get("task"))
                        .or_else(|| item.get("title"))
                        .and_then(Value::as_str),
                ) {
                    snap.tasks.insert(k.to_string(), v.to_string());
                }
            }
        }
    }

    if let Some(m_val) = val.get("members").or_else(|| val.get("roster")) {
        snap.members = parse_members_value(m_val);
    }

    if let Some(b_val) = val.get("board").or_else(|| val.get("messages")) {
        snap.board = parse_board_value(b_val);
    }

    if let Some(s_val) = val.get("screenshots") {
        snap.screenshots = parse_screenshots_value(s_val);
    }
}

fn parse_members_value(val: &Value) -> Vec<NativeSwarmMember> {
    let mut out = Vec::new();
    if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(member) = parse_single_member(None, item) {
                out.push(member);
            }
        }
    } else if let Some(obj) = val.as_object() {
        for (key, item) in obj {
            if let Some(member) = parse_single_member(Some(key), item) {
                out.push(member);
            }
        }
    }
    out
}

fn resolve_member_state(obj: &serde_json::Map<String, Value>) -> String {
    if obj.get("killed").and_then(Value::as_bool) == Some(true) {
        return "killed".to_string();
    }

    if let Some(explicit) = obj
        .get("state")
        .or_else(|| obj.get("status"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return explicit.to_ascii_lowercase();
    }

    if let Some(wake_mode) = obj
        .get("wake_mode")
        .or_else(|| obj.get("wakeMode"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match wake_mode.to_ascii_lowercase().as_str() {
            "working" => return "working".to_string(),
            "waiting" | "mentions" | "any" | "idle" => return "waiting".to_string(),
            _ => {}
        }
    }

    for key in ["phase", "desired_state", "desiredState"] {
        if let Some(raw) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return match raw.to_ascii_uppercase().as_str() {
                "STOPPED" => "stopped".to_string(),
                "STARTING" => "starting".to_string(),
                "RUNNING" => "working".to_string(),
                _ => "waiting".to_string(),
            };
        }
    }

    "waiting".to_string()
}

fn parse_single_member(fallback_name: Option<&str>, item: &Value) -> Option<NativeSwarmMember> {
    let obj = item.as_object()?;
    let name = obj
        .get("name")
        .or_else(|| obj.get("id"))
        .and_then(Value::as_str)
        .or(fallback_name)?
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }
    let state = resolve_member_state(obj);
    Some(NativeSwarmMember {
        name,
        role: obj
            .get("role")
            .and_then(Value::as_str)
            .map(str::to_string),
        model: obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
        state,
        summary: obj
            .get("summary")
            .or_else(|| obj.get("lastPost"))
            .and_then(Value::as_str)
            .map(str::to_string),
        workspace: obj
            .get("workspace")
            .or_else(|| obj.get("workspace_mode"))
            .or_else(|| obj.get("workspaceMode"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

fn parse_board_text(raw: &str) -> Vec<NativeSwarmBoardPost> {
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        let posts = parse_board_value(val.get("messages").or_else(|| val.get("board")).unwrap_or(&val));
        if !posts.is_empty() {
            return posts;
        }
    }
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if let Some(post) = parse_single_board_post((idx + 1) as u64, &val) {
                out.push(post);
            }
        }
    }
    out
}

fn parse_board_value(val: &Value) -> Vec<NativeSwarmBoardPost> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(idx, item)| parse_single_board_post((idx + 1) as u64, item))
        .collect()
}

fn parse_single_board_post(default_seq: u64, item: &Value) -> Option<NativeSwarmBoardPost> {
    let obj = item.as_object()?;
    let text = obj
        .get("text")
        .or_else(|| obj.get("content"))
        .and_then(Value::as_str)?
        .to_string();
    let agent = obj
        .get("agent")
        .or_else(|| obj.get("from"))
        .or_else(|| obj.get("sender"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let seq = obj
        .get("seq")
        .and_then(Value::as_u64)
        .unwrap_or(default_seq);
    Some(NativeSwarmBoardPost {
        seq,
        agent,
        text,
        time: obj
            .get("time")
            .or_else(|| obj.get("timestamp"))
            .and_then(Value::as_str)
            .map(str::to_string),
        kind: obj
            .get("kind")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn parse_screenshots_value(val: &Value) -> Vec<NativeSwarmScreenshot> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let path = obj.get("path").and_then(Value::as_str)?.to_string();
            let caption = obj
                .get("caption")
                .or_else(|| obj.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(NativeSwarmScreenshot {
                path,
                caption,
                agent: obj
                    .get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                seq: obj.get("seq").and_then(Value::as_u64),
            })
        })
        .collect()
}

/// Build an isolated map of member -> task descriptions when tasks only exist in `plan.json`.
#[allow(dead_code)]
pub fn empty_tasks_map() -> HashMap<String, String> {
    HashMap::new()
}

fn normalize_tool_id(tool_name: &str) -> String {
    let lower = tool_name.trim().to_ascii_lowercase();
    let stripped = lower
        .strip_prefix("run ")
        .unwrap_or(&lower)
        .trim();
    if let Some((_, tail)) = stripped.rsplit_once(':') {
        return tail.trim().to_string();
    }
    if let Some(tail) = stripped.strip_prefix("functions.") {
        return tail.trim().to_string();
    }
    stripped.to_string()
}

fn first_line_preview(raw: &str, max_chars: usize) -> String {
    let first = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim();
    if first.chars().count() <= max_chars {
        first.to_string()
    } else {
        let mut s: String = first.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn now_hhmm() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn ensure_coordinator_member(snap: &mut NativeSwarmSnapshot) {
    if !snap
        .members
        .iter()
        .any(|m| m.name.eq_ignore_ascii_case("coordinator"))
    {
        snap.members.insert(
            0,
            NativeSwarmMember {
                name: "coordinator".to_string(),
                role: Some("主协调者".to_string()),
                model: None,
                state: "working".to_string(),
                summary: snap.title.clone().or_else(|| snap.goal_title.clone()),
                workspace: Some("inherit".to_string()),
            },
        );
    }
}

fn upsert_member(snap: &mut NativeSwarmSnapshot, incoming: NativeSwarmMember) {
    if let Some(existing) = snap
        .members
        .iter_mut()
        .find(|m| m.name.eq_ignore_ascii_case(&incoming.name))
    {
        if !incoming.state.trim().is_empty() {
            existing.state = incoming.state;
        }
        if incoming.role.is_some() {
            existing.role = incoming.role;
        }
        if incoming.model.is_some() {
            existing.model = incoming.model;
        }
        if incoming.summary.is_some() {
            existing.summary = incoming.summary;
        }
        if incoming.workspace.is_some() {
            existing.workspace = incoming.workspace;
        }
    } else {
        snap.members.push(incoming);
    }
}

fn split_leading_mention(raw: &str) -> (Option<&str>, &str) {
    let trimmed = raw.trim();
    if let Some(after_at) = trimmed.strip_prefix('@') {
        let name_len = after_at
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            .count();
        if name_len > 0 {
            let name = &after_at[..name_len];
            let rest = after_at[name_len..].trim_start_matches(':').trim_start();
            if !rest.is_empty() {
                return (Some(name), rest);
            }
        }
    }
    (None, trimmed)
}

fn board_posts_equivalent(a: &NativeSwarmBoardPost, b: &NativeSwarmBoardPost) -> bool {
    if !a.agent.eq_ignore_ascii_case(&b.agent) {
        return false;
    }
    let ta = a.text.trim();
    let tb = b.text.trim();
    if ta == tb {
        return true;
    }
    let (ma, ba) = split_leading_mention(ta);
    let (mb, bb) = split_leading_mention(tb);
    if ba != bb {
        return false;
    }
    match (ma, mb) {
        (Some(na), Some(nb)) => na.eq_ignore_ascii_case(nb),
        _ => true,
    }
}

fn append_board_post_dedup(snap: &mut NativeSwarmSnapshot, mut post: NativeSwarmBoardPost) -> bool {
    let clean_text = post.text.trim();
    if clean_text.is_empty() {
        return false;
    }
    post.text = clean_text.to_string();

    if let Some(existing_idx) = snap
        .board
        .iter()
        .position(|p| board_posts_equivalent(p, &post))
    {
        if post.seq > 0 && snap.board[existing_idx].seq != post.seq {
            let seq_free = !snap
                .board
                .iter()
                .enumerate()
                .any(|(i, p)| i != existing_idx && p.seq == post.seq);
            if seq_free {
                snap.board[existing_idx].seq = post.seq;
                if snap.board[existing_idx].time.is_none() {
                    snap.board[existing_idx].time = post.time;
                }
                if snap.board[existing_idx].kind.is_none() {
                    snap.board[existing_idx].kind = post.kind;
                }
                snap.board.sort_by_key(|p| p.seq);
                return true;
            }
        }
        return false;
    }

    if post.seq > 0 {
        if let Some(existing) = snap.board.iter_mut().find(|p| p.seq == post.seq) {
            if board_posts_equivalent(existing, &post) {
                return false;
            }
            *existing = post;
            return true;
        }
    }

    if post.seq == 0 {
        let next_seq = snap.board.iter().map(|p| p.seq).max().unwrap_or(0) + 1;
        post.seq = next_seq;
    }
    snap.board.push(post);
    snap.board.sort_by_key(|p| p.seq);
    true
}

fn extract_screenshots_from_board(posts: &[NativeSwarmBoardPost]) -> Vec<NativeSwarmScreenshot> {
    let mut out = Vec::new();
    for post in posts {
        for line in post.text.lines() {
            let trimmed = line.trim();
            let Some(rest) = trimmed
                .strip_prefix("Screenshot:")
                .or_else(|| trimmed.strip_prefix("screenshot:"))
            else {
                continue;
            };
            let rest = rest.trim();
            if rest.is_empty() {
                continue;
            }
            let (raw_path, caption) = match rest.split_once('|') {
                Some((p, c)) => (p.trim(), c.trim()),
                None => (rest, ""),
            };
            let path = raw_path.trim_matches('`').trim();
            if path.is_empty() {
                continue;
            }
            out.push(NativeSwarmScreenshot {
                path: path.to_string(),
                caption: caption.to_string(),
                agent: Some(post.agent.clone()),
                seq: Some(post.seq),
            });
        }
    }
    out
}

fn merge_screenshots_dedup(
    target: &mut Vec<NativeSwarmScreenshot>,
    incoming: Vec<NativeSwarmScreenshot>,
) {
    for shot in incoming {
        if shot.path.trim().is_empty() {
            continue;
        }
        if !target.iter().any(|s| s.path == shot.path) {
            target.push(shot);
        }
    }
}

fn parse_text_status_lines(raw: &str) -> Vec<NativeSwarmMember> {
    let mut out = Vec::new();
    const KNOWN_STATES: &[&str] = &[
        "working", "waiting", "stopped", "killed", "starting", "blocked", "done", "idle", "active",
    ];
    for line in raw.lines() {
        let clean = line
            .trim()
            .trim_start_matches(['-', '*', '•', '|'])
            .trim();
        if clean.is_empty() || clean.starts_with('#') {
            continue;
        }
        // Try tabular/colon/whitespace formats like:
        // "worker-1: working (gemini-3-pro)" or "worker-1 | working | gemini-3-pro"
        let normalized = clean.replace('|', " ");
        let tokens: Vec<&str> = normalized.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        let candidate_name = tokens[0].trim_end_matches(':').trim_start_matches('@');
        if candidate_name.is_empty()
            || candidate_name.eq_ignore_ascii_case("name")
            || candidate_name.eq_ignore_ascii_case("member")
            || candidate_name.eq_ignore_ascii_case("state")
            || !candidate_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            continue;
        }
        let state_idx = tokens.iter().skip(1).position(|tok| {
            let t = tok
                .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .to_ascii_lowercase();
            KNOWN_STATES.contains(&t.as_str())
        });
        let Some(rel_idx) = state_idx else {
            continue;
        };
        let state = tokens[rel_idx + 1]
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .to_ascii_lowercase();
        let model = tokens.iter().skip(1).enumerate().find_map(|(i, tok)| {
            if i == rel_idx {
                return None;
            }
            let cleaned = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';'));
            if cleaned.contains('-')
                && (cleaned.contains("gemini")
                    || cleaned.contains("claude")
                    || cleaned.contains("gpt")
                    || cleaned.contains("o3")
                    || cleaned.contains("o4")
                    || cleaned.contains("opus")
                    || cleaned.contains("sonnet")
                    || cleaned.contains("flash")
                    || cleaned.contains("pro"))
            {
                Some(cleaned.to_string())
            } else {
                None
            }
        });
        out.push(NativeSwarmMember {
            name: candidate_name.to_string(),
            role: None,
            model,
            state,
            summary: None,
            workspace: None,
        });
    }
    out
}

fn parse_text_board_lines(raw: &str) -> Vec<NativeSwarmBoardPost> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(after_hash) = trimmed.strip_prefix('#') else {
            continue;
        };
        let digits_len = after_hash
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits_len == 0 {
            continue;
        }
        let Ok(seq) = after_hash[..digits_len].parse::<u64>() else {
            continue;
        };
        let rest = after_hash[digits_len..].trim();
        if rest.is_empty() {
            continue;
        }
        // Find the first ':' that separates header from message body (skip HH:MM timestamps).
        let bytes = rest.as_bytes();
        let colon_pos = bytes.iter().enumerate().find_map(|(idx, &b)| {
            if b != b':' {
                return None;
            }
            let prev_digit = idx > 0 && bytes[idx - 1].is_ascii_digit();
            let next_digit = idx + 1 < bytes.len() && bytes[idx + 1].is_ascii_digit();
            if prev_digit && next_digit {
                None
            } else {
                Some(idx)
            }
        });
        let Some(pos) = colon_pos else {
            continue;
        };
        let (head, body) = (rest[..pos].trim(), rest[pos + 1..].trim());
        if body.is_empty() {
            continue;
        }
        let mut head_parts = head.split_whitespace();
        let agent = head_parts
            .next()
            .unwrap_or("unknown")
            .trim_start_matches('@')
            .to_string();
        let time = head_parts
            .find(|tok| tok.contains(':'))
            .map(|t| t.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']')).to_string());
        out.push(NativeSwarmBoardPost {
            seq,
            agent,
            text: body.to_string(),
            time,
            kind: None,
        });
    }
    out
}

fn parse_members_from_json_value(val: &Value) -> Vec<NativeSwarmMember> {
    if let Some(explicit) = val
        .get("members")
        .or_else(|| val.get("roster"))
        .or_else(|| val.get("status").filter(|v| v.is_object() || v.is_array()))
    {
        return parse_members_value(explicit);
    }
    if let Some(arr) = val.as_array() {
        let looks_like_roster = arr.iter().any(|item| {
            item.as_object().is_some_and(|obj| {
                (obj.contains_key("state")
                    || obj.contains_key("status")
                    || obj.contains_key("wake_mode")
                    || obj.contains_key("wakeMode")
                    || obj.contains_key("phase")
                    || obj.contains_key("desired_state")
                    || obj.contains_key("killed"))
                    && (obj.contains_key("name") || obj.contains_key("id"))
                    && !obj.contains_key("text")
            })
        });
        if looks_like_roster {
            return parse_members_value(val);
        }
    }
    Vec::new()
}

fn parse_members_from_output(
    raw_output: Option<&Value>,
    text: Option<&str>,
) -> Vec<NativeSwarmMember> {
    if let Some(val) = raw_output {
        let direct = parse_members_from_json_value(val);
        if !direct.is_empty() {
            return direct;
        }
        if let Some(s) = val.as_str() {
            if let Ok(parsed_json) = serde_json::from_str::<Value>(s) {
                let nested = parse_members_from_json_value(&parsed_json);
                if !nested.is_empty() {
                    return nested;
                }
            }
            let lines = parse_text_status_lines(s);
            if !lines.is_empty() {
                return lines;
            }
        }
    }
    if let Some(t) = text {
        if let Ok(parsed_json) = serde_json::from_str::<Value>(t) {
            let nested = parse_members_from_json_value(&parsed_json);
            if !nested.is_empty() {
                return nested;
            }
        }
        return parse_text_status_lines(t);
    }
    Vec::new()
}

fn parse_board_from_output(
    raw_output: Option<&Value>,
    text: Option<&str>,
) -> Vec<NativeSwarmBoardPost> {
    if let Some(val) = raw_output {
        let direct = parse_board_value(
            val.get("messages")
                .or_else(|| val.get("board"))
                .or_else(|| val.get("posts"))
                .unwrap_or(val),
        );
        if !direct.is_empty() {
            return direct;
        }
        if let Some(s) = val.as_str() {
            let from_json = parse_board_text(s);
            if !from_json.is_empty() {
                return from_json;
            }
            let from_lines = parse_text_board_lines(s);
            if !from_lines.is_empty() {
                return from_lines;
            }
        }
    }
    if let Some(t) = text {
        let from_json = parse_board_text(t);
        if !from_json.is_empty() {
            return from_json;
        }
        return parse_text_board_lines(t);
    }
    Vec::new()
}

fn text_looks_like_tool_error(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower.starts_with("error:")
        || lower.starts_with("error ")
        || lower.starts_with("failed:")
        || lower.starts_with("failed to ")
        || lower.contains("tool execution failed")
        || lower.contains("already exists")
        || lower.contains("invalid worker name")
        || lower.contains("cannot add ")
        || lower.contains("permission denied")
}

fn is_tool_result_error(raw_output: Option<&Value>, text: Option<&str>) -> bool {
    if let Some(val) = raw_output {
        if val.get("isError").and_then(Value::as_bool) == Some(true)
            || val.get("is_error").and_then(Value::as_bool) == Some(true)
            || val.get("ok").and_then(Value::as_bool) == Some(false)
        {
            return true;
        }
        if let Some(err_val) = val.get("error") {
            match err_val {
                Value::Null | Value::Bool(false) => {}
                Value::String(s) if s.trim().is_empty() => {}
                _ => return true,
            }
        }
        if let Some(status) = val.get("status").and_then(Value::as_str) {
            let s = status.trim().to_ascii_lowercase();
            if matches!(s.as_str(), "error" | "failed" | "failure" | "rejected") {
                return true;
            }
        }
        if let Some(s) = val.as_str() {
            if text_looks_like_tool_error(s) {
                return true;
            }
        }
    }
    if let Some(t) = text {
        if text_looks_like_tool_error(t) {
            return true;
        }
    }
    false
}

fn tool_error_mentions_already_exists(raw_output: Option<&Value>, text: Option<&str>) -> bool {
    let contains = |s: &str| s.to_ascii_lowercase().contains("already exists");
    if let Some(t) = text {
        if contains(t) {
            return true;
        }
    }
    if let Some(val) = raw_output {
        if let Some(s) = val.as_str() {
            if contains(s) {
                return true;
            }
        }
        if let Some(s) = val.get("error").and_then(Value::as_str) {
            if contains(s) {
                return true;
            }
        }
        if let Some(s) = val.get("message").and_then(Value::as_str) {
            if contains(s) {
                return true;
            }
        }
    }
    false
}

/// Observe live Antigravity native `/swarm` tool calls & tool results over ACP so Keel's
/// Swarm panel updates in real time even before/without disk `roster.json` / `board.json` writes.
/// Returns `true` whenever the snapshot changed OR when a `.system_generated/swarm/` file was edited.
pub fn apply_native_swarm_tool_activity(
    snap: &mut NativeSwarmSnapshot,
    tool_name: &str,
    is_result: bool,
    raw_input: Option<&Value>,
    raw_output: Option<&Value>,
    text: Option<&str>,
) -> bool {
    let norm = normalize_tool_id(tool_name);

    // 1. Detect writes/edits to `.system_generated/swarm/plan.json` (triggers instant disk reload)
    if matches!(
        norm.as_str(),
        "write_file" | "edit_file" | "write_to_file" | "replace_file_content"
    ) {
        let target_path = raw_input.and_then(|v| {
            v.get("Path")
                .or_else(|| v.get("path"))
                .or_else(|| v.get("file_path"))
                .or_else(|| v.get("TargetFile"))
                .and_then(Value::as_str)
        });
        if let Some(path) = target_path {
            let path_norm = path.replace('\\', "/");
            if path_norm.contains("/.system_generated/swarm/") {
                return true;
            }
        }
        return false;
    }

    // 2. Native Antigravity `swarm` tool (`title`, `add`, `status`, `model`, `kill`)
    if norm == "swarm" {
        let action = raw_input
            .and_then(|v| v.get("action"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let mut changed = false;

        match action {
            "title" => {
                if let Some(title) = raw_input
                    .and_then(|v| v.get("title"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    snap.active = true;
                    snap.title = Some(title.to_string());
                    ensure_coordinator_member(snap);
                    changed = true;
                }
            }
            "add" => {
                if let Some(inp) = raw_input {
                    let base_name = inp
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(base) = base_name {
                        let model = inp
                            .get("model")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let workspace = inp
                            .get("workspace")
                            .or_else(|| inp.get("workspace_mode"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let brief = inp
                            .get("brief")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty());

                        let task_slices: Vec<String> = inp
                            .get("tasks")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let count_n = inp.get("n").and_then(Value::as_u64).unwrap_or(1) as usize;

                        let spawned_entries: Vec<(String, Option<String>)> =
                            if !task_slices.is_empty() {
                                task_slices
                                    .iter()
                                    .enumerate()
                                    .map(|(idx, slice)| {
                                        (format!("{base}-{}", idx + 1), Some(slice.clone()))
                                    })
                                    .collect()
                            } else if count_n > 1 {
                                (1..=count_n)
                                    .map(|idx| (format!("{base}-{idx}"), None))
                                    .collect()
                            } else {
                                vec![(base.to_string(), None)]
                            };

                        // Never duplicate board posts or add phantom workers when `swarm add` fails!
                        if is_result && is_tool_result_error(raw_output, text) {
                            if !tool_error_mentions_already_exists(raw_output, text) {
                                let before_posts = snap.board.len();
                                let before_members = snap.members.len();
                                for (member_name, slice_target) in &spawned_entries {
                                    if let Some(b) = brief {
                                        let candidate_text = match slice_target {
                                            Some(sl) => format!("@{member_name} [{sl}] {b}"),
                                            None => format!("@{member_name} {b}"),
                                        };
                                        let synthetic = NativeSwarmBoardPost {
                                            seq: 0,
                                            agent: "coordinator".to_string(),
                                            text: candidate_text,
                                            time: None,
                                            kind: Some("brief".to_string()),
                                        };
                                        snap.board.retain(|p| {
                                            !(p.kind.as_deref() == Some("brief")
                                                && board_posts_equivalent(p, &synthetic))
                                        });
                                    }
                                    let has_posts_from_member = snap
                                        .board
                                        .iter()
                                        .any(|p| p.agent.eq_ignore_ascii_case(member_name));
                                    if !has_posts_from_member {
                                        snap.members
                                            .retain(|m| !m.name.eq_ignore_ascii_case(member_name));
                                    }
                                }
                                changed =
                                    snap.board.len() != before_posts || snap.members.len() != before_members;
                            }
                            return changed;
                        }

                        snap.active = true;
                        ensure_coordinator_member(snap);

                        for (member_name, slice_target) in spawned_entries {
                            let summary = match (slice_target.as_deref(), brief) {
                                (Some(sl), _) => Some(first_line_preview(sl, 120)),
                                (None, Some(b)) => Some(first_line_preview(b, 120)),
                                (None, None) => None,
                            };
                            upsert_member(
                                snap,
                                NativeSwarmMember {
                                    name: member_name.clone(),
                                    role: None,
                                    model: model.clone(),
                                    state: "working".to_string(),
                                    summary,
                                    workspace: workspace.clone(),
                                },
                            );
                            if let Some(b) = brief {
                                let post_text = match slice_target {
                                    Some(sl) => format!("@{member_name} [{sl}] {b}"),
                                    None => format!("@{member_name} {b}"),
                                };
                                append_board_post_dedup(
                                    snap,
                                    NativeSwarmBoardPost {
                                        seq: 0,
                                        agent: "coordinator".to_string(),
                                        text: post_text,
                                        time: Some(now_hhmm()),
                                        kind: Some("brief".to_string()),
                                    },
                                );
                            }
                        }
                        changed = true;
                    }
                }
            }
            "model" => {
                if let Some(model) = raw_input
                    .and_then(|v| v.get("model"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let name = raw_input
                        .and_then(|v| v.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("coordinator");
                    snap.active = true;
                    upsert_member(
                        snap,
                        NativeSwarmMember {
                            name: name.to_string(),
                            role: None,
                            model: Some(model.to_string()),
                            state: "working".to_string(),
                            summary: None,
                            workspace: None,
                        },
                    );
                    changed = true;
                }
            }
            "kill" => {
                if let Some(name) = raw_input
                    .and_then(|v| v.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    snap.active = true;
                    upsert_member(
                        snap,
                        NativeSwarmMember {
                            name: name.to_string(),
                            role: None,
                            model: None,
                            state: "killed".to_string(),
                            summary: None,
                            workspace: None,
                        },
                    );
                    changed = true;
                }
            }
            "status" => {
                if is_result {
                    let parsed_members = parse_members_from_output(raw_output, text);
                    if !parsed_members.is_empty() {
                        snap.active = true;
                        for m in parsed_members {
                            upsert_member(snap, m);
                        }
                        changed = true;
                    }
                }
            }
            _ => {
                // On partial ToolResult where raw_input wasn't resent, still inspect output for status
                if is_result {
                    let parsed_members = parse_members_from_output(raw_output, text);
                    if !parsed_members.is_empty() {
                        snap.active = true;
                        for m in parsed_members {
                            upsert_member(snap, m);
                        }
                        changed = true;
                    }
                }
            }
        }
        return changed;
    }

    // 3. Native board posting tools (`post_message`, `post_board`, `board_post`)
    if matches!(norm.as_str(), "post_message" | "post_board" | "board_post") {
        if is_result && is_tool_result_error(raw_output, text) {
            return false;
        }
        let msg = raw_input.and_then(|v| {
            v.get("message")
                .or_else(|| v.get("text"))
                .or_else(|| v.get("content"))
                .or_else(|| v.get("body"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
        if let Some(body) = msg {
            snap.active = true;
            ensure_coordinator_member(snap);
            let agent = raw_input
                .and_then(|v| {
                    v.get("from")
                        .or_else(|| v.get("agent"))
                        .or_else(|| v.get("sender"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or("coordinator")
                .to_string();
            let post = NativeSwarmBoardPost {
                seq: 0,
                agent,
                text: body.to_string(),
                time: Some(now_hhmm()),
                kind: None,
            };
            let shots = extract_screenshots_from_board(std::slice::from_ref(&post));
            let has_shots = !shots.is_empty();
            let added = append_board_post_dedup(snap, post);
            if has_shots {
                merge_screenshots_dedup(&mut snap.screenshots, shots);
            }
            return added || has_shots;
        }
        return false;
    }

    // 4. Native board read / wait tools (`read_board`, `board_read`, `swarm_wait`)
    if matches!(norm.as_str(), "read_board" | "board_read" | "swarm_wait") {
        if !is_result {
            return false;
        }
        let mut changed = false;
        let parsed_posts = parse_board_from_output(raw_output, text);
        if !parsed_posts.is_empty() {
            snap.active = true;
            let shots = extract_screenshots_from_board(&parsed_posts);
            for post in parsed_posts {
                if append_board_post_dedup(snap, post) {
                    changed = true;
                }
            }
            if !shots.is_empty() {
                merge_screenshots_dedup(&mut snap.screenshots, shots);
                changed = true;
            }
        }
        let parsed_members = parse_members_from_output(raw_output, text);
        if !parsed_members.is_empty() {
            snap.active = true;
            for m in parsed_members {
                upsert_member(snap, m);
            }
            changed = true;
        }
        return changed;
    }

    false
}

/// Merge disk-backed Antigravity `.system_generated/swarm/` snapshot with live ACP tool-observed state.
pub fn merge_native_swarm_snapshots(
    disk: NativeSwarmSnapshot,
    live: Option<NativeSwarmSnapshot>,
) -> NativeSwarmSnapshot {
    let Some(live) = live else {
        return disk;
    };
    if !disk.active {
        return live;
    }
    if !live.active {
        return disk;
    }

    let mut merged = disk;
    if merged.title.is_none() {
        merged.title = live.title;
    }
    if merged.goal_title.is_none() {
        merged.goal_title = live.goal_title;
    }
    if merged.goal_line.is_none() {
        merged.goal_line = live.goal_line;
    }
    if merged.threads.is_empty() {
        merged.threads = live.threads;
    }
    for (k, v) in live.tasks {
        merged.tasks.entry(k).or_insert(v);
    }

    // Merge members: preserve disk roster entries when present, enriching missing fields & adding live workers
    if merged.members.is_empty() {
        merged.members = live.members;
    } else {
        for lm in live.members {
            if let Some(dm) = merged
                .members
                .iter_mut()
                .find(|m| m.name.eq_ignore_ascii_case(&lm.name))
            {
                if dm.role.is_none() {
                    dm.role = lm.role;
                }
                if dm.model.is_none() {
                    dm.model = lm.model;
                }
                if dm.summary.is_none() {
                    dm.summary = lm.summary;
                }
                if dm.workspace.is_none() {
                    dm.workspace = lm.workspace;
                }
            } else {
                merged.members.push(lm);
            }
        }
    }

    // Merge board posts (disk authoritative when non-empty; append any unique live posts without clobbering disk seqs)
    if merged.board.is_empty() {
        merged.board = live.board;
    } else {
        for mut post in live.board {
            post.seq = 0;
            append_board_post_dedup(&mut merged, post);
        }
    }

    // Merge screenshots + extract any Screenshot: lines from merged board
    merge_screenshots_dedup(&mut merged.screenshots, live.screenshots);
    let board_shots = extract_screenshots_from_board(&merged.board);
    merge_screenshots_dedup(&mut merged.screenshots, board_shots);

    merged.active = true;
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_real_antigravity_members_json_states_and_workspace_mode() {
        let dir = tempfile::tempdir().unwrap();
        let members_json = json!({
            "members": [
                {
                    "name": "coordinator",
                    "model": "claude-opus-4-6",
                    "killed": false,
                    "wake_mode": "mentions",
                    "phase": "RUNNING",
                    "desired_state": "RUNNING",
                    "workspace_mode": "inherit"
                },
                {
                    "name": "desktop-rust",
                    "model": "claude-opus-4-6",
                    "killed": false,
                    "wake_mode": "working",
                    "phase": "RUNNING",
                    "desired_state": "RUNNING",
                    "workspace_mode": "share"
                },
                {
                    "name": "booting-worker",
                    "killed": false,
                    "phase": "STARTING",
                    "workspace_mode": "branch"
                },
                {
                    "name": "running-no-wake",
                    "killed": false,
                    "phase": "RUNNING",
                    "workspace_mode": "inherit"
                },
                {
                    "name": "paused-worker",
                    "killed": false,
                    "phase": "STOPPED",
                    "desired_state": "STOPPED"
                },
                {
                    "name": "retired-worker",
                    "killed": true,
                    "wake_mode": "working",
                    "phase": "RUNNING"
                },
                {
                    "name": "explicit-worker",
                    "killed": false,
                    "state": "done",
                    "wake_mode": "working",
                    "workspace": "share"
                }
            ]
        });
        std::fs::write(
            dir.path().join("members.json"),
            serde_json::to_string_pretty(&members_json).unwrap(),
        )
        .unwrap();

        let snap = read_native_swarm_snapshot_from_dir(dir.path());
        assert!(snap.active);
        assert_eq!(snap.members.len(), 7);

        let by_name = |name: &str| {
            snap.members
                .iter()
                .find(|m| m.name == name)
                .unwrap_or_else(|| panic!("missing member {name}"))
        };

        assert_eq!(by_name("coordinator").state, "waiting");
        assert_eq!(by_name("coordinator").workspace.as_deref(), Some("inherit"));

        assert_eq!(by_name("desktop-rust").state, "working");
        assert_eq!(by_name("desktop-rust").workspace.as_deref(), Some("share"));

        assert_eq!(by_name("booting-worker").state, "starting");
        assert_eq!(by_name("booting-worker").workspace.as_deref(), Some("branch"));

        assert_eq!(by_name("running-no-wake").state, "working");
        assert_eq!(by_name("paused-worker").state, "stopped");
        assert_eq!(by_name("retired-worker").state, "killed");
        assert_eq!(by_name("explicit-worker").state, "done");
        assert_eq!(by_name("explicit-worker").workspace.as_deref(), Some("share"));
    }

    #[test]
    fn board_post_dedup_ignores_at_mention_prefix_and_failed_swarm_add() {
        let mut snap = NativeSwarmSnapshot::default();

        // Disk/board.jsonl entry without `@desktop-rust` prefix
        assert!(append_board_post_dedup(
            &mut snap,
            NativeSwarmBoardPost {
                seq: 2,
                agent: "coordinator".to_string(),
                text: "Implement src-tauri/src/account.rs".to_string(),
                time: Some("16:25".to_string()),
                kind: Some("brief".to_string()),
            },
        ));

        // Live brief entry with `@desktop-rust ` prefix -> MUST deduplicate!
        assert!(!append_board_post_dedup(
            &mut snap,
            NativeSwarmBoardPost {
                seq: 0,
                agent: "coordinator".to_string(),
                text: "@desktop-rust Implement src-tauri/src/account.rs".to_string(),
                time: Some("16:25".to_string()),
                kind: Some("brief".to_string()),
            },
        ));
        assert_eq!(snap.board.len(), 1);
        assert_eq!(snap.board[0].seq, 2);

        // Distinct @mentions with same body (homogeneous workers) stay distinct!
        assert!(append_board_post_dedup(
            &mut snap,
            NativeSwarmBoardPost {
                seq: 0,
                agent: "coordinator".to_string(),
                text: "@worker-1 Run tests".to_string(),
                time: None,
                kind: Some("brief".to_string()),
            },
        ));
        assert!(append_board_post_dedup(
            &mut snap,
            NativeSwarmBoardPost {
                seq: 0,
                agent: "coordinator".to_string(),
                text: "@worker-2 Run tests".to_string(),
                time: None,
                kind: Some("brief".to_string()),
            },
        ));
        assert_eq!(snap.board.len(), 3);

        // Failed `swarm add` (e.g., invalid model) rolls back tentative synthetic brief & doesn't duplicate
        let mut live = NativeSwarmSnapshot::default();
        let add_input = json!({
            "action": "add",
            "name": "bad-worker",
            "model": "nonexistent-model",
            "brief": "Do impossible work"
        });
        assert!(apply_native_swarm_tool_activity(
            &mut live,
            "swarm",
            false,
            Some(&add_input),
            None,
            None,
        ));
        assert_eq!(live.board.len(), 1);
        assert!(live.members.iter().any(|m| m.name == "bad-worker"));

        // Result arrives with error -> tentative post & phantom member are removed, zero duplicates!
        assert!(apply_native_swarm_tool_activity(
            &mut live,
            "swarm",
            true,
            Some(&add_input),
            Some(&json!({ "isError": true, "error": "unknown model" })),
            Some("error: unknown model"),
        ));
        assert!(live.board.is_empty());
        assert!(!live.members.iter().any(|m| m.name == "bad-worker"));

        // Duplicate `swarm add` failing with "already exists" keeps existing member & does not duplicate board
        let ok_input = json!({
            "action": "add",
            "name": "desktop-rust",
            "brief": "Build account module"
        });
        assert!(apply_native_swarm_tool_activity(
            &mut live,
            "swarm",
            false,
            Some(&ok_input),
            None,
            None,
        ));
        assert_eq!(live.board.len(), 1);
        assert!(!apply_native_swarm_tool_activity(
            &mut live,
            "swarm",
            true,
            Some(&ok_input),
            Some(&json!({ "error": "member desktop-rust already exists" })),
            Some("error: member desktop-rust already exists"),
        ));
        assert_eq!(live.board.len(), 1);
        assert!(live.members.iter().any(|m| m.name == "desktop-rust"));
    }

    #[test]
    fn merge_native_swarm_snapshots_dedups_live_brief_against_disk_board() {
        let mut disk = NativeSwarmSnapshot::default();
        disk.active = true;
        disk.board.push(NativeSwarmBoardPost {
            seq: 1,
            agent: "coordinator".to_string(),
            text: "@server-account Build server".to_string(),
            time: Some("16:25".to_string()),
            kind: Some("brief".to_string()),
        });
        disk.board.push(NativeSwarmBoardPost {
            seq: 2,
            agent: "coordinator".to_string(),
            text: "@desktop-rust Build desktop".to_string(),
            time: Some("16:25".to_string()),
            kind: Some("brief".to_string()),
        });

        let mut live = NativeSwarmSnapshot::default();
        live.active = true;
        // Synthetic seq=1 on live matches disk seq=2 — MUST NOT overwrite disk seq=1 or duplicate!
        live.board.push(NativeSwarmBoardPost {
            seq: 1,
            agent: "coordinator".to_string(),
            text: "Build desktop".to_string(),
            time: Some("16:25".to_string()),
            kind: Some("brief".to_string()),
        });

        let merged = merge_native_swarm_snapshots(disk, Some(live));
        assert_eq!(merged.board.len(), 2);
        assert_eq!(merged.board[0].seq, 1);
        assert!(merged.board[0].text.contains("Build server"));
        assert_eq!(merged.board[1].seq, 2);
        assert!(merged.board[1].text.contains("Build desktop"));
    }
}

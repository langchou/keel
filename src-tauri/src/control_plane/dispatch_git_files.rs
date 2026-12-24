use crate::commands::code_search::{
    workspace_file_symbols_confined, workspace_search_content_confined,
};
use crate::commands::file_explorer::{
    list_workspace_tree_sync, search_workspace_files_sync, write_workspace_file_confined_with_etag,
    WorkspaceTreeNode, WorkspaceTreeResponse, WorkspaceWriteResult,
};
use crate::commands::forge_review::{
    build_independent_review_prompt, dismiss_ai_review_finding_in_dir,
    list_ai_review_findings_in_dir, parse_ai_review_response, persist_ai_review_report_in_dir,
    AiSelfReviewReport, AiSelfReviewRequest,
};
use crate::commands::git_checkpoints::{git_diff_scoped_in_dir, worktree_merge_back_in_dir};
use crate::control_plane::dispatcher::{
    opt_bool, opt_str, opt_usize, parse_arg, req_str,
};
use crate::remote::rpc::KernelServices;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPromptRequest, CreatePrRequest, EngineId, PtySpawnRequest, StreamItem,
};
use crate::workspace::code_search::{CodeSearchRequest, CodeSearchResponse, CodeSymbolItem};
use crate::workspace::diff::ScopedGitDiffResponse;
use crate::workspace::forge::{ForgeIssueItem, ForgePrStatus, ForgeRepoInfo};
use crate::workspace::watcher::{global_watcher, WorkspaceWatchStatus};
use crate::workspace::{checkpoint, diff, forge, git, path_guard};
use anyhow::{anyhow, Result};
use chrono::{SecondsFormat, Utc};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) async fn collect_kernel_allowed_roots_filtered(
    kernel: &Arc<KernelServices>,
    exclude_firewalled: bool,
) -> Vec<PathBuf> {
    let active_sessions: Vec<(String, String)> = kernel
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed" && !s.cwd.trim().is_empty())
        .map(|s| (s.thread_id, s.cwd))
        .collect();
    let store = kernel.store.clone();
    tokio::task::spawn_blocking(move || {
        path_guard::collect_store_allowed_roots_for_sessions_ex(
            &store,
            &active_sessions,
            exclude_firewalled,
            !exclude_firewalled,
        )
    })
    .await
    .unwrap_or_default()
}

pub(crate) async fn resolve_confined_git_repo_kernel_filtered(
    kernel: &Arc<KernelServices>,
    raw_repo_path: &str,
    exclude_firewalled: bool,
) -> Result<String> {
    if raw_repo_path.contains('\0') {
        anyhow::bail!("repo_path must not contain NUL bytes");
    }
    let clean_repo = raw_repo_path.trim().to_string();
    if clean_repo.is_empty() {
        anyhow::bail!("repo_path cannot be empty");
    }
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    tokio::task::spawn_blocking(move || {
        let confined = path_guard::validate_workspace_path(&allowed_roots, &clean_repo, false)
            .map_err(|e| anyhow!(e))?;
        let validated = forge::validate_git_repo_path(&confined.to_string_lossy())?;
        Ok::<String, anyhow::Error>(validated.display().to_string())
    })
    .await?
}

async fn resolve_git_repo_for_caller(
    kernel: &Arc<KernelServices>,
    raw_repo_path: String,
    is_remote: bool,
) -> Result<String> {
    if is_remote {
        resolve_confined_git_repo_kernel_filtered(kernel, &raw_repo_path, true).await
    } else {
        Ok(raw_repo_path)
    }
}

pub(crate) async fn worktree_remove_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    worktree_path: String,
    force: bool,
) -> Result<()> {
    if let Some(safe_wt) =
        crate::acp::agy_env::resolve_safe_worktree_removal_target_async(&repo_path, &worktree_path)
            .await
    {
        kernel
            .acp
            .close_sessions_for_cwd(&safe_wt.to_string_lossy())
            .await;
    }
    let ws = kernel.workspace.clone();
    tokio::task::spawn_blocking(move || ws.remove_worktree(&repo_path, &worktree_path, force))
        .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn workspace_list_tree_cmd(
    kernel: &Arc<KernelServices>,
    root_path: String,
    max_depth: Option<usize>,
    max_entries: Option<usize>,
) -> Result<WorkspaceTreeResponse> {
    workspace_list_tree_cmd_filtered(kernel, root_path, max_depth, max_entries, false).await
}

async fn workspace_list_tree_cmd_filtered(
    kernel: &Arc<KernelServices>,
    root_path: String,
    max_depth: Option<usize>,
    max_entries: Option<usize>,
    exclude_firewalled: bool,
) -> Result<WorkspaceTreeResponse> {
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    tokio::task::spawn_blocking(move || {
        let validated_root = path_guard::validate_workspace_scan_root(&allowed_roots, &root_path)
            .map_err(|e| anyhow!(e))?;
        list_workspace_tree_sync(&validated_root.to_string_lossy(), max_depth, max_entries)
            .map_err(|e| anyhow!(e))
    })
    .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn workspace_search_files_cmd(
    kernel: &Arc<KernelServices>,
    root_path: String,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceTreeNode>> {
    workspace_search_files_cmd_filtered(kernel, root_path, query, limit, false).await
}

async fn workspace_search_files_cmd_filtered(
    kernel: &Arc<KernelServices>,
    root_path: String,
    query: String,
    limit: Option<usize>,
    exclude_firewalled: bool,
) -> Result<Vec<WorkspaceTreeNode>> {
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    tokio::task::spawn_blocking(move || {
        let validated_root = path_guard::validate_workspace_scan_root(&allowed_roots, &root_path)
            .map_err(|e| anyhow!(e))?;
        search_workspace_files_sync(&validated_root.to_string_lossy(), &query, limit)
            .map_err(|e| anyhow!(e))
    })
    .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn workspace_write_file_with_etag_cmd(
    kernel: &Arc<KernelServices>,
    path: String,
    content: String,
    repo_root: Option<String>,
    expected_etag: Option<String>,
) -> Result<WorkspaceWriteResult> {
    workspace_write_file_with_etag_cmd_filtered(
        kernel,
        path,
        content,
        repo_root,
        expected_etag,
        false,
    )
    .await
}

async fn workspace_write_file_with_etag_cmd_filtered(
    kernel: &Arc<KernelServices>,
    path: String,
    content: String,
    repo_root: Option<String>,
    expected_etag: Option<String>,
    exclude_firewalled: bool,
) -> Result<WorkspaceWriteResult> {
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    tokio::task::spawn_blocking(move || {
        let effective_roots = if let Some(raw_root) =
            repo_root.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            let validated_root = path_guard::validate_workspace_path(&allowed_roots, raw_root, false)
                .map_err(|e| anyhow!(e))?;
            if !validated_root.is_dir() {
                anyhow::bail!(
                    "拒绝写入：指定工作区根目录不是目录：{}",
                    validated_root.display()
                );
            }
            vec![validated_root]
        } else {
            allowed_roots
        };
        write_workspace_file_confined_with_etag(
            &path,
            &content,
            &effective_roots,
            expected_etag.as_deref(),
        )
        .map_err(|e| anyhow!(e))
    })
    .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn workspace_search_content_cmd(
    kernel: &Arc<KernelServices>,
    req: CodeSearchRequest,
) -> Result<CodeSearchResponse> {
    workspace_search_content_cmd_filtered(kernel, req, false).await
}

async fn workspace_search_content_cmd_filtered(
    kernel: &Arc<KernelServices>,
    req: CodeSearchRequest,
    exclude_firewalled: bool,
) -> Result<CodeSearchResponse> {
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    tokio::task::spawn_blocking(move || {
        workspace_search_content_confined(&allowed_roots, req).map_err(|e| anyhow!(e))
    })
    .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn workspace_file_symbols_cmd(
    kernel: &Arc<KernelServices>,
    path: String,
    repo_root: Option<String>,
) -> Result<Vec<CodeSymbolItem>> {
    workspace_file_symbols_cmd_filtered(kernel, path, repo_root, false).await
}

async fn workspace_file_symbols_cmd_filtered(
    kernel: &Arc<KernelServices>,
    path: String,
    repo_root: Option<String>,
    exclude_firewalled: bool,
) -> Result<Vec<CodeSymbolItem>> {
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    tokio::task::spawn_blocking(move || {
        workspace_file_symbols_confined(&allowed_roots, &path, repo_root.as_deref())
            .map_err(|e| anyhow!(e))
    })
    .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn workspace_watch_start_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
) -> Result<WorkspaceWatchStatus> {
    workspace_watch_start_cmd_filtered(kernel, repo_path, false).await
}

async fn workspace_watch_start_cmd_filtered(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    exclude_firewalled: bool,
) -> Result<WorkspaceWatchStatus> {
    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, exclude_firewalled).await;
    let sink: Arc<dyn EventSink> = kernel.event_bus.clone();
    global_watcher()
        .start_confined(&allowed_roots, &repo_path, sink)
        .await
        .map_err(|e| anyhow!(e))
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn forge_detect_repo_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
) -> Result<ForgeRepoInfo> {
    forge_detect_repo_cmd_filtered(kernel, repo_path, false).await
}

async fn forge_detect_repo_cmd_filtered(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    exclude_firewalled: bool,
) -> Result<ForgeRepoInfo> {
    let confined =
        resolve_confined_git_repo_kernel_filtered(kernel, &repo_path, exclude_firewalled).await?;
    forge::detect_forge_repo(&confined).await
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn forge_get_pr_status_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
) -> Result<Option<ForgePrStatus>> {
    forge_get_pr_status_cmd_filtered(kernel, repo_path, false).await
}

async fn forge_get_pr_status_cmd_filtered(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    exclude_firewalled: bool,
) -> Result<Option<ForgePrStatus>> {
    let confined =
        resolve_confined_git_repo_kernel_filtered(kernel, &repo_path, exclude_firewalled).await?;
    forge::get_pr_status(&confined).await
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn forge_get_check_log_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    check_id_or_url: String,
) -> Result<String> {
    forge_get_check_log_cmd_filtered(kernel, repo_path, check_id_or_url, false).await
}

async fn forge_get_check_log_cmd_filtered(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    check_id_or_url: String,
    exclude_firewalled: bool,
) -> Result<String> {
    let confined =
        resolve_confined_git_repo_kernel_filtered(kernel, &repo_path, exclude_firewalled).await?;
    forge::get_check_log(&confined, &check_id_or_url).await
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn forge_list_issues_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    limit: Option<usize>,
) -> Result<Vec<ForgeIssueItem>> {
    forge_list_issues_cmd_filtered(kernel, repo_path, limit, false).await
}

async fn forge_list_issues_cmd_filtered(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    limit: Option<usize>,
    exclude_firewalled: bool,
) -> Result<Vec<ForgeIssueItem>> {
    let confined =
        resolve_confined_git_repo_kernel_filtered(kernel, &repo_path, exclude_firewalled).await?;
    forge::list_issues(&confined, limit).await
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn git_diff_turn_scope_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    thread_id: String,
    checkpoint_ref: String,
) -> Result<ScopedGitDiffResponse> {
    git_diff_turn_scope_cmd_filtered(kernel, repo_path, thread_id, checkpoint_ref, false).await
}

async fn git_diff_turn_scope_cmd_filtered(
    kernel: &Arc<KernelServices>,
    repo_path: String,
    thread_id: String,
    checkpoint_ref: String,
    exclude_firewalled: bool,
) -> Result<ScopedGitDiffResponse> {
    let confined =
        resolve_confined_git_repo_kernel_filtered(kernel, &repo_path, exclude_firewalled).await?;
    tokio::task::spawn_blocking(move || {
        forge::git_diff_turn_checkpoint(&confined, &thread_id, &checkpoint_ref)
    })
    .await?
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn run_independent_ai_review_cmd(
    kernel: &Arc<KernelServices>,
    req: AiSelfReviewRequest,
) -> Result<AiSelfReviewReport> {
    run_independent_ai_review_cmd_filtered(kernel, req, false).await
}

async fn run_independent_ai_review_cmd_filtered(
    kernel: &Arc<KernelServices>,
    req: AiSelfReviewRequest,
    exclude_firewalled: bool,
) -> Result<AiSelfReviewReport> {
    let clean_thread = req.thread_id.trim().to_string();
    if clean_thread.is_empty() {
        anyhow::bail!("thread_id cannot be empty");
    }
    let clean_repo =
        resolve_confined_git_repo_kernel_filtered(kernel, &req.repo_path, exclude_firewalled)
            .await?;

    let resolved_engine = req
        .engine
        .or_else(|| {
            kernel
                .store
                .get_thread(&clean_thread)
                .ok()
                .flatten()
                .and_then(|t| t.acp_engine)
        })
        .or_else(|| kernel.store.get_settings().ok().map(|s| s.default_engine))
        .unwrap_or(EngineId::Agy);

    let diff_repo = clean_repo.clone();
    let diff_thread = clean_thread.clone();
    let diff_ckpt = req
        .checkpoint_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let diff_scope = req
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all")
        .to_string();
    let diff_base = req.base_branch.clone();

    let scoped = tokio::task::spawn_blocking(move || {
        if let Some(ckpt_ref) = diff_ckpt {
            forge::git_diff_turn_checkpoint(&diff_repo, &diff_thread, &ckpt_ref)
        } else {
            let expanded = git::expand_tilde(&diff_repo);
            diff::git_diff_scoped_detailed(&expanded, &diff_scope, diff_base.as_deref())
        }
    })
    .await??;

    let report_id = format!("air-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let reviewed_file_paths: Vec<String> =
        scoped.diff.files.iter().map(|f| f.path.clone()).collect();
    let reviewed_files = reviewed_file_paths.len();
    let data_dir = kernel.store.data_dir().clone();

    if scoped.diff.files.is_empty() {
        let report = AiSelfReviewReport {
            id: report_id,
            thread_id: clean_thread,
            scope: scoped.scope,
            engine: resolved_engine.as_str().to_string(),
            summary: "当前评审范围内未检测到代码变更，无需执行 AI 自审。".to_string(),
            reviewed_files,
            reviewed_file_paths,
            findings: Vec::new(),
            created_at,
        };
        let report_for_db = report.clone();
        tokio::task::spawn_blocking(move || {
            persist_ai_review_report_in_dir(&data_dir, &report_for_db)
        })
        .await?
        .map_err(|e| anyhow!(e))?;
        return Ok(report);
    }

    let review_thread_id = format!(
        "review::{}::{}",
        clean_thread,
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let review_prompt = build_independent_review_prompt(&scoped);
    let expanded_cwd = git::expand_tilde(&clean_repo).display().to_string();

    let acp_resp = kernel
        .acp
        .send_prompt(AcpPromptRequest {
            thread_id: review_thread_id,
            engine: resolved_engine,
            text: review_prompt,
            mention: None,
            cwd: Some(expanded_cwd),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .map_err(|e| anyhow!("独立 AI 自审执行失败: {e}"))?;

    let _ = kernel.acp.close_session(&acp_resp.session_id).await;

    let reply_text = match &acp_resp.assistant_item {
        StreamItem::Assistant { text, .. } => text.as_str(),
        _ => "",
    };

    let (summary, findings) = parse_ai_review_response(
        reply_text,
        &report_id,
        &clean_thread,
        &created_at,
        &reviewed_file_paths,
    );

    let report = AiSelfReviewReport {
        id: report_id,
        thread_id: clean_thread,
        scope: scoped.scope,
        engine: resolved_engine.as_str().to_string(),
        summary,
        reviewed_files,
        reviewed_file_paths,
        findings,
        created_at,
    };

    let report_for_db = report.clone();
    tokio::task::spawn_blocking(move || persist_ai_review_report_in_dir(&data_dir, &report_for_db))
        .await?
        .map_err(|e| anyhow!(e))?;

    Ok(report)
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
    is_remote: bool,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "worktree_list" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                Ok(repo_path) => {
                    let ws = kernel.workspace.clone();
                    tokio::task::spawn_blocking(move || ws.list_worktrees(&repo_path))
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "worktree_create" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["branch"]),
        ) {
            (Ok(repo_path), Ok(branch)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let base_ref = opt_str(params, &["baseRef", "base_ref"]);
                        let ws = kernel.workspace.clone();
                        tokio::task::spawn_blocking(move || {
                            ws.create_worktree(&repo_path, &branch, base_ref.as_deref())
                        })
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "worktree_remove" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["worktreePath", "worktree_path"]),
        ) {
            (Ok(repo_path), Ok(worktree_path)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let force = opt_bool(params, &["force"]).unwrap_or(false);
                        worktree_remove_cmd(kernel, repo_path, worktree_path, force)
                            .await
                            .map(|_| Value::Null)
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_diff_summary" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                Ok(repo_path) => {
                    let ws = kernel.workspace.clone();
                    tokio::task::spawn_blocking(move || ws.git_diff(&repo_path))
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "git_create_pr" => match parse_arg::<CreatePrRequest>(params, &["req"]) {
            Ok(mut req) => {
                match resolve_git_repo_for_caller(kernel, req.repo_path, is_remote).await {
                    Ok(repo_path) => {
                        req.repo_path = repo_path;
                        let ws = kernel.workspace.clone();
                        tokio::task::spawn_blocking(move || ws.create_pr(req))
                            .await
                            .map_err(|e| anyhow!(e))
                            .and_then(|r| r)
                            .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        },
        "pty_spawn" => match parse_arg::<PtySpawnRequest>(params, &["req"]) {
            Ok(mut req) => {
                if is_remote {
                    if req.cwd.trim().is_empty() {
                        return Some(Err(anyhow!(
                            "FORBIDDEN: remote pty_spawn requires an explicit non-firewalled workspace cwd"
                        )));
                    }
                    let allowed_roots = collect_kernel_allowed_roots_filtered(kernel, true).await;
                    let cwd_raw = req.cwd.clone();
                    match tokio::task::spawn_blocking(move || {
                        path_guard::validate_workspace_scan_root(&allowed_roots, &cwd_raw)
                            .map_err(|e| anyhow!(e))
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    {
                        Ok(confined) => {
                            req.cwd = confined.display().to_string();
                        }
                        Err(e) => return Some(Err(e)),
                    }
                }
                let ws = kernel.workspace.clone();
                tokio::task::spawn_blocking(move || ws.pty_spawn(req))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "pty_write" => match (
            req_str(params, &["sessionKey", "session_key"]),
            req_str(params, &["data"]),
        ) {
            (Ok(session_key), Ok(data)) => {
                let ws = kernel.workspace.clone();
                tokio::task::spawn_blocking(move || ws.pty_write(&session_key, &data))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null)
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "pty_resize" => match (
            req_str(params, &["sessionKey", "session_key"]),
            parse_arg::<u16>(params, &["cols"]),
            parse_arg::<u16>(params, &["rows"]),
        ) {
            (Ok(session_key), Ok(cols), Ok(rows)) => {
                let ws = kernel.workspace.clone();
                tokio::task::spawn_blocking(move || ws.pty_resize(&session_key, cols, rows))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null)
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "pty_kill" => match req_str(params, &["sessionKey", "session_key"]) {
            Ok(session_key) => {
                let ws = kernel.workspace.clone();
                tokio::task::spawn_blocking(move || ws.pty_kill(&session_key))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null)
            }
            Err(e) => Err(e),
        },
        "pty_snapshot" => (|| {
            let session_key = req_str(params, &["sessionKey", "session_key"])?;
            Ok(serde_json::to_value(
                kernel.workspace.pty_snapshot(&session_key),
            )?)
        })(),
        "pty_list" => serde_json::to_value(kernel.workspace.pty_list()).map_err(Into::into),
        "workspace_list_tree" => match (
            req_str(params, &["rootPath", "root_path"]),
            opt_usize(params, &["maxDepth", "max_depth"]),
            opt_usize(params, &["maxEntries", "max_entries"]),
        ) {
            (Ok(root_path), Ok(max_depth), Ok(max_entries)) => {
                workspace_list_tree_cmd_filtered(kernel, root_path, max_depth, max_entries, is_remote)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "workspace_search_files" => match (
            req_str(params, &["rootPath", "root_path"]),
            req_str(params, &["query"]),
            opt_usize(params, &["limit"]),
        ) {
            (Ok(root_path), Ok(query), Ok(limit)) => {
                workspace_search_files_cmd_filtered(kernel, root_path, query, limit, is_remote)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "workspace_write_file" => match (
            req_str(params, &["path"]),
            req_str(params, &["content"]),
        ) {
            (Ok(path), Ok(content)) => {
                let repo_root = opt_str(params, &["repoRoot", "repo_root"]);
                let expected_etag = opt_str(params, &["expectedEtag", "expected_etag"]);
                workspace_write_file_with_etag_cmd_filtered(
                    kernel,
                    path,
                    content,
                    repo_root,
                    expected_etag,
                    is_remote,
                )
                .await
                .and_then(|v| Ok(serde_json::to_value(v.bytes_written)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "workspace_write_file_with_etag" => match (
            req_str(params, &["path"]),
            req_str(params, &["content"]),
        ) {
            (Ok(path), Ok(content)) => {
                let repo_root = opt_str(params, &["repoRoot", "repo_root"]);
                let expected_etag = opt_str(params, &["expectedEtag", "expected_etag"]);
                workspace_write_file_with_etag_cmd_filtered(
                    kernel,
                    path,
                    content,
                    repo_root,
                    expected_etag,
                    is_remote,
                )
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "workspace_search_content" => match parse_arg::<CodeSearchRequest>(params, &["req"]) {
            Ok(req) => workspace_search_content_cmd_filtered(kernel, req, is_remote)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "workspace_file_symbols" => match req_str(params, &["path"]) {
            Ok(path) => {
                let repo_root = opt_str(params, &["repoRoot", "repo_root"]);
                workspace_file_symbols_cmd_filtered(kernel, path, repo_root, is_remote)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "workspace_watch_start" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => workspace_watch_start_cmd_filtered(kernel, repo_path, is_remote)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "workspace_watch_stop" => {
            let repo_path = opt_str(params, &["repoPath", "repo_path"]);
            global_watcher()
                .stop(repo_path.as_deref())
                .map_err(|e| anyhow!(e))
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "workspace_watch_status" => global_watcher()
            .status()
            .map_err(|e| anyhow!(e))
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "checkpoint_create" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["turnId", "turn_id"]),
        ) {
            (Ok(repo_path), Ok(thread_id), Ok(turn_id)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let label = opt_str(params, &["label"]);
                        tokio::task::spawn_blocking(move || {
                            let expanded = git::expand_tilde(&repo_path);
                            checkpoint::create_turn_checkpoint(
                                &expanded,
                                &thread_id,
                                &turn_id,
                                label.as_deref(),
                            )
                        })
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "checkpoint_list" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["threadId", "thread_id"]),
        ) {
            (Ok(repo_path), Ok(thread_id)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        let expanded = git::expand_tilde(&repo_path);
                        checkpoint::list_turn_checkpoints(&expanded, &thread_id)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "checkpoint_preview_restore" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["checkpointRef", "checkpoint_ref"]),
        ) {
            (Ok(repo_path), Ok(checkpoint_ref)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        let expanded = git::expand_tilde(&repo_path);
                        checkpoint::preview_checkpoint_restore(&expanded, &checkpoint_ref)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "checkpoint_restore" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["checkpointRef", "checkpoint_ref"]),
        ) {
            (Ok(repo_path), Ok(thread_id), Ok(checkpoint_ref)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        let expanded = git::expand_tilde(&repo_path);
                        checkpoint::restore_turn_checkpoint(&expanded, &thread_id, &checkpoint_ref)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "git_diff_scoped" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["scope"]),
        ) {
            (Ok(repo_path), Ok(scope)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let base_branch = opt_str(params, &["baseBranch", "base_branch"]);
                        let data_dir = kernel.store.data_dir().clone();
                        git_diff_scoped_in_dir(Some(data_dir), repo_path, scope, base_branch)
                            .await
                            .map_err(|e| anyhow!(e))
                            .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_stage_file" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["relPath", "rel_path"]),
        ) {
            (Ok(repo_path), Ok(rel_path)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        tokio::task::spawn_blocking(move || git::stage_file(&repo_path, &rel_path))
                            .await
                            .map_err(|e| anyhow!(e))
                            .and_then(|r| r)
                            .map(|_| Value::Null)
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_unstage_file" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["relPath", "rel_path"]),
        ) {
            (Ok(repo_path), Ok(rel_path)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        git::unstage_file(&repo_path, &rel_path)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_stage_hunk" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["patchText", "patch_text"]),
        ) {
            (Ok(repo_path), Ok(patch_text)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        git::stage_hunk(&repo_path, &patch_text)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_unstage_hunk" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["patchText", "patch_text"]),
        ) {
            (Ok(repo_path), Ok(patch_text)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        git::unstage_hunk(&repo_path, &patch_text)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_discard_file" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["relPath", "rel_path"]),
        ) {
            (Ok(repo_path), Ok(rel_path)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let untracked =
                            opt_bool(params, &["isUntracked", "is_untracked"]).unwrap_or(false);
                        tokio::task::spawn_blocking(move || {
                            git::discard_file(&repo_path, &rel_path, untracked)
                        })
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .map(|_| Value::Null)
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_discard_hunk" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["patchText", "patch_text"]),
        ) {
            (Ok(repo_path), Ok(patch_text)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => tokio::task::spawn_blocking(move || {
                        git::discard_hunk(&repo_path, &patch_text)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .map(|_| Value::Null),
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_commit_staged" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["message"]),
        ) {
            (Ok(repo_path), Ok(message)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let stage_all =
                            opt_bool(params, &["stageAll", "stage_all"]).unwrap_or(false);
                        tokio::task::spawn_blocking(move || {
                            git::commit_staged(&repo_path, &message, stage_all)
                        })
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_list_branches" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                Ok(repo_path) => tokio::task::spawn_blocking(move || git::list_branches(&repo_path))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "git_checkout_branch" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["branch"]),
        ) {
            (Ok(repo_path), Ok(branch)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let create_new =
                            opt_bool(params, &["createNew", "create_new"]).unwrap_or(false);
                        tokio::task::spawn_blocking(move || {
                            git::checkout_branch(&repo_path, &branch, create_new)
                        })
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_push_current_branch" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                Ok(repo_path) => {
                    let remote = opt_str(params, &["remote"]);
                    let set_upstream =
                        opt_bool(params, &["setUpstream", "set_upstream"]).unwrap_or(false);
                    tokio::task::spawn_blocking(move || {
                        git::push_current_branch(&repo_path, remote.as_deref(), set_upstream)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "worktree_rich_status" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                Ok(repo_path) => {
                    tokio::task::spawn_blocking(move || git::worktree_rich_status(&repo_path))
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r)
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "worktree_merge_back" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["branch"]),
        ) {
            (Ok(repo_path), Ok(branch)) => {
                match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                    Ok(repo_path) => {
                        let target_branch = opt_str(params, &["targetBranch", "target_branch"]);
                        let data_dir = kernel.store.data_dir().clone();
                        worktree_merge_back_in_dir(Some(data_dir), repo_path, branch, target_branch)
                            .await
                            .map_err(|e| anyhow!(e))
                            .and_then(|v| Ok(serde_json::to_value(v)?))
                    }
                    Err(e) => Err(e),
                }
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "worktree_prune" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => match resolve_git_repo_for_caller(kernel, repo_path, is_remote).await {
                Ok(repo_path) => tokio::task::spawn_blocking(move || git::worktree_prune(&repo_path))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "forge_detect_repo" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => forge_detect_repo_cmd_filtered(kernel, repo_path, is_remote)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "forge_get_pr_status" => match req_str(params, &["repoPath", "repo_path"]) {
            Ok(repo_path) => forge_get_pr_status_cmd_filtered(kernel, repo_path, is_remote)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "forge_get_check_log" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["checkIdOrUrl", "check_id_or_url"]),
        ) {
            (Ok(repo_path), Ok(check_id_or_url)) => {
                forge_get_check_log_cmd_filtered(kernel, repo_path, check_id_or_url, is_remote)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "forge_list_issues" => match (
            req_str(params, &["repoPath", "repo_path"]),
            opt_usize(params, &["limit"]),
        ) {
            (Ok(repo_path), Ok(limit)) => {
                forge_list_issues_cmd_filtered(kernel, repo_path, limit, is_remote)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "git_diff_turn_scope" => match (
            req_str(params, &["repoPath", "repo_path"]),
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["checkpointRef", "checkpoint_ref"]),
        ) {
            (Ok(repo_path), Ok(thread_id), Ok(checkpoint_ref)) => {
                git_diff_turn_scope_cmd_filtered(
                    kernel,
                    repo_path,
                    thread_id,
                    checkpoint_ref,
                    is_remote,
                )
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "run_independent_ai_review" => match parse_arg::<AiSelfReviewRequest>(params, &["req"]) {
            Ok(req) => run_independent_ai_review_cmd_filtered(kernel, req, is_remote)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "list_ai_review_findings" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    list_ai_review_findings_in_dir(&data_dir, &thread_id)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "dismiss_ai_review_finding" => match req_str(params, &["findingId", "finding_id"]) {
            Ok(finding_id) => {
                let flag = opt_bool(params, &["dismissed"]).unwrap_or(true);
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    dismiss_ai_review_finding_in_dir(&data_dir, &finding_id, flag)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

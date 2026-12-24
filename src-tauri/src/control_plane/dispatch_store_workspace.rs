use crate::commands::diagnostics::{
    build_augmented_path, execute_self_check, locate_keel_repo_root_in_store,
};
use crate::commands::search_export::{
    export_thread_document_in_dir, list_thread_flags_in_dir, rebuild_message_search_index_in_dir,
    search_all_messages_in_dir, set_thread_flags_in_dir,
};
use crate::commands::store_workspace::{
    inspect_local_paths_metadata, read_image_preview_from_path, read_local_file_preview,
    save_pasted_image_to_dir,
};
use crate::control_plane::dispatcher::{
    opt_bool, opt_i64, opt_str, opt_usize, parse_arg, req_bool, req_str,
};
use crate::remote::push;
use crate::remote::rpc::KernelServices;
use crate::store::messages::{PerfDiagnostics, ThreadStreamPage};
use crate::traits::StoreApi;
use crate::types::{
    AppSettings, CreateGlobalAgentRequest, CreateThreadRequest, GlobalAgent,
    InitLocalProjectRequest, InlineNote, LivingArtifact, LocalFilePreviewResponse,
    MemoryQueryRequest, MemoryUpsertRequest, ProjectRun, PushWebhookTestResult,
    RepoWorkspace, SelfCheckResult, StreamItem, ThreadUiMetaPatch,
    UpdateGlobalAgentRequest, UpdaterStateSnapshot,
};
use crate::updater;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) async fn update_settings_cmd(
    kernel: &Arc<KernelServices>,
    settings: AppSettings,
) -> Result<AppSettings> {
    let prev_effective = kernel
        .store
        .get_settings()
        .ok()
        .map(|s| crate::acp::effective_permission_mode_from_settings(&s));
    let saved = kernel.store.update_settings(settings)?;
    let next_effective = crate::acp::effective_permission_mode_from_settings(&saved);
    if prev_effective != Some(next_effective) {
        kernel
            .acp
            .sync_permission_mode_to_live_sessions(&saved)
            .await;
    }
    Ok(saved)
}

pub(crate) async fn init_local_project_cmd(
    kernel: &Arc<KernelServices>,
    req: InitLocalProjectRequest,
) -> Result<RepoWorkspace> {
    let ws_mgr = kernel.workspace.clone();
    let store = kernel.store.clone();
    tokio::task::spawn_blocking(move || {
        let ws = ws_mgr.init_local_project(req)?;
        store.add_repo(ws.name.clone(), ws.path.clone())
    })
    .await?
}

pub(crate) fn publish_artifact_cmd(
    kernel: &Arc<KernelServices>,
    thread_id: &str,
    artifact: LivingArtifact,
) -> Result<LivingArtifact> {
    let saved = kernel.store.publish_artifact(thread_id, artifact)?;
    let _ = crate::commands::plan_qa::record_artifact_revision(
        kernel.store.data_dir(),
        thread_id,
        &saved.id,
        &saved.title,
        &saved.source,
    );
    Ok(saved)
}

pub(crate) fn create_global_agent_cmd(
    kernel: &Arc<KernelServices>,
    req: CreateGlobalAgentRequest,
) -> Result<GlobalAgent> {
    let created = kernel.store.create_global_agent(req)?;
    let all = kernel.store.list_global_agents().unwrap_or_default();
    kernel
        .event_bus
        .publish("store:agents_updated", json!({ "agents": all }));
    Ok(created)
}

pub(crate) fn update_global_agent_cmd(
    kernel: &Arc<KernelServices>,
    req: UpdateGlobalAgentRequest,
) -> Result<GlobalAgent> {
    let updated = kernel.store.update_global_agent(req)?;
    let all = kernel.store.list_global_agents().unwrap_or_default();
    kernel
        .event_bus
        .publish("store:agents_updated", json!({ "agents": all }));
    Ok(updated)
}

pub(crate) fn delete_global_agent_cmd(
    kernel: &Arc<KernelServices>,
    agent_id: &str,
) -> Result<()> {
    kernel.store.delete_global_agent(agent_id)?;
    let all = kernel.store.list_global_agents().unwrap_or_default();
    kernel
        .event_bus
        .publish("store:agents_updated", json!({ "agents": all }));
    Ok(())
}

#[cfg(feature = "desktop-gui")]
pub(crate) async fn read_local_file_cmd(
    kernel: &Arc<KernelServices>,
    path: String,
    base_dir: Option<String>,
) -> Result<LocalFilePreviewResponse> {
    read_local_file_cmd_with_filter(kernel, path, base_dir, false).await
}

pub(crate) async fn read_local_file_cmd_with_filter(
    kernel: &Arc<KernelServices>,
    path: String,
    base_dir: Option<String>,
    exclude_firewalled: bool,
) -> Result<LocalFilePreviewResponse> {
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
        let allowed_roots = crate::workspace::path_guard::collect_store_allowed_roots_for_sessions(
            &store,
            &active_sessions,
            exclude_firewalled,
        );
        read_local_file_preview(&path, base_dir.as_deref(), &allowed_roots)
    })
    .await?
    .map_err(|e| anyhow!(e))
}

pub(crate) async fn load_thread_stream_cmd(
    kernel: &Arc<KernelServices>,
    thread_id: String,
    limit: Option<usize>,
    before_seq: Option<i64>,
) -> Result<ThreadStreamPage> {
    let trimmed = thread_id.trim().to_string();
    if trimmed.is_empty() {
        anyhow::bail!("thread_id must not be empty");
    }
    let page_limit = limit.unwrap_or(crate::store::messages::DEFAULT_STREAM_PAGE_LIMIT);
    let store = kernel.store.clone();
    tokio::task::spawn_blocking(move || store.load_thread_stream(&trimmed, page_limit, before_seq))
        .await?
}

pub(crate) async fn get_perf_diagnostics_cmd(
    kernel: &Arc<KernelServices>,
) -> Result<PerfDiagnostics> {
    let active_acp_sessions = kernel.acp.connected_session_count().await;
    let active_ptys = kernel.workspace.pty_list().len();
    let store = kernel.store.clone();
    tokio::task::spawn_blocking(move || {
        store.collect_perf_diagnostics(active_acp_sessions, active_ptys)
    })
    .await?
}

pub(crate) async fn run_self_check_cmd(
    kernel: &Arc<KernelServices>,
    repo_path: Option<String>,
    scope: Option<String>,
) -> Result<SelfCheckResult> {
    let repo_root = locate_keel_repo_root_in_store(&kernel.store, repo_path.as_deref())
        .ok_or_else(|| {
            anyhow!(
                "未找到 scripts/keel-self-debug.mjs。请确认当前工作区已添加 Keel 源码仓库。"
            )
        })?;
    let normalized_scope = match scope
        .as_deref()
        .map(str::trim)
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("frontend") | Some("ts") => "frontend".to_string(),
        Some("rust") | Some("cargo") => "rust".to_string(),
        _ => "all".to_string(),
    };
    let augmented_path = build_augmented_path();
    let scope_for_task = normalized_scope.clone();
    let repo_for_task = repo_root.clone();
    let result = tokio::task::spawn_blocking(move || {
        execute_self_check(&repo_for_task, &scope_for_task, augmented_path.as_deref())
    })
    .await
    .map_err(|e| anyhow!("自检任务执行中断: {e}"))?;
    let passed = result.steps.iter().filter(|s| s.ok).count();
    let total = result.steps.len();
    if result.ok {
        tracing::info!(
            "Self-check passed (scope={}, steps={}/{}, duration={}ms, root={})",
            normalized_scope,
            passed,
            total,
            result.duration_ms,
            repo_root.display()
        );
    } else {
        tracing::warn!(
            "Self-check failed (scope={}, steps={}/{}, duration={}ms, root={})",
            normalized_scope,
            passed,
            total,
            result.duration_ms,
            repo_root.display()
        );
    }
    kernel.self_debug.record_self_check(result.clone());
    Ok(result)
}

pub(crate) async fn updater_get_state_cmd(
    kernel: &Arc<KernelServices>,
) -> Result<UpdaterStateSnapshot> {
    let data_dir = kernel.store.data_dir().to_path_buf();
    tokio::task::spawn_blocking(move || {
        updater::read_updater_state_snapshot(&data_dir, env!("CARGO_PKG_VERSION"))
    })
    .await
    .map_err(|e| anyhow!("读取更新状态失败: {e}"))
}

pub(crate) async fn updater_mark_version_seen_cmd(
    kernel: &Arc<KernelServices>,
    version: Option<String>,
) -> Result<UpdaterStateSnapshot> {
    let data_dir = kernel.store.data_dir().to_path_buf();
    let target = version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(env!("CARGO_PKG_VERSION"))
        .to_string();
    tokio::task::spawn_blocking(move || {
        updater::mark_version_seen(&data_dir, env!("CARGO_PKG_VERSION"), &target)
    })
    .await
    .map_err(|e| anyhow!("更新版本已读状态失败: {e}"))?
}

pub(crate) async fn updater_test_push_webhook_cmd(
    kernel: &Arc<KernelServices>,
    webhook_url: String,
) -> PushWebhookTestResult {
    let host_name = {
        let guard = kernel.p2p_server.read().await;
        guard
            .as_ref()
            .map(|srv| srv.status().host_name)
            .unwrap_or_else(push::default_host_name)
    };
    push::send_test_push_webhook(&webhook_url, &host_name).await
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
    is_remote: bool,
) -> Option<Result<Value>> {
    Some(dispatch_inner(kernel, method, params, is_remote).await?)
}

async fn dispatch_inner(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
    is_remote: bool,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "ping" => Ok(json!({
            "ok": true,
            "latestSeq": kernel.event_bus.latest_seq(),
            "version": env!("CARGO_PKG_VERSION"),
        })),
        "host_info" => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "latestSeq": kernel.event_bus.latest_seq(),
            "dataDir": kernel.store.data_dir().display().to_string(),
        })),
        "bootstrap_state" => kernel
            .bootstrap_state()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "get_settings" => kernel
            .store
            .get_settings()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "update_settings" => match parse_arg::<AppSettings>(params, &["settings"]) {
            Ok(settings) => update_settings_cmd(kernel, settings)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "list_repos" => kernel
            .store
            .list_repos()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "add_repo" => (|| {
            let name = req_str(params, &["name"])?;
            let path = req_str(params, &["path"])?;
            Ok(serde_json::to_value(kernel.store.add_repo(name, path)?)?)
        })(),
        "remove_repo" => (|| {
            let repo_id = req_str(params, &["repoId", "repo_id"])?;
            kernel.store.remove_repo(&repo_id)?;
            Ok(Value::Null)
        })(),
        "set_repo_firewall" => (|| {
            let repo_id = req_str(params, &["repoId", "repo_id"])?;
            let firewall = req_bool(params, &["firewall"])?;
            Ok(serde_json::to_value(
                kernel.store.set_repo_firewall(&repo_id, firewall)?,
            )?)
        })(),
        "init_local_project" => match parse_arg::<InitLocalProjectRequest>(params, &["req"]) {
            Ok(req) => init_local_project_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "list_threads" => kernel
            .store
            .list_threads()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "get_thread" => (|| {
            let thread_id = req_str(params, &["threadId", "thread_id"])?;
            Ok(serde_json::to_value(kernel.store.get_thread(&thread_id)?)?)
        })(),
        "create_thread" => (|| {
            let req: CreateThreadRequest = parse_arg(params, &["req"])?;
            Ok(serde_json::to_value(kernel.store.create_thread(req)?)?)
        })(),
        "save_thread" => (|| {
            let thread: ProjectRun = parse_arg(params, &["thread"])?;
            kernel.store.save_thread(&thread)?;
            Ok(Value::Null)
        })(),
        "patch_thread_ui_meta" => match (
            req_str(params, &["threadId", "thread_id"]),
            parse_arg::<ThreadUiMetaPatch>(params, &["patch"]),
        ) {
            (Ok(thread_id), Ok(mut patch)) => {
                if is_remote {
                    if let Some(Some(ref raw_wt)) = patch.worktree_path {
                        let trimmed = raw_wt.trim().to_string();
                        if !trimmed.is_empty() {
                            let allowed_roots = crate::control_plane::dispatch_git_files::collect_kernel_allowed_roots_filtered(
                                kernel,
                                true,
                            )
                            .await;
                            match tokio::task::spawn_blocking(move || {
                                crate::workspace::path_guard::validate_workspace_scan_root(
                                    &allowed_roots,
                                    &trimmed,
                                )
                                .map_err(|e| {
                                    anyhow!(
                                        "FORBIDDEN: remote patch_thread_ui_meta worktreePath outside authorized workspaces: {e}"
                                    )
                                })
                            })
                            .await
                            .map_err(|e| anyhow!(e))
                            .and_then(|r| r)
                            {
                                Ok(confined) => {
                                    patch.worktree_path =
                                        Some(Some(confined.display().to_string()));
                                }
                                Err(e) => return Some(Err(e)),
                            }
                        }
                    }
                }
                kernel
                    .store
                    .patch_thread_ui_meta(&thread_id, &patch)
                    .map(|_| Value::Null)
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "delete_thread" => (|| {
            let thread_id = req_str(params, &["threadId", "thread_id"])?;
            kernel.store.delete_thread(&thread_id)?;
            kernel.pending_approvals.clear_thread(&thread_id);
            Ok(Value::Null)
        })(),
        "append_stream_item" => (|| {
            let thread_id = req_str(params, &["threadId", "thread_id"])?;
            let item: StreamItem = parse_arg(params, &["item"])?;
            kernel.store.append_stream_item(&thread_id, item)?;
            Ok(Value::Null)
        })(),
        "publish_artifact" => match (
            req_str(params, &["threadId", "thread_id"]),
            parse_arg::<LivingArtifact>(params, &["artifact"]),
        ) {
            (Ok(thread_id), Ok(artifact)) => {
                let kernel_c = kernel.clone();
                tokio::task::spawn_blocking(move || {
                    publish_artifact_cmd(&kernel_c, &thread_id, artifact)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "resolve_decision" => (|| {
            let thread_id = req_str(params, &["threadId", "thread_id"])?;
            let decision_id = req_str(params, &["decisionId", "decision_id"])?;
            let option_id = req_str(params, &["optionId", "option_id"])?;
            Ok(serde_json::to_value(kernel.store.resolve_decision(
                &thread_id,
                &decision_id,
                &option_id,
            )?)?)
        })(),
        "add_inline_note" => (|| {
            let thread_id = req_str(params, &["threadId", "thread_id"])?;
            let note: InlineNote = parse_arg(params, &["note"])?;
            Ok(serde_json::to_value(
                kernel.store.add_inline_note(&thread_id, note)?,
            )?)
        })(),
        "mark_notes_dispatched" => (|| {
            let thread_id = req_str(params, &["threadId", "thread_id"])?;
            Ok(serde_json::to_value(
                kernel.store.mark_notes_dispatched(&thread_id)?,
            )?)
        })(),
        "list_global_agents" => kernel
            .store
            .list_global_agents()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "create_global_agent" => (|| {
            let req: CreateGlobalAgentRequest = parse_arg(params, &["req"])?;
            Ok(serde_json::to_value(create_global_agent_cmd(kernel, req)?)?)
        })(),
        "update_global_agent" => (|| {
            let req: UpdateGlobalAgentRequest = parse_arg(params, &["req"])?;
            Ok(serde_json::to_value(update_global_agent_cmd(kernel, req)?)?)
        })(),
        "delete_global_agent" => (|| {
            let agent_id = req_str(params, &["agentId", "agent_id"])?;
            delete_global_agent_cmd(kernel, &agent_id)?;
            Ok(Value::Null)
        })(),
        "query_memories" => (|| {
            let req: MemoryQueryRequest = parse_arg(params, &["req"])?;
            Ok(serde_json::to_value(kernel.store.query_memories(&req)?)?)
        })(),
        "upsert_memory" => (|| {
            let req: MemoryUpsertRequest = parse_arg(params, &["req"])?;
            Ok(serde_json::to_value(kernel.store.upsert_memory(&req)?)?)
        })(),
        "delete_memory" => (|| {
            let memory_id = req_str(params, &["memoryId", "memory_id"])?;
            kernel.store.delete_memory(&memory_id)?;
            Ok(Value::Null)
        })(),
        "toggle_memory" => (|| {
            let memory_id = req_str(params, &["memoryId", "memory_id"])?;
            let enabled = req_bool(params, &["enabled"])?;
            Ok(serde_json::to_value(
                kernel.store.toggle_memory(&memory_id, enabled)?,
            )?)
        })(),
        "list_extensions" => {
            let exts = kernel.extensions.clone();
            tokio::task::spawn_blocking(move || exts.list())
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "toggle_extension_install" => match (
            req_str(params, &["extId", "ext_id", "extensionId", "extension_id"]),
            req_bool(params, &["installed"]),
        ) {
            (Ok(ext_id), Ok(installed)) => {
                let exts = kernel.extensions.clone();
                tokio::task::spawn_blocking(move || exts.set_installed(&ext_id, installed))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "toggle_extension_connect" => match (
            req_str(params, &["extId", "ext_id", "extensionId", "extension_id"]),
            req_bool(params, &["connected"]),
        ) {
            (Ok(ext_id), Ok(connected)) => {
                let exts = kernel.extensions.clone();
                tokio::task::spawn_blocking(move || exts.set_connected(&ext_id, connected))
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "inspect_local_paths" => match parse_arg::<Vec<String>>(params, &["paths"]) {
            Ok(paths) => tokio::task::spawn_blocking(move || inspect_local_paths_metadata(&paths))
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "save_pasted_image" => match (
            req_str(params, &["base64Data", "base64_data"]),
            req_str(params, &["mimeType", "mime_type"]),
        ) {
            (Ok(base64_data), Ok(mime_type)) => {
                let data_dir = kernel.store.data_dir().to_path_buf();
                tokio::task::spawn_blocking(move || {
                    save_pasted_image_to_dir(&data_dir, &base64_data, &mime_type)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "read_image_preview" => match req_str(params, &["path"]) {
            Ok(path) => {
                if is_remote {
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
                        let allowed_roots =
                            crate::workspace::path_guard::collect_store_allowed_roots_for_sessions(
                                &store,
                                &active_sessions,
                                true,
                            );
                        let confined = crate::workspace::path_guard::validate_workspace_path(
                            &allowed_roots,
                            &path,
                            false,
                        )?;
                        read_image_preview_from_path(&confined.to_string_lossy())
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r.map_err(|e| anyhow!(e)))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                } else {
                    tokio::task::spawn_blocking(move || read_image_preview_from_path(&path))
                        .await
                        .map_err(|e| anyhow!(e))
                        .and_then(|r| r.map_err(|e| anyhow!(e)))
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
            }
            Err(e) => Err(e),
        },
        "read_local_file" => match req_str(params, &["path"]) {
            Ok(path) => {
                let base_dir = opt_str(params, &["baseDir", "base_dir"]);
                read_local_file_cmd_with_filter(kernel, path, base_dir, is_remote)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "get_starter_prompts" => {
            match parse_arg::<crate::starter_prompts::GetStarterPromptsRequest>(params, &["req"]) {
                Ok(req) => {
                    let store = kernel.store.clone();
                    tokio::task::spawn_blocking(move || {
                        crate::starter_prompts::build_starter_prompts(&store, &req)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "load_thread_stream" => match (
            req_str(params, &["threadId", "thread_id"]),
            opt_usize(params, &["limit"]),
            opt_i64(params, &["beforeSeq", "before_seq"]),
        ) {
            (Ok(thread_id), Ok(limit), Ok(before_seq)) => {
                load_thread_stream_cmd(kernel, thread_id, limit, before_seq)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "get_perf_diagnostics" => get_perf_diagnostics_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "rebuild_message_search_index" => {
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || rebuild_message_search_index_in_dir(&data_dir))
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "search_all_messages" => match (
            req_str(params, &["query"]),
            opt_usize(params, &["limit"]),
        ) {
            (Ok(query), Ok(limit)) => {
                let repo = opt_str(params, &["repo"]);
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    search_all_messages_in_dir(&data_dir, &query, repo.as_deref(), limit)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "set_thread_flags" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => {
                let pinned = opt_bool(params, &["pinned"]);
                let archived = opt_bool(params, &["archived"]);
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    set_thread_flags_in_dir(&data_dir, &thread_id, pinned, archived)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "list_thread_flags" => {
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || list_thread_flags_in_dir(&data_dir))
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "export_thread_document" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["format"]),
        ) {
            (Ok(thread_id), Ok(format)) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    export_thread_document_in_dir(&data_dir, &thread_id, &format)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r.map_err(|e| anyhow!(e)))
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "get_runtime_diagnostics" => match opt_usize(params, &["logLimit", "log_limit"]) {
            Ok(limit) => kernel
                .runtime_diagnostics(limit.unwrap_or(500))
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "clear_runtime_logs" => {
            kernel.logs.clear();
            Ok(Value::Null)
        }
        "run_self_check" => {
            let repo_path = opt_str(params, &["repoPath", "repo_path"]);
            let scope = opt_str(params, &["scope"]);
            run_self_check_cmd(kernel, repo_path, scope)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "updater_get_state" => updater_get_state_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "updater_mark_version_seen" => {
            let version = opt_str(params, &["version"]);
            updater_mark_version_seen_cmd(kernel, version)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "updater_test_push_webhook" => match req_str(params, &["webhookUrl", "webhook_url"]) {
            Ok(url) => serde_json::to_value(updater_test_push_webhook_cmd(kernel, url).await)
                .map_err(Into::into),
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

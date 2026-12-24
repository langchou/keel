use crate::acp::config::SetAcpConfigRequest;
use crate::acp::resilience::{
    build_engine_handoff_context, classify_acp_error, login_command_for_engine,
    probe_all_engines_health, probe_single_engine_health, EngineHandoffSummary,
    EngineHealthProbeResult,
};
use crate::commands::perf_store::probe_engines_async_inner;
use crate::control_plane::dispatcher::{
    opt_bool, opt_str, parse_arg, parse_opt_arg, req_str,
};
use crate::remote::rpc::KernelServices;
use crate::traits::StoreApi;
use crate::types::{
    AcpPermissionRequestEvent, AcpPromptRequest, AcpPromptResponse, AcpTestRequest, EngineId,
    EngineInfo, EnqueueThreadPromptRequest, ManageQueuedEditLeaseRequest,
    MoveQueuedMessageRequest, ProjectRun, QueuedSendNowMode, SendAllQueuedRequest, StreamItem,
    SummarizeThreadTitleRequest, UpdateQueuedMessageRequest,
};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

pub(crate) async fn send_acp_prompt_cmd(
    kernel: &Arc<KernelServices>,
    req: AcpPromptRequest,
) -> Result<AcpPromptResponse> {
    if let Some(remote_bot) = kernel.mesh_runtime.resolve_remote_bot_for_prompt(&req) {
        return kernel
            .mesh_runtime
            .send_remote_bot_prompt(req, remote_bot)
            .await;
    }
    kernel.acp.send_prompt(req).await
}

pub(crate) async fn cancel_acp_session_cmd(
    kernel: &Arc<KernelServices>,
    session_id: &str,
) -> Result<()> {
    if kernel
        .mesh_runtime
        .cancel_remote_bot_session(session_id)
        .await
        .unwrap_or(false)
    {
        return Ok(());
    }
    kernel.acp.cancel_session(session_id).await
}

pub(crate) async fn respond_acp_permission_cmd(
    kernel: &Arc<KernelServices>,
    request_id: &str,
    option_id: &str,
) -> Result<()> {
    if kernel
        .mesh_runtime
        .try_respond_remote_permission(request_id, option_id)
        .await?
    {
        kernel.pending_approvals.resolve(request_id);
        return Ok(());
    }
    let res = kernel.acp.respond_permission(request_id, option_id).await;
    if res.is_ok() {
        kernel.pending_approvals.resolve(request_id);
    }
    res
}

pub(crate) fn get_pending_approvals_cmd(
    kernel: &Arc<KernelServices>,
    thread_id: Option<&str>,
) -> Vec<AcpPermissionRequestEvent> {
    kernel.pending_approvals.list(thread_id)
}

pub(crate) async fn probe_engines_async_cmd(
    kernel: &Arc<KernelServices>,
) -> Result<Vec<EngineInfo>> {
    let settings = kernel.store.get_settings().unwrap_or_default();
    let running: HashSet<EngineId> = kernel
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed")
        .map(|s| s.engine)
        .collect();
    probe_engines_async_inner(settings, running, kernel.event_bus.clone())
        .await
        .map_err(|e| anyhow!(e))
}

pub(crate) async fn probe_engine_health_cmd(
    kernel: &Arc<KernelServices>,
    engine: Option<EngineId>,
) -> Vec<EngineHealthProbeResult> {
    let settings = kernel.store.get_settings().unwrap_or_default();
    let mut running_engines: HashSet<EngineId> = kernel
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed")
        .map(|s| s.engine)
        .collect();
    if kernel.acp.get_agy_daemon_status().await.running {
        running_engines.insert(EngineId::Agy);
    }
    match engine {
        Some(target) => vec![probe_single_engine_health(target, &settings, &running_engines).await],
        None => probe_all_engines_health(&settings, &running_engines).await,
    }
}

fn infer_thread_source_engine(thread: &ProjectRun, fallback: EngineId) -> EngineId {
    for item in thread.stream.iter().rev() {
        if let StreamItem::Assistant { engine, .. } = item {
            return *engine;
        }
    }
    thread.acp_engine.unwrap_or(fallback)
}

pub(crate) async fn preview_engine_handoff_cmd(
    kernel: &Arc<KernelServices>,
    thread_id: &str,
    target_engine: EngineId,
) -> Result<Option<EngineHandoffSummary>> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(None);
    }
    let Some(thread) = kernel.store.get_thread(tid)? else {
        return Ok(None);
    };
    let active_plan = kernel.acp.get_plan(tid).await;
    if thread.stream.is_empty()
        && thread.files.is_empty()
        && active_plan.is_empty()
        && thread
            .swarm_goal
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Ok(None);
    }
    let default_engine = kernel
        .store
        .get_settings()
        .map(|s| s.default_engine)
        .unwrap_or(EngineId::Agy);
    let from_engine = infer_thread_source_engine(&thread, default_engine);
    Ok(Some(build_engine_handoff_context(
        &thread,
        from_engine,
        target_engine,
        &active_plan,
    )))
}

async fn confine_remote_acp_cwd(
    kernel: &Arc<KernelServices>,
    raw_cwd: String,
) -> Result<String> {
    let clean = raw_cwd.trim().to_string();
    if clean.is_empty() {
        anyhow::bail!("FORBIDDEN: remote ACP cwd must not be empty");
    }
    let allowed_roots =
        crate::control_plane::dispatch_git_files::collect_kernel_allowed_roots_filtered(
            kernel, true,
        )
        .await;
    tokio::task::spawn_blocking(move || {
        let confined = crate::workspace::path_guard::validate_workspace_scan_root(
            &allowed_roots,
            &clean,
        )
        .map_err(|e| anyhow!("FORBIDDEN: remote ACP cwd outside authorized workspaces: {e}"))?;
        Ok::<String, anyhow::Error>(confined.display().to_string())
    })
    .await?
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
    is_remote: bool,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "probe_engines" => serde_json::to_value(kernel.acp.probe_engines().await).map_err(Into::into),
        "probe_engines_async" => probe_engines_async_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "test_acp_engine" => match parse_arg::<AcpTestRequest>(params, &["req"]) {
            Ok(req) => serde_json::to_value(kernel.acp.test_engine(req).await).map_err(Into::into),
            Err(e) => Err(e),
        },
        "get_acp_config_options" => match parse_arg::<EngineId>(params, &["engine"]) {
            Ok(engine) => {
                let mut thread_id = opt_str(params, &["threadId", "thread_id"])
                    .filter(|s| !s.trim().is_empty());
                let mut cwd = opt_str(params, &["cwd"]);
                if is_remote {
                    if let Some(raw_cwd) = cwd.take() {
                        if !raw_cwd.trim().is_empty() {
                            match confine_remote_acp_cwd(kernel, raw_cwd).await {
                                Ok(c) => cwd = Some(c),
                                Err(e) => return Some(Err(e)),
                            }
                        }
                    }
                    // When `thread_id` is omitted remotely, pass a non-matching sentinel so
                    // `get_engine_config_options` never claims a live firewalled session's
                    // `session_id`, `thread_id`, or `pending_session_configs`.
                    if thread_id.is_none() {
                        thread_id = Some("__remote_no_thread__".to_string());
                    }
                }
                let refresh = opt_bool(params, &["refresh"]).unwrap_or(false);
                kernel
                    .acp
                    .get_engine_config_options(engine, thread_id, cwd, refresh)
                    .await
                    .and_then(|mut state| {
                        if state.thread_id.as_deref() == Some("__remote_no_thread__") {
                            state.thread_id = None;
                        }
                        Ok(serde_json::to_value(state)?)
                    })
            }
            Err(e) => Err(e),
        },
        "set_acp_config_option" => match parse_arg::<SetAcpConfigRequest>(params, &["req"]) {
            Ok(mut req) => {
                if is_remote {
                    if let Some(raw_cwd) = req.cwd.take() {
                        if !raw_cwd.trim().is_empty() {
                            match confine_remote_acp_cwd(kernel, raw_cwd).await {
                                Ok(c) => req.cwd = Some(c),
                                Err(e) => return Some(Err(e)),
                            }
                        }
                    }
                    // Defense-in-depth: never allow `allow_any_thread = true` remotely even if
                    // unknown/snake_case keys were passed and dropped by serde.
                    let has_valid_tid = req
                        .thread_id
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|s| !s.is_empty());
                    if !has_valid_tid {
                        req.thread_id = Some("__remote_no_thread__".to_string());
                    }
                }
                kernel
                    .acp
                    .set_session_config(req)
                    .await
                    .and_then(|mut state| {
                        if state.thread_id.as_deref() == Some("__remote_no_thread__") {
                            state.thread_id = None;
                        }
                        Ok(serde_json::to_value(state)?)
                    })
            }
            Err(e) => Err(e),
        },
        "list_acp_sessions" => {
            serde_json::to_value(kernel.acp.list_sessions().await).map_err(Into::into)
        }
        "start_acp_session" => match (
            req_str(params, &["threadId", "thread_id"]),
            parse_arg::<EngineId>(params, &["engine"]),
            req_str(params, &["cwd"]),
        ) {
            (Ok(thread_id), Ok(engine), Ok(cwd)) => {
                let effective_cwd = if is_remote {
                    match confine_remote_acp_cwd(kernel, cwd).await {
                        Ok(c) => c,
                        Err(e) => return Some(Err(e)),
                    }
                } else {
                    cwd
                };
                kernel
                    .acp
                    .start_session(thread_id, engine, effective_cwd)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "send_acp_prompt" => match parse_arg::<AcpPromptRequest>(params, &["req"]) {
            Ok(mut req) => {
                if is_remote {
                    if let Some(raw_cwd) = req.cwd.take() {
                        if !raw_cwd.trim().is_empty() {
                            match confine_remote_acp_cwd(kernel, raw_cwd).await {
                                Ok(c) => req.cwd = Some(c),
                                Err(e) => return Some(Err(e)),
                            }
                        }
                    }
                }
                send_acp_prompt_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "summarize_thread_title" => {
            match parse_arg::<SummarizeThreadTitleRequest>(params, &["req"]) {
                Ok(mut req) => {
                    if is_remote {
                        if let Some(raw_cwd) = req.cwd.take() {
                            if !raw_cwd.trim().is_empty() {
                                match confine_remote_acp_cwd(kernel, raw_cwd).await {
                                    Ok(c) => req.cwd = Some(c),
                                    Err(e) => return Some(Err(e)),
                                }
                            }
                        }
                    }
                    kernel
                        .acp
                        .summarize_thread_title(req)
                        .await
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "cancel_acp_session" => match req_str(params, &["sessionId", "session_id"]) {
            Ok(session_id) => cancel_acp_session_cmd(kernel, &session_id)
                .await
                .map(|_| Value::Null),
            Err(e) => Err(e),
        },
        "cancel_acp_thread" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => kernel
                .queue
                .handle_thread_stop(&thread_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "respond_acp_permission" => match (
            req_str(params, &["requestId", "request_id"]),
            req_str(params, &["optionId", "option_id"]),
        ) {
            (Ok(request_id), Ok(option_id)) => {
                respond_acp_permission_cmd(kernel, &request_id, &option_id)
                    .await
                    .map(|_| Value::Null)
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "get_pending_approvals" => {
            let thread_id = opt_str(params, &["threadId", "thread_id"]);
            serde_json::to_value(get_pending_approvals_cmd(kernel, thread_id.as_deref()))
                .map_err(Into::into)
        }
        "close_acp_session" => match req_str(params, &["sessionId", "session_id"]) {
            Ok(session_id) => kernel
                .acp
                .close_session(&session_id)
                .await
                .map(|_| Value::Null),
            Err(e) => Err(e),
        },
        "get_acp_slash_commands" => match parse_opt_arg::<EngineId>(params, &["engine"]) {
            Ok(engine) => {
                let thread_id = opt_str(params, &["threadId", "thread_id"]);
                serde_json::to_value(kernel.acp.get_slash_commands(thread_id, engine).await)
                    .map_err(Into::into)
            }
            Err(e) => Err(e),
        },
        "set_acp_session_mode" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["mode"]),
        ) {
            (Ok(thread_id), Ok(mode)) => kernel
                .acp
                .set_session_mode(&thread_id, &mode)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "fork_acp_session" => match (
            req_str(params, &["sourceThreadId", "source_thread_id"]),
            req_str(params, &["targetThreadId", "target_thread_id"]),
        ) {
            (Ok(src), Ok(tgt)) => kernel
                .acp
                .fork_session(&src, &tgt)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "get_agy_daemon_status" => {
            serde_json::to_value(kernel.acp.get_agy_daemon_status().await).map_err(Into::into)
        }
        "login_acp_engine" => match parse_arg::<EngineId>(params, &["engine"]) {
            Ok(engine) => kernel
                .acp
                .login_engine(engine)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "get_acp_plan" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => {
                serde_json::to_value(kernel.acp.get_plan(&thread_id).await).map_err(Into::into)
            }
            Err(e) => Err(e),
        },
        "get_acp_live_turn_snapshot" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => serde_json::to_value(
                kernel.acp.get_live_turn_snapshot(&thread_id).await,
            )
            .map_err(Into::into),
            Err(e) => Err(e),
        },
        "get_native_swarm_snapshot" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => serde_json::to_value(
                kernel.acp.get_native_swarm_snapshot(&thread_id).await,
            )
            .map_err(Into::into),
            Err(e) => Err(e),
        },
        "enqueue_thread_prompt" => {
            match parse_arg::<EnqueueThreadPromptRequest>(params, &["req"]) {
                Ok(mut req) => {
                    if is_remote {
                        if let Some(raw_cwd) = req.cwd.take() {
                            if !raw_cwd.trim().is_empty() {
                                match confine_remote_acp_cwd(kernel, raw_cwd).await {
                                    Ok(c) => req.cwd = Some(c),
                                    Err(e) => return Some(Err(e)),
                                }
                            }
                        }
                    }
                    kernel
                        .queue
                        .enqueue_prompt(req)
                        .await
                        .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "get_thread_queue_snapshot" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => kernel
                .queue
                .get_snapshot(&thread_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "send_queued_message_now" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["messageId", "message_id"]),
            parse_opt_arg::<QueuedSendNowMode>(params, &["mode"]),
        ) {
            (Ok(thread_id), Ok(message_id), Ok(mode)) => kernel
                .queue
                .send_queued_message_now(&thread_id, &message_id, mode.unwrap_or_default())
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "send_all_queued_messages" => {
            match parse_arg::<SendAllQueuedRequest>(params, &["req"]) {
                Ok(req) => kernel
                    .queue
                    .send_all_queued_messages(req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "resume_thread_queue" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => kernel
                .queue
                .resume_thread_queue(&thread_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "clear_thread_queue" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => kernel
                .queue
                .clear_thread_queue(&thread_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "update_queued_message" => {
            match parse_arg::<UpdateQueuedMessageRequest>(params, &["req"]) {
                Ok(req) => kernel
                    .queue
                    .update_queued_message(req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "manage_queued_edit_lease" => {
            match parse_arg::<ManageQueuedEditLeaseRequest>(params, &["req"]) {
                Ok(req) => kernel
                    .queue
                    .manage_edit_lease(req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "move_queued_message" => match parse_arg::<MoveQueuedMessageRequest>(params, &["req"]) {
            Ok(req) => kernel
                .queue
                .move_queued_message(req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "delete_queued_message" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["messageId", "message_id"]),
        ) {
            (Ok(thread_id), Ok(message_id)) => kernel
                .queue
                .delete_queued_message(&thread_id, &message_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "probe_engine_health" => match parse_opt_arg::<EngineId>(params, &["engine"]) {
            Ok(engine) => serde_json::to_value(probe_engine_health_cmd(kernel, engine).await)
                .map_err(Into::into),
            Err(e) => Err(e),
        },
        "preview_engine_handoff" => match (
            req_str(params, &["threadId", "thread_id"]),
            parse_arg::<EngineId>(params, &["targetEngine", "target_engine"]),
        ) {
            (Ok(thread_id), Ok(target_engine)) => {
                preview_engine_handoff_cmd(kernel, &thread_id, target_engine)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "get_engine_login_command" => match parse_arg::<EngineId>(params, &["engine"]) {
            Ok(engine) => {
                serde_json::to_value(login_command_for_engine(engine)).map_err(Into::into)
            }
            Err(e) => Err(e),
        },
        "classify_turn_error_preview" => match req_str(params, &["rawError", "raw_error"]) {
            Ok(raw_error) => {
                let stderr_tail = opt_str(params, &["stderrTail", "stderr_tail"]);
                let partial_saved =
                    opt_bool(params, &["partialSaved", "partial_saved"]).unwrap_or(false);
                serde_json::to_value(classify_acp_error(
                    &raw_error,
                    None,
                    stderr_tail.as_deref(),
                    partial_saved,
                ))
                .map_err(Into::into)
            }
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

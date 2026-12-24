use crate::acp::config::{AcpEngineConfigState, SetAcpConfigRequest};
use crate::state::AppState;
use crate::types::{
    AcpLoginResult, AcpPermissionRequestEvent, AcpPlanEntry, AcpPromptRequest, AcpPromptResponse,
    AcpSessionInfo, AcpSessionModeState, AcpSlashCommand, AcpTestRequest, AcpTestResult,
    AgyDaemonStatus, DelegateTaskRequest, DispatchSwarmWorkerRequest, EditLeaseResult, EngineId,
    EngineInfo, EnqueueThreadPromptRequest, EnqueueThreadPromptResponse, HandoffThreadRequest,
    ManageQueuedEditLeaseRequest, McpHubInfo, MoveQueuedMessageRequest, NativeSwarmSnapshot,
    ProjectRun, QueuedSendNowMode, ReplyDelegatedQuestionRequest, SendAllQueuedRequest,
    SendAllQueuedResponse, SendChildMessageRequest, SummarizeThreadTitleRequest,
    SummarizeThreadTitleResponse, SwarmBoardPost, SwarmRunResponse, SwarmStartRequest,
    ThreadQueueSnapshot, UpdateQueuedMessageRequest, UpdateQueuedMessageResponse, WorkerNode,
};
use tauri::State;

#[tauri::command]
pub async fn probe_engines(state: State<'_, AppState>) -> Result<Vec<EngineInfo>, String> {
    Ok(state.embedded_kernel()?.acp.probe_engines().await)
}

#[tauri::command]
pub async fn test_acp_engine(
    state: State<'_, AppState>,
    req: AcpTestRequest,
) -> Result<AcpTestResult, String> {
    Ok(state.embedded_kernel()?.acp.test_engine(req).await)
}

#[tauri::command]
pub async fn get_acp_config_options(
    state: State<'_, AppState>,
    engine: EngineId,
    thread_id: Option<String>,
    cwd: Option<String>,
    refresh: Option<bool>,
) -> Result<AcpEngineConfigState, String> {
    state
        .embedded_kernel()?
        .acp
        .get_engine_config_options(engine, thread_id, cwd, refresh.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_acp_config_option(
    state: State<'_, AppState>,
    req: SetAcpConfigRequest,
) -> Result<AcpEngineConfigState, String> {
    state
        .embedded_kernel()?
        .acp
        .set_session_config(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_acp_sessions(state: State<'_, AppState>) -> Result<Vec<AcpSessionInfo>, String> {
    Ok(state.embedded_kernel()?.acp.list_sessions().await)
}

#[tauri::command]
pub async fn start_acp_session(
    state: State<'_, AppState>,
    thread_id: String,
    engine: EngineId,
    cwd: String,
) -> Result<AcpSessionInfo, String> {
    state
        .embedded_kernel()?
        .acp
        .start_session(thread_id, engine, cwd)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn send_acp_prompt(
    state: State<'_, AppState>,
    req: AcpPromptRequest,
) -> Result<AcpPromptResponse, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_acp_queue::send_acp_prompt_cmd(kernel, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn summarize_thread_title(
    state: State<'_, AppState>,
    req: SummarizeThreadTitleRequest,
) -> Result<SummarizeThreadTitleResponse, String> {
    state
        .embedded_kernel()?
        .acp
        .summarize_thread_title(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cancel_acp_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_acp_queue::cancel_acp_session_cmd(kernel, &session_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cancel_acp_thread(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<bool, String> {
    state
        .embedded_kernel()?
        .queue
        .handle_thread_stop(&thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn enqueue_thread_prompt(
    state: State<'_, AppState>,
    req: EnqueueThreadPromptRequest,
) -> Result<EnqueueThreadPromptResponse, String> {
    state
        .embedded_kernel()?
        .queue
        .enqueue_prompt(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_thread_queue_snapshot(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<ThreadQueueSnapshot, String> {
    state
        .embedded_kernel()?
        .queue
        .get_snapshot(&thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn send_queued_message_now(
    state: State<'_, AppState>,
    thread_id: String,
    message_id: String,
    mode: Option<QueuedSendNowMode>,
) -> Result<ThreadQueueSnapshot, String> {
    state
        .embedded_kernel()?
        .queue
        .send_queued_message_now(&thread_id, &message_id, mode.unwrap_or_default())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn send_all_queued_messages(
    state: State<'_, AppState>,
    req: SendAllQueuedRequest,
) -> Result<SendAllQueuedResponse, String> {
    state
        .embedded_kernel()?
        .queue
        .send_all_queued_messages(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn resume_thread_queue(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<ThreadQueueSnapshot, String> {
    state
        .embedded_kernel()?
        .queue
        .resume_thread_queue(&thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clear_thread_queue(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<ThreadQueueSnapshot, String> {
    state
        .embedded_kernel()?
        .queue
        .clear_thread_queue(&thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_queued_message(
    state: State<'_, AppState>,
    req: UpdateQueuedMessageRequest,
) -> Result<UpdateQueuedMessageResponse, String> {
    state
        .embedded_kernel()?
        .queue
        .update_queued_message(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn manage_queued_edit_lease(
    state: State<'_, AppState>,
    req: ManageQueuedEditLeaseRequest,
) -> Result<EditLeaseResult, String> {
    state
        .embedded_kernel()?
        .queue
        .manage_edit_lease(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn move_queued_message(
    state: State<'_, AppState>,
    req: MoveQueuedMessageRequest,
) -> Result<ThreadQueueSnapshot, String> {
    state
        .embedded_kernel()?
        .queue
        .move_queued_message(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_queued_message(
    state: State<'_, AppState>,
    thread_id: String,
    message_id: String,
) -> Result<ThreadQueueSnapshot, String> {
    state
        .embedded_kernel()?
        .queue
        .delete_queued_message(&thread_id, &message_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn respond_acp_permission(
    state: State<'_, AppState>,
    request_id: String,
    option_id: String,
) -> Result<(), String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_acp_queue::respond_acp_permission_cmd(
        kernel,
        &request_id,
        &option_id,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_pending_approvals(
    state: State<'_, AppState>,
    thread_id: Option<String>,
) -> Result<Vec<AcpPermissionRequestEvent>, String> {
    let kernel = state.embedded_kernel()?;
    Ok(crate::control_plane::dispatch_acp_queue::get_pending_approvals_cmd(
        kernel,
        thread_id.as_deref(),
    ))
}

#[tauri::command]
pub async fn close_acp_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    state
        .embedded_kernel()?
        .acp
        .close_session(&session_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_acp_slash_commands(
    state: State<'_, AppState>,
    thread_id: Option<String>,
    engine: Option<EngineId>,
) -> Result<Vec<AcpSlashCommand>, String> {
    Ok(state.embedded_kernel()?.acp.get_slash_commands(thread_id, engine).await)
}

#[tauri::command]
pub async fn set_acp_session_mode(
    state: State<'_, AppState>,
    thread_id: String,
    mode: String,
) -> Result<AcpSessionModeState, String> {
    state
        .embedded_kernel()?
        .acp
        .set_session_mode(&thread_id, &mode)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn fork_acp_session(
    state: State<'_, AppState>,
    source_thread_id: String,
    target_thread_id: String,
) -> Result<AcpSessionInfo, String> {
    state
        .embedded_kernel()?
        .acp
        .fork_session(&source_thread_id, &target_thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_agy_daemon_status(
    state: State<'_, AppState>,
) -> Result<AgyDaemonStatus, String> {
    Ok(state.embedded_kernel()?.acp.get_agy_daemon_status().await)
}

#[tauri::command]
pub async fn login_acp_engine(
    state: State<'_, AppState>,
    engine: EngineId,
) -> Result<AcpLoginResult, String> {
    state
        .embedded_kernel()?
        .acp
        .login_engine(engine)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_acp_plan(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<Vec<AcpPlanEntry>, String> {
    Ok(state.embedded_kernel()?.acp.get_plan(&thread_id).await)
}

#[tauri::command]
pub async fn get_acp_live_turn_snapshot(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<Option<crate::types::AcpLiveTurnSnapshot>, String> {
    Ok(state.embedded_kernel()?.acp.get_live_turn_snapshot(&thread_id).await)
}

#[tauri::command]
pub async fn get_native_swarm_snapshot(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<NativeSwarmSnapshot, String> {
    Ok(state.embedded_kernel()?.acp.get_native_swarm_snapshot(&thread_id).await)
}

#[tauri::command]
pub async fn get_mcp_hub_info(state: State<'_, AppState>) -> Result<McpHubInfo, String> {
    Ok(state.embedded_kernel()?.mcp_hub.info().await)
}

#[tauri::command]
pub async fn start_swarm_run(
    state: State<'_, AppState>,
    req: SwarmStartRequest,
) -> Result<SwarmRunResponse, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .start_swarm(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn dispatch_swarm_worker(
    state: State<'_, AppState>,
    req: DispatchSwarmWorkerRequest,
) -> Result<WorkerNode, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .dispatch_swarm_worker(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn post_swarm_board_message(
    state: State<'_, AppState>,
    thread_id: String,
    from: String,
    engine: EngineId,
    text: String,
) -> Result<SwarmBoardPost, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .post_board(&thread_id, from, engine, text)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn steer_swarm_worker(
    state: State<'_, AppState>,
    thread_id: String,
    worker_slug: String,
    instruction: String,
) -> Result<SwarmBoardPost, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .steer_worker(&thread_id, &worker_slug, &instruction)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delegate_child_task(
    state: State<'_, AppState>,
    req: DelegateTaskRequest,
) -> Result<ProjectRun, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .delegate_child_task(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn send_child_thread_message(
    state: State<'_, AppState>,
    req: SendChildMessageRequest,
) -> Result<ProjectRun, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .send_child_thread_message(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn reply_delegated_question(
    state: State<'_, AppState>,
    req: ReplyDelegatedQuestionRequest,
) -> Result<ProjectRun, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .reply_delegated_question(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cancel_delegated_child(
    state: State<'_, AppState>,
    child_thread_id: String,
) -> Result<ProjectRun, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .cancel_delegated_child(&child_thread_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn handoff_thread(
    state: State<'_, AppState>,
    req: HandoffThreadRequest,
) -> Result<ProjectRun, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .handoff_thread(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_child_threads(
    state: State<'_, AppState>,
    parent_thread_id: String,
) -> Result<Vec<ProjectRun>, String> {
    state
        .embedded_kernel()?
        .mcp_hub
        .list_child_threads(&parent_thread_id)
        .map_err(|e| e.to_string())
}

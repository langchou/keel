use crate::control_plane::{dispatch_mcp_bots, dispatch_mesh_account};
use crate::state::AppState;
use crate::types::{
    ActiveTunnelRecord, DesktopConsentRequestRecord, DesktopMediaStatusSnapshot,
    DesktopViewportSessionRecord, DiskBudgetStatusSnapshot, DiskGcResult,
    EmergencyKillDesktopResult, LocalInboundPolicy, MeshConfigureNodeTransportRequest,
    MeshCreateEnrollTicketRequest, MeshEnrollDeviceRequest, MeshEnrollServerViaSshRequest,
    MeshEnrollServerViaSshResult, MeshEnrollTicketResult, MeshInitResult, MeshNodeRecord,
    MeshPrebindServerSshRequest, MeshProbeNodeTransportResult, MeshRevokeNodeRequest,
    MeshStatusSnapshot, MeshSyncNowRequest, MeshSyncStatusSnapshot, MeshTakeOverResult,
    MeshTakeOverThreadRequest, NodeCapabilityManifest, OpenTunnelRequest,
    RequestDesktopConsentRequest, RespondDesktopConsentRequest, SendDesktopInputRequest,
    SendDesktopInputResult, SharedBotRecord, SharedBotRunResult, StartDesktopStreamRequest,
    UpsertSharedBotRequest,
};
use tauri::State;

#[tauri::command]
pub async fn mesh_get_status(state: State<'_, AppState>) -> Result<MeshStatusSnapshot, String> {
    dispatch_mesh_account::mesh_get_status_cmd(state.embedded_kernel()?)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_init_identity(
    state: State<'_, AppState>,
    mesh_name: Option<String>,
) -> Result<MeshInitResult, String> {
    dispatch_mesh_account::mesh_init_identity_cmd(state.embedded_kernel()?, mesh_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_create_enroll_ticket(
    state: State<'_, AppState>,
    req: Option<MeshCreateEnrollTicketRequest>,
) -> Result<MeshEnrollTicketResult, String> {
    dispatch_mesh_account::mesh_create_enroll_ticket_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_enroll_device(
    state: State<'_, AppState>,
    req: MeshEnrollDeviceRequest,
) -> Result<MeshStatusSnapshot, String> {
    dispatch_mesh_account::mesh_enroll_device_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_list_nodes(state: State<'_, AppState>) -> Result<Vec<MeshNodeRecord>, String> {
    dispatch_mesh_account::mesh_list_nodes_cmd(state.embedded_kernel()?)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_revoke_node(
    state: State<'_, AppState>,
    req: MeshRevokeNodeRequest,
) -> Result<MeshStatusSnapshot, String> {
    dispatch_mesh_account::mesh_revoke_node_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_update_inbound_policy(
    state: State<'_, AppState>,
    policy: LocalInboundPolicy,
) -> Result<LocalInboundPolicy, String> {
    dispatch_mesh_account::mesh_update_inbound_policy_cmd(state.embedded_kernel()?, policy)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_probe_capabilities(
    state: State<'_, AppState>,
) -> Result<NodeCapabilityManifest, String> {
    Ok(state.embedded_kernel()?.mesh_runtime.refresh_local_capabilities().await)
}

#[tauri::command]
pub fn list_shared_bots(state: State<'_, AppState>) -> Result<Vec<SharedBotRecord>, String> {
    state
        .embedded_kernel()?
        .store
        .list_shared_bots()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn upsert_shared_bot(
    state: State<'_, AppState>,
    req: UpsertSharedBotRequest,
) -> Result<SharedBotRecord, String> {
    dispatch_mcp_bots::upsert_shared_bot_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_shared_bot(
    state: State<'_, AppState>,
    bot_id: String,
) -> Result<(), String> {
    dispatch_mcp_bots::delete_shared_bot_cmd(state.embedded_kernel()?, &bot_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_list_tunnels(
    state: State<'_, AppState>,
) -> Result<Vec<ActiveTunnelRecord>, String> {
    Ok(state.embedded_kernel()?.mesh_runtime.list_tunnels().await)
}

#[tauri::command]
pub async fn mesh_open_tunnel(
    state: State<'_, AppState>,
    req: OpenTunnelRequest,
) -> Result<ActiveTunnelRecord, String> {
    state
        .embedded_kernel()?
        .mesh_runtime
        .open_tunnel(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_close_tunnel(
    state: State<'_, AppState>,
    tunnel_id: String,
) -> Result<bool, String> {
    Ok(state.embedded_kernel()?.mesh_runtime.close_tunnel(&tunnel_id).await)
}

#[tauri::command]
pub async fn mesh_sync_now(
    state: State<'_, AppState>,
    req: Option<MeshSyncNowRequest>,
) -> Result<MeshSyncStatusSnapshot, String> {
    state
        .embedded_kernel()?
        .mesh_runtime
        .sync_now(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_take_over_thread(
    state: State<'_, AppState>,
    req: MeshTakeOverThreadRequest,
) -> Result<MeshTakeOverResult, String> {
    state
        .embedded_kernel()?
        .mesh_runtime
        .take_over_thread(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_disk_budget_status(
    state: State<'_, AppState>,
) -> Result<DiskBudgetStatusSnapshot, String> {
    state
        .embedded_kernel()?
        .mesh_runtime
        .disk_budget_status()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_run_disk_gc(state: State<'_, AppState>) -> Result<DiskGcResult, String> {
    dispatch_mesh_account::mesh_run_disk_gc_cmd(state.embedded_kernel()?)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn run_shared_bot(
    state: State<'_, AppState>,
    bot_id: String,
    prompt: Option<String>,
) -> Result<SharedBotRunResult, String> {
    state
        .embedded_kernel()?
        .mesh_runtime
        .run_shared_bot(&bot_id, prompt)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_desktop_status(
    state: State<'_, AppState>,
) -> Result<DesktopMediaStatusSnapshot, String> {
    Ok(state.embedded_kernel()?.mesh_runtime.desktop_media().status().await)
}

#[tauri::command]
pub async fn mesh_request_desktop_consent(
    state: State<'_, AppState>,
    req: RequestDesktopConsentRequest,
) -> Result<DesktopConsentRequestRecord, String> {
    dispatch_mesh_account::mesh_request_desktop_consent_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_respond_desktop_consent(
    state: State<'_, AppState>,
    req: RespondDesktopConsentRequest,
) -> Result<DesktopMediaStatusSnapshot, String> {
    dispatch_mesh_account::mesh_respond_desktop_consent_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_downgrade_desktop_consent(
    state: State<'_, AppState>,
    grant_id: Option<String>,
) -> Result<DesktopMediaStatusSnapshot, String> {
    dispatch_mesh_account::mesh_downgrade_desktop_consent_cmd(state.embedded_kernel()?, grant_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_start_desktop_stream(
    state: State<'_, AppState>,
    req: StartDesktopStreamRequest,
) -> Result<DesktopViewportSessionRecord, String> {
    dispatch_mesh_account::mesh_start_desktop_stream_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_stop_desktop_session(
    state: State<'_, AppState>,
) -> Result<DesktopMediaStatusSnapshot, String> {
    Ok(state.embedded_kernel()?.mesh_runtime.desktop_media().stop_session().await)
}

#[tauri::command]
pub async fn mesh_send_desktop_input(
    state: State<'_, AppState>,
    req: SendDesktopInputRequest,
) -> Result<SendDesktopInputResult, String> {
    dispatch_mesh_account::mesh_send_desktop_input_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_request_desktop_keyframe(state: State<'_, AppState>) -> Result<bool, String> {
    state
        .embedded_kernel()?
        .mesh_runtime
        .desktop_media()
        .request_keyframe()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_emergency_kill_desktop(
    state: State<'_, AppState>,
    reason: Option<String>,
) -> Result<EmergencyKillDesktopResult, String> {
    Ok(dispatch_mesh_account::mesh_emergency_kill_desktop_cmd(state.embedded_kernel()?, reason).await)
}

#[tauri::command]
pub async fn mesh_report_physical_input(state: State<'_, AppState>) -> Result<u64, String> {
    Ok(state
        .embedded_kernel()?
        .mesh_runtime
        .desktop_media()
        .report_physical_input()
        .await)
}

#[tauri::command]
pub async fn mesh_configure_node_transport(
    state: State<'_, AppState>,
    req: MeshConfigureNodeTransportRequest,
) -> Result<MeshStatusSnapshot, String> {
    dispatch_mesh_account::mesh_configure_node_transport_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_probe_node_transport(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<MeshProbeNodeTransportResult, String> {
    dispatch_mesh_account::mesh_probe_node_transport_cmd(state.embedded_kernel()?, &node_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_enroll_server_via_ssh(
    state: State<'_, AppState>,
    req: MeshEnrollServerViaSshRequest,
) -> Result<MeshEnrollServerViaSshResult, String> {
    dispatch_mesh_account::mesh_enroll_server_via_ssh_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_prebind_server_ssh(
    state: State<'_, AppState>,
    req: MeshPrebindServerSshRequest,
) -> Result<bool, String> {
    dispatch_mesh_account::mesh_prebind_server_ssh_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

use crate::control_plane::dispatch_mesh_account;
use crate::state::AppState;
use crate::types::{
    DeviceScope, P2pStatusInfo, PairedDevice, PairingTicketInfo, RemoteHostRecord, RemoteHostStatus,
};
use serde_json::Value;
use tauri::State;

#[tauri::command]
pub async fn p2p_status(state: State<'_, AppState>) -> Result<P2pStatusInfo, String> {
    Ok(dispatch_mesh_account::p2p_status_cmd(state.embedded_kernel()?).await)
}

#[tauri::command]
pub async fn p2p_start_sharing(
    state: State<'_, AppState>,
    host_name: Option<String>,
    relay_url: Option<String>,
) -> Result<P2pStatusInfo, String> {
    dispatch_mesh_account::p2p_start_sharing_cmd(state.embedded_kernel()?, host_name, relay_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn p2p_stop_sharing(state: State<'_, AppState>) -> Result<P2pStatusInfo, String> {
    Ok(dispatch_mesh_account::p2p_stop_sharing_cmd(state.embedded_kernel()?).await)
}

#[tauri::command]
pub async fn p2p_create_pairing_ticket(
    state: State<'_, AppState>,
    ttl_secs: Option<u64>,
    scopes: Option<Vec<DeviceScope>>,
) -> Result<PairingTicketInfo, String> {
    dispatch_mesh_account::p2p_create_pairing_ticket_cmd(state.embedded_kernel()?, ttl_secs, scopes)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn p2p_list_paired_devices(state: State<'_, AppState>) -> Result<Vec<PairedDevice>, String> {
    state.embedded_kernel()?.store.list_paired_devices().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn p2p_revoke_device(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<bool, String> {
    dispatch_mesh_account::p2p_revoke_device_cmd(state.embedded_kernel()?, &endpoint_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn p2p_list_remote_hosts(state: State<'_, AppState>) -> Result<Vec<RemoteHostRecord>, String> {
    state.embedded_kernel()?.store.list_remote_hosts().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_list_hosts(state: State<'_, AppState>) -> Result<Vec<RemoteHostStatus>, String> {
    state
        .embedded_kernel()?
        .remote_manager
        .list_host_statuses()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_pair_host(
    state: State<'_, AppState>,
    uri: String,
    device_name: Option<String>,
) -> Result<RemoteHostStatus, String> {
    state
        .embedded_kernel()?
        .remote_manager
        .pair_host(&uri, device_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_connect_host(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<RemoteHostStatus, String> {
    state
        .embedded_kernel()?
        .remote_manager
        .connect_host(&endpoint_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_disconnect_host(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<(), String> {
    state.embedded_kernel()?.remote_manager.disconnect_host(&endpoint_id);
    Ok(())
}

#[tauri::command]
pub fn remote_remove_host(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<bool, String> {
    state
        .embedded_kernel()?
        .remote_manager
        .remove_host(&endpoint_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_rpc_call(
    state: State<'_, AppState>,
    endpoint_id: String,
    method: String,
    params: Option<Value>,
) -> Result<Value, String> {
    state
        .embedded_kernel()?
        .remote_manager
        .call_rpc(&endpoint_id, &method, params.unwrap_or(Value::Null))
        .await
        .map_err(|e| e.to_string())
}

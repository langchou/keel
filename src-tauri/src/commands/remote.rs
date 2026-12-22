use crate::remote::{KeelP2pServer, P2pRelayConfig, P2pServerConfig};
use crate::state::AppState;
use crate::types::{
    DeviceScope, P2pStatusInfo, PairedDevice, PairingTicketInfo, RemoteHostRecord, RemoteHostStatus,
};
use serde_json::Value;
use tauri::State;

#[tauri::command]
pub async fn p2p_status(state: State<'_, AppState>) -> Result<P2pStatusInfo, String> {
    let guard = state.p2p_server.read().await;
    if let Some(server) = guard.as_ref() {
        return Ok(server.status());
    }
    let cfg = P2pServerConfig::default();
    let paired_device_count = state
        .store
        .list_paired_devices()
        .map(|list| list.into_iter().filter(|d| d.revoked_at.is_none()).count())
        .unwrap_or(0);
    Ok(P2pStatusInfo {
        running: false,
        endpoint_id: None,
        host_name: cfg.host_name,
        relay_url: None,
        direct_addrs: Vec::new(),
        active_connections: 0,
        paired_device_count,
        latest_seq: state.event_bus.latest_seq(),
    })
}

#[tauri::command]
pub async fn p2p_start_sharing(
    state: State<'_, AppState>,
    host_name: Option<String>,
    relay_url: Option<String>,
) -> Result<P2pStatusInfo, String> {
    let mut guard = state.p2p_server.write().await;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.status());
    }
    let mut cfg = P2pServerConfig::default();
    if let Some(name) = host_name.filter(|s| !s.trim().is_empty()) {
        cfg.host_name = name.trim().to_string();
    }
    if let Some(url) = relay_url.filter(|s| !s.trim().is_empty()) {
        cfg.relay = P2pRelayConfig::Custom(url.trim().to_string());
    }
    let server = KeelP2pServer::start(state.kernel.clone(), cfg)
        .await
        .map_err(|e| e.to_string())?;
    let info = server.status();
    *guard = Some(server);
    Ok(info)
}

#[tauri::command]
pub async fn p2p_stop_sharing(state: State<'_, AppState>) -> Result<P2pStatusInfo, String> {
    let prev = {
        let mut guard = state.p2p_server.write().await;
        guard.take()
    };
    if let Some(server) = prev {
        server.stop().await;
    }
    p2p_status(state).await
}

#[tauri::command]
pub async fn p2p_create_pairing_ticket(
    state: State<'_, AppState>,
    ttl_secs: Option<u64>,
    scopes: Option<Vec<DeviceScope>>,
) -> Result<PairingTicketInfo, String> {
    let guard = state.p2p_server.read().await;
    let server = guard
        .as_ref()
        .ok_or_else(|| "请先开启本机多端共享服务，再生成配对码。".to_string())?;
    server
        .create_pairing_ticket(ttl_secs.unwrap_or(600), scopes)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn p2p_list_paired_devices(state: State<'_, AppState>) -> Result<Vec<PairedDevice>, String> {
    state.store.list_paired_devices().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn p2p_revoke_device(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<bool, String> {
    let guard = state.p2p_server.read().await;
    if let Some(server) = guard.as_ref() {
        return server.revoke_device(&endpoint_id).map_err(|e| e.to_string());
    }
    state
        .store
        .revoke_paired_device(&endpoint_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn p2p_list_remote_hosts(state: State<'_, AppState>) -> Result<Vec<RemoteHostRecord>, String> {
    state.store.list_remote_hosts().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_list_hosts(state: State<'_, AppState>) -> Result<Vec<RemoteHostStatus>, String> {
    state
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
    state.remote_manager.disconnect_host(&endpoint_id);
    Ok(())
}

#[tauri::command]
pub fn remote_remove_host(
    state: State<'_, AppState>,
    endpoint_id: String,
) -> Result<bool, String> {
    state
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
        .remote_manager
        .call_rpc(&endpoint_id, &method, params.unwrap_or(Value::Null))
        .await
        .map_err(|e| e.to_string())
}

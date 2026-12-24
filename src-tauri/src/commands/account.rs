use crate::account::{
    AccountOAuthStartResult, AccountServerProviders, AccountStateSnapshot,
};
use crate::state::AppState;
use tauri::State;

#[tauri::command]
pub fn account_get_state(state: State<'_, AppState>) -> Result<AccountStateSnapshot, String> {
    Ok(state.embedded_kernel()?.account.get_state())
}

#[tauri::command]
pub async fn account_set_server_url(
    state: State<'_, AppState>,
    server_url: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .set_server_url(server_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_probe_server(
    state: State<'_, AppState>,
    server_url: Option<String>,
) -> Result<AccountServerProviders, String> {
    state
        .embedded_kernel()?
        .account
        .probe_server(server_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_start_google_login(
    state: State<'_, AppState>,
    server_url: Option<String>,
) -> Result<AccountOAuthStartResult, String> {
    state
        .embedded_kernel()?
        .account
        .start_google_login(server_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn account_cancel_google_login(
    state: State<'_, AppState>,
) -> Result<AccountStateSnapshot, String> {
    Ok(state.embedded_kernel()?.account.cancel_google_login())
}

#[tauri::command]
pub async fn account_login_email(
    state: State<'_, AppState>,
    email: String,
    password: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .login_email(email, password)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_register_email(
    state: State<'_, AppState>,
    email: String,
    password: String,
    display_name: Option<String>,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .register_email(email, password, display_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_dev_login(
    state: State<'_, AppState>,
    email: Option<String>,
    display_name: Option<String>,
    simulate_google: Option<bool>,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .dev_login(email, display_name, simulate_google)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_logout(state: State<'_, AppState>) -> Result<AccountStateSnapshot, String> {
    state.embedded_kernel()?.account.logout().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_refresh(state: State<'_, AppState>) -> Result<AccountStateSnapshot, String> {
    state.embedded_kernel()?.account.refresh().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_update_profile(
    state: State<'_, AppState>,
    display_name: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .update_profile(display_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_revoke_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .revoke_session(session_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_unlink_provider(
    state: State<'_, AppState>,
    provider: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .unlink_provider(provider)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_sync_mesh_devices(
    state: State<'_, AppState>,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .sync_mesh_devices()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_remove_mesh_device(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .remove_mesh_device(node_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_backup_mesh_vault(
    state: State<'_, AppState>,
    passphrase: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .backup_mesh_vault(passphrase)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_restore_mesh_vault(
    state: State<'_, AppState>,
    passphrase: String,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .restore_mesh_vault(passphrase)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn account_delete_mesh_vault(
    state: State<'_, AppState>,
) -> Result<AccountStateSnapshot, String> {
    state
        .embedded_kernel()?
        .account
        .delete_mesh_vault()
        .await
        .map_err(|e| e.to_string())
}

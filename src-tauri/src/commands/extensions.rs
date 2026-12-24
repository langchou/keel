use crate::control_plane::dispatch_extensions;
use crate::extensions::manifest::{
    ExtApproveOriginRequest, ExtBundlePayload, ExtHostCallRequest, ExtHostCallResponse,
    ExtReadBundleRequest, ExtReloadResult, ExtRemoveRequest, ExtRemoveResult, ExtToggleRequest,
    ExtensionDescriptor, ExtensionGrantRecord,
};
use crate::state::AppState;
use tauri::State;

/// 1. List all built-in, directory, local_link, and archive extensions with grant & origin state.
#[tauri::command]
pub async fn ext_list(state: State<'_, AppState>) -> Result<Vec<ExtensionDescriptor>, String> {
    dispatch_extensions::ext_list_cmd(state.embedded_kernel()?)
        .await
        .map_err(|e| e.to_string())
}

/// 2. Enable or disable an extension (requires `approve_capabilities = true` on initial grant or reconsent).
#[tauri::command]
pub async fn ext_toggle(
    state: State<'_, AppState>,
    req: ExtToggleRequest,
) -> Result<ExtensionDescriptor, String> {
    dispatch_extensions::ext_toggle_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

/// 3. Zero-copy register a local developer directory (`source_kind = local_link`).
#[tauri::command]
pub async fn ext_link_dev_dir(
    state: State<'_, AppState>,
    path: String,
) -> Result<ExtensionDescriptor, String> {
    dispatch_extensions::ext_link_dev_dir_cmd(state.embedded_kernel()?, path)
        .await
        .map_err(|e| e.to_string())
}

/// 4. Safely validate and atomically extract a `.keel-ext` / `.zip` offline extension archive.
#[tauri::command]
pub async fn ext_install_archive(
    state: State<'_, AppState>,
    archive_path: String,
) -> Result<ExtensionDescriptor, String> {
    dispatch_extensions::ext_install_archive_cmd(state.embedded_kernel()?, archive_path)
        .await
        .map_err(|e| e.to_string())
}

/// 5. Hot-reload an external extension.
#[tauri::command]
pub async fn ext_reload(
    state: State<'_, AppState>,
    ext_id: String,
) -> Result<ExtReloadResult, String> {
    dispatch_extensions::ext_reload_cmd(state.embedded_kernel()?, ext_id)
        .await
        .map_err(|e| e.to_string())
}

/// 6. Remove an external extension.
#[tauri::command]
pub async fn ext_remove(
    state: State<'_, AppState>,
    req: ExtRemoveRequest,
) -> Result<ExtRemoveResult, String> {
    dispatch_extensions::ext_remove_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

/// 7. Approve or revoke an HTTP(S) Origin for an extension.
#[tauri::command]
pub async fn ext_approve_origin(
    state: State<'_, AppState>,
    req: ExtApproveOriginRequest,
) -> Result<ExtensionGrantRecord, String> {
    dispatch_extensions::ext_approve_origin_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

/// 8. Read an enabled & granted extension's sandboxed Worker JS or self-contained Panel HTML bundle.
#[tauri::command]
pub async fn ext_read_bundle(
    state: State<'_, AppState>,
    req: ExtReadBundleRequest,
) -> Result<ExtBundlePayload, String> {
    dispatch_extensions::ext_read_bundle_cmd(state.embedded_kernel()?, req)
        .await
        .map_err(|e| e.to_string())
}

/// 9. Unified controlled host capability gateway for sandboxed Extension Workers and Panels.
#[tauri::command]
pub async fn ext_host_call(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    req: ExtHostCallRequest,
) -> Result<ExtHostCallResponse, String> {
    let _ = app;
    Ok(dispatch_extensions::ext_host_call_cmd(state.embedded_kernel()?, req).await)
}

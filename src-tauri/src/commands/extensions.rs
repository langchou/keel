use crate::extensions::host_rpc::dispatch_host_call;
use crate::extensions::manifest::{
    ExtApproveOriginRequest, ExtBundlePayload, ExtHostCallRequest, ExtHostCallResponse,
    ExtReadBundleRequest, ExtReloadResult, ExtRemoveRequest, ExtRemoveResult, ExtToggleRequest,
    ExtensionDescriptor, ExtensionGrantRecord,
};
use crate::state::AppState;
use crate::traits::EventSink;
use serde_json::json;
use tauri::State;

/// 1. List all built-in, directory, local_link, and archive extensions with grant & origin state.
#[tauri::command]
pub async fn ext_list(state: State<'_, AppState>) -> Result<Vec<ExtensionDescriptor>, String> {
    let extensions = state.extensions.clone();
    tokio::task::spawn_blocking(move || extensions.list_descriptors())
        .await
        .map_err(|e| format!("ERR_INTERNAL: 列表任务异常: {e}"))?
        .map_err(|e| e.to_ipc_string())
}

/// 2. Enable or disable an extension (requires `approve_capabilities = true` on initial grant or reconsent).
#[tauri::command]
pub async fn ext_toggle(
    state: State<'_, AppState>,
    req: ExtToggleRequest,
) -> Result<ExtensionDescriptor, String> {
    let extensions = state.extensions.clone();
    let desc = tokio::task::spawn_blocking(move || extensions.toggle_extension(req))
        .await
        .map_err(|e| format!("ERR_INTERNAL: 切换扩展任务异常: {e}"))?
        .map_err(|e| e.to_ipc_string())?;

    state.events.emit_json(
        "ext:registry_updated",
        json!({
            "extId": desc.id,
            "installed": desc.installed,
            "sourceKind": desc.source_kind,
        }),
    );
    Ok(desc)
}

/// 3. Zero-copy register a local developer directory (`source_kind = local_link`).
#[tauri::command]
pub async fn ext_link_dev_dir(
    state: State<'_, AppState>,
    path: String,
) -> Result<ExtensionDescriptor, String> {
    let extensions = state.extensions.clone();
    let desc = tokio::task::spawn_blocking(move || extensions.link_dev_dir(&path))
        .await
        .map_err(|e| format!("ERR_INTERNAL: 链接开发目录任务异常: {e}"))?
        .map_err(|e| e.to_ipc_string())?;

    state.events.emit_json(
        "ext:registry_updated",
        json!({
            "extId": desc.id,
            "installed": desc.installed,
            "sourceKind": desc.source_kind,
        }),
    );
    Ok(desc)
}

/// 4. Safely validate and atomically extract a `.keel-ext` / `.zip` offline extension archive.
#[tauri::command]
pub async fn ext_install_archive(
    state: State<'_, AppState>,
    archive_path: String,
) -> Result<ExtensionDescriptor, String> {
    let extensions = state.extensions.clone();
    let (desc, upgrade_info) =
        tokio::task::spawn_blocking(move || extensions.install_archive_with_info(&archive_path))
            .await
            .map_err(|e| format!("ERR_INTERNAL: 安装离线扩展包任务异常: {e}"))?
            .map_err(|e| e.to_ipc_string())?;

    state.events.emit_json(
        "ext:registry_updated",
        json!({
            "extId": desc.id,
            "installed": desc.installed,
            "sourceKind": desc.source_kind,
        }),
    );
    // When upgrading an already-enabled extension in place, notify the frontend host runtime
    // to hot-restart its Worker/iframe or enforce capability reconsent (P1-6).
    if let Some(info) = upgrade_info {
        if info.was_installed {
            state.events.emit_json(
                "ext:reloaded",
                json!({
                    "extId": desc.id,
                    "version": desc.version,
                    "bundleSha256": desc.bundle_sha256,
                    "reconsentRequired": info.reconsent_required,
                    "previousCapabilities": info.previous_capabilities,
                    "currentCapabilities": desc.manifest.as_ref().map(|m| &m.capabilities),
                }),
            );
        }
    }
    Ok(desc)
}

/// 5. Hot-reload an external extension (re-reads manifest & bundle digest; downgrades to
/// `grant_pending` automatically when capabilities change).
#[tauri::command]
pub async fn ext_reload(
    state: State<'_, AppState>,
    ext_id: String,
) -> Result<ExtReloadResult, String> {
    let extensions = state.extensions.clone();
    let res = tokio::task::spawn_blocking(move || extensions.reload_extension(&ext_id))
        .await
        .map_err(|e| format!("ERR_INTERNAL: 重载扩展任务异常: {e}"))?
        .map_err(|e| e.to_ipc_string())?;

    state.events.emit_json(
        "ext:reloaded",
        json!({
            "extId": res.descriptor.id,
            "version": res.descriptor.version,
            "bundleSha256": res.descriptor.bundle_sha256,
            "reconsentRequired": res.reconsent_required,
            "previousCapabilities": res.previous_capabilities,
            "currentCapabilities": res
                .descriptor
                .manifest
                .as_ref()
                .map(|m| &m.capabilities),
        }),
    );
    Ok(res)
}

/// 6. Remove an external extension (`local_link` unbinds without deleting external source files;
/// `directory`/`archive` safely cleans managed files and optionally purges data & keyring secrets).
#[tauri::command]
pub async fn ext_remove(
    state: State<'_, AppState>,
    req: ExtRemoveRequest,
) -> Result<ExtRemoveResult, String> {
    let extensions = state.extensions.clone();
    let res = tokio::task::spawn_blocking(move || extensions.remove_extension(req))
        .await
        .map_err(|e| format!("ERR_INTERNAL: 移除扩展任务异常: {e}"))?
        .map_err(|e| e.to_ipc_string())?;

    state.events.emit_json(
        "ext:removed",
        json!({
            "extId": res.ext_id,
            "removedSourceKind": res.removed_source_kind,
            "hasFallback": res.fallback_descriptor.is_some(),
        }),
    );
    Ok(res)
}

/// 7. Approve or revoke an HTTP(S) Origin for an extension (includes non-blocking SSRF preflight).
#[tauri::command]
pub async fn ext_approve_origin(
    state: State<'_, AppState>,
    req: ExtApproveOriginRequest,
) -> Result<ExtensionGrantRecord, String> {
    let record = state
        .extensions
        .approve_origin(req)
        .await
        .map_err(|e| e.to_ipc_string())?;

    state.events.emit_json(
        "ext:grants_updated",
        json!({
            "extId": record.ext_id,
            "approvedOrigins": record.approved_origins,
        }),
    );
    Ok(record)
}

/// 8. Read an enabled & granted extension's sandboxed Worker JS or self-contained Panel HTML bundle.
#[tauri::command]
pub async fn ext_read_bundle(
    state: State<'_, AppState>,
    req: ExtReadBundleRequest,
) -> Result<ExtBundlePayload, String> {
    let extensions = state.extensions.clone();
    tokio::task::spawn_blocking(move || extensions.read_bundle(req))
        .await
        .map_err(|e| format!("ERR_INTERNAL: 读取扩展产物任务异常: {e}"))?
        .map_err(|e| e.to_ipc_string())
}

/// 9. Unified controlled host capability gateway for sandboxed Extension Workers and Panels.
#[tauri::command]
pub async fn ext_host_call(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    req: ExtHostCallRequest,
) -> Result<ExtHostCallResponse, String> {
    let _ = app;
    Ok(dispatch_host_call(
        &state.extensions,
        &state.queue,
        state.events.as_ref(),
        req,
    )
    .await)
}

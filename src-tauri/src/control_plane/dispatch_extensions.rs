use crate::control_plane::dispatcher::{parse_arg, req_str};
use crate::extensions::host_rpc::dispatch_host_call;
use crate::extensions::manifest::{
    ExtApproveOriginRequest, ExtBundlePayload, ExtHostCallRequest, ExtHostCallResponse,
    ExtReadBundleRequest, ExtReloadResult, ExtRemoveRequest, ExtRemoveResult, ExtToggleRequest,
    ExtensionDescriptor, ExtensionGrantRecord,
};
use crate::remote::rpc::KernelServices;
use crate::traits::EventSink;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) async fn ext_list_cmd(kernel: &Arc<KernelServices>) -> Result<Vec<ExtensionDescriptor>> {
    let extensions = kernel.extensions.clone();
    tokio::task::spawn_blocking(move || extensions.list_descriptors())
        .await
        .map_err(|e| anyhow!("ERR_INTERNAL: 列表任务异常: {e}"))?
        .map_err(|e| anyhow!(e.to_ipc_string()))
}

pub(crate) async fn ext_toggle_cmd(
    kernel: &Arc<KernelServices>,
    req: ExtToggleRequest,
) -> Result<ExtensionDescriptor> {
    let extensions = kernel.extensions.clone();
    let desc = tokio::task::spawn_blocking(move || extensions.toggle_extension(req))
        .await
        .map_err(|e| anyhow!("ERR_INTERNAL: 切换扩展任务异常: {e}"))?
        .map_err(|e| anyhow!(e.to_ipc_string()))?;

    kernel.event_bus.emit_json(
        "ext:registry_updated",
        json!({
            "extId": desc.id,
            "installed": desc.installed,
            "sourceKind": desc.source_kind,
        }),
    );
    Ok(desc)
}

pub(crate) async fn ext_link_dev_dir_cmd(
    kernel: &Arc<KernelServices>,
    path: String,
) -> Result<ExtensionDescriptor> {
    let extensions = kernel.extensions.clone();
    let desc = tokio::task::spawn_blocking(move || extensions.link_dev_dir(&path))
        .await
        .map_err(|e| anyhow!("ERR_INTERNAL: 链接开发目录任务异常: {e}"))?
        .map_err(|e| anyhow!(e.to_ipc_string()))?;

    kernel.event_bus.emit_json(
        "ext:registry_updated",
        json!({
            "extId": desc.id,
            "installed": desc.installed,
            "sourceKind": desc.source_kind,
        }),
    );
    Ok(desc)
}

pub(crate) async fn ext_install_archive_cmd(
    kernel: &Arc<KernelServices>,
    archive_path: String,
) -> Result<ExtensionDescriptor> {
    let extensions = kernel.extensions.clone();
    let (desc, upgrade_info) =
        tokio::task::spawn_blocking(move || extensions.install_archive_with_info(&archive_path))
            .await
            .map_err(|e| anyhow!("ERR_INTERNAL: 安装离线扩展包任务异常: {e}"))?
            .map_err(|e| anyhow!(e.to_ipc_string()))?;

    kernel.event_bus.emit_json(
        "ext:registry_updated",
        json!({
            "extId": desc.id,
            "installed": desc.installed,
            "sourceKind": desc.source_kind,
        }),
    );
    if let Some(info) = upgrade_info {
        if info.was_installed {
            kernel.event_bus.emit_json(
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

pub(crate) async fn ext_reload_cmd(
    kernel: &Arc<KernelServices>,
    ext_id: String,
) -> Result<ExtReloadResult> {
    let extensions = kernel.extensions.clone();
    let res = tokio::task::spawn_blocking(move || extensions.reload_extension(&ext_id))
        .await
        .map_err(|e| anyhow!("ERR_INTERNAL: 重载扩展任务异常: {e}"))?
        .map_err(|e| anyhow!(e.to_ipc_string()))?;

    kernel.event_bus.emit_json(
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

pub(crate) async fn ext_remove_cmd(
    kernel: &Arc<KernelServices>,
    req: ExtRemoveRequest,
) -> Result<ExtRemoveResult> {
    let extensions = kernel.extensions.clone();
    let res = tokio::task::spawn_blocking(move || extensions.remove_extension(req))
        .await
        .map_err(|e| anyhow!("ERR_INTERNAL: 移除扩展任务异常: {e}"))?
        .map_err(|e| anyhow!(e.to_ipc_string()))?;

    kernel.event_bus.emit_json(
        "ext:removed",
        json!({
            "extId": res.ext_id,
            "removedSourceKind": res.removed_source_kind,
            "hasFallback": res.fallback_descriptor.is_some(),
        }),
    );
    Ok(res)
}

pub(crate) async fn ext_approve_origin_cmd(
    kernel: &Arc<KernelServices>,
    req: ExtApproveOriginRequest,
) -> Result<ExtensionGrantRecord> {
    let record = kernel
        .extensions
        .approve_origin(req)
        .await
        .map_err(|e| anyhow!(e.to_ipc_string()))?;

    kernel.event_bus.emit_json(
        "ext:grants_updated",
        json!({
            "extId": record.ext_id,
            "approvedOrigins": record.approved_origins,
        }),
    );
    Ok(record)
}

pub(crate) async fn ext_read_bundle_cmd(
    kernel: &Arc<KernelServices>,
    req: ExtReadBundleRequest,
) -> Result<ExtBundlePayload> {
    let extensions = kernel.extensions.clone();
    tokio::task::spawn_blocking(move || extensions.read_bundle(req))
        .await
        .map_err(|e| anyhow!("ERR_INTERNAL: 读取扩展产物任务异常: {e}"))?
        .map_err(|e| anyhow!(e.to_ipc_string()))
}

pub(crate) async fn ext_host_call_cmd(
    kernel: &Arc<KernelServices>,
    req: ExtHostCallRequest,
) -> ExtHostCallResponse {
    dispatch_host_call(&kernel.extensions, &kernel.queue, kernel.event_bus.as_ref(), req).await
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "ext_list" => ext_list_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "ext_toggle" => match parse_arg::<ExtToggleRequest>(params, &["req"]) {
            Ok(req) => ext_toggle_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_link_dev_dir" => match req_str(params, &["path"]) {
            Ok(path) => ext_link_dev_dir_cmd(kernel, path)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_install_archive" => match req_str(params, &["archivePath", "archive_path"]) {
            Ok(archive_path) => ext_install_archive_cmd(kernel, archive_path)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_reload" => match req_str(params, &["extId", "ext_id"]) {
            Ok(ext_id) => ext_reload_cmd(kernel, ext_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_remove" => match parse_arg::<ExtRemoveRequest>(params, &["req"]) {
            Ok(req) => ext_remove_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_approve_origin" => match parse_arg::<ExtApproveOriginRequest>(params, &["req"]) {
            Ok(req) => ext_approve_origin_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_read_bundle" => match parse_arg::<ExtReadBundleRequest>(params, &["req"]) {
            Ok(req) => ext_read_bundle_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "ext_host_call" => match parse_arg::<ExtHostCallRequest>(params, &["req"]) {
            Ok(req) => serde_json::to_value(ext_host_call_cmd(kernel, req).await)
                .map_err(Into::into),
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

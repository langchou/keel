use crate::control_plane::dispatcher::{
    opt_bool, opt_str, opt_u64, parse_arg, parse_opt_arg, parse_opt_req, req_str,
};
use crate::remote::rpc::KernelServices;
use crate::remote::{KeelP2pServer, P2pRelayConfig, P2pServerConfig};
use crate::store::mesh_store::{enforce_role_scope_ceiling, normalize_node_role};
use crate::types::{
    DesktopConsentRequestRecord, DesktopMediaStatusSnapshot, DesktopViewportSessionRecord,
    DeviceScope, DiskGcResult, EmergencyKillDesktopResult, LocalInboundPolicy,
    MeshConfigureNodeTransportRequest, MeshCreateEnrollTicketRequest, MeshEnrollDeviceRequest,
    MeshEnrollServerViaSshRequest, MeshEnrollServerViaSshResult, MeshEnrollTicketResult,
    MeshInitResult, MeshNodeRecord, MeshPrebindServerSshRequest, MeshProbeNodeTransportResult,
    MeshRevokeNodeRequest, MeshStatusSnapshot, MeshSyncNowRequest, MeshSyncStatusSnapshot,
    MeshTakeOverResult, MeshTakeOverThreadRequest, OpenTunnelRequest, P2pStatusInfo,
    PairingTicketInfo, RequestDesktopConsentRequest, RespondDesktopConsentRequest,
    SendDesktopInputRequest, SendDesktopInputResult, StartDesktopStreamRequest,
};
use anyhow::{anyhow, Result};
use keel_mesh::SensitiveLocalAction;
use serde_json::Value;
use std::sync::Arc;

async fn active_relay_url(kernel: &Arc<KernelServices>) -> Option<String> {
    let guard = kernel.p2p_server.read().await;
    guard.as_ref().and_then(|srv| srv.status().relay_url)
}

pub(crate) async fn p2p_status_cmd(kernel: &Arc<KernelServices>) -> P2pStatusInfo {
    {
        let guard = kernel.p2p_server.read().await;
        if let Some(server) = guard.as_ref() {
            return server.status();
        }
    }
    let store = kernel.store.clone();
    let (host_name, paired_device_count) = tokio::task::spawn_blocking(move || {
        let cfg = P2pServerConfig::default();
        let count = store
            .list_paired_devices()
            .map(|list| list.into_iter().filter(|d| d.revoked_at.is_none()).count())
            .unwrap_or(0);
        (cfg.host_name, count)
    })
    .await
    .unwrap_or_else(|_| ("Keel Host".to_string(), 0));
    P2pStatusInfo {
        running: false,
        endpoint_id: None,
        host_name,
        relay_url: None,
        direct_addrs: Vec::new(),
        active_connections: 0,
        paired_device_count,
        latest_seq: kernel.event_bus.latest_seq(),
    }
}

pub(crate) fn p2p_start_sharing_cmd<'a>(
    kernel: &'a Arc<KernelServices>,
    host_name: Option<String>,
    relay_url: Option<String>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<P2pStatusInfo>> + Send + 'a>> {
    Box::pin(async move {
        {
            let guard = kernel.p2p_server.read().await;
            if let Some(existing) = guard.as_ref() {
                return Ok(existing.status());
            }
        }
        let mut cfg = tokio::task::spawn_blocking(P2pServerConfig::default)
            .await
            .map_err(|e| anyhow!("load P2P config failed: {e}"))?;
        if let Some(name) = host_name.filter(|s| !s.trim().is_empty()) {
            cfg.host_name = name.trim().to_string();
        }
        if let Some(url) = relay_url.filter(|s| !s.trim().is_empty()) {
            cfg.relay = P2pRelayConfig::Custom(url.trim().to_string());
        }
        let started = KeelP2pServer::start(kernel.clone(), cfg).await?;
        let mut duplicate_to_stop = None;
        let info = {
            let mut guard = kernel.p2p_server.write().await;
            if let Some(existing) = guard.as_ref() {
                duplicate_to_stop = Some(started);
                existing.status()
            } else {
                let status = started.status();
                *guard = Some(started);
                status
            }
        };
        if let Some(dup) = duplicate_to_stop {
            dup.stop().await;
        }
        Ok(info)
    })
}

pub(crate) async fn p2p_stop_sharing_cmd(kernel: &Arc<KernelServices>) -> P2pStatusInfo {
    let prev = {
        let mut guard = kernel.p2p_server.write().await;
        guard.take()
    };
    if let Some(server) = prev {
        server.stop().await;
    }
    p2p_status_cmd(kernel).await
}

pub(crate) async fn p2p_create_pairing_ticket_cmd(
    kernel: &Arc<KernelServices>,
    ttl_secs: Option<u64>,
    scopes: Option<Vec<DeviceScope>>,
) -> Result<PairingTicketInfo> {
    let guard = kernel.p2p_server.read().await;
    let server = guard
        .as_ref()
        .ok_or_else(|| anyhow!("请先开启本机多端共享服务，再生成配对码。"))?;
    server.create_pairing_ticket(ttl_secs.unwrap_or(600), scopes)
}

pub(crate) async fn p2p_revoke_device_cmd(
    kernel: &Arc<KernelServices>,
    endpoint_id: &str,
) -> Result<bool> {
    let guard = kernel.p2p_server.read().await;
    if let Some(server) = guard.as_ref() {
        return server.revoke_device(endpoint_id);
    }
    kernel.store.revoke_paired_device(endpoint_id)
}

pub(crate) async fn mesh_get_status_cmd(
    kernel: &Arc<KernelServices>,
) -> Result<MeshStatusSnapshot> {
    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(kernel).await;
    kernel.mesh_runtime.get_mesh_status_live(caps, relay_url).await
}

pub(crate) async fn mesh_init_identity_cmd(
    kernel: &Arc<KernelServices>,
    mesh_name: Option<String>,
) -> Result<MeshInitResult> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::UnlockMeshRootKey)
        .await?;
    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(kernel).await;
    let mut res = kernel.store.init_mesh_identity(mesh_name, caps, relay_url)?;
    kernel
        .mesh_runtime
        .enrich_status_snapshot(&mut res.status)
        .await;
    kernel
        .mesh_runtime
        .emit_mesh_status_updated("identity_initialized", None);
    Ok(res)
}

pub(crate) async fn mesh_create_enroll_ticket_cmd(
    kernel: &Arc<KernelServices>,
    req: Option<MeshCreateEnrollTicketRequest>,
) -> Result<MeshEnrollTicketResult> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::CreateEnrollTicket)
        .await?;
    let mut normalized = req.unwrap_or_default();
    let role = normalize_node_role(
        normalized
            .target_role
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("workstation"),
    )?;
    normalized.target_role = Some(role.to_string());
    if let Some(requested_scopes) = normalized.scopes.take() {
        normalized.scopes = Some(enforce_role_scope_ceiling(role, &requested_scopes));
    }
    if normalized
        .relay_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        normalized.relay_url = active_relay_url(kernel).await;
    }

    let ttl_secs = normalized.ttl_secs.unwrap_or(600).clamp(60, 600) as i64;
    match kernel
        .mesh_runtime
        .create_live_enroll_ticket(role, normalized.scopes.as_deref(), ttl_secs)
        .await
    {
        Ok(live_ticket) => Ok(live_ticket),
        Err(live_err) => {
            let err_text = live_err.to_string();
            if err_text.contains("NON_ADMIN_ENROLLER") {
                return Err(anyhow!(err_text.replace("NON_ADMIN_ENROLLER: ", "")));
            }
            tracing::warn!(
                role = role,
                "Live MeshNode ticket creation unavailable ({live_err}); falling back to local store ticket"
            );
            kernel.store.create_enroll_ticket(Some(normalized))
        }
    }
}

fn looks_like_six_digit_sas(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let digits_only: String = trimmed
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .collect();
    digits_only.len() == 6 && digits_only.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) async fn mesh_enroll_device_cmd(
    kernel: &Arc<KernelServices>,
    req: MeshEnrollDeviceRequest,
) -> Result<MeshStatusSnapshot> {
    let trimmed = req.ticket_uri.trim().to_string();
    if looks_like_six_digit_sas(&trimmed) {
        anyhow::bail!(
            "你输入的是 6 位「安全核对码」（仅用于肉眼核对设备身份），不是配对码。请在另一台电脑点击「复制配对码」，粘贴以 keel://enroll?v=2&t=... 开头的完整配对码。"
        );
    }
    if trimmed.starts_with("keel://pair?") {
        anyhow::bail!(
            "这是旧版远程同步配对链接（keel://pair?v=1...），请在另一台电脑的「Keel Connect → 添加设备 → 电脑 / 手机」点击「复制配对码」获取 keel://enroll?v=2&t=... 配对码。"
        );
    }

    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(kernel).await;
    if keel_mesh::EnrollTicketV2::from_uri(&trimmed).is_ok() {
        let mut clean_req = req;
        clean_req.ticket_uri = trimmed;
        return kernel
            .mesh_runtime
            .enroll_with_live_ticket(&clean_req, caps, relay_url)
            .await;
    }

    if let Ok(legacy_json_ticket) =
        crate::store::mesh_store::EnrollTicketV2Payload::from_uri(&trimmed)
    {
        let local_mesh_id = kernel
            .store
            .get_mesh_status(caps.clone(), relay_url.clone())
            .ok()
            .and_then(|s| s.mesh_id);
        if local_mesh_id.as_deref() != Some(legacy_json_ticket.mesh_id.as_str()) {
            anyhow::bail!(
                "该配对码来自旧版 Keel（或离线降级模式，不含实时 P2P 网络地址），无法跨电脑直连。请将另一台电脑的 Keel 更新到最新版本后，重新点击「添加设备」生成配对码。"
            );
        }
    }

    let mut status = kernel.store.enroll_device(req, caps, relay_url)?;
    kernel
        .mesh_runtime
        .enrich_status_snapshot(&mut status)
        .await;
    kernel
        .mesh_runtime
        .emit_mesh_status_updated("device_enrolled", None);
    Ok(status)
}

pub(crate) async fn mesh_list_nodes_cmd(
    kernel: &Arc<KernelServices>,
) -> Result<Vec<MeshNodeRecord>> {
    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    kernel.mesh_runtime.list_mesh_nodes_for_ipc(&caps).await
}

pub(crate) async fn mesh_revoke_node_cmd(
    kernel: &Arc<KernelServices>,
    req: MeshRevokeNodeRequest,
) -> Result<MeshStatusSnapshot> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::RevokeNode)
        .await?;
    let node_id = req.node_id.clone();
    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(kernel).await;
    let revoked_snapshot = kernel
        .store
        .revoke_mesh_node(req, caps.clone(), relay_url.clone())?;

    let mut revoked_ids: Vec<String> = revoked_snapshot
        .nodes
        .iter()
        .filter(|n| n.is_revoked)
        .map(|n| n.node_id.clone())
        .collect();
    if !revoked_ids.iter().any(|id| id == &node_id) {
        revoked_ids.push(node_id.clone());
    }

    {
        let guard = kernel.p2p_server.read().await;
        if let Some(server) = guard.as_ref() {
            for rid in &revoked_ids {
                let _ = server.revoke_device(rid);
            }
        }
    }

    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    for rid in &revoked_ids {
        kernel.mesh_runtime.stop_ssh_tunnel_for_node(rid).await;
        let _ = kernel.store.delete_node_transport(rid);
        let closed_tunnels = kernel.mesh_runtime.close_tunnels_for_node(rid).await;
        if closed_tunnels > 0 {
            tracing::info!(
                node_id = %rid,
                closed_tunnels,
                "closed active loopback tunnels for revoked mesh node"
            );
        }
        let _ = kernel
            .mesh_runtime
            .desktop_media()
            .revoke_for_node(rid, live_node.as_ref())
            .await;
    }

    let mut snapshot = kernel.store.get_mesh_status(caps, relay_url)?;
    kernel
        .mesh_runtime
        .enrich_status_snapshot(&mut snapshot)
        .await;
    kernel
        .mesh_runtime
        .emit_mesh_status_updated("node_revoked", Some(&node_id));
    Ok(snapshot)
}

pub(crate) async fn mesh_update_inbound_policy_cmd(
    kernel: &Arc<KernelServices>,
    policy: LocalInboundPolicy,
) -> Result<LocalInboundPolicy> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
        .await?;
    let updated = kernel.store.update_inbound_policy(policy)?;
    kernel.mesh_runtime.sync_inbound_policy_to_node(&updated).await;
    kernel.mesh_runtime.invalidate_capabilities_cache().await;
    kernel
        .mesh_runtime
        .emit_mesh_status_updated("inbound_policy_updated", None);
    Ok(updated)
}

pub(crate) async fn mesh_run_disk_gc_cmd(kernel: &Arc<KernelServices>) -> Result<DiskGcResult> {
    let res = kernel.mesh_runtime.run_disk_gc().await?;
    kernel.mesh_runtime.invalidate_capabilities_cache().await;
    Ok(res)
}

pub(crate) async fn mesh_request_desktop_consent_cmd(
    kernel: &Arc<KernelServices>,
    req: RequestDesktopConsentRequest,
) -> Result<DesktopConsentRequestRecord> {
    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    kernel
        .mesh_runtime
        .desktop_media()
        .request_consent(req, live_node.as_ref())
        .await
}

pub(crate) async fn mesh_respond_desktop_consent_cmd(
    kernel: &Arc<KernelServices>,
    req: RespondDesktopConsentRequest,
) -> Result<DesktopMediaStatusSnapshot> {
    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    kernel
        .mesh_runtime
        .desktop_media()
        .respond_consent(req, live_node.as_ref())
        .await
}

pub(crate) async fn mesh_downgrade_desktop_consent_cmd(
    kernel: &Arc<KernelServices>,
    grant_id: Option<String>,
) -> Result<DesktopMediaStatusSnapshot> {
    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    kernel
        .mesh_runtime
        .desktop_media()
        .downgrade_consent(grant_id.as_deref(), live_node.as_ref())
        .await
}

pub(crate) async fn mesh_start_desktop_stream_cmd(
    kernel: &Arc<KernelServices>,
    req: StartDesktopStreamRequest,
) -> Result<DesktopViewportSessionRecord> {
    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    kernel
        .mesh_runtime
        .desktop_media()
        .start_stream(req, live_node.as_ref())
        .await
}

pub(crate) async fn mesh_send_desktop_input_cmd(
    kernel: &Arc<KernelServices>,
    req: SendDesktopInputRequest,
) -> Result<SendDesktopInputResult> {
    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    kernel
        .mesh_runtime
        .desktop_media()
        .send_input(req, live_node.as_ref())
        .await
}

pub(crate) async fn mesh_emergency_kill_desktop_cmd(
    kernel: &Arc<KernelServices>,
    reason: Option<String>,
) -> EmergencyKillDesktopResult {
    let live_node = kernel.mesh_runtime.live_mesh_node().await;
    kernel
        .mesh_runtime
        .desktop_media()
        .emergency_kill_all(
            reason.as_deref().unwrap_or("hotkey_kill_switch"),
            live_node.as_ref(),
        )
        .await
}

pub(crate) async fn mesh_configure_node_transport_cmd(
    kernel: &Arc<KernelServices>,
    req: MeshConfigureNodeTransportRequest,
) -> Result<MeshStatusSnapshot> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
        .await?;
    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(kernel).await;
    kernel
        .mesh_runtime
        .configure_node_transport(req, caps, relay_url)
        .await
}

pub(crate) async fn mesh_probe_node_transport_cmd(
    kernel: &Arc<KernelServices>,
    node_id: &str,
) -> Result<MeshProbeNodeTransportResult> {
    kernel.mesh_runtime.probe_node_transport(node_id).await
}

pub(crate) async fn mesh_enroll_server_via_ssh_cmd(
    kernel: &Arc<KernelServices>,
    req: MeshEnrollServerViaSshRequest,
) -> Result<MeshEnrollServerViaSshResult> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::CreateEnrollTicket)
        .await?;
    let caps = kernel.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(kernel).await;
    kernel
        .mesh_runtime
        .enroll_server_via_ssh(req, caps, relay_url)
        .await
}

pub(crate) async fn mesh_prebind_server_ssh_cmd(
    kernel: &Arc<KernelServices>,
    req: MeshPrebindServerSshRequest,
) -> Result<bool> {
    kernel
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
        .await?;
    kernel.mesh_runtime.prebind_server_ssh(req)
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        // ── P2P & Remote Hosts ──
        "p2p_status" => serde_json::to_value(p2p_status_cmd(kernel).await).map_err(Into::into),
        "p2p_start_sharing" => {
            let host_name = opt_str(params, &["hostName", "host_name"]);
            let relay_url = opt_str(params, &["relayUrl", "relay_url"]);
            p2p_start_sharing_cmd(kernel, host_name, relay_url)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "p2p_stop_sharing" => {
            serde_json::to_value(p2p_stop_sharing_cmd(kernel).await).map_err(Into::into)
        }
        "p2p_create_pairing_ticket" => match (
            opt_u64(params, &["ttlSecs", "ttl_secs"]),
            parse_opt_arg::<Vec<DeviceScope>>(params, &["scopes"]),
        ) {
            (Ok(ttl_secs), Ok(scopes)) => {
                p2p_create_pairing_ticket_cmd(kernel, ttl_secs, scopes)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "p2p_list_paired_devices" | "list_paired_devices" => kernel
            .store
            .list_paired_devices()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "p2p_revoke_device" | "revoke_paired_device" => {
            match req_str(params, &["endpointId", "endpoint_id"]) {
                Ok(endpoint_id) => p2p_revoke_device_cmd(kernel, &endpoint_id)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "delete_paired_device" => match req_str(params, &["endpointId", "endpoint_id"]) {
            Ok(endpoint_id) => kernel
                .store
                .delete_paired_device(&endpoint_id)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "p2p_list_remote_hosts" | "list_remote_hosts" => kernel
            .store
            .list_remote_hosts()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "delete_remote_host" => match req_str(params, &["endpointId", "endpoint_id"]) {
            Ok(endpoint_id) => kernel
                .store
                .delete_remote_host(&endpoint_id)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "remote_list_hosts" => kernel
            .remote_manager
            .list_host_statuses()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "remote_pair_host" => match req_str(params, &["uri"]) {
            Ok(uri) => {
                let device_name = opt_str(params, &["deviceName", "device_name"]);
                kernel
                    .remote_manager
                    .pair_host(&uri, device_name)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "remote_connect_host" => match req_str(params, &["endpointId", "endpoint_id"]) {
            Ok(endpoint_id) => kernel
                .remote_manager
                .connect_host(&endpoint_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "remote_disconnect_host" => match req_str(params, &["endpointId", "endpoint_id"]) {
            Ok(endpoint_id) => {
                kernel.remote_manager.disconnect_host(&endpoint_id);
                Ok(Value::Null)
            }
            Err(e) => Err(e),
        },
        "remote_remove_host" => match req_str(params, &["endpointId", "endpoint_id"]) {
            Ok(endpoint_id) => kernel
                .remote_manager
                .remove_host(&endpoint_id)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "remote_rpc_call" => match (
            req_str(params, &["endpointId", "endpoint_id"]),
            req_str(params, &["method"]),
        ) {
            (Ok(endpoint_id), Ok(rpc_method)) => {
                let rpc_params = params.get("params").cloned().unwrap_or(Value::Null);
                kernel
                    .remote_manager
                    .call_rpc(&endpoint_id, &rpc_method, rpc_params)
                    .await
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },

        // ── Mesh Governance, Tunnels, Sync, Lease, Disk GC & Desktop Media ──
        "mesh_get_status" => mesh_get_status_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "mesh_init_identity" => {
            let mesh_name = opt_str(params, &["meshName", "mesh_name"]);
            mesh_init_identity_cmd(kernel, mesh_name)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "mesh_create_enroll_ticket" => {
            match parse_opt_req::<MeshCreateEnrollTicketRequest>(params, &["req"]) {
                Ok(req) => mesh_create_enroll_ticket_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_enroll_device" => match parse_arg::<MeshEnrollDeviceRequest>(params, &["req"]) {
            Ok(req) => mesh_enroll_device_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_list_nodes" => mesh_list_nodes_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "mesh_revoke_node" => match parse_arg::<MeshRevokeNodeRequest>(params, &["req"]) {
            Ok(req) => mesh_revoke_node_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_update_inbound_policy" => match parse_arg::<LocalInboundPolicy>(params, &["policy"]) {
            Ok(policy) => mesh_update_inbound_policy_cmd(kernel, policy)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_probe_capabilities" => {
            serde_json::to_value(kernel.mesh_runtime.refresh_local_capabilities().await)
                .map_err(Into::into)
        }
        "mesh_list_tunnels" => {
            serde_json::to_value(kernel.mesh_runtime.list_tunnels().await).map_err(Into::into)
        }
        "mesh_open_tunnel" => match parse_arg::<OpenTunnelRequest>(params, &["req"]) {
            Ok(req) => kernel
                .mesh_runtime
                .open_tunnel(req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_close_tunnel" => match req_str(params, &["tunnelId", "tunnel_id"]) {
            Ok(tunnel_id) => serde_json::to_value(
                kernel.mesh_runtime.close_tunnel(&tunnel_id).await,
            )
            .map_err(Into::into),
            Err(e) => Err(e),
        },
        "mesh_sync_now" => match parse_opt_req::<MeshSyncNowRequest>(params, &["req"]) {
            Ok(req) => kernel
                .mesh_runtime
                .sync_now(req)
                .await
                .and_then(|v: MeshSyncStatusSnapshot| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_take_over_thread" => match parse_arg::<MeshTakeOverThreadRequest>(params, &["req"]) {
            Ok(req) => kernel
                .mesh_runtime
                .take_over_thread(req)
                .await
                .and_then(|v: MeshTakeOverResult| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_disk_budget_status" => kernel
            .mesh_runtime
            .disk_budget_status()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "mesh_run_disk_gc" => mesh_run_disk_gc_cmd(kernel)
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "mesh_desktop_status" => {
            serde_json::to_value(kernel.mesh_runtime.desktop_media().status().await)
                .map_err(Into::into)
        }
        "mesh_request_desktop_consent" => {
            match parse_arg::<RequestDesktopConsentRequest>(params, &["req"]) {
                Ok(req) => mesh_request_desktop_consent_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_respond_desktop_consent" => {
            match parse_arg::<RespondDesktopConsentRequest>(params, &["req"]) {
                Ok(req) => mesh_respond_desktop_consent_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_downgrade_desktop_consent" => {
            let grant_id = opt_str(params, &["grantId", "grant_id"]);
            mesh_downgrade_desktop_consent_cmd(kernel, grant_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "mesh_start_desktop_stream" => {
            match parse_arg::<StartDesktopStreamRequest>(params, &["req"]) {
                Ok(req) => mesh_start_desktop_stream_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_stop_desktop_session" => {
            serde_json::to_value(kernel.mesh_runtime.desktop_media().stop_session().await)
                .map_err(Into::into)
        }
        "mesh_send_desktop_input" => {
            match parse_arg::<SendDesktopInputRequest>(params, &["req"]) {
                Ok(req) => mesh_send_desktop_input_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_request_desktop_keyframe" => kernel
            .mesh_runtime
            .desktop_media()
            .request_keyframe()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "mesh_emergency_kill_desktop" => {
            let reason = opt_str(params, &["reason"]);
            serde_json::to_value(mesh_emergency_kill_desktop_cmd(kernel, reason).await)
                .map_err(Into::into)
        }
        "mesh_report_physical_input" => serde_json::to_value(
            kernel
                .mesh_runtime
                .desktop_media()
                .report_physical_input()
                .await,
        )
        .map_err(Into::into),
        "mesh_configure_node_transport" => {
            match parse_arg::<MeshConfigureNodeTransportRequest>(params, &["req"]) {
                Ok(req) => mesh_configure_node_transport_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_probe_node_transport" => match req_str(params, &["nodeId", "node_id"]) {
            Ok(node_id) => mesh_probe_node_transport_cmd(kernel, &node_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "mesh_enroll_server_via_ssh" => {
            match parse_arg::<MeshEnrollServerViaSshRequest>(params, &["req"]) {
                Ok(req) => mesh_enroll_server_via_ssh_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "mesh_prebind_server_ssh" => {
            match parse_arg::<MeshPrebindServerSshRequest>(params, &["req"]) {
                Ok(req) => mesh_prebind_server_ssh_cmd(kernel, req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }

        // ── Keel Account, OAuth & Zero-Knowledge Mesh Recovery Vault ──
        "account_get_state" => serde_json::to_value(kernel.account.get_state()).map_err(Into::into),
        "account_set_server_url" => match req_str(params, &["serverUrl", "server_url"]) {
            Ok(server_url) => kernel
                .account
                .set_server_url(server_url)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_probe_server" => {
            let server_url = opt_str(params, &["serverUrl", "server_url"]);
            kernel
                .account
                .probe_server(server_url)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "account_start_google_login" => {
            let server_url = opt_str(params, &["serverUrl", "server_url"]);
            kernel
                .account
                .start_google_login(server_url)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "account_cancel_google_login" => {
            serde_json::to_value(kernel.account.cancel_google_login()).map_err(Into::into)
        }
        "account_login_email" => match (
            req_str(params, &["email"]),
            req_str(params, &["password"]),
        ) {
            (Ok(email), Ok(password)) => kernel
                .account
                .login_email(email, password)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "account_register_email" => match (
            req_str(params, &["email"]),
            req_str(params, &["password"]),
        ) {
            (Ok(email), Ok(password)) => {
                let display_name = opt_str(params, &["displayName", "display_name"]);
                kernel
                    .account
                    .register_email(email, password, display_name)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "account_dev_login" => {
            let email = opt_str(params, &["email"]);
            let display_name = opt_str(params, &["displayName", "display_name"]);
            let simulate_google = opt_bool(params, &["simulateGoogle", "simulate_google"]);
            kernel
                .account
                .dev_login(email, display_name, simulate_google)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "account_logout" => kernel
            .account
            .logout()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "account_refresh" => kernel
            .account
            .refresh()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "account_update_profile" => match req_str(params, &["displayName", "display_name"]) {
            Ok(display_name) => kernel
                .account
                .update_profile(display_name)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_revoke_session" => match req_str(params, &["sessionId", "session_id"]) {
            Ok(session_id) => kernel
                .account
                .revoke_session(session_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_unlink_provider" => match req_str(params, &["provider"]) {
            Ok(provider) => kernel
                .account
                .unlink_provider(provider)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_sync_mesh_devices" => kernel
            .account
            .sync_mesh_devices()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "account_remove_mesh_device" => match req_str(params, &["nodeId", "node_id"]) {
            Ok(node_id) => kernel
                .account
                .remove_mesh_device(node_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_backup_mesh_vault" => match req_str(params, &["passphrase"]) {
            Ok(passphrase) => kernel
                .account
                .backup_mesh_vault(passphrase)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_restore_mesh_vault" => match req_str(params, &["passphrase"]) {
            Ok(passphrase) => kernel
                .account
                .restore_mesh_vault(passphrase)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "account_delete_mesh_vault" => kernel
            .account
            .delete_mesh_vault()
            .await
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "account_handle_auth_deep_link" => match req_str(params, &["url"]) {
            Ok(url) => kernel
                .account
                .handle_auth_deep_link(&url)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

use crate::state::AppState;
use crate::store::mesh_store::{enforce_role_scope_ceiling, normalize_node_role};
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
use keel_mesh::SensitiveLocalAction;
use tauri::State;

async fn active_relay_url(state: &State<'_, AppState>) -> Option<String> {
    let guard = state.p2p_server.read().await;
    guard.as_ref().and_then(|srv| srv.status().relay_url)
}

#[tauri::command]
pub async fn mesh_get_status(state: State<'_, AppState>) -> Result<MeshStatusSnapshot, String> {
    let caps = state.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(&state).await;
    state
        .mesh_runtime
        .get_mesh_status_live(caps, relay_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_init_identity(
    state: State<'_, AppState>,
    mesh_name: Option<String>,
) -> Result<MeshInitResult, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::UnlockMeshRootKey)
        .await
        .map_err(|e| e.to_string())?;
    let caps = state.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(&state).await;
    let mut res = state
        .store
        .init_mesh_identity(mesh_name, caps, relay_url)
        .map_err(|e| e.to_string())?;
    state
        .mesh_runtime
        .enrich_status_snapshot(&mut res.status)
        .await;
    state
        .mesh_runtime
        .emit_mesh_status_updated("identity_initialized", None);
    Ok(res)
}

#[tauri::command]
pub async fn mesh_create_enroll_ticket(
    state: State<'_, AppState>,
    req: Option<MeshCreateEnrollTicketRequest>,
) -> Result<MeshEnrollTicketResult, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::CreateEnrollTicket)
        .await
        .map_err(|e| e.to_string())?;
    let mut normalized = req.unwrap_or_default();
    let role = normalize_node_role(
        normalized
            .target_role
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("workstation"),
    )
    .map_err(|e| e.to_string())?;
    normalized.target_role = Some(role.to_string());

    // Enforce protocol privilege ceiling at the IPC boundary as well as in the store:
    // SuperNode NEVER receives mesh_admin, approve, desktop_view, or desktop_control.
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
        normalized.relay_url = active_relay_url(&state).await;
    }

    let ttl_secs = normalized.ttl_secs.unwrap_or(600).clamp(60, 600) as i64;
    // Prefer live QUIC Postcard `EnrollTicketV2` (compatible with headless `keel-server enroll`
    // and desktop P2P enrollment), falling back to SQLite-only ticket only if socket bind is restricted.
    match state
        .mesh_runtime
        .create_live_enroll_ticket(role, normalized.scopes.as_deref(), ttl_secs)
        .await
    {
        Ok(live_ticket) => Ok(live_ticket),
        Err(live_err) => {
            let err_text = live_err.to_string();
            if err_text.contains("NON_ADMIN_ENROLLER") {
                return Err(err_text.replace("NON_ADMIN_ENROLLER: ", ""));
            }
            tracing::warn!(
                role = role,
                "Live MeshNode ticket creation unavailable ({live_err}); falling back to local store ticket"
            );
            state
                .store
                .create_enroll_ticket(Some(normalized))
                .map_err(|e| e.to_string())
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

#[tauri::command]
pub async fn mesh_enroll_device(
    state: State<'_, AppState>,
    req: MeshEnrollDeviceRequest,
) -> Result<MeshStatusSnapshot, String> {
    let trimmed = req.ticket_uri.trim().to_string();
    if looks_like_six_digit_sas(&trimmed) {
        return Err(
            "你输入的是 6 位「安全核对码」（仅用于肉眼核对设备身份），不是配对码。请在另一台电脑点击「复制配对码」，粘贴以 keel://enroll?v=2&t=... 开头的完整配对码。"
                .to_string(),
        );
    }
    if trimmed.starts_with("keel://pair?") {
        return Err(
            "这是旧版远程同步配对链接（keel://pair?v=1...），请在另一台电脑的「Keel Connect → 添加设备 → 电脑 / 手机」点击「复制配对码」获取 keel://enroll?v=2&t=... 配对码。"
                .to_string(),
        );
    }

    let caps = state.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(&state).await;
    if keel_mesh::EnrollTicketV2::from_uri(&trimmed).is_ok() {
        let mut clean_req = req;
        clean_req.ticket_uri = trimmed;
        return state
            .mesh_runtime
            .enroll_with_live_ticket(&clean_req, caps, relay_url)
            .await
            .map_err(|e| e.to_string());
    }

    if let Ok(legacy_json_ticket) =
        crate::store::mesh_store::EnrollTicketV2Payload::from_uri(&trimmed)
    {
        let local_mesh_id = state
            .store
            .get_mesh_status(caps.clone(), relay_url.clone())
            .ok()
            .and_then(|s| s.mesh_id);
        if local_mesh_id.as_deref() != Some(legacy_json_ticket.mesh_id.as_str()) {
            return Err(
                "该配对码来自旧版 Keel（或离线降级模式，不含实时 P2P 网络地址），无法跨电脑直连。请将另一台电脑的 Keel 更新到最新版本后，重新点击「添加设备」生成配对码。"
                    .to_string(),
            );
        }
    }

    let mut status = state
        .store
        .enroll_device(req, caps, relay_url)
        .map_err(|e| e.to_string())?;
    state
        .mesh_runtime
        .enrich_status_snapshot(&mut status)
        .await;
    state
        .mesh_runtime
        .emit_mesh_status_updated("device_enrolled", None);
    Ok(status)
}

#[tauri::command]
pub async fn mesh_list_nodes(state: State<'_, AppState>) -> Result<Vec<MeshNodeRecord>, String> {
    let caps = state.mesh_runtime.cached_local_capabilities().await;
    state
        .mesh_runtime
        .list_mesh_nodes_for_ipc(&caps)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_revoke_node(
    state: State<'_, AppState>,
    req: MeshRevokeNodeRequest,
) -> Result<MeshStatusSnapshot, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::RevokeNode)
        .await
        .map_err(|e| e.to_string())?;
    let node_id = req.node_id.clone();
    let caps = state.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(&state).await;
    let revoked_snapshot = state
        .store
        .revoke_mesh_node(req, caps.clone(), relay_url.clone())
        .map_err(|e| e.to_string())?;

    // Collect direct target plus any cascaded revoked nodes so every revoked peer's P2P, SSH,
    // loopback tunnel, and remote desktop handles are terminated immediately.
    let mut revoked_ids: Vec<String> = revoked_snapshot
        .nodes
        .iter()
        .filter(|n| n.is_revoked)
        .map(|n| n.node_id.clone())
        .collect();
    if !revoked_ids.iter().any(|id| id == &node_id) {
        revoked_ids.push(node_id.clone());
    }

    // Best-effort teardown of any live v1 P2P connections matching revoked node IDs.
    {
        let guard = state.p2p_server.read().await;
        if let Some(server) = guard.as_ref() {
            for rid in &revoked_ids {
                let _ = server.revoke_device(rid);
            }
        }
    }

    // Immediately terminate active SSH tunnels, clear transport bindings, loopback tunnels,
    // and remote desktop grants for the target and all cascaded revoked nodes.
    let live_node = state.mesh_runtime.live_mesh_node().await;
    for rid in &revoked_ids {
        state.mesh_runtime.stop_ssh_tunnel_for_node(rid).await;
        let _ = state.store.delete_node_transport(rid);
        let closed_tunnels = state.mesh_runtime.close_tunnels_for_node(rid).await;
        if closed_tunnels > 0 {
            tracing::info!(
                node_id = %rid,
                closed_tunnels,
                "closed active loopback tunnels for revoked mesh node"
            );
        }
        let _ = state
            .mesh_runtime
            .desktop_media()
            .revoke_for_node(rid, live_node.as_ref())
            .await;
    }

    // Reload enriched snapshot after teardown so all revoked transport bindings are cleared
    // and all remaining SSH-connected peers preserve their live `ssh_direct` telemetry.
    let mut snapshot = state
        .store
        .get_mesh_status(caps, relay_url)
        .map_err(|e| e.to_string())?;
    state
        .mesh_runtime
        .enrich_status_snapshot(&mut snapshot)
        .await;
    state
        .mesh_runtime
        .emit_mesh_status_updated("node_revoked", Some(&node_id));

    Ok(snapshot)
}

#[tauri::command]
pub async fn mesh_update_inbound_policy(
    state: State<'_, AppState>,
    policy: LocalInboundPolicy,
) -> Result<LocalInboundPolicy, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
        .await
        .map_err(|e| e.to_string())?;
    let updated = state
        .store
        .update_inbound_policy(policy)
        .map_err(|e| e.to_string())?;
    state.mesh_runtime.sync_inbound_policy_to_node(&updated).await;
    state.mesh_runtime.invalidate_capabilities_cache().await;
    state
        .mesh_runtime
        .emit_mesh_status_updated("inbound_policy_updated", None);
    Ok(updated)
}

#[tauri::command]
pub async fn mesh_probe_capabilities(
    state: State<'_, AppState>,
) -> Result<NodeCapabilityManifest, String> {
    Ok(state.mesh_runtime.refresh_local_capabilities().await)
}

#[tauri::command]
pub fn list_shared_bots(state: State<'_, AppState>) -> Result<Vec<SharedBotRecord>, String> {
    state.store.list_shared_bots().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn upsert_shared_bot(
    state: State<'_, AppState>,
    req: UpsertSharedBotRequest,
) -> Result<SharedBotRecord, String> {
    let saved = state
        .store
        .upsert_shared_bot(req)
        .map_err(|e| e.to_string())?;
    if state.mesh_runtime.is_remote_host(&saved.host_node_id) {
        let rt = state.mesh_runtime.clone();
        let saved_bg = saved.clone();
        tokio::spawn(async move {
            rt.sync_shared_bot_to_remote(&saved_bg).await;
        });
    }
    Ok(saved)
}

#[tauri::command]
pub async fn delete_shared_bot(
    state: State<'_, AppState>,
    bot_id: String,
) -> Result<(), String> {
    if bot_id.trim() == crate::store::mesh_store::NATIVE_MASCOT_BOT_ID {
        return Err(crate::store::mesh_store::NATIVE_MASCOT_DELETE_ERROR.to_string());
    }
    let existing = state.store.get_shared_bot(&bot_id).ok().flatten();
    state
        .store
        .delete_shared_bot(&bot_id)
        .map(|_| ())
        .map_err(|e| e.to_string())?;
    if let Some(bot) = existing {
        if state.mesh_runtime.is_remote_host(&bot.host_node_id) {
            let rt = state.mesh_runtime.clone();
            tokio::spawn(async move {
                rt.delete_shared_bot_on_remote(&bot).await;
            });
        }
    }
    Ok(())
}

/* ── M3 Live Mesh Runtime Commands ── */

#[tauri::command]
pub async fn mesh_list_tunnels(
    state: State<'_, AppState>,
) -> Result<Vec<ActiveTunnelRecord>, String> {
    Ok(state.mesh_runtime.list_tunnels().await)
}

#[tauri::command]
pub async fn mesh_open_tunnel(
    state: State<'_, AppState>,
    req: OpenTunnelRequest,
) -> Result<ActiveTunnelRecord, String> {
    state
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
    Ok(state.mesh_runtime.close_tunnel(&tunnel_id).await)
}

#[tauri::command]
pub async fn mesh_sync_now(
    state: State<'_, AppState>,
    req: Option<MeshSyncNowRequest>,
) -> Result<MeshSyncStatusSnapshot, String> {
    state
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
        .mesh_runtime
        .disk_budget_status()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_run_disk_gc(state: State<'_, AppState>) -> Result<DiskGcResult, String> {
    let res = state
        .mesh_runtime
        .run_disk_gc()
        .await
        .map_err(|e| e.to_string())?;
    state.mesh_runtime.invalidate_capabilities_cache().await;
    Ok(res)
}

#[tauri::command]
pub async fn run_shared_bot(
    state: State<'_, AppState>,
    bot_id: String,
    prompt: Option<String>,
) -> Result<SharedBotRunResult, String> {
    state
        .mesh_runtime
        .run_shared_bot(&bot_id, prompt)
        .await
        .map_err(|e| e.to_string())
}

/* ── M4 In-App Remote Desktop Media (`keel/media/1`) & Triple-Lock Consent Commands ── */

#[tauri::command]
pub async fn mesh_desktop_status(
    state: State<'_, AppState>,
) -> Result<DesktopMediaStatusSnapshot, String> {
    Ok(state.mesh_runtime.desktop_media().status().await)
}

#[tauri::command]
pub async fn mesh_request_desktop_consent(
    state: State<'_, AppState>,
    req: RequestDesktopConsentRequest,
) -> Result<DesktopConsentRequestRecord, String> {
    let live_node = state.mesh_runtime.live_mesh_node().await;
    state
        .mesh_runtime
        .desktop_media()
        .request_consent(req, live_node.as_ref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_respond_desktop_consent(
    state: State<'_, AppState>,
    req: RespondDesktopConsentRequest,
) -> Result<DesktopMediaStatusSnapshot, String> {
    let live_node = state.mesh_runtime.live_mesh_node().await;
    state
        .mesh_runtime
        .desktop_media()
        .respond_consent(req, live_node.as_ref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_downgrade_desktop_consent(
    state: State<'_, AppState>,
    grant_id: Option<String>,
) -> Result<DesktopMediaStatusSnapshot, String> {
    let live_node = state.mesh_runtime.live_mesh_node().await;
    state
        .mesh_runtime
        .desktop_media()
        .downgrade_consent(grant_id.as_deref(), live_node.as_ref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_start_desktop_stream(
    state: State<'_, AppState>,
    req: StartDesktopStreamRequest,
) -> Result<DesktopViewportSessionRecord, String> {
    let live_node = state.mesh_runtime.live_mesh_node().await;
    state
        .mesh_runtime
        .desktop_media()
        .start_stream(req, live_node.as_ref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_stop_desktop_session(
    state: State<'_, AppState>,
) -> Result<DesktopMediaStatusSnapshot, String> {
    Ok(state.mesh_runtime.desktop_media().stop_session().await)
}

#[tauri::command]
pub async fn mesh_send_desktop_input(
    state: State<'_, AppState>,
    req: SendDesktopInputRequest,
) -> Result<SendDesktopInputResult, String> {
    let live_node = state.mesh_runtime.live_mesh_node().await;
    state
        .mesh_runtime
        .desktop_media()
        .send_input(req, live_node.as_ref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_request_desktop_keyframe(state: State<'_, AppState>) -> Result<bool, String> {
    state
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
    let live_node = state.mesh_runtime.live_mesh_node().await;
    Ok(state
        .mesh_runtime
        .desktop_media()
        .emergency_kill_all(reason.as_deref().unwrap_or("hotkey_kill_switch"), live_node.as_ref())
        .await)
}

#[tauri::command]
pub async fn mesh_report_physical_input(state: State<'_, AppState>) -> Result<u64, String> {
    Ok(state
        .mesh_runtime
        .desktop_media()
        .report_physical_input()
        .await)
}

/* ── Dual-Channel SSH Tunnel Transport & Pure-SSH Zero-UDP Enrollment Commands ── */

#[tauri::command]
pub async fn mesh_configure_node_transport(
    state: State<'_, AppState>,
    req: MeshConfigureNodeTransportRequest,
) -> Result<MeshStatusSnapshot, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
        .await
        .map_err(|e| e.to_string())?;
    let caps = state.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(&state).await;
    state
        .mesh_runtime
        .configure_node_transport(req, caps, relay_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_probe_node_transport(
    state: State<'_, AppState>,
    node_id: String,
) -> Result<MeshProbeNodeTransportResult, String> {
    state
        .mesh_runtime
        .probe_node_transport(&node_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_enroll_server_via_ssh(
    state: State<'_, AppState>,
    req: MeshEnrollServerViaSshRequest,
) -> Result<MeshEnrollServerViaSshResult, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::CreateEnrollTicket)
        .await
        .map_err(|e| e.to_string())?;
    let caps = state.mesh_runtime.cached_local_capabilities().await;
    let relay_url = active_relay_url(&state).await;
    state
        .mesh_runtime
        .enroll_server_via_ssh(req, caps, relay_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mesh_prebind_server_ssh(
    state: State<'_, AppState>,
    req: MeshPrebindServerSshRequest,
) -> Result<bool, String> {
    state
        .mesh_runtime
        .desktop_media()
        .enforce_guard_mode(SensitiveLocalAction::ModifyInboundPolicy)
        .await
        .map_err(|e| e.to_string())?;
    state
        .mesh_runtime
        .prebind_server_ssh(req)
        .map_err(|e| e.to_string())
}

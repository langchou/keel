use crate::remote::event_bus::SeqEvent;
use crate::types::DeviceScope;
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const KEEL_SYNC_ALPN: &[u8] = b"keel/sync/1";
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const PAIRING_URI_PREFIX: &str = "keel://pair?v=1&t=";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingTicket {
    pub v: u8,
    pub host_name: String,
    pub endpoint_addr: iroh::EndpointAddr,
    pub token: String,
    pub expires_at: String,
    pub default_scopes: Vec<DeviceScope>,
}

impl PairingTicket {
    pub fn to_uri(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        Ok(format!("{PAIRING_URI_PREFIX}{encoded}"))
    }

    pub fn from_uri(uri: &str) -> Result<Self> {
        let trimmed = uri.trim();
        let encoded = trimmed
            .strip_prefix(PAIRING_URI_PREFIX)
            .ok_or_else(|| anyhow!("无效的 Keel 配对链接（应以 `{PAIRING_URI_PREFIX}` 开头）"))?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| anyhow!("配对票据 Base64 解码失败：{e}"))?;
        let ticket: Self =
            serde_json::from_slice(&bytes).map_err(|e| anyhow!("配对票据 JSON 解析失败：{e}"))?;
        if ticket.v != 1 {
            bail!("不支持的配对票据版本 v{}", ticket.v);
        }
        Ok(ticket)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    Pair {
        token: String,
        device_name: String,
        platform: String,
        #[serde(default)]
        requested_scopes: Vec<DeviceScope>,
    },
    Rpc {
        id: String,
        method: String,
        #[serde(default)]
        params: Value,
    },
    SubscribeEvents {
        since_seq: u64,
    },
    Ping {
        nonce: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    PairResult {
        ok: bool,
        host_id: Option<String>,
        host_name: Option<String>,
        granted_scopes: Vec<DeviceScope>,
        latest_seq: u64,
        error: Option<String>,
    },
    RpcResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event(SeqEvent),
    ReplayGap {
        oldest_available_seq: u64,
        latest_seq: u64,
    },
    Pong {
        nonce: u64,
        latest_seq: u64,
    },
    Error {
        code: String,
        message: String,
    },
}

pub async fn write_frame<W, T>(writer: &mut W, frame: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(frame)?;
    if payload.len() > MAX_FRAME_BYTES {
        bail!("frame exceeds max size ({} > {})", payload.len(), MAX_FRAME_BYTES);
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    writer.write_all(&len_bytes).await?;
    writer.write_all(&payload).await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        bail!("invalid frame length: {len}");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    let val = serde_json::from_slice(&buf)?;
    Ok(Some(val))
}

/// Strictly narrow requested scopes against host-allowed scopes (never escalate privileges).
/// If `requested` is empty, returns `allowed` (excluding reserved remote desktop scopes).
pub fn narrow_scopes(requested: &[DeviceScope], allowed: &[DeviceScope]) -> Vec<DeviceScope> {
    let base: Vec<DeviceScope> = allowed
        .iter()
        .copied()
        .filter(|s| !matches!(s, DeviceScope::DesktopView | DeviceScope::DesktopControl))
        .collect();
    if requested.is_empty() {
        return base;
    }
    let mut out = Vec::new();
    for s in requested {
        if base.contains(s) && !out.contains(s) {
            out.push(*s);
        }
    }
    if out.is_empty() && base.contains(&DeviceScope::Read) {
        out.push(DeviceScope::Read);
    }
    out
}

pub fn required_scope_for_method(method: &str) -> DeviceScope {
    match method {
        // Read-only queries
        "ping"
        | "host_info"
        | "bootstrap_state"
        | "get_settings"
        | "list_repos"
        | "list_threads"
        | "get_thread"
        | "load_thread_stream"
        | "list_global_agents"
        | "query_memories"
        | "list_extensions"
        | "worktree_list"
        | "worktree_rich_status"
        | "git_diff_summary"
        | "git_diff_scoped"
        | "git_diff_turn_scope"
        | "git_list_branches"
        | "checkpoint_list"
        | "checkpoint_preview_restore"
        | "workspace_list_tree"
        | "workspace_search_files"
        | "workspace_search_content"
        | "workspace_file_symbols"
        | "workspace_watch_status"
        | "forge_detect_repo"
        | "forge_get_pr_status"
        | "forge_get_check_log"
        | "forge_list_issues"
        | "list_ai_review_findings"
        | "pty_snapshot"
        | "pty_list"
        | "read_image_preview"
        | "read_local_file"
        | "get_starter_prompts"
        | "get_perf_diagnostics"
        | "search_all_messages"
        | "list_thread_flags"
        | "export_thread_document"
        | "probe_engines"
        | "probe_engines_async"
        | "get_acp_config_options"
        | "list_acp_sessions"
        | "get_acp_slash_commands"
        | "get_agy_daemon_status"
        | "get_acp_plan"
        | "get_acp_live_turn_snapshot"
        | "get_native_swarm_snapshot"
        | "get_pending_approvals"
        | "get_thread_queue_snapshot"
        | "probe_engine_health"
        | "preview_engine_handoff"
        | "get_engine_login_command"
        | "classify_turn_error_preview"
        | "get_mcp_hub_info"
        | "list_child_threads"
        | "list_shared_bots"
        | "bot_scheduler_status"
        | "list_bot_runs"
        | "list_bot_todos"
        | "get_bot_todo_detail"
        | "list_document_annotations"
        | "build_annotation_revision_prompt"
        | "list_artifact_revisions"
        | "list_structured_questions"
        | "list_pending_structured_questions"
        | "security_probe_sandbox"
        | "security_get_sandbox_policy"
        | "security_classify_command"
        | "security_redact_text"
        | "security_list_audit_log"
        | "list_permission_rules"
        | "get_extended_settings"
        | "list_lifecycle_hooks"
        | "hooks_list_recent_runs"
        | "ext_list"
        | "p2p_status"
        | "mesh_get_status"
        | "mesh_list_nodes"
        | "mesh_probe_capabilities"
        | "mesh_list_tunnels"
        | "mesh_disk_budget_status"
        | "mesh_desktop_status"
        | "mesh_probe_node_transport"
        | "updater_get_state"
        | "get_runtime_diagnostics" => DeviceScope::Read,

        // Approval / decision gates
        "resolve_decision"
        | "respond_acp_permission"
        | "reply_delegated_question"
        | "submit_structured_question_answers" => DeviceScope::Approve,

        // Interactive chat, steering, orchestration, Bot Todos & Q&A
        "create_thread"
        | "patch_thread_ui_meta"
        | "append_stream_item"
        | "publish_artifact"
        | "add_inline_note"
        | "mark_notes_dispatched"
        | "save_pasted_image"
        | "set_thread_flags"
        | "set_acp_config_option"
        | "start_acp_session"
        | "send_acp_prompt"
        | "summarize_thread_title"
        | "enqueue_thread_prompt"
        | "send_queued_message_now"
        | "send_all_queued_messages"
        | "resume_thread_queue"
        | "clear_thread_queue"
        | "update_queued_message"
        | "manage_queued_edit_lease"
        | "move_queued_message"
        | "delete_queued_message"
        | "cancel_acp_session"
        | "cancel_acp_thread"
        | "close_acp_session"
        | "set_acp_session_mode"
        | "fork_acp_session"
        | "start_swarm_run"
        | "dispatch_swarm_worker"
        | "post_swarm_board_message"
        | "steer_swarm_worker"
        | "delegate_child_task"
        | "send_child_thread_message"
        | "cancel_delegated_child"
        | "handoff_thread"
        | "retry_delegated_child"
        | "run_shared_bot"
        | "execute_shared_bot_live"
        | "create_bot_todo"
        | "update_bot_todo"
        | "add_bot_todo_comment"
        | "mark_bot_todo_deliverable_read"
        | "wake_bot_todo"
        | "delete_bot_todo"
        | "add_document_annotation"
        | "resolve_document_annotation"
        | "delete_document_annotation"
        | "create_structured_questions"
        | "run_independent_ai_review"
        | "dismiss_ai_review_finding" => DeviceScope::Chat,

        // Terminal / PTY access
        "pty_spawn" | "pty_write" | "pty_resize" | "pty_kill" => DeviceScope::Terminal,

        // Admin / governance / trust / security / account / extension management
        "list_paired_devices"
        | "p2p_list_paired_devices"
        | "revoke_paired_device"
        | "delete_paired_device"
        | "list_remote_hosts"
        | "p2p_list_remote_hosts"
        | "remote_list_hosts"
        | "delete_remote_host"
        | "clear_runtime_logs"
        | "p2p_start_sharing"
        | "p2p_stop_sharing"
        | "p2p_create_pairing_ticket"
        | "p2p_revoke_device"
        | "remote_pair_host"
        | "remote_connect_host"
        | "remote_disconnect_host"
        | "remote_remove_host"
        | "remote_rpc_call"
        | "mesh_init_identity"
        | "mesh_create_enroll_ticket"
        | "mesh_enroll_device"
        | "mesh_revoke_node"
        | "mesh_update_inbound_policy"
        | "mesh_open_tunnel"
        | "mesh_close_tunnel"
        | "mesh_sync_now"
        | "mesh_take_over_thread"
        | "mesh_run_disk_gc"
        | "mesh_request_desktop_consent"
        | "mesh_respond_desktop_consent"
        | "mesh_downgrade_desktop_consent"
        | "mesh_start_desktop_stream"
        | "mesh_stop_desktop_session"
        | "mesh_send_desktop_input"
        | "mesh_request_desktop_keyframe"
        | "mesh_emergency_kill_desktop"
        | "mesh_report_physical_input"
        | "mesh_configure_node_transport"
        | "mesh_enroll_server_via_ssh"
        | "mesh_prebind_server_ssh"
        | "account_get_state"
        | "account_probe_server"
        | "account_set_server_url"
        | "account_start_google_login"
        | "account_cancel_google_login"
        | "account_login_email"
        | "account_register_email"
        | "account_dev_login"
        | "account_logout"
        | "account_refresh"
        | "account_update_profile"
        | "account_revoke_session"
        | "account_unlink_provider"
        | "account_sync_mesh_devices"
        | "account_remove_mesh_device"
        | "account_backup_mesh_vault"
        | "account_restore_mesh_vault"
        | "account_delete_mesh_vault"
        | "ext_read_bundle"
        | "ext_toggle"
        | "toggle_extension_install"
        | "toggle_extension_connect"
        | "ext_link_dev_dir"
        | "ext_install_archive"
        | "ext_reload"
        | "ext_remove"
        | "ext_approve_origin"
        | "ext_host_call"
        | "security_upsert_sandbox_policy"
        | "security_clear_audit_log"
        | "upsert_permission_rule"
        | "delete_permission_rule"
        | "list_external_mcp_servers"
        | "probe_external_mcp_server"
        | "upsert_external_mcp_server"
        | "delete_external_mcp_server"
        | "import_external_mcp_configs"
        | "update_extended_settings"
        | "upsert_lifecycle_hook"
        | "delete_lifecycle_hook"
        | "list_rules_and_skills"
        | "read_rule_or_skill"
        | "save_rule_or_skill"
        | "set_repo_firewall"
        | "add_repo"
        | "remove_repo"
        | "init_local_project"
        | "inspect_local_paths"
        | "save_thread"
        | "git_push_current_branch"
        | "git_create_pr"
        | "git_discard_file"
        | "git_discard_hunk"
        | "worktree_remove"
        | "update_settings"
        | "upsert_shared_bot"
        | "delete_shared_bot"
        | "read_bot_disk_profile"
        | "save_bot_disk_profile"
        | "test_acp_engine"
        | "login_acp_engine"
        | "run_self_check"
        | "updater_mark_version_seen"
        | "updater_test_push_webhook" => DeviceScope::Admin,

        // Workspace / file / git / repo / agent / memory mutations
        _ => DeviceScope::Write,
    }
}

/// Constant-time string comparison for one-time pairing tokens.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

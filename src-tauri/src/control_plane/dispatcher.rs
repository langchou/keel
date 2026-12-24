use crate::control_plane::idempotency::{
    is_write_rpc_method, scoped_idempotency_key, IdempotencyAcquire, MAX_IDEMPOTENCY_KEY_LEN,
};
use crate::control_plane::{
    dispatch_acp_queue, dispatch_extensions, dispatch_git_files, dispatch_mcp_bots,
    dispatch_mesh_account, dispatch_security_rules, dispatch_store_workspace, dispatch_todos_qa,
};
use crate::remote::protocol::required_scope_for_method;
use crate::remote::rpc::KernelServices;
use crate::traits::StoreApi;
use crate::types::{AgentMemoryItem, DeviceScope};
use anyhow::{anyhow, bail, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Complete canonical registry of all Control Plane RPC methods (`~269` methods).
/// Strictly excludes desktop OS-only `HOST_ONLY_COMMANDS` (`<= 26` pure desktop shell bridges).
/// Cross-verified statically by `scripts/check-control-plane-contract.mjs` and unit tests.
pub const CONTROL_PLANE_METHODS: &[&str] = &[
    // ── 1. Store, Workspace Metadata, Search/Export, Perf, Diagnostics & Updater State (49) ──
    "ping",
    "host_info",
    "bootstrap_state",
    "get_settings",
    "update_settings",
    "list_repos",
    "add_repo",
    "remove_repo",
    "set_repo_firewall",
    "init_local_project",
    "list_threads",
    "get_thread",
    "create_thread",
    "save_thread",
    "patch_thread_ui_meta",
    "delete_thread",
    "append_stream_item",
    "publish_artifact",
    "resolve_decision",
    "add_inline_note",
    "mark_notes_dispatched",
    "list_global_agents",
    "create_global_agent",
    "update_global_agent",
    "delete_global_agent",
    "query_memories",
    "upsert_memory",
    "delete_memory",
    "toggle_memory",
    "list_extensions",
    "toggle_extension_install",
    "toggle_extension_connect",
    "inspect_local_paths",
    "save_pasted_image",
    "read_image_preview",
    "read_local_file",
    "get_starter_prompts",
    "load_thread_stream",
    "get_perf_diagnostics",
    "rebuild_message_search_index",
    "search_all_messages",
    "set_thread_flags",
    "list_thread_flags",
    "export_thread_document",
    "get_runtime_diagnostics",
    "clear_runtime_logs",
    "run_self_check",
    "updater_get_state",
    "updater_mark_version_seen",
    "updater_test_push_webhook",
    // ── 2. Git, Worktrees, Checkpoints, File Explorer, Code Search, Watcher, PTY & Forge (46) ──
    "worktree_list",
    "worktree_create",
    "worktree_remove",
    "git_diff_summary",
    "git_create_pr",
    "pty_spawn",
    "pty_write",
    "pty_resize",
    "pty_kill",
    "pty_snapshot",
    "pty_list",
    "workspace_list_tree",
    "workspace_search_files",
    "workspace_write_file",
    "workspace_write_file_with_etag",
    "workspace_search_content",
    "workspace_file_symbols",
    "workspace_watch_start",
    "workspace_watch_stop",
    "workspace_watch_status",
    "checkpoint_create",
    "checkpoint_list",
    "checkpoint_preview_restore",
    "checkpoint_restore",
    "git_diff_scoped",
    "git_stage_file",
    "git_unstage_file",
    "git_stage_hunk",
    "git_unstage_hunk",
    "git_discard_file",
    "git_discard_hunk",
    "git_commit_staged",
    "git_list_branches",
    "git_checkout_branch",
    "git_push_current_branch",
    "worktree_rich_status",
    "worktree_merge_back",
    "worktree_prune",
    "forge_detect_repo",
    "forge_get_pr_status",
    "forge_get_check_log",
    "forge_list_issues",
    "git_diff_turn_scope",
    "run_independent_ai_review",
    "list_ai_review_findings",
    "dismiss_ai_review_finding",
    // ── 3. ACP Engines, Sessions, Approvals, Thread Queue & Resilience (36) ──
    "probe_engines",
    "probe_engines_async",
    "test_acp_engine",
    "get_acp_config_options",
    "set_acp_config_option",
    "list_acp_sessions",
    "start_acp_session",
    "send_acp_prompt",
    "summarize_thread_title",
    "cancel_acp_session",
    "cancel_acp_thread",
    "respond_acp_permission",
    "get_pending_approvals",
    "close_acp_session",
    "get_acp_slash_commands",
    "set_acp_session_mode",
    "fork_acp_session",
    "get_agy_daemon_status",
    "login_acp_engine",
    "get_acp_plan",
    "get_acp_live_turn_snapshot",
    "get_native_swarm_snapshot",
    "enqueue_thread_prompt",
    "get_thread_queue_snapshot",
    "send_queued_message_now",
    "send_all_queued_messages",
    "resume_thread_queue",
    "clear_thread_queue",
    "update_queued_message",
    "manage_queued_edit_lease",
    "move_queued_message",
    "delete_queued_message",
    "probe_engine_health",
    "preview_engine_handoff",
    "get_engine_login_command",
    "classify_turn_error_preview",
    // ── 4. MCP Hub, Swarm Orchestration, Delegation, Shared Bots & Scheduler (21) ──
    "get_mcp_hub_info",
    "start_swarm_run",
    "dispatch_swarm_worker",
    "post_swarm_board_message",
    "steer_swarm_worker",
    "delegate_child_task",
    "send_child_thread_message",
    "reply_delegated_question",
    "cancel_delegated_child",
    "handoff_thread",
    "list_child_threads",
    "retry_delegated_child",
    "list_shared_bots",
    "upsert_shared_bot",
    "delete_shared_bot",
    "run_shared_bot",
    "bot_scheduler_status",
    "list_bot_runs",
    "execute_shared_bot_live",
    "read_bot_disk_profile",
    "save_bot_disk_profile",
    // ── 5. Bot Todos, Document Annotations, Artifact Revisions & Structured Q&A (18) ──
    "list_bot_todos",
    "get_bot_todo_detail",
    "create_bot_todo",
    "update_bot_todo",
    "add_bot_todo_comment",
    "mark_bot_todo_deliverable_read",
    "wake_bot_todo",
    "delete_bot_todo",
    "list_document_annotations",
    "add_document_annotation",
    "resolve_document_annotation",
    "delete_document_annotation",
    "build_annotation_revision_prompt",
    "list_artifact_revisions",
    "list_structured_questions",
    "list_pending_structured_questions",
    "create_structured_questions",
    "submit_structured_question_answers",
    // ── 6. Security Sandbox, Permission Rules, External MCP, Rules/Skills & Hooks (24) ──
    "security_probe_sandbox",
    "security_get_sandbox_policy",
    "security_upsert_sandbox_policy",
    "security_classify_command",
    "security_redact_text",
    "security_list_audit_log",
    "security_clear_audit_log",
    "list_permission_rules",
    "upsert_permission_rule",
    "delete_permission_rule",
    "list_external_mcp_servers",
    "upsert_external_mcp_server",
    "delete_external_mcp_server",
    "probe_external_mcp_server",
    "import_external_mcp_configs",
    "get_extended_settings",
    "update_extended_settings",
    "list_rules_and_skills",
    "read_rule_or_skill",
    "save_rule_or_skill",
    "list_lifecycle_hooks",
    "upsert_lifecycle_hook",
    "delete_lifecycle_hook",
    "hooks_list_recent_runs",
    // ── 7. External Third-Party Extensions Microkernel (9) ──
    "ext_list",
    "ext_toggle",
    "ext_link_dev_dir",
    "ext_install_archive",
    "ext_reload",
    "ext_remove",
    "ext_approve_origin",
    "ext_read_bundle",
    "ext_host_call",
    // ── 8. P2P, Remote Hosts, Mesh Governance/Runtime/Desktop & Account/Vault (66) ──
    "p2p_status",
    "p2p_start_sharing",
    "p2p_stop_sharing",
    "p2p_create_pairing_ticket",
    "p2p_list_paired_devices",
    "p2p_revoke_device",
    "p2p_list_remote_hosts",
    "remote_list_hosts",
    "remote_pair_host",
    "remote_connect_host",
    "remote_disconnect_host",
    "remote_remove_host",
    "remote_rpc_call",
    "list_paired_devices",
    "revoke_paired_device",
    "delete_paired_device",
    "list_remote_hosts",
    "delete_remote_host",
    "mesh_get_status",
    "mesh_init_identity",
    "mesh_create_enroll_ticket",
    "mesh_enroll_device",
    "mesh_list_nodes",
    "mesh_revoke_node",
    "mesh_update_inbound_policy",
    "mesh_probe_capabilities",
    "mesh_list_tunnels",
    "mesh_open_tunnel",
    "mesh_close_tunnel",
    "mesh_sync_now",
    "mesh_take_over_thread",
    "mesh_disk_budget_status",
    "mesh_run_disk_gc",
    "mesh_desktop_status",
    "mesh_request_desktop_consent",
    "mesh_respond_desktop_consent",
    "mesh_downgrade_desktop_consent",
    "mesh_start_desktop_stream",
    "mesh_stop_desktop_session",
    "mesh_send_desktop_input",
    "mesh_request_desktop_keyframe",
    "mesh_emergency_kill_desktop",
    "mesh_report_physical_input",
    "mesh_configure_node_transport",
    "mesh_probe_node_transport",
    "mesh_enroll_server_via_ssh",
    "mesh_prebind_server_ssh",
    "account_get_state",
    "account_set_server_url",
    "account_probe_server",
    "account_start_google_login",
    "account_cancel_google_login",
    "account_login_email",
    "account_register_email",
    "account_dev_login",
    "account_logout",
    "account_refresh",
    "account_update_profile",
    "account_revoke_session",
    "account_unlink_provider",
    "account_sync_mesh_devices",
    "account_remove_mesh_device",
    "account_backup_mesh_vault",
    "account_restore_mesh_vault",
    "account_delete_mesh_vault",
    "account_handle_auth_deep_link",
];

/// High-risk host-local governance, credential, firewall-mutation, extension-install, and
/// remote-pivoting RPCs that MUST NEVER be invoked remotely over `iroh`/Mesh P2P,
/// even if the remote peer holds `Admin` or `Write` scopes.
pub const REMOTE_LOCAL_ONLY_METHODS: &[&str] = &[
    // Host governance, settings, workspace roots, destructive git & bot profiles
    "set_repo_firewall",
    "add_repo",
    "remove_repo",
    "init_local_project",
    "inspect_local_paths",
    "save_thread",
    "update_settings",
    "update_extended_settings",
    "upsert_shared_bot",
    "delete_shared_bot",
    "read_bot_disk_profile",
    "save_bot_disk_profile",
    "test_acp_engine",
    "login_acp_engine",
    "run_self_check",
    "clear_runtime_logs",
    "updater_mark_version_seen",
    "updater_test_push_webhook",
    "git_push_current_branch",
    "git_create_pr",
    "git_discard_file",
    "git_discard_hunk",
    "worktree_remove",
    // Security / sandbox / hooks / external MCP / rules mutations & host-local listings
    "security_upsert_sandbox_policy",
    "security_clear_audit_log",
    "upsert_permission_rule",
    "delete_permission_rule",
    "list_external_mcp_servers",
    "probe_external_mcp_server",
    "upsert_external_mcp_server",
    "delete_external_mcp_server",
    "import_external_mcp_configs",
    "upsert_lifecycle_hook",
    "delete_lifecycle_hook",
    "list_rules_and_skills",
    "read_rule_or_skill",
    "save_rule_or_skill",
    // External code extension installs / toggles / bundles / grants / host proxy
    "ext_read_bundle",
    "ext_toggle",
    "toggle_extension_install",
    "toggle_extension_connect",
    "ext_link_dev_dir",
    "ext_install_archive",
    "ext_reload",
    "ext_remove",
    "ext_approve_origin",
    "ext_host_call",
    // P2P / remote host governance & pivoting
    "list_paired_devices",
    "p2p_list_paired_devices",
    "revoke_paired_device",
    "p2p_revoke_device",
    "delete_paired_device",
    "list_remote_hosts",
    "p2p_list_remote_hosts",
    "remote_list_hosts",
    "delete_remote_host",
    "p2p_start_sharing",
    "p2p_stop_sharing",
    "p2p_create_pairing_ticket",
    "remote_pair_host",
    "remote_connect_host",
    "remote_disconnect_host",
    "remote_remove_host",
    "remote_rpc_call",
    // Mesh root identity, enrollment, tunnels, sync, takeover, SSH prebind & desktop media
    "mesh_init_identity",
    "mesh_create_enroll_ticket",
    "mesh_enroll_device",
    "mesh_revoke_node",
    "mesh_update_inbound_policy",
    "mesh_open_tunnel",
    "mesh_close_tunnel",
    "mesh_sync_now",
    "mesh_take_over_thread",
    "mesh_run_disk_gc",
    "mesh_configure_node_transport",
    "mesh_enroll_server_via_ssh",
    "mesh_prebind_server_ssh",
    "mesh_request_desktop_consent",
    "mesh_respond_desktop_consent",
    "mesh_downgrade_desktop_consent",
    "mesh_start_desktop_stream",
    "mesh_stop_desktop_session",
    "mesh_send_desktop_input",
    "mesh_request_desktop_keyframe",
    "mesh_emergency_kill_desktop",
    "mesh_report_physical_input",
    // Account metadata, credentials, OAuth, SSRF probe & zero-knowledge recovery vault
    "account_get_state",
    "account_probe_server",
    "account_refresh",
    "account_set_server_url",
    "account_start_google_login",
    "account_cancel_google_login",
    "account_login_email",
    "account_register_email",
    "account_dev_login",
    "account_logout",
    "account_update_profile",
    "account_revoke_session",
    "account_unlink_provider",
    "account_sync_mesh_devices",
    "account_remove_mesh_device",
    "account_backup_mesh_vault",
    "account_restore_mesh_vault",
    "account_delete_mesh_vault",
    "account_handle_auth_deep_link",
];

#[derive(Debug, Clone)]
pub enum RpcCallerContext {
    /// Local trusted caller (desktop Tauri IPC or authenticated loopback HTTP/WS `keeld`).
    Local,
    /// Remote peer via `iroh`/Mesh P2P with narrowed `DeviceScope` grants and strict firewall isolation.
    Remote { scopes: Vec<DeviceScope> },
}

pub(crate) fn parse_arg<T: DeserializeOwned>(params: &Value, keys: &[&str]) -> Result<T> {
    for key in keys {
        if let Some(v) = params.get(*key) {
            return serde_json::from_value(v.clone())
                .map_err(|e| anyhow!("invalid argument '{key}': {e}"));
        }
    }
    serde_json::from_value(params.clone())
        .map_err(|e| anyhow!("missing required argument {:?}: {e}", keys))
}

pub(crate) fn parse_opt_arg<T: DeserializeOwned>(
    params: &Value,
    keys: &[&str],
) -> Result<Option<T>> {
    for key in keys {
        if let Some(v) = params.get(*key) {
            if v.is_null() {
                return Ok(None);
            }
            return Ok(Some(
                serde_json::from_value(v.clone())
                    .map_err(|e| anyhow!("invalid argument '{key}': {e}"))?,
            ));
        }
    }
    Ok(None)
}

/// Optional request-struct parser: accepts `{ "req": {...} }`, `{}`/`null` -> `None`, or flat fields on root object.
pub(crate) fn parse_opt_req<T: DeserializeOwned>(
    params: &Value,
    keys: &[&str],
) -> Result<Option<T>> {
    for key in keys {
        if let Some(v) = params.get(*key) {
            if v.is_null() {
                return Ok(None);
            }
            return Ok(Some(
                serde_json::from_value(v.clone())
                    .map_err(|e| anyhow!("invalid argument '{key}': {e}"))?,
            ));
        }
    }
    match params {
        Value::Null => Ok(None),
        Value::Object(map) if map.is_empty() => Ok(None),
        _ => Ok(Some(
            serde_json::from_value(params.clone())
                .map_err(|e| anyhow!("invalid optional request {:?}: {e}", keys))?,
        )),
    }
}

pub(crate) fn req_str(params: &Value, keys: &[&str]) -> Result<String> {
    for key in keys {
        if let Some(s) = params.get(*key).and_then(Value::as_str) {
            return Ok(s.to_string());
        }
    }
    bail!("missing required string argument {:?}", keys)
}

pub(crate) fn opt_str(params: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = params.get(*key).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    None
}

pub(crate) fn req_bool(params: &Value, keys: &[&str]) -> Result<bool> {
    for key in keys {
        if let Some(b) = params.get(*key).and_then(Value::as_bool) {
            return Ok(b);
        }
    }
    bail!("missing required boolean argument {:?}", keys)
}

pub(crate) fn opt_bool(params: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(b) = params.get(*key).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

pub(crate) fn opt_usize(params: &Value, keys: &[&str]) -> Result<Option<usize>> {
    parse_opt_arg::<usize>(params, keys)
}

pub(crate) fn opt_i64(params: &Value, keys: &[&str]) -> Result<Option<i64>> {
    parse_opt_arg::<i64>(params, keys)
}

pub(crate) fn opt_u64(params: &Value, keys: &[&str]) -> Result<Option<u64>> {
    parse_opt_arg::<u64>(params, keys)
}

/* ── Remote Firewall Isolation Guard (`firewall: true` Local-Only Enforcement) ── */

fn canonicalize_with_existing_ancestor(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path;
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            missing_tail.push(name.to_os_string());
        }
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let mut rebuilt = canon_parent;
            for part in missing_tail.into_iter().rev() {
                rebuilt.push(part);
            }
            return Some(crate::workspace::path_guard::normalize_lexical(&rebuilt));
        }
        cursor = parent;
    }
    None
}

fn normalize_path_for_firewall(raw: &str, base_dir: Option<&str>) -> Vec<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    // Use the exact same `file://` + `#L1-L2` + `:10-20` parser as `read_local_file_preview`.
    let (clean_path, _, _) = crate::commands::store_workspace::split_path_and_lines(trimmed);
    let expanded = crate::workspace::git::expand_tilde(clean_path.trim());
    let resolved = if !expanded.is_absolute() {
        if let Some(base) = base_dir.map(str::trim).filter(|s| !s.is_empty()) {
            let (clean_base, _, _) = crate::commands::store_workspace::split_path_and_lines(base);
            crate::workspace::git::expand_tilde(clean_base.trim()).join(&expanded)
        } else {
            expanded
        }
    } else {
        expanded
    };
    let lexical = crate::workspace::path_guard::normalize_lexical(&resolved);
    let mut out = vec![lexical.clone()];
    if let Some(canon) = canonicalize_with_existing_ancestor(&lexical) {
        if canon != lexical {
            out.push(canon);
        }
    }
    out
}

fn path_matches_firewalled_root(candidate: &Path, firewalled_roots: &[PathBuf]) -> bool {
    firewalled_roots.iter().any(|root| {
        candidate == root || candidate.starts_with(root) || root.starts_with(candidate)
    })
}

pub(crate) struct FirewallSnapshot {
    repo_ids: HashSet<String>,
    repo_names_lower: HashSet<String>,
    repo_roots: Vec<PathBuf>,
    known_thread_ids: HashSet<String>,
    firewalled_thread_ids: HashSet<String>,
    firewalled_thread_slugs_lower: Vec<String>,
    firewalled_todo_refs: HashSet<String>,
    firewalled_bot_ids: HashSet<String>,
}

fn normalize_bot_ref(raw: &str) -> String {
    raw.trim().trim_start_matches('@').to_ascii_lowercase()
}

pub(crate) enum SyntheticThreadRef<'a> {
    Thread(&'a str),
    BotBoard(&'a str),
}

/// Unwrap Keel's synthetic/ephemeral thread ID formats (`review::<tid>::<uuid>`,
/// `<tid>::swarm::<worker>`, `<tid>::group::<seat>`, `side:<tid>`, `bot-board:<bot_id>`)
/// to their canonical owning DB thread ID or bot reference.
pub(crate) fn unwrap_synthetic_thread_ref(raw: &str) -> SyntheticThreadRef<'_> {
    let mut cur = raw.trim();
    for _ in 0..4 {
        if let Some((parent, _)) = cur.split_once("::swarm::") {
            cur = parent.trim();
            continue;
        }
        if let Some((parent, _)) = cur.split_once("::group::") {
            cur = parent.trim();
            continue;
        }
        if let Some(rest) = cur.strip_prefix("review::") {
            if let Some((parent, _)) = rest.split_once("::") {
                cur = parent.trim();
                continue;
            }
        }
        if let Some(rest) = cur.strip_prefix("side:") {
            cur = rest.trim();
            continue;
        }
        if let Some(rest) = cur.strip_prefix("bot-board:") {
            return SyntheticThreadRef::BotBoard(rest.trim());
        }
        break;
    }
    SyntheticThreadRef::Thread(cur)
}

impl FirewallSnapshot {
    pub(crate) fn from_store_sync(store: &crate::store::Store) -> Self {
        let mut repo_ids = HashSet::new();
        let mut repo_names_lower = HashSet::new();
        let mut repo_roots = Vec::new();
        if let Ok(repos) = store.list_repos() {
            for r in repos {
                if r.firewall {
                    repo_ids.insert(r.id);
                    repo_names_lower.insert(r.name.to_ascii_lowercase());
                    for p in normalize_path_for_firewall(&r.path, None) {
                        if !repo_roots.contains(&p) {
                            repo_roots.push(p);
                        }
                    }
                }
            }
        }

        let mut snap = Self {
            repo_ids,
            repo_names_lower,
            repo_roots,
            known_thread_ids: HashSet::new(),
            firewalled_thread_ids: HashSet::new(),
            firewalled_thread_slugs_lower: Vec::new(),
            firewalled_todo_refs: HashSet::new(),
            firewalled_bot_ids: HashSet::new(),
        };

        let thread_rows = store.list_thread_firewall_rows().unwrap_or_default();
        for (id, ..) in &thread_rows {
            snap.known_thread_ids.insert(id.clone());
        }
        let bots = store.list_shared_bot_firewall_rows().unwrap_or_default();

        // Fixed-point convergence loop (converges in <= 3 iterations): propagates repo firewall ->
        // threads -> external worktrees -> shared bots (including UI `boundRepos` metadata in
        // `description`/`config_json`) <-> bot home `thread_id` -> bot-delegated threads cleanly
        // regardless of SQL row order.
        let mut processed_fw_threads: HashSet<String> = HashSet::new();
        loop {
            let prev_threads = snap.firewalled_thread_ids.len();
            let prev_processed = processed_fw_threads.len();
            let prev_roots = snap.repo_roots.len();
            let prev_bots = snap.firewalled_bot_ids.len();

            for (bot_id, bot_handle, bot_thread_id, scope_summary, description, config_json) in &bots
            {
                let thread_fw = bot_thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_some_and(|tid| snap.firewalled_thread_ids.contains(tid));
                let scope_fw = snap.matches_scope_str(scope_summary);
                let meta = crate::bot_scheduler::parse_bot_metadata_with_config(
                    description,
                    config_json.as_deref(),
                    None,
                );
                let bound_repo_fw = meta
                    .bound_repos
                    .iter()
                    .any(|r| snap.matches_repo_ref(r) || snap.matches_path(r, None));
                if thread_fw || scope_fw || bound_repo_fw {
                    let norm_id = normalize_bot_ref(bot_id);
                    if !norm_id.is_empty() {
                        snap.firewalled_bot_ids.insert(norm_id);
                    }
                    let raw_id = bot_id.trim();
                    if !raw_id.is_empty() {
                        snap.firewalled_bot_ids.insert(raw_id.to_string());
                    }
                    let norm_handle = normalize_bot_ref(bot_handle);
                    if !norm_handle.is_empty() {
                        snap.firewalled_bot_ids.insert(norm_handle);
                    }
                    // Propagate `bot_fw -> bot.thread_id` so the firewalled bot's home thread
                    // (even if repo="global" and delegated_agent_handle=None) is protected too.
                    if let Some(tid) = bot_thread_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        snap.firewalled_thread_ids.insert(tid.to_string());
                    }
                }
            }

            for (id, slug, repo, wt_opt, delegated_handle, tainted) in &thread_rows {
                if processed_fw_threads.contains(id) {
                    continue;
                }
                let is_fw = snap.firewalled_thread_ids.contains(id)
                    || *tainted
                    || snap.matches_repo_ref(repo)
                    || wt_opt.as_deref().is_some_and(|wt| snap.matches_path(wt, None))
                    || delegated_handle
                        .as_deref()
                        .is_some_and(|h| snap.is_bot_firewalled(h));
                if is_fw {
                    snap.firewalled_thread_ids.insert(id.clone());
                    processed_fw_threads.insert(id.clone());
                    let clean_slug = slug.trim().to_ascii_lowercase();
                    if clean_slug.len() >= 4
                        && !snap.firewalled_thread_slugs_lower.contains(&clean_slug)
                    {
                        snap.firewalled_thread_slugs_lower.push(clean_slug);
                    }
                    if let Some(wt) = wt_opt.as_deref() {
                        for p in normalize_path_for_firewall(wt, None) {
                            if !snap.repo_roots.contains(&p) {
                                snap.repo_roots.push(p);
                            }
                        }
                    }
                }
            }

            if snap.firewalled_thread_ids.len() == prev_threads
                && processed_fw_threads.len() == prev_processed
                && snap.repo_roots.len() == prev_roots
                && snap.firewalled_bot_ids.len() == prev_bots
            {
                break;
            }
        }

        // Preload firewalled/tainted bot todos (including todos owned by firewalled bots!) in ONE SQL query.
        if let Ok(todos) = store.list_bot_todo_firewall_rows() {
            for (id, seq, bot_id, bot_handle, thread_id, repo_id, tainted) in todos {
                let is_fw = tainted
                    || snap.is_thread_firewalled(&thread_id)
                    || snap.is_bot_firewalled(&bot_id)
                    || snap.is_bot_firewalled(&bot_handle)
                    || repo_id
                        .as_deref()
                        .is_some_and(|r| snap.matches_repo_ref(r));
                if is_fw {
                    snap.firewalled_todo_refs.insert(id);
                    snap.firewalled_todo_refs.insert(seq.to_string());
                    snap.firewalled_todo_refs.insert(format!("#{seq}"));
                }
            }
        }

        snap
    }

    pub(crate) async fn load_async(kernel: &Arc<KernelServices>) -> Self {
        let store = kernel.store.clone();
        tokio::task::spawn_blocking(move || Self::from_store_sync(&store))
            .await
            .unwrap_or_else(|_| Self {
                repo_ids: HashSet::new(),
                repo_names_lower: HashSet::new(),
                repo_roots: Vec::new(),
                known_thread_ids: HashSet::new(),
                firewalled_thread_ids: HashSet::new(),
                firewalled_thread_slugs_lower: Vec::new(),
                firewalled_todo_refs: HashSet::new(),
                firewalled_bot_ids: HashSet::new(),
            })
    }

    /// Returns true if an event carries a persistent DB `threadId` not present in `known_thread_ids`
    /// (unwrapping synthetic `review::`/`::swarm::`/`::group::`/`side:` forms to their base thread ID)
    /// so unseen out-of-process threads force an immediate fail-closed refresh without per-delta
    /// SQLite reloads during known Swarm/review/sidechat/bot-board streams.
    pub(crate) fn has_unknown_thread_in_event(&self, payload: &Value) -> bool {
        let check_tid = |tid: &str| -> bool {
            let trimmed = tid.trim();
            if trimmed.is_empty() {
                return false;
            }
            match unwrap_synthetic_thread_ref(trimmed) {
                SyntheticThreadRef::BotBoard(_) => false,
                SyntheticThreadRef::Thread(base) => {
                    !base.is_empty() && !self.known_thread_ids.contains(base)
                }
            }
        };
        let check_obj = |obj: &Value| -> bool {
            for key in [
                "threadId",
                "thread_id",
                "childThreadId",
                "child_thread_id",
                "parentThreadId",
                "parent_thread_id",
                "sourceThreadId",
                "source_thread_id",
                "targetThreadId",
                "target_thread_id",
            ] {
                if let Some(tid) = obj.get(key).and_then(Value::as_str) {
                    if check_tid(tid) {
                        return true;
                    }
                }
            }
            false
        };
        if check_obj(payload) {
            return true;
        }
        for nested_key in [
            "todo",
            "thread",
            "childThread",
            "card",
            "item",
            "questionSet",
            "detail",
        ] {
            if let Some(nested) = payload.get(nested_key) {
                if check_obj(nested) {
                    return true;
                }
                if matches!(nested_key, "thread" | "childThread") {
                    if let Some(id_str) = nested.get("id").and_then(Value::as_str) {
                        if check_tid(id_str) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn is_empty(&self) -> bool {
        self.repo_ids.is_empty()
            && self.repo_roots.is_empty()
            && self.firewalled_thread_ids.is_empty()
            && self.firewalled_todo_refs.is_empty()
            && self.firewalled_bot_ids.is_empty()
    }

    pub(crate) fn matches_repo_ref(&self, raw: &str) -> bool {
        let trimmed = raw.trim();
        !trimmed.is_empty()
            && (self.repo_ids.contains(trimmed)
                || self.repo_names_lower.contains(&trimmed.to_ascii_lowercase()))
    }

    fn matches_scope_str(&self, scope: &str) -> bool {
        if self.repo_ids.is_empty() && self.repo_names_lower.is_empty() {
            return false;
        }
        let lower = scope.to_ascii_lowercase();
        for tok in lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '.')
            .filter(|s| !s.is_empty())
        {
            if self.repo_names_lower.contains(tok) {
                return true;
            }
        }
        for id in &self.repo_ids {
            if !id.is_empty() && scope.contains(id.as_str()) {
                return true;
            }
        }
        false
    }

    fn matches_memory_item(&self, mem: &AgentMemoryItem) -> bool {
        if mem
            .source_repo
            .as_deref()
            .is_some_and(|r| self.matches_repo_ref(r))
            || mem
                .target_repo
                .as_deref()
                .is_some_and(|r| self.matches_repo_ref(r))
        {
            return true;
        }
        for repo in crate::acp::memory_policy::extract_memory_repos(mem) {
            if self.matches_repo_ref(&repo) {
                return true;
            }
        }
        self.matches_scope_str(&mem.scope)
    }

    fn matches_path(&self, raw: &str, base_dir: Option<&str>) -> bool {
        if self.repo_roots.is_empty() {
            return false;
        }
        normalize_path_for_firewall(raw, base_dir)
            .iter()
            .any(|p| path_matches_firewalled_root(p, &self.repo_roots))
    }

    pub(crate) fn is_thread_firewalled(&self, thread_id: &str) -> bool {
        let tid = thread_id.trim();
        if tid.is_empty() {
            return false;
        }
        if self.firewalled_thread_ids.contains(tid) {
            return true;
        }
        match unwrap_synthetic_thread_ref(tid) {
            SyntheticThreadRef::Thread(base) => {
                !base.is_empty() && self.firewalled_thread_ids.contains(base)
            }
            SyntheticThreadRef::BotBoard(bot_ref) => self.is_bot_firewalled(bot_ref),
        }
    }

    fn is_todo_firewalled(&self, todo_ref: &str) -> bool {
        let clean = todo_ref.trim();
        if clean.is_empty() {
            return false;
        }
        if self.firewalled_todo_refs.contains(clean) {
            return true;
        }
        // Mirror `store::bot_todos::parse_todo_ref` so non-canonical numeric refs
        // like `"01"`, `"# 1"`, `"#01"` can never bypass set membership.
        let stripped = clean.strip_prefix('#').unwrap_or(clean).trim();
        if !stripped.is_empty() && stripped.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(seq) = stripped.parse::<i64>() {
                if seq > 0 && self.firewalled_todo_refs.contains(&seq.to_string()) {
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn is_bot_firewalled(&self, bot_ref: &str) -> bool {
        let clean = bot_ref.trim();
        if clean.is_empty() {
            return false;
        }
        let norm = normalize_bot_ref(clean);
        self.firewalled_bot_ids.contains(clean)
            || (!norm.is_empty() && self.firewalled_bot_ids.contains(&norm))
    }

    fn text_mentions_firewalled_entity(&self, text: &str) -> bool {
        if self.is_empty() || text.is_empty() {
            return false;
        }
        for tid in &self.firewalled_thread_ids {
            if !tid.is_empty() && text.contains(tid.as_str()) {
                return true;
            }
        }
        for root in &self.repo_roots {
            let rs = root.to_string_lossy();
            if !rs.is_empty() && text.contains(rs.as_ref()) {
                return true;
            }
        }
        let lower = text.to_ascii_lowercase();
        for name in &self.repo_names_lower {
            if name.len() >= 3 && lower.contains(name.as_str()) {
                return true;
            }
        }
        for slug in &self.firewalled_thread_slugs_lower {
            if slug.len() >= 4 && lower.contains(slug.as_str()) {
                return true;
            }
        }
        false
    }
}

#[derive(Default)]
struct IndirectFirewallLookups {
    request_ids: Vec<String>,
    session_ids: Vec<String>,
    session_keys: Vec<String>,
    question_set_ids: Vec<String>,
    finding_ids: Vec<String>,
    annotation_ids: Vec<String>,
    memory_ids: Vec<String>,
}

fn find_sibling_base_dir(obj: &serde_json::Map<String, Value>) -> Option<&str> {
    for key in [
        "baseDir",
        "base_dir",
        "repoRoot",
        "repo_root",
        "cwd",
        "repoPath",
        "repo_path",
        "rootPath",
        "root_path",
        "worktreePath",
        "worktree_path",
    ] {
        if let Some(s) = obj.get(key).and_then(Value::as_str).map(str::trim) {
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn inspect_params_recursive(
    fw: &FirewallSnapshot,
    method: &str,
    val: &Value,
    depth: usize,
    lookups: &mut IndirectFirewallLookups,
) -> Result<()> {
    if depth > 6 {
        return Ok(());
    }
    // Check `workspace_watch_stop` wildcard ABOVE `match val` so `params: null` / `[]` / `{}`
    // are ALL blocked when firewalled repos exist.
    if depth == 0 && method == "workspace_watch_stop" && !fw.is_empty() {
        let has_repo = val
            .as_object()
            .and_then(|obj| obj.get("repoPath").or_else(|| obj.get("repo_path")))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if !has_repo {
            bail!("FIREWALL_LOCAL_ONLY: wildcard workspace_watch_stop is forbidden remotely while firewalled repositories exist");
        }
    }
    // Prevent remote `set_acp_config_option` with omitted/empty `threadId` from falling back to
    // `allow_any_thread = true` and mutating a live firewalled ACP session.
    // Match ONLY camelCase `"threadId"` (SetAcpConfigRequest's exact serde field) so snake_case
    // `"thread_id"` cannot pass this guard and silently deserialize to `None`.
    if depth == 0 && method == "set_acp_config_option" && !fw.is_empty() {
        let req_obj = val
            .as_object()
            .and_then(|o| o.get("req").and_then(Value::as_object).or(Some(o)));
        let has_thread = req_obj
            .and_then(|o| o.get("threadId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if !has_thread {
            bail!("FIREWALL_LOCAL_ONLY: remote set_acp_config_option requires an explicit non-firewalled threadId while firewalled repositories exist");
        }
    }
    match val {
        Value::Array(arr) => {
            for item in arr {
                inspect_params_recursive(fw, method, item, depth + 1, lookups)?;
            }
            return Ok(());
        }
        Value::Object(obj) => {
            let sibling_base = find_sibling_base_dir(obj);
            for (k, v) in obj {
                match k.as_str() {
                    "repoId" | "repo_id" | "repo" | "sourceRepo" | "source_repo"
                    | "targetRepo" | "target_repo" => {
                        if let Some(s) = v.as_str() {
                            if fw.matches_repo_ref(s) || fw.matches_path(s, None) {
                                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled repository '{s}' is forbidden");
                            }
                        }
                    }
                    "scope" => {
                        if let Some(s) = v.as_str() {
                            if fw.matches_scope_str(s) {
                                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled scope is forbidden");
                            }
                        }
                    }
                    "threadId"
                    | "thread_id"
                    | "childThreadId"
                    | "child_thread_id"
                    | "parentThreadId"
                    | "parent_thread_id"
                    | "sourceThreadId"
                    | "source_thread_id"
                    | "targetThreadId"
                    | "target_thread_id" => {
                        if let Some(tid) = v.as_str() {
                            if fw.is_thread_firewalled(tid) {
                                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled thread '{tid}' is forbidden");
                            }
                        }
                    }
                    "id" => {
                        if let Some(id_str) = v.as_str() {
                            match method {
                                "create_thread" | "save_thread" => {
                                    if fw.is_thread_firewalled(id_str) {
                                        bail!("FIREWALL_LOCAL_ONLY: remote mutation of firewalled thread '{id_str}' is forbidden");
                                    }
                                }
                                "resolve_document_annotation" | "delete_document_annotation" => {
                                    lookups.annotation_ids.push(id_str.to_string());
                                }
                                "upsert_memory" => {
                                    lookups.memory_ids.push(id_str.to_string());
                                }
                                _ => {}
                            }
                        }
                    }
                    "todoRef" | "todo_ref" | "todoId" | "todo_id" => {
                        if let Some(tref) = v.as_str() {
                            if method == "mark_bot_todo_deliverable_read"
                                && tref.trim().eq_ignore_ascii_case("all")
                                && !fw.is_empty()
                            {
                                bail!("FIREWALL_LOCAL_ONLY: wildcard 'all' todo update is forbidden remotely while firewalled repositories exist");
                            }
                            if fw.is_todo_firewalled(tref) {
                                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled todo '{tref}' is forbidden");
                            }
                        }
                    }
                    "botId"
                    | "bot_id"
                    | "assigneeBotId"
                    | "assignee_bot_id"
                    | "agentHandle"
                    | "agent_handle"
                    | "delegatedAgentHandle"
                    | "delegated_agent_handle"
                    | "mention"
                    | "targetBot"
                    | "target_bot"
                    | "handle" => {
                        if let Some(bid) = v.as_str() {
                            if fw.is_bot_firewalled(bid) {
                                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled bot '{bid}' is forbidden");
                            }
                        }
                    }
                    "requestId" | "request_id" => {
                        if let Some(rid) = v.as_str() {
                            lookups.request_ids.push(rid.to_string());
                        }
                    }
                    "sessionId" | "session_id" => {
                        if let Some(sid) = v.as_str() {
                            lookups.session_ids.push(sid.to_string());
                        }
                    }
                    "sessionKey" | "session_key" => {
                        if let Some(skey) = v.as_str() {
                            if fw.text_mentions_firewalled_entity(skey) {
                                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled PTY session is forbidden");
                            }
                            lookups.session_keys.push(skey.to_string());
                        }
                    }
                    "questionSetId" | "question_set_id" => {
                        if let Some(qid) = v.as_str() {
                            lookups.question_set_ids.push(qid.to_string());
                        }
                    }
                    "findingId" | "finding_id" => {
                        if let Some(fid) = v.as_str() {
                            lookups.finding_ids.push(fid.to_string());
                        }
                    }
                    "memoryId" | "memory_id" => {
                        if let Some(mid) = v.as_str() {
                            lookups.memory_ids.push(mid.to_string());
                        }
                    }
                    "path" | "filePath" | "file_path" => {
                        if let Some(p) = v.as_str() {
                            if fw.matches_path(p, sibling_base) {
                                bail!("FIREWALL_LOCAL_ONLY: remote filesystem access inside firewalled repository is forbidden");
                            }
                            // For relative paths with no sibling anchor on path-reading/writing RPCs,
                            // check directly against firewalled roots (defense-in-depth alongside root exclusion).
                            if sibling_base.is_none()
                                && !fw.repo_roots.is_empty()
                                && matches!(
                                    method,
                                    "read_local_file"
                                        | "read_image_preview"
                                        | "workspace_write_file"
                                        | "workspace_write_file_with_etag"
                                        | "workspace_file_symbols"
                                )
                            {
                                let (clean, _, _) =
                                    crate::commands::store_workspace::split_path_and_lines(p);
                                let expanded = crate::workspace::git::expand_tilde(clean.trim());
                                if !expanded.is_absolute() {
                                    bail!("FIREWALL_LOCAL_ONLY: remote relative path requires an explicit non-firewalled base directory");
                                }
                            }
                        }
                    }
                    "repoPath"
                    | "repo_path"
                    | "rootPath"
                    | "root_path"
                    | "repoRoot"
                    | "repo_root"
                    | "worktreePath"
                    | "worktree_path"
                    | "cwd"
                    | "baseDir"
                    | "base_dir"
                    | "parentDir"
                    | "parent_dir"
                    | "mailboxPath"
                    | "mailbox_path" => {
                        if let Some(p) = v.as_str() {
                            if fw.matches_path(p, None) {
                                bail!("FIREWALL_LOCAL_ONLY: remote filesystem access inside firewalled repository is forbidden");
                            }
                        }
                    }
                    "paths" => {
                        if let Some(arr) = v.as_array() {
                            for item in arr {
                                if let Some(p) = item.as_str() {
                                    if fw.matches_path(p, sibling_base) {
                                        bail!("FIREWALL_LOCAL_ONLY: remote path inspection inside firewalled repository is forbidden");
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if v.is_object() || v.is_array() {
                    inspect_params_recursive(fw, method, v, depth + 1, lookups)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

async fn inspect_params_for_firewall_async(
    kernel: &Arc<KernelServices>,
    fw: &FirewallSnapshot,
    method: &str,
    params: &Value,
) -> Result<()> {
    let mut lookups = IndirectFirewallLookups::default();
    inspect_params_recursive(fw, method, params, 0, &mut lookups)?;

    if fw.is_empty() {
        return Ok(());
    }

    // 1. Validate `requestId` against in-memory `PendingApprovalsRegistry`.
    for rid in &lookups.request_ids {
        if let Some(ev) = kernel.pending_approvals.lookup(rid) {
            if fw.is_thread_firewalled(&ev.thread_id) {
                bail!("FIREWALL_LOCAL_ONLY: remote permission response for firewalled thread is forbidden");
            }
        }
    }

    // 2. Validate `sessionId` against live ACP sessions.
    if !lookups.session_ids.is_empty() {
        let sessions = kernel.acp.list_sessions().await;
        for sid in &lookups.session_ids {
            if let Some(sess) = sessions.iter().find(|s| s.session_id == *sid) {
                if fw.is_thread_firewalled(&sess.thread_id) || fw.matches_path(&sess.cwd, None) {
                    bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled ACP session '{sid}' is forbidden");
                }
            }
        }
    }

    // 3. Validate `sessionKey` against live PTY sessions.
    if !lookups.session_keys.is_empty() {
        let ptys = kernel.workspace.pty_list();
        for skey in &lookups.session_keys {
            if let Some(pty) = ptys.iter().find(|p| p.session_key == *skey) {
                if fw.matches_path(&pty.cwd, None) {
                    bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled PTY session '{skey}' is forbidden");
                }
            }
        }
    }

    // 4. Validate DB-backed indirect IDs in a single `spawn_blocking` batch.
    if !lookups.question_set_ids.is_empty()
        || !lookups.finding_ids.is_empty()
        || !lookups.annotation_ids.is_empty()
        || !lookups.memory_ids.is_empty()
    {
        let store = kernel.store.clone();
        let q_ids = lookups.question_set_ids;
        let f_ids = lookups.finding_ids;
        let a_ids = lookups.annotation_ids;
        let m_ids = lookups.memory_ids;
        let (q_rows, f_rows, a_rows, m_rows) = tokio::task::spawn_blocking(move || {
            let mut qs = Vec::new();
            for qid in q_ids {
                if let Ok(Some(pair)) = store.lookup_structured_question_thread_id(&qid) {
                    qs.push(pair);
                }
            }
            let mut fs = Vec::new();
            for fid in f_ids {
                if let Ok(Some(tid)) = store.lookup_ai_review_finding_thread_id(&fid) {
                    fs.push(tid);
                }
            }
            let mut ans = Vec::new();
            for aid in a_ids {
                if let Ok(Some(tid)) = store.lookup_document_annotation_thread_id(&aid) {
                    ans.push(tid);
                }
            }
            let mut mems = Vec::new();
            for mid in m_ids {
                if let Ok(Some(mem)) = store.get_memory(&mid) {
                    mems.push(mem);
                }
            }
            (qs, fs, ans, mems)
        })
        .await
        .map_err(|e| anyhow!("firewall lookup failed: {e}"))?;

        for (tid, todo_opt) in q_rows {
            if fw.is_thread_firewalled(&tid)
                || todo_opt.as_deref().is_some_and(|t| fw.is_todo_firewalled(t))
            {
                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled structured question is forbidden");
            }
        }
        for tid in f_rows {
            if fw.is_thread_firewalled(&tid) {
                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled AI review finding is forbidden");
            }
        }
        for tid in a_rows {
            if fw.is_thread_firewalled(&tid) {
                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled document annotation is forbidden");
            }
        }
        for mem in m_rows {
            if fw.matches_memory_item(&mem) {
                bail!("FIREWALL_LOCAL_ONLY: remote access to firewalled memory is forbidden");
            }
        }
    }

    Ok(())
}

fn redact_remote_settings(val: &mut Value) {
    let Some(obj) = val.as_object_mut() else {
        return;
    };
    obj.remove("updateGiteaToken");
    obj.remove("pushWebhookUrl");
    if let Some(overrides) = obj.get_mut("acpOverrides").and_then(Value::as_object_mut) {
        for entry in overrides.values_mut() {
            if let Some(eobj) = entry.as_object_mut() {
                if let Some(env_map) = eobj.get_mut("env").and_then(Value::as_object_mut) {
                    env_map.clear();
                }
            }
        }
    }
    if let Some(agents) = obj.get_mut("customAcpAgents").and_then(Value::as_array_mut) {
        for agent in agents {
            if let Some(aobj) = agent.as_object_mut() {
                if let Some(env_map) = aobj.get_mut("env").and_then(Value::as_object_mut) {
                    env_map.clear();
                }
            }
        }
    }
}

fn json_item_is_firewalled_thread(fw: &FirewallSnapshot, t: &Value) -> bool {
    let id_fw = t
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|tid| fw.is_thread_firewalled(tid));
    let repo_fw = t
        .get("repo")
        .and_then(Value::as_str)
        .is_some_and(|r| fw.matches_repo_ref(r));
    let wt_fw = t
        .get("worktreePath")
        .or_else(|| t.get("worktree_path"))
        .and_then(Value::as_str)
        .is_some_and(|wt| fw.matches_path(wt, None));
    id_fw || repo_fw || wt_fw
}

fn json_item_touches_firewall(fw: &FirewallSnapshot, item: &Value) -> bool {
    if fw.is_empty() {
        return false;
    }
    if item
        .get("firewallTainted")
        .or_else(|| item.get("firewall_tainted"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    for key in [
        "threadId",
        "thread_id",
        "childThreadId",
        "child_thread_id",
        "parentThreadId",
        "parent_thread_id",
        "sourceThreadId",
        "source_thread_id",
        "targetThreadId",
        "target_thread_id",
    ] {
        if item
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|tid| fw.is_thread_firewalled(tid))
        {
            return true;
        }
    }
    for key in [
        "repoId",
        "repo_id",
        "repo",
        "sourceRepo",
        "targetRepo",
        "targetRepoId",
        "target_repo_id",
    ] {
        if item
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|r| fw.matches_repo_ref(r) || fw.matches_path(r, None))
        {
            return true;
        }
    }
    for key in [
        "cwd",
        "path",
        "repoPath",
        "repo_path",
        "worktreePath",
        "worktree_path",
    ] {
        if item
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|p| fw.matches_path(p, None))
        {
            return true;
        }
    }
    for key in ["todoId", "todo_id"] {
        if item
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|t| fw.is_todo_firewalled(t))
        {
            return true;
        }
    }
    for key in ["botId", "bot_id", "targetBotId", "target_bot_id", "handle"] {
        if item
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|b| fw.is_bot_firewalled(b))
        {
            return true;
        }
    }
    for key in ["scope", "scopeSummary", "scope_summary"] {
        if item
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| fw.matches_scope_str(s))
        {
            return true;
        }
    }
    if item
        .get("sessionKey")
        .or_else(|| item.get("session_key"))
        .and_then(Value::as_str)
        .is_some_and(|s| fw.text_mentions_firewalled_entity(s))
    {
        return true;
    }
    false
}

/// O(1) in-memory event suppression predicate using a preloaded `FirewallSnapshot`.
pub(crate) fn should_suppress_remote_event_with_snapshot(
    fw: &FirewallSnapshot,
    event: &str,
    payload: &Value,
) -> bool {
    if payload
        .get("firewallTainted")
        .or_else(|| payload.get("firewall_tainted"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    if fw.is_empty() {
        return false;
    }
    if json_item_touches_firewall(fw, payload) {
        return true;
    }
    // Check nested payload wrappers used by `todo:updated`, `qa:questions_*`,
    // `orchestration:handoff_created`, `orchestration:child_update`, `workspace:files_changed`.
    for nested_key in [
        "todo",
        "thread",
        "childThread",
        "card",
        "item",
        "questionSet",
        "detail",
    ] {
        if let Some(nested) = payload.get(nested_key) {
            if json_item_touches_firewall(fw, nested) {
                return true;
            }
            if matches!(nested_key, "thread" | "childThread")
                && json_item_is_firewalled_thread(fw, nested)
            {
                return true;
            }
            if nested_key == "todo"
                && nested
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| fw.is_todo_firewalled(id))
            {
                return true;
            }
        }
    }
    if event == "workspace:files_changed" {
        for paths_key in ["changedPaths", "paths"] {
            if let Some(paths) = payload.get(paths_key).and_then(Value::as_array) {
                if paths
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|p| fw.matches_path(p, None))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Predicate used by one-off checks and tests to verify live event firewall suppression.
pub async fn should_suppress_remote_event(
    kernel: &Arc<KernelServices>,
    event: &str,
    payload: &Value,
) -> bool {
    if payload
        .get("firewallTainted")
        .or_else(|| payload.get("firewall_tainted"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    let fw = FirewallSnapshot::load_async(kernel).await;
    should_suppress_remote_event_with_snapshot(&fw, event, payload)
}

/// Redacts secrets and filters firewalled repositories, threads, todos, memories, sessions,
/// approvals, and diagnostic artifacts from remote bulk listing responses in O(1) per item.
fn filter_remote_firewall_response(
    fw: &FirewallSnapshot,
    method: &str,
    mut value: Value,
) -> Value {
    match method {
        "get_settings" => {
            redact_remote_settings(&mut value);
        }
        "list_repos" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|r| !r.get("firewall").and_then(Value::as_bool).unwrap_or(false));
            }
        }
        "list_threads" | "list_child_threads" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|t| !json_item_is_firewalled_thread(fw, t));
            }
        }
        "bootstrap_state" => {
            if let Some(obj) = value.as_object_mut() {
                if let Some(settings) = obj.get_mut("settings") {
                    redact_remote_settings(settings);
                }
                if let Some(repos) = obj.get_mut("repos").and_then(Value::as_array_mut) {
                    repos.retain(|r| !r.get("firewall").and_then(Value::as_bool).unwrap_or(false));
                }
                if let Some(projects) = obj.get_mut("projects").and_then(Value::as_array_mut) {
                    projects.retain(|t| !json_item_is_firewalled_thread(fw, t));
                }
            }
        }
        "list_bot_todos" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|todo| !json_item_touches_firewall(fw, todo));
            }
        }
        "search_all_messages" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|hit| !json_item_touches_firewall(fw, hit));
            }
        }
        "query_memories" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|mem| {
                    if let Ok(parsed) = serde_json::from_value::<AgentMemoryItem>(mem.clone()) {
                        !fw.matches_memory_item(&parsed)
                    } else {
                        !json_item_touches_firewall(fw, mem)
                    }
                });
            }
        }
        "list_shared_bots" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|bot| {
                    let id_fw = bot
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| fw.is_bot_firewalled(id));
                    !id_fw && !json_item_touches_firewall(fw, bot)
                });
            }
        }
        "bot_scheduler_status" => {
            if !fw.is_empty() {
                if let Some(obj) = value.as_object_mut() {
                    if let Some(active) = obj.get_mut("activeBotIds").and_then(Value::as_array_mut) {
                        active.retain(|id| {
                            id.as_str().map(|s| !fw.is_bot_firewalled(s)).unwrap_or(true)
                        });
                        let new_len = active.len();
                        obj.insert("activeRunCount".to_string(), Value::from(new_len));
                    }
                    if let Some(fired) = obj
                        .get_mut("lastFiredMinute")
                        .and_then(Value::as_object_mut)
                    {
                        fired.retain(|k, _| !fw.is_bot_firewalled(k));
                    }
                    if !fw.firewalled_bot_ids.is_empty() {
                        obj.insert("scheduledBotCount".to_string(), Value::from(0));
                        obj.insert("totalRunsTriggered".to_string(), Value::from(0));
                    }
                }
            }
        }
        "get_acp_config_options" | "set_acp_config_option" => {
            if let Some(obj) = value.as_object_mut() {
                let tid_is_fw = obj
                    .get("threadId")
                    .and_then(Value::as_str)
                    .is_some_and(|tid| {
                        tid == "__remote_no_thread__" || fw.is_thread_firewalled(tid)
                    });
                if tid_is_fw {
                    obj.insert("threadId".to_string(), Value::Null);
                    obj.insert("sessionId".to_string(), Value::Null);
                }
            }
        }
        "mark_bot_todo_deliverable_read" => {
            if let Some(obj) = value.as_object_mut() {
                if let Some(arr) = obj.get_mut("updatedTodos").and_then(Value::as_array_mut) {
                    arr.retain(|todo| !json_item_touches_firewall(fw, todo));
                }
            }
        }
        "get_pending_approvals"
        | "list_pending_structured_questions"
        | "list_acp_sessions"
        | "pty_list"
        | "list_thread_flags"
        | "security_list_audit_log"
        | "hooks_list_recent_runs"
        | "list_permission_rules"
        | "list_lifecycle_hooks"
        | "list_bot_runs" => {
            if let Some(arr) = value.as_array_mut() {
                arr.retain(|item| !json_item_touches_firewall(fw, item));
            }
        }
        "get_starter_prompts" => {
            if !fw.is_empty() {
                if let Some(obj) = value.as_object_mut() {
                    if let Some(items) = obj.get_mut("items").and_then(Value::as_array_mut) {
                        items.retain(|p| {
                            if json_item_touches_firewall(fw, p) {
                                return false;
                            }
                            for text_key in ["title", "meta", "prompt", "tag"] {
                                if p.get(text_key)
                                    .and_then(Value::as_str)
                                    .is_some_and(|txt| fw.text_mentions_firewalled_entity(txt))
                                {
                                    return false;
                                }
                            }
                            true
                        });
                    }
                    if obj
                        .get("contextHint")
                        .and_then(Value::as_str)
                        .is_some_and(|hint| fw.text_mentions_firewalled_entity(hint))
                    {
                        obj.remove("contextHint");
                    }
                }
            }
        }
        "get_runtime_diagnostics" => {
            if !fw.is_empty() {
                if let Some(obj) = value.as_object_mut() {
                    if let Some(logs) = obj.get_mut("recentLogs").and_then(Value::as_array_mut) {
                        logs.retain(|entry| {
                            let msg_fw = entry
                                .get("message")
                                .and_then(Value::as_str)
                                .is_some_and(|m| fw.text_mentions_firewalled_entity(m));
                            let target_fw = entry
                                .get("target")
                                .and_then(Value::as_str)
                                .is_some_and(|t| fw.text_mentions_firewalled_entity(t));
                            !msg_fw && !target_fw
                        });
                    }
                    if let Some(sessions) =
                        obj.get_mut("acpSessions").and_then(Value::as_array_mut)
                    {
                        sessions.retain(|s| !json_item_touches_firewall(fw, s));
                    }
                    if let Some(ptys) = obj.get_mut("ptySessions").and_then(Value::as_array_mut) {
                        ptys.retain(|p| !json_item_touches_firewall(fw, p));
                    }
                    if let Some(instances) = obj
                        .get_mut("managedInstances")
                        .and_then(Value::as_array_mut)
                    {
                        instances.retain(|inst| {
                            !inst
                                .get("repoRoot")
                                .and_then(Value::as_str)
                                .is_some_and(|p| fw.matches_path(p, None))
                        });
                    }
                    obj.insert("lastSelfCheck".to_string(), Value::Null);
                }
            }
        }
        "workspace_watch_status" | "workspace_watch_start" | "workspace_watch_stop" => {
            if !fw.is_empty() {
                if let Some(obj) = value.as_object_mut() {
                    let mut remaining_paths = 0usize;
                    if let Some(paths) = obj.get_mut("watchedPaths").and_then(Value::as_array_mut) {
                        paths.retain(|p| {
                            p.as_str().map(|s| !fw.matches_path(s, None)).unwrap_or(true)
                        });
                        remaining_paths = paths.len();
                    }
                    let mut recomputed_events = 0u64;
                    if let Some(repos) = obj.get_mut("repos").and_then(Value::as_array_mut) {
                        repos.retain(|r| !json_item_touches_firewall(fw, r));
                        for r in repos.iter() {
                            if let Some(n) = r.get("eventsEmitted").and_then(Value::as_u64) {
                                recomputed_events = recomputed_events.saturating_add(n);
                            }
                        }
                    }
                    obj.insert("active".to_string(), Value::Bool(remaining_paths > 0));
                    obj.insert(
                        "totalEventsEmitted".to_string(),
                        Value::from(recomputed_events),
                    );
                }
            }
        }
        _ => {}
    }
    value
}

/// Unified Control Plane RPC Dispatcher (`ControlPlaneRpc`).
///
/// Serves desktop Tauri commands, loopback HTTP/WS `keeld`, and remote `iroh` P2P peers
/// from a single canonical method registry with global write idempotency and strict remote security boundaries.
pub struct ControlPlaneRpc;

impl ControlPlaneRpc {
    pub fn registered_methods() -> &'static [&'static str] {
        CONTROL_PLANE_METHODS
    }

    pub fn is_registered(method: &str) -> bool {
        CONTROL_PLANE_METHODS.contains(&method)
    }

    pub fn is_remote_local_only(method: &str) -> bool {
        REMOTE_LOCAL_ONLY_METHODS.contains(&method)
    }

    /// Dispatch a local owner call without idempotency deduplication.
    pub async fn dispatch_local(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        Self::dispatch_with_context(kernel, method, params, &RpcCallerContext::Local, None).await
    }

    /// Dispatch a local owner call with optional `X-Keel-Idempotency-Key` write deduplication.
    pub async fn dispatch_local_with_idempotency(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
        idempotency_key: Option<&str>,
    ) -> Result<Value> {
        Self::dispatch_with_context(
            kernel,
            method,
            params,
            &RpcCallerContext::Local,
            idempotency_key,
        )
        .await
    }

    /// Dispatch a remote `iroh` / Mesh peer call with strict `DeviceScope`, local-only blocklist,
    /// and `firewall: true` isolation guards.
    pub async fn dispatch_remote(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
        caller_scopes: &[DeviceScope],
    ) -> Result<Value> {
        let ctx = RpcCallerContext::Remote {
            scopes: caller_scopes.to_vec(),
        };
        Self::dispatch_with_context(kernel, method, params, &ctx, None).await
    }

    pub async fn dispatch_with_context(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
        caller: &RpcCallerContext,
        idempotency_key: Option<&str>,
    ) -> Result<Value> {
        let mut remote_firewall: Option<FirewallSnapshot> = None;
        let is_remote = matches!(caller, RpcCallerContext::Remote { .. });

        if let RpcCallerContext::Remote { scopes } = caller {
            if Self::is_remote_local_only(method) {
                bail!(
                    "FORBIDDEN_REMOTE_LOCAL_ONLY: method '{}' is restricted to local host callers",
                    method
                );
            }
            let needed = required_scope_for_method(method);
            if !scopes.contains(&needed) {
                bail!(
                    "FORBIDDEN: method '{}' requires scope '{:?}'",
                    method,
                    needed
                );
            }
            let fw = FirewallSnapshot::load_async(kernel).await;
            inspect_params_for_firewall_async(kernel, &fw, method, &params).await?;
            remote_firewall = Some(fw);
        }

        // Global control-plane write idempotency (1024 slots, 120s TTL).
        // Security checks ALWAYS run before consulting the idempotency cache so revoked/firewalled
        // callers can never bypass enforcement by replaying a cached key.
        let clean_idem = idempotency_key
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(raw_key) = clean_idem {
            if raw_key.len() > MAX_IDEMPOTENCY_KEY_LEN {
                bail!(
                    "invalid argument 'idempotencyKey': exceeds maximum length of {MAX_IDEMPOTENCY_KEY_LEN} bytes"
                );
            }
        }
        let leader_guard = if let Some(raw_key) = clean_idem {
            if is_write_rpc_method(method) {
                let caller_tag = match caller {
                    RpcCallerContext::Local => "local",
                    RpcCallerContext::Remote { .. } => "remote",
                };
                let scoped = scoped_idempotency_key(caller_tag, method, raw_key);
                match kernel.idempotency.acquire(&scoped).await {
                    IdempotencyAcquire::Cached(val) => {
                        return Ok(match remote_firewall {
                            Some(ref fw) => filter_remote_firewall_response(fw, method, val),
                            None => val,
                        });
                    }
                    IdempotencyAcquire::Leader(guard) => Some(guard),
                }
            } else {
                None
            }
        } else {
            None
        };

        let result = Self::route_to_domain(kernel, method, params, is_remote).await;

        match result {
            Ok(val) => {
                if let Some(guard) = leader_guard {
                    guard.complete(val.clone());
                }
                Ok(match remote_firewall {
                    Some(ref fw) => filter_remote_firewall_response(fw, method, val),
                    None => val,
                })
            }
            Err(err) => {
                // Dropping `leader_guard` without calling `complete()` removes the in-flight slot
                // and allows waiting retries to re-elect a leader cleanly.
                drop(leader_guard);
                Err(err)
            }
        }
    }

    async fn route_to_domain(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
        is_remote: bool,
    ) -> Result<Value> {
        if let Some(res) =
            dispatch_store_workspace::try_dispatch(kernel, method, &params, is_remote).await
        {
            return res;
        }
        if let Some(res) =
            dispatch_git_files::try_dispatch(kernel, method, &params, is_remote).await
        {
            return res;
        }
        if let Some(res) =
            dispatch_acp_queue::try_dispatch(kernel, method, &params, is_remote).await
        {
            return res;
        }
        if let Some(res) = dispatch_mcp_bots::try_dispatch(kernel, method, &params).await {
            return res;
        }
        if let Some(res) = dispatch_todos_qa::try_dispatch(kernel, method, &params).await {
            return res;
        }
        if let Some(res) = dispatch_security_rules::try_dispatch(kernel, method, &params).await {
            return res;
        }
        if let Some(res) = dispatch_extensions::try_dispatch(kernel, method, &params).await {
            return res;
        }
        if let Some(res) = dispatch_mesh_account::try_dispatch(kernel, method, &params).await {
            return res;
        }
        bail!("unknown RPC method '{method}'")
    }
}

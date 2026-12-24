pub mod account;
pub mod acp;
pub mod bot_scheduler;
pub mod commands;
pub mod control_plane;
pub mod daemon;
pub mod diagnostics;
pub mod extensions;
#[cfg(feature = "desktop-gui")]
pub mod host_shell;
pub mod mcp_hub;
pub mod remote;
pub mod security;
pub mod starter_prompts;
#[cfg(feature = "desktop-gui")]
pub mod state;
pub mod store;
pub mod traits;
#[cfg(feature = "desktop-gui")]
pub mod tray_menu;
pub mod tray_notify;
pub mod types;
pub mod updater;
pub mod workspace;

#[cfg(feature = "desktop-gui")]
use crate::diagnostics::{LogRingBuffer, RingBufferLayer};
#[cfg(feature = "desktop-gui")]
use crate::remote::KernelServices;
#[cfg(feature = "desktop-gui")]
use crate::state::{AppState, TauriEventSink};
#[cfg(feature = "desktop-gui")]
use crate::traits::EventSink;
#[cfg(feature = "desktop-gui")]
use std::sync::Arc;
#[cfg(feature = "desktop-gui")]
use tauri::Manager;
#[cfg(feature = "desktop-gui")]
use tracing_subscriber::layer::SubscriberExt;
#[cfg(feature = "desktop-gui")]
use tracing_subscriber::util::SubscriberInitExt;

#[cfg(feature = "desktop-gui")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    crate::daemon::ensure_rustls_provider();
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "keel_lib=info".into());
    let _ = tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer())
        .with(RingBufferLayer::new(logs.clone()))
        .try_init();

    let events = Arc::new(TauriEventSink::new());
    let local_sink: Arc<dyn EventSink> = events.clone();

    let data_dir = store::migration::resolve_default_data_dir()
        .expect("failed to resolve Keel data directory");
    let use_embedded = daemon::should_use_embedded_kernel(&data_dir);

    let (app_state, embedded_kernel_bg) = if use_embedded {
        let kernel = KernelServices::open_default(logs.clone(), Some(local_sink.clone()))
            .expect("failed to initialize Keel embedded kernel");
        let supervisor = host_shell::daemon_supervisor::DaemonSupervisor::new_embedded(
            kernel.store.data_dir().to_path_buf(),
            kernel.clone(),
            local_sink,
        );
        let state = AppState {
            data_dir: kernel.store.data_dir().to_path_buf(),
            events: events.clone(),
            logs: kernel.logs.clone(),
            self_debug: kernel.self_debug.clone(),
            daemon_supervisor: supervisor,
            embedded_kernel: Some(kernel.clone()),
        };
        (state, Some(kernel))
    } else {
        let self_debug = Arc::new(
            diagnostics::SelfDebugManager::new(local_sink.clone())
                .with_host_data_dir(data_dir.clone()),
        );
        let supervisor = host_shell::daemon_supervisor::DaemonSupervisor::new_daemon(
            data_dir.clone(),
            local_sink,
        );
        let state = AppState {
            data_dir: data_dir.clone(),
            events: events.clone(),
            logs: logs.clone(),
            self_debug,
            daemon_supervisor: supervisor,
            embedded_kernel: None,
        };
        (state, None)
    };

    let instance_label = diagnostics::instance_label();
    tracing::info!(
        "Keel desktop host initialized (pid={}, mode={}, instance={}, data_dir={})",
        std::process::id(),
        if use_embedded { "embedded" } else { "daemon" },
        instance_label.as_deref().unwrap_or("primary"),
        app_state.data_dir.display()
    );

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .manage(app_state)
        .setup(move |app| {
            host_shell::window_lifecycle::ensure_or_create_main_window(app.handle())
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

            let state = app.state::<AppState>();
            state.events.bind(app.handle().clone());
            if let Err(err) = tray_menu::setup_system_tray(app.handle()) {
                tracing::debug!("System tray setup skipped (non-fatal): {err}");
            }

            for arg in std::env::args().skip(1) {
                if arg.starts_with("keel://") {
                    let _ = tray_menu::handle_keel_deep_link(app.handle(), &arg);
                }
            }

            if let Some(kernel_bg) = embedded_kernel_bg {
                let account_bg = kernel_bg.account.clone();
                tauri::async_runtime::spawn(async move {
                    tauri::async_runtime::spawn(async move {
                        account_bg.refresh_on_startup().await;
                    });
                    kernel_bg.start_blind_push_observer(None);
                    match kernel_bg.start_mcp_hub().await {
                        Ok(info) => {
                            tracing::info!(
                                "Keel Orchestrator MCP Hub listening at {} ({} tools)",
                                info.url,
                                info.tools.len()
                            );
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Failed to start embedded Orchestrator MCP Hub: {err}"
                            );
                        }
                    }
                    let acp_prewarm = kernel_bg.acp.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ =
                            tokio::task::spawn_blocking(crate::acp::registry::prewarm_shell_env)
                                .await;
                        acp_prewarm.prewarm_default_engine().await;
                    });
                    bot_scheduler::start_desktop_bot_scheduler(
                        kernel_bg.store.clone(),
                        kernel_bg.acp.clone(),
                        kernel_bg.event_bus.clone(),
                    );
                    if kernel_bg.mesh_runtime.has_persisted_live_state() {
                        match kernel_bg.mesh_runtime.ensure_live_mesh_node().await {
                            Ok(node) => {
                                tracing::info!(
                                    node_id = %node.node_id().short_id(),
                                    mesh_id = %node.mesh_id().short_fingerprint(),
                                    "Keel Connect live MeshNode restored from persisted state"
                                );
                            }
                            Err(err) => {
                                tracing::warn!(
                                    "Failed to restore persisted Keel Connect live MeshNode: {err}"
                                );
                            }
                        }
                    }
                });
            } else {
                // Default Phase 2 detached `keeld` mode: ensure external daemon is live
                // (or coordinate DrainMode upgrade) and keep tray synced when WebView closes.
                let supervisor = state.daemon_supervisor.clone();
                let app_for_tray = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    match supervisor.ensure_daemon().await {
                        Ok(status) => {
                            tracing::info!(
                                pid = status.pid,
                                version = %status.version,
                                draining = status.draining,
                                http = ?status.http_base_url,
                                "Keel desktop host connected to detached keeld daemon"
                            );
                        }
                        Err(err) => {
                            tracing::error!(
                                "Keel desktop host failed to ensure keeld daemon on startup: {err:#}"
                            );
                        }
                    }
                    host_shell::daemon_supervisor::spawn_background_tray_daemon_sync(
                        app_for_tray,
                        supervisor,
                    );
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Phase 2 Thin-Host Daemon Supervision (4 commands within <=26 HOST_ONLY_COMMANDS)
            host_shell::host_daemon_status,
            host_shell::host_daemon_ensure,
            host_shell::host_daemon_drain_restart,
            host_shell::host_daemon_stop,
            // Store, Memory, Agents, Extensions, Workspace, Git & Lazy PTY
            commands::store_workspace::bootstrap_state,
            commands::store_workspace::get_settings,
            commands::store_workspace::update_settings,
            commands::store_workspace::list_repos,
            commands::store_workspace::add_repo,
            commands::store_workspace::remove_repo,
            commands::store_workspace::set_repo_firewall,
            commands::store_workspace::init_local_project,
            commands::store_workspace::list_threads,
            commands::store_workspace::get_thread,
            commands::store_workspace::create_thread,
            commands::store_workspace::save_thread,
            commands::store_workspace::patch_thread_ui_meta,
            commands::store_workspace::delete_thread,
            commands::store_workspace::append_stream_item,
            commands::store_workspace::publish_artifact,
            commands::store_workspace::open_artifact_in_browser,
            commands::store_workspace::resolve_decision,
            commands::store_workspace::add_inline_note,
            commands::store_workspace::mark_notes_dispatched,
            commands::store_workspace::list_global_agents,
            commands::store_workspace::create_global_agent,
            commands::store_workspace::update_global_agent,
            commands::store_workspace::delete_global_agent,
            commands::store_workspace::query_memories,
            commands::store_workspace::upsert_memory,
            commands::store_workspace::delete_memory,
            commands::store_workspace::toggle_memory,
            commands::store_workspace::list_extensions,
            commands::store_workspace::toggle_extension_install,
            commands::store_workspace::toggle_extension_connect,
            // External Third-Party Extension Microkernel (keel-extension.json v1)
            commands::extensions::ext_list,
            commands::extensions::ext_toggle,
            commands::extensions::ext_link_dev_dir,
            commands::extensions::ext_install_archive,
            commands::extensions::ext_reload,
            commands::extensions::ext_remove,
            commands::extensions::ext_approve_origin,
            commands::extensions::ext_read_bundle,
            commands::extensions::ext_host_call,
            commands::store_workspace::worktree_list,
            commands::store_workspace::worktree_create,
            commands::store_workspace::worktree_remove,
            commands::store_workspace::git_diff_summary,
            commands::store_workspace::git_create_pr,
            commands::store_workspace::open_in_editor,
            commands::store_workspace::pty_spawn,
            commands::store_workspace::pty_write,
            commands::store_workspace::pty_resize,
            commands::store_workspace::pty_kill,
            commands::store_workspace::pty_snapshot,
            commands::store_workspace::pty_list,
            commands::store_workspace::inspect_local_paths,
            commands::store_workspace::save_pasted_image,
            commands::store_workspace::read_image_preview,
            commands::store_workspace::read_local_file,
            commands::store_workspace::get_starter_prompts,
            // ACP Router & Embedded Orchestrator MCP Hub
            commands::acp_mcp::probe_engines,
            commands::acp_mcp::test_acp_engine,
            commands::acp_mcp::get_acp_config_options,
            commands::acp_mcp::set_acp_config_option,
            commands::acp_mcp::list_acp_sessions,
            commands::acp_mcp::start_acp_session,
            commands::acp_mcp::send_acp_prompt,
            commands::acp_mcp::enqueue_thread_prompt,
            commands::acp_mcp::get_thread_queue_snapshot,
            commands::acp_mcp::send_queued_message_now,
            commands::acp_mcp::send_all_queued_messages,
            commands::acp_mcp::resume_thread_queue,
            commands::acp_mcp::clear_thread_queue,
            commands::acp_mcp::update_queued_message,
            commands::acp_mcp::manage_queued_edit_lease,
            commands::acp_mcp::move_queued_message,
            commands::acp_mcp::delete_queued_message,
            commands::acp_mcp::summarize_thread_title,
            commands::acp_mcp::cancel_acp_session,
            commands::acp_mcp::cancel_acp_thread,
            commands::acp_mcp::respond_acp_permission,
            commands::acp_mcp::get_pending_approvals,
            commands::acp_mcp::close_acp_session,
            commands::acp_mcp::get_acp_slash_commands,
            commands::acp_mcp::set_acp_session_mode,
            commands::acp_mcp::fork_acp_session,
            commands::acp_mcp::get_agy_daemon_status,
            commands::acp_mcp::login_acp_engine,
            commands::acp_mcp::get_acp_plan,
            commands::acp_mcp::get_acp_live_turn_snapshot,
            commands::acp_mcp::get_native_swarm_snapshot,
            commands::acp_mcp::get_mcp_hub_info,
            commands::acp_mcp::start_swarm_run,
            commands::acp_mcp::dispatch_swarm_worker,
            commands::acp_mcp::post_swarm_board_message,
            commands::acp_mcp::steer_swarm_worker,
            commands::acp_mcp::delegate_child_task,
            commands::acp_mcp::send_child_thread_message,
            commands::acp_mcp::reply_delegated_question,
            commands::acp_mcp::cancel_delegated_child,
            commands::acp_mcp::handoff_thread,
            commands::acp_mcp::list_child_threads,
            // Self-Bootstrap & Runtime Diagnostics
            commands::diagnostics::get_runtime_diagnostics,
            commands::diagnostics::clear_runtime_logs,
            commands::diagnostics::toggle_devtools,
            commands::diagnostics::read_clipboard_text,
            commands::diagnostics::write_clipboard_text,
            commands::diagnostics::launch_self_debug_instance,
            commands::diagnostics::list_self_debug_instances,
            commands::diagnostics::get_self_debug_logs,
            commands::diagnostics::stop_self_debug_instance,
            commands::diagnostics::run_self_check,
            // Multi-Device Co-Connection (Pure Rust iroh P2P)
            commands::remote::p2p_status,
            commands::remote::p2p_start_sharing,
            commands::remote::p2p_stop_sharing,
            commands::remote::p2p_create_pairing_ticket,
            commands::remote::p2p_list_paired_devices,
            commands::remote::p2p_revoke_device,
            commands::remote::p2p_list_remote_hosts,
            commands::remote::remote_list_hosts,
            commands::remote::remote_pair_host,
            commands::remote::remote_connect_host,
            commands::remote::remote_disconnect_host,
            commands::remote::remote_remove_host,
            commands::remote::remote_rpc_call,
            // Gitea Online Auto-Updater & Blind Push Webhook
            commands::updater::updater_check,
            commands::updater::updater_install,
            commands::updater::updater_get_state,
            commands::updater::updater_mark_version_seen,
            commands::updater::updater_relaunch,
            commands::updater::updater_test_push_webhook,
            // Personal Mesh Identity, Governance, Capability Probe & Shared BOTs
            commands::mesh::mesh_get_status,
            commands::mesh::mesh_init_identity,
            commands::mesh::mesh_create_enroll_ticket,
            commands::mesh::mesh_enroll_device,
            commands::mesh::mesh_list_nodes,
            commands::mesh::mesh_revoke_node,
            commands::mesh::mesh_update_inbound_policy,
            commands::mesh::mesh_probe_capabilities,
            commands::mesh::mesh_configure_node_transport,
            commands::mesh::mesh_probe_node_transport,
            commands::mesh::mesh_enroll_server_via_ssh,
            commands::mesh::mesh_prebind_server_ssh,
            commands::mesh::list_shared_bots,
            commands::mesh::upsert_shared_bot,
            commands::mesh::delete_shared_bot,
            // M3 Live Mesh Runtime: Tunnels, Sync Mailbox, Lease Takeover, Disk Budget GC & Bot Runs
            commands::mesh::mesh_list_tunnels,
            commands::mesh::mesh_open_tunnel,
            commands::mesh::mesh_close_tunnel,
            commands::mesh::mesh_sync_now,
            commands::mesh::mesh_take_over_thread,
            commands::mesh::mesh_disk_budget_status,
            commands::mesh::mesh_run_disk_gc,
            commands::mesh::run_shared_bot,
            // M4 In-App Remote Desktop Media (`keel/media/1`) & Triple-Lock Consent
            commands::mesh::mesh_desktop_status,
            commands::mesh::mesh_request_desktop_consent,
            commands::mesh::mesh_respond_desktop_consent,
            commands::mesh::mesh_downgrade_desktop_consent,
            commands::mesh::mesh_start_desktop_stream,
            commands::mesh::mesh_stop_desktop_session,
            commands::mesh::mesh_send_desktop_input,
            commands::mesh::mesh_request_desktop_keyframe,
            commands::mesh::mesh_emergency_kill_desktop,
            commands::mesh::mesh_report_physical_input,
            // Workspace File Explorer
            commands::file_explorer::workspace_list_tree,
            commands::file_explorer::workspace_search_files,
            commands::file_explorer::workspace_write_file,
            commands::file_explorer::workspace_write_file_with_etag,
            // Per-Turn Git Checkpoints, Scoped Diff, Git Ops & Worktree Lifecycle
            commands::git_checkpoints::checkpoint_create,
            commands::git_checkpoints::checkpoint_list,
            commands::git_checkpoints::checkpoint_preview_restore,
            commands::git_checkpoints::checkpoint_restore,
            commands::git_checkpoints::git_diff_scoped,
            commands::git_checkpoints::git_stage_file,
            commands::git_checkpoints::git_unstage_file,
            commands::git_checkpoints::git_stage_hunk,
            commands::git_checkpoints::git_unstage_hunk,
            commands::git_checkpoints::git_discard_file,
            commands::git_checkpoints::git_discard_hunk,
            commands::git_checkpoints::git_commit_staged,
            commands::git_checkpoints::git_list_branches,
            commands::git_checkpoints::git_checkout_branch,
            commands::git_checkpoints::git_push_current_branch,
            commands::git_checkpoints::worktree_rich_status,
            commands::git_checkpoints::worktree_merge_back,
            commands::git_checkpoints::worktree_prune,
            // Persistent Permission Rules, External MCP Servers & Extended Settings
            commands::permissions_mcp::list_permission_rules,
            commands::permissions_mcp::upsert_permission_rule,
            commands::permissions_mcp::delete_permission_rule,
            commands::permissions_mcp::list_external_mcp_servers,
            commands::permissions_mcp::upsert_external_mcp_server,
            commands::permissions_mcp::delete_external_mcp_server,
            commands::permissions_mcp::probe_external_mcp_server,
            commands::permissions_mcp::import_external_mcp_configs,
            commands::permissions_mcp::get_extended_settings,
            commands::permissions_mcp::update_extended_settings,
            // Rules, Skills & Lifecycle Hooks Studio
            commands::rules_skills::list_rules_and_skills,
            commands::rules_skills::read_rule_or_skill,
            commands::rules_skills::save_rule_or_skill,
            commands::rules_skills::list_lifecycle_hooks,
            commands::rules_skills::upsert_lifecycle_hook,
            commands::rules_skills::delete_lifecycle_hook,
            // FTS5 Global Message Search, Thread Flags & Conversation Export
            commands::search_export::rebuild_message_search_index,
            commands::search_export::search_all_messages,
            commands::search_export::set_thread_flags,
            commands::search_export::list_thread_flags,
            commands::search_export::export_thread_document,
            // Desktop Local Bot Scheduler & Live ACP Runs
            bot_scheduler::bot_scheduler_status,
            bot_scheduler::list_bot_runs,
            bot_scheduler::execute_shared_bot_live,
            bot_scheduler::read_bot_disk_profile,
            bot_scheduler::save_bot_disk_profile,
            // Native OS Notifications, Dock Badge & Keep-Awake Power Assertion
            tray_notify::desktop_send_notification,
            tray_notify::desktop_set_keep_awake,
            tray_notify::desktop_notify_status,
            tray_notify::desktop_set_dock_badge,
            // Track M: Normalized Thread Stream, Async Engine Probing & Perf Diagnostics
            commands::perf_store::load_thread_stream,
            commands::perf_store::probe_engines_async,
            commands::perf_store::get_perf_diagnostics,
            // Track L: Engine Auth/Health Probing, Cross-Engine Handoff & Fault Classification
            commands::resilience::probe_engine_health,
            commands::resilience::preview_engine_handoff,
            commands::resilience::get_engine_login_command,
            commands::resilience::classify_turn_error_preview,
            // Track N: OS Sandbox, 4-Level Command Risk Classifier, Secret Redactor & Audit Log
            commands::security::security_probe_sandbox,
            commands::security::security_get_sandbox_policy,
            commands::security::security_upsert_sandbox_policy,
            commands::security::security_classify_command,
            commands::security::security_redact_text,
            commands::security::security_list_audit_log,
            commands::security::security_clear_audit_log,
            // Track Q: Forge PR/CI/Issues, Turn-Scoped Diff & Independent AI Self-Review
            commands::forge_review::forge_detect_repo,
            commands::forge_review::forge_get_pr_status,
            commands::forge_review::forge_get_check_log,
            commands::forge_review::forge_list_issues,
            commands::forge_review::git_diff_turn_scope,
            commands::forge_review::run_independent_ai_review,
            commands::forge_review::list_ai_review_findings,
            commands::forge_review::dismiss_ai_review_finding,
            // Track R: Plan/Artifact Inline Annotations, Revision History & Structured Q&A
            commands::plan_qa::list_document_annotations,
            commands::plan_qa::add_document_annotation,
            commands::plan_qa::resolve_document_annotation,
            commands::plan_qa::delete_document_annotation,
            commands::plan_qa::build_annotation_revision_prompt,
            commands::plan_qa::list_artifact_revisions,
            commands::plan_qa::list_structured_questions,
            commands::plan_qa::list_pending_structured_questions,
            commands::plan_qa::create_structured_questions,
            commands::plan_qa::submit_structured_question_answers,
            // Bot TodoList & Activity Timeline (v1.2)
            commands::bot_todos::list_bot_todos,
            commands::bot_todos::get_bot_todo_detail,
            commands::bot_todos::create_bot_todo,
            commands::bot_todos::update_bot_todo,
            commands::bot_todos::add_bot_todo_comment,
            commands::bot_todos::mark_bot_todo_deliverable_read,
            commands::bot_todos::wake_bot_todo,
            commands::bot_todos::retry_delegated_child,
            commands::bot_todos::delete_bot_todo,
            // Wave 3: Native System Tray, Workspace Watcher, Lifecycle Hooks & Code Search
            tray_menu::tray_update_summary,
            tray_menu::tray_notify_thread_event,
            tray_menu::tray_consume_pending_focus_thread,
            workspace::watcher::workspace_watch_start,
            workspace::watcher::workspace_watch_stop,
            workspace::watcher::workspace_watch_status,
            acp::hooks_runner::hooks_list_recent_runs,
            commands::code_search::workspace_search_content,
            commands::code_search::workspace_file_symbols,
            // System Permissions, Proxy Preflight & App Relaunch
            commands::system_setup::system_setup_probe,
            commands::system_setup::system_open_permission_settings,
            commands::system_setup::system_relaunch_app,
            // Keel Account, Google OAuth Loopback & Zero-Knowledge Mesh Recovery Vault
            commands::account::account_get_state,
            commands::account::account_set_server_url,
            commands::account::account_probe_server,
            commands::account::account_start_google_login,
            commands::account::account_cancel_google_login,
            commands::account::account_login_email,
            commands::account::account_register_email,
            commands::account::account_dev_login,
            commands::account::account_logout,
            commands::account::account_refresh,
            commands::account::account_update_profile,
            commands::account::account_revoke_session,
            commands::account::account_unlink_provider,
            commands::account::account_sync_mesh_devices,
            commands::account::account_remove_mesh_device,
            commands::account::account_backup_mesh_vault,
            commands::account::account_restore_mesh_vault,
            commands::account::account_delete_mesh_vault,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Keel Tauri application")
        .run(|app_handle, event| {
            match event {
                tauri::RunEvent::ExitRequested { api, code, .. } => {
                    host_shell::window_lifecycle::handle_exit_requested(&api, code);
                }
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen {
                    has_visible_windows,
                    ..
                } => {
                    if !has_visible_windows {
                        let _ = host_shell::window_lifecycle::ensure_or_create_main_window(
                            app_handle,
                        );
                    }
                }
                tauri::RunEvent::Exit => {
                    // Only tear down in-process kernel resources when running in embedded escape-hatch
                    // mode. In default Phase 2 daemon mode, detached `keeld` MUST survive GUI exits
                    // and `updater_relaunch` untouched unless explicitly stopped via tray full quit.
                    if let Some(state) = app_handle.try_state::<AppState>() {
                        if let Some(ref kernel) = state.embedded_kernel {
                            kernel.acp.shutdown_daemons_sync();
                            kernel.mesh_runtime.shutdown_all_ssh_tunnels_sync();
                            kernel.account.shutdown_sync();
                            bot_scheduler::stop_desktop_bot_scheduler();
                            workspace::watcher::stop_all_workspace_watchers();
                        }
                    }
                    tray_notify::release_global_keep_awake();
                }
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                tauri::RunEvent::Opened { urls } => {
                    for url in urls {
                        let _ = tray_menu::handle_keel_deep_link(app_handle, url.as_str());
                    }
                }
                _ => {
                    let _ = app_handle;
                }
            }
        });
}

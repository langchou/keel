use crate::acp::config::SetAcpConfigRequest;
use crate::acp::{AcpRouter, ThreadQueueCoordinator};
use crate::commands::store_workspace::{
    inspect_local_paths_metadata, read_image_preview_from_path, read_local_file_preview,
    save_pasted_image_to_dir,
};
use crate::diagnostics::{self, DiagnosticsContext, LogRingBuffer, SelfDebugManager};
use crate::extensions::ExtensionRegistry;
use crate::mcp_hub::McpHub;
use crate::remote::event_bus::SeqEventBus;
use crate::remote::mesh_runtime::MeshRuntime;
use crate::remote::protocol::required_scope_for_method;
use crate::remote::push;
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPromptRequest, AcpTestRequest, AppSettings, BootstrapState, CreateGlobalAgentRequest,
    CreateThreadRequest, DelegateTaskRequest, DeviceScope, DispatchSwarmWorkerRequest, EngineId,
    EnqueueThreadPromptRequest, HandoffThreadRequest, InitLocalProjectRequest, InlineNote,
    LivingArtifact, ManageQueuedEditLeaseRequest, MemoryQueryRequest, MemoryUpsertRequest,
    MoveQueuedMessageRequest, ProjectRun, PtySpawnRequest, QueuedSendNowMode,
    ReplyDelegatedQuestionRequest, RuntimeDiagnostics, SendAllQueuedRequest,
    SendChildMessageRequest, StreamItem, SwarmStartRequest, UpdateGlobalAgentRequest,
    UpdateQueuedMessageRequest,
};
use anyhow::{anyhow, bail, Result};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Tauri-independent Keel microkernel runtime shared identically by:
/// - Desktop Tauri app (`src-tauri/src/lib.rs`)
/// - Headless 7×24 daemon (`src-tauri/src/bin/keel_server.rs`)
/// - Integration tests
pub struct KernelServices {
    pub store: Arc<Store>,
    pub workspace: Arc<crate::workspace::WorkspaceManager>,
    pub extensions: Arc<ExtensionRegistry>,
    pub acp: Arc<AcpRouter>,
    pub queue: Arc<ThreadQueueCoordinator>,
    pub mcp_hub: Arc<McpHub>,
    pub event_bus: Arc<SeqEventBus>,
    pub logs: Arc<LogRingBuffer>,
    pub self_debug: Arc<SelfDebugManager>,
    pub mesh_runtime: Arc<MeshRuntime>,
    push_observer_started: AtomicBool,
}

impl KernelServices {
    pub fn open_default(
        logs: Arc<LogRingBuffer>,
        local_forward: Option<Arc<dyn EventSink>>,
    ) -> Result<Arc<Self>> {
        let store = Arc::new(Store::open_default()?);
        Ok(Self::from_store(store, logs, local_forward))
    }

    pub fn open_in_dir(
        data_dir: PathBuf,
        logs: Arc<LogRingBuffer>,
        local_forward: Option<Arc<dyn EventSink>>,
    ) -> Result<Arc<Self>> {
        let store = Arc::new(Store::open_in_dir(data_dir)?);
        Ok(Self::from_store(store, logs, local_forward))
    }

    pub fn from_store(
        store: Arc<Store>,
        logs: Arc<LogRingBuffer>,
        local_forward: Option<Arc<dyn EventSink>>,
    ) -> Arc<Self> {
        let bus = SeqEventBus::default_capacity();
        if let Some(sink) = local_forward {
            bus.set_local_forward(Some(sink));
        }
        let event_bus = Arc::new(bus);
        let event_sink: Arc<dyn EventSink> = event_bus.clone();
        let store_api: Arc<dyn StoreApi> = store.clone();

        let workspace = Arc::new(
            crate::workspace::WorkspaceManager::new(event_sink.clone())
                .with_sandbox_context(store.data_dir().clone(), store_api.clone()),
        );
        let extensions = Arc::new(ExtensionRegistry::new(store.clone()));
        let acp = Arc::new(AcpRouter::new(store_api.clone(), event_sink.clone()));
        let queue = ThreadQueueCoordinator::new(store.clone(), acp.clone(), event_sink.clone());
        let self_debug = Arc::new(SelfDebugManager::new(event_sink.clone()));
        let mesh_runtime =
            Arc::new(MeshRuntime::new(store.clone(), event_sink.clone()).with_acp(acp.clone()));
        queue.set_mesh_runtime(mesh_runtime.clone());
        let diagnostics_ctx = DiagnosticsContext {
            logs: logs.clone(),
            self_debug: self_debug.clone(),
        };
        let mcp_hub = Arc::new(
            McpHub::new(store_api, acp.clone(), event_sink)
                .with_diagnostics(diagnostics_ctx)
                .with_mesh_runtime(mesh_runtime.clone())
                .with_queue(queue.clone()),
        );

        let kernel = Arc::new(Self {
            store,
            workspace,
            extensions,
            acp,
            queue,
            mcp_hub,
            event_bus,
            logs,
            self_debug,
            mesh_runtime,
            push_observer_started: AtomicBool::new(false),
        });
        let _ = crate::remote::workstation_bridge::WorkstationBridgeClient::spawn_attached(&kernel);
        kernel
    }

    /// Start the fire-and-forget Blind Push Webhook observer on `event_bus` (idempotent).
    pub fn start_blind_push_observer(&self, host_name: Option<String>) {
        if self.push_observer_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let host = host_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(push::default_host_name);
        let _ = push::spawn_blind_push_observer(self.event_bus.clone(), self.store.clone(), host);
    }

    /// Start the embedded Orchestrator MCP Hub and wire its loopback URL into the ACP Router.
    pub async fn start_mcp_hub(&self) -> Result<crate::types::McpHubInfo> {
        let info = self.mcp_hub.start().await?;
        self.acp
            .set_mcp_hub_url(info.url.clone(), info.bridge_binary.clone());
        Ok(info)
    }

    pub async fn bootstrap_state(&self) -> Result<BootstrapState> {
        let repos = self.store.list_repos()?;
        let projects = self.store.list_threads()?;
        let global_agents = self.store.list_global_agents()?;
        let extensions = self.extensions.list()?;
        let settings = self.store.get_settings()?;
        let engines = self.acp.probe_engines().await;
        let mcp_hub = self.mcp_hub.info().await;
        Ok(BootstrapState {
            repos,
            projects,
            global_agents,
            extensions,
            settings,
            engines,
            mcp_hub,
        })
    }

    pub async fn runtime_diagnostics(&self, log_limit: usize) -> Result<RuntimeDiagnostics> {
        let settings = self.store.get_settings()?;
        let mcp_hub = self.mcp_hub.info().await;
        let acp_sessions = self.acp.list_sessions().await;
        let pty_sessions = self.workspace.pty_list();
        let mut recent_logs = self.logs.snapshot();
        let cap = log_limit.clamp(1, 500);
        if recent_logs.len() > cap {
            let drain = recent_logs.len() - cap;
            recent_logs.drain(0..drain);
        }
        let managed_instances = self.self_debug.list_instances();
        let last_self_check = self.self_debug.last_self_check();
        let db_path = self.store.data_dir().join("keel.db").display().to_string();
        Ok(RuntimeDiagnostics {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            instance_label: diagnostics::instance_label(),
            is_debug_build: cfg!(debug_assertions),
            data_dir: self.store.data_dir().display().to_string(),
            db_path,
            config_path: settings.config_path,
            dev_url: std::env::var("KEEL_DEV_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            mcp_hub,
            acp_sessions,
            pty_sessions,
            recent_logs,
            managed_instances,
            last_self_check,
        })
    }
}

fn parse_arg<T: DeserializeOwned>(params: &Value, keys: &[&str]) -> Result<T> {
    for key in keys {
        if let Some(v) = params.get(*key) {
            return serde_json::from_value(v.clone())
                .map_err(|e| anyhow!("invalid argument '{key}': {e}"));
        }
    }
    // Fallback: allow passing the request struct directly as the root `params` object
    serde_json::from_value(params.clone())
        .map_err(|e| anyhow!("missing required argument {:?}: {e}", keys))
}

fn parse_opt_arg<T: DeserializeOwned>(params: &Value, keys: &[&str]) -> Result<Option<T>> {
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

fn req_str(params: &Value, keys: &[&str]) -> Result<String> {
    for key in keys {
        if let Some(s) = params.get(*key).and_then(Value::as_str) {
            return Ok(s.to_string());
        }
    }
    bail!("missing required string argument {:?}", keys)
}

fn opt_str(params: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = params.get(*key).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    None
}

fn req_bool(params: &Value, keys: &[&str]) -> Result<bool> {
    for key in keys {
        if let Some(b) = params.get(*key).and_then(Value::as_bool) {
            return Ok(b);
        }
    }
    bail!("missing required boolean argument {:?}", keys)
}

/// Unified RPC dispatcher shared between local & remote `iroh` clients, with fine-grained Scope enforcement.
pub struct KernelRpc;

impl KernelRpc {
    pub async fn dispatch(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
        caller_scopes: &[DeviceScope],
    ) -> Result<Value> {
        let needed = required_scope_for_method(method);
        if !caller_scopes.contains(&needed) {
            bail!(
                "FORBIDDEN: method '{}' requires scope '{:?}'",
                method,
                needed
            );
        }

        match method {
            "ping" => Ok(json!({
                "ok": true,
                "latestSeq": kernel.event_bus.latest_seq(),
                "version": env!("CARGO_PKG_VERSION"),
            })),

            "host_info" => Ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "platform": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "latestSeq": kernel.event_bus.latest_seq(),
                "dataDir": kernel.store.data_dir().display().to_string(),
            })),

            "bootstrap_state" => Ok(serde_json::to_value(kernel.bootstrap_state().await?)?),

            "get_settings" => Ok(serde_json::to_value(kernel.store.get_settings()?)?),
            "update_settings" => {
                let settings: AppSettings = parse_arg(&params, &["settings"])?;
                let prev_effective = kernel
                    .store
                    .get_settings()
                    .ok()
                    .map(|s| crate::acp::effective_permission_mode_from_settings(&s));
                let saved = kernel.store.update_settings(settings)?;
                let next_effective = crate::acp::effective_permission_mode_from_settings(&saved);
                if prev_effective != Some(next_effective) {
                    kernel
                        .acp
                        .sync_permission_mode_to_live_sessions(&saved)
                        .await;
                }
                Ok(serde_json::to_value(saved)?)
            }

            "list_repos" => Ok(serde_json::to_value(kernel.store.list_repos()?)?),
            "add_repo" => {
                let name = req_str(&params, &["name"])?;
                let path = req_str(&params, &["path"])?;
                Ok(serde_json::to_value(kernel.store.add_repo(name, path)?)?)
            }
            "remove_repo" => {
                let repo_id = req_str(&params, &["repoId", "repo_id"])?;
                kernel.store.remove_repo(&repo_id)?;
                Ok(Value::Null)
            }
            "set_repo_firewall" => {
                let repo_id = req_str(&params, &["repoId", "repo_id"])?;
                let firewall = req_bool(&params, &["firewall"])?;
                Ok(serde_json::to_value(
                    kernel.store.set_repo_firewall(&repo_id, firewall)?,
                )?)
            }
            "init_local_project" => {
                let req: InitLocalProjectRequest = parse_arg(&params, &["req"])?;
                let ws_mgr = kernel.workspace.clone();
                let store = kernel.store.clone();
                let repo = tokio::task::spawn_blocking(move || {
                    let ws = ws_mgr.init_local_project(req)?;
                    store.add_repo(ws.name.clone(), ws.path.clone())
                })
                .await??;
                Ok(serde_json::to_value(repo)?)
            }

            "list_threads" => Ok(serde_json::to_value(kernel.store.list_threads()?)?),
            "create_thread" => {
                let req: CreateThreadRequest = parse_arg(&params, &["req"])?;
                let created = kernel.store.create_thread(req)?;
                Ok(serde_json::to_value(created)?)
            }
            "save_thread" => {
                let thread: ProjectRun = parse_arg(&params, &["thread"])?;
                kernel.store.save_thread(&thread)?;
                Ok(Value::Null)
            }
            "delete_thread" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                kernel.store.delete_thread(&thread_id)?;
                Ok(Value::Null)
            }
            "append_stream_item" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let item: StreamItem = parse_arg(&params, &["item"])?;
                kernel.store.append_stream_item(&thread_id, item)?;
                Ok(Value::Null)
            }
            "publish_artifact" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let artifact: LivingArtifact = parse_arg(&params, &["artifact"])?;
                Ok(serde_json::to_value(
                    kernel.store.publish_artifact(&thread_id, artifact)?,
                )?)
            }
            "resolve_decision" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let decision_id = req_str(&params, &["decisionId", "decision_id"])?;
                let option_id = req_str(&params, &["optionId", "option_id"])?;
                Ok(serde_json::to_value(kernel.store.resolve_decision(
                    &thread_id,
                    &decision_id,
                    &option_id,
                )?)?)
            }
            "add_inline_note" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let note: InlineNote = parse_arg(&params, &["note"])?;
                Ok(serde_json::to_value(
                    kernel.store.add_inline_note(&thread_id, note)?,
                )?)
            }
            "mark_notes_dispatched" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                Ok(serde_json::to_value(
                    kernel.store.mark_notes_dispatched(&thread_id)?,
                )?)
            }

            "list_global_agents" => Ok(serde_json::to_value(kernel.store.list_global_agents()?)?),
            "create_global_agent" => {
                let req: CreateGlobalAgentRequest = parse_arg(&params, &["req"])?;
                let created = kernel.store.create_global_agent(req)?;
                let all = kernel.store.list_global_agents().unwrap_or_default();
                kernel
                    .event_bus
                    .publish("store:agents_updated", json!({ "agents": all }));
                Ok(serde_json::to_value(created)?)
            }
            "update_global_agent" => {
                let req: UpdateGlobalAgentRequest = parse_arg(&params, &["req"])?;
                let updated = kernel.store.update_global_agent(req)?;
                let all = kernel.store.list_global_agents().unwrap_or_default();
                kernel
                    .event_bus
                    .publish("store:agents_updated", json!({ "agents": all }));
                Ok(serde_json::to_value(updated)?)
            }
            "delete_global_agent" => {
                let agent_id = req_str(&params, &["agentId", "agent_id"])?;
                kernel.store.delete_global_agent(&agent_id)?;
                let all = kernel.store.list_global_agents().unwrap_or_default();
                kernel
                    .event_bus
                    .publish("store:agents_updated", json!({ "agents": all }));
                Ok(Value::Null)
            }

            "query_memories" => {
                let req: MemoryQueryRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(kernel.store.query_memories(&req)?)?)
            }
            "upsert_memory" => {
                let req: MemoryUpsertRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(kernel.store.upsert_memory(&req)?)?)
            }
            "delete_memory" => {
                let memory_id = req_str(&params, &["memoryId", "memory_id"])?;
                kernel.store.delete_memory(&memory_id)?;
                Ok(Value::Null)
            }
            "toggle_memory" => {
                let memory_id = req_str(&params, &["memoryId", "memory_id"])?;
                let enabled = req_bool(&params, &["enabled"])?;
                Ok(serde_json::to_value(
                    kernel.store.toggle_memory(&memory_id, enabled)?,
                )?)
            }

            "list_extensions" => Ok(serde_json::to_value(kernel.extensions.list()?)?),
            "toggle_extension_install" => {
                let extension_id = req_str(&params, &["extId", "ext_id", "extensionId", "extension_id"])?;
                let installed = req_bool(&params, &["installed"])?;
                Ok(serde_json::to_value(
                    kernel.extensions.set_installed(&extension_id, installed)?,
                )?)
            }
            "toggle_extension_connect" => {
                let extension_id = req_str(&params, &["extId", "ext_id", "extensionId", "extension_id"])?;
                let connected = req_bool(&params, &["connected"])?;
                Ok(serde_json::to_value(
                    kernel.extensions.set_connected(&extension_id, connected)?,
                )?)
            }

            "worktree_list" => {
                let repo_path = req_str(&params, &["repoPath", "repo_path"])?;
                let ws = kernel.workspace.clone();
                let out = tokio::task::spawn_blocking(move || ws.list_worktrees(&repo_path)).await??;
                Ok(serde_json::to_value(out)?)
            }
            "worktree_create" => {
                let repo_path = req_str(&params, &["repoPath", "repo_path"])?;
                let branch = req_str(&params, &["branch"])?;
                let base_ref = opt_str(&params, &["baseRef", "base_ref"]);
                let ws = kernel.workspace.clone();
                let out = tokio::task::spawn_blocking(move || {
                    ws.create_worktree(&repo_path, &branch, base_ref.as_deref())
                })
                .await??;
                Ok(serde_json::to_value(out)?)
            }
            "worktree_remove" => {
                let repo_path = req_str(&params, &["repoPath", "repo_path"])?;
                let worktree_path = req_str(&params, &["worktreePath", "worktree_path"])?;
                let force = parse_opt_arg::<bool>(&params, &["force"])?.unwrap_or(false);
                if let Some(safe_wt) =
                    crate::acp::agy_env::resolve_safe_worktree_removal_target_async(
                        &repo_path,
                        &worktree_path,
                    )
                    .await
                {
                    kernel
                        .acp
                        .close_sessions_for_cwd(&safe_wt.to_string_lossy())
                        .await;
                }
                let ws = kernel.workspace.clone();
                tokio::task::spawn_blocking(move || {
                    ws.remove_worktree(&repo_path, &worktree_path, force)
                })
                .await??;
                Ok(Value::Null)
            }
            "git_diff_summary" => {
                let repo_path = req_str(&params, &["repoPath", "repo_path"])?;
                let ws = kernel.workspace.clone();
                let out =
                    tokio::task::spawn_blocking(move || ws.git_diff(&repo_path)).await??;
                Ok(serde_json::to_value(out)?)
            }

            "pty_spawn" => {
                let req: PtySpawnRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(kernel.workspace.pty_spawn(req)?)?)
            }
            "pty_write" => {
                let session_key = req_str(&params, &["sessionKey", "session_key"])?;
                let data = req_str(&params, &["data"])?;
                kernel.workspace.pty_write(&session_key, &data)?;
                Ok(Value::Null)
            }
            "pty_resize" => {
                let session_key = req_str(&params, &["sessionKey", "session_key"])?;
                let cols: u16 = parse_arg(&params, &["cols"])?;
                let rows: u16 = parse_arg(&params, &["rows"])?;
                kernel.workspace.pty_resize(&session_key, cols, rows)?;
                Ok(Value::Null)
            }
            "pty_kill" => {
                let session_key = req_str(&params, &["sessionKey", "session_key"])?;
                kernel.workspace.pty_kill(&session_key)?;
                Ok(Value::Null)
            }
            "pty_snapshot" => {
                let session_key = req_str(&params, &["sessionKey", "session_key"])?;
                Ok(serde_json::to_value(kernel.workspace.pty_snapshot(&session_key))?)
            }
            "pty_list" => Ok(serde_json::to_value(kernel.workspace.pty_list())?),

            "inspect_local_paths" => {
                let paths: Vec<String> = parse_arg(&params, &["paths"])?;
                Ok(serde_json::to_value(inspect_local_paths_metadata(&paths))?)
            }
            "save_pasted_image" => {
                let base64_data = req_str(&params, &["base64Data", "base64_data"])?;
                let mime_type = req_str(&params, &["mimeType", "mime_type"])?;
                let att = save_pasted_image_to_dir(kernel.store.data_dir(), &base64_data, &mime_type)
                    .map_err(|e| anyhow!(e))?;
                Ok(serde_json::to_value(att)?)
            }
            "read_image_preview" => {
                let path = req_str(&params, &["path"])?;
                let data = tokio::task::spawn_blocking(move || read_image_preview_from_path(&path))
                    .await?
                    .map_err(|e| anyhow!(e))?;
                Ok(serde_json::to_value(data)?)
            }
            "read_local_file" => {
                let path = req_str(&params, &["path"])?;
                let base_dir = opt_str(&params, &["baseDir", "base_dir"]);
                let active_cwds: Vec<String> = kernel
                    .acp
                    .list_sessions()
                    .await
                    .into_iter()
                    .filter(|s| s.status != "closed" && !s.cwd.trim().is_empty())
                    .map(|s| s.cwd)
                    .collect();
                let allowed_roots = crate::workspace::path_guard::collect_store_allowed_roots(
                    &kernel.store,
                    &active_cwds,
                );
                let resp = tokio::task::spawn_blocking(move || {
                    read_local_file_preview(&path, base_dir.as_deref(), &allowed_roots)
                })
                .await?
                .map_err(|e| anyhow!(e))?;
                Ok(serde_json::to_value(resp)?)
            }

            "probe_engines" => Ok(serde_json::to_value(kernel.acp.probe_engines().await)?),
            "test_acp_engine" => {
                let req: AcpTestRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(kernel.acp.test_engine(req).await)?)
            }
            "get_acp_config_options" => {
                let engine: EngineId = parse_arg(&params, &["engine"])?;
                let thread_id = opt_str(&params, &["threadId", "thread_id"]);
                let cwd = opt_str(&params, &["cwd"]);
                let refresh = parse_opt_arg::<bool>(&params, &["refresh"])?.unwrap_or(false);
                Ok(serde_json::to_value(
                    kernel
                        .acp
                        .get_engine_config_options(engine, thread_id, cwd, refresh)
                        .await?,
                )?)
            }
            "set_acp_config_option" => {
                let req: SetAcpConfigRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(kernel.acp.set_session_config(req).await?)?)
            }
            "list_acp_sessions" => Ok(serde_json::to_value(kernel.acp.list_sessions().await)?),
            "start_acp_session" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let engine: EngineId = parse_arg(&params, &["engine"])?;
                let cwd = req_str(&params, &["cwd"])?;
                Ok(serde_json::to_value(
                    kernel.acp.start_session(thread_id, engine, cwd).await?,
                )?)
            }
            "send_acp_prompt" => {
                let req: AcpPromptRequest = parse_arg(&params, &["req"])?;
                if let Some(remote_bot) = kernel.mesh_runtime.resolve_remote_bot_for_prompt(&req) {
                    return Ok(serde_json::to_value(
                        kernel
                            .mesh_runtime
                            .send_remote_bot_prompt(req, remote_bot)
                            .await?,
                    )?);
                }
                Ok(serde_json::to_value(kernel.acp.send_prompt(req).await?)?)
            }
            "cancel_acp_session" => {
                let session_id = req_str(&params, &["sessionId", "session_id"])?;
                if kernel
                    .mesh_runtime
                    .cancel_remote_bot_session(&session_id)
                    .await
                    .unwrap_or(false)
                {
                    return Ok(Value::Null);
                }
                kernel.acp.cancel_session(&session_id).await?;
                Ok(Value::Null)
            }
            "cancel_acp_thread" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let cancelled = kernel.queue.handle_thread_stop(&thread_id).await?;
                Ok(serde_json::to_value(cancelled)?)
            }
            "enqueue_thread_prompt" => {
                let req: EnqueueThreadPromptRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.queue.enqueue_prompt(req).await?,
                )?)
            }
            "get_thread_queue_snapshot" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                Ok(serde_json::to_value(
                    kernel.queue.get_snapshot(&thread_id).await?,
                )?)
            }
            "send_queued_message_now" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let message_id = req_str(&params, &["messageId", "message_id"])?;
                let mode: QueuedSendNowMode =
                    parse_opt_arg(&params, &["mode"])?.unwrap_or_default();
                Ok(serde_json::to_value(
                    kernel
                        .queue
                        .send_queued_message_now(&thread_id, &message_id, mode)
                        .await?,
                )?)
            }
            "send_all_queued_messages" => {
                let req: SendAllQueuedRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.queue.send_all_queued_messages(req).await?,
                )?)
            }
            "resume_thread_queue" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                Ok(serde_json::to_value(
                    kernel.queue.resume_thread_queue(&thread_id).await?,
                )?)
            }
            "clear_thread_queue" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                Ok(serde_json::to_value(
                    kernel.queue.clear_thread_queue(&thread_id).await?,
                )?)
            }
            "update_queued_message" => {
                let req: UpdateQueuedMessageRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.queue.update_queued_message(req).await?,
                )?)
            }
            "manage_queued_edit_lease" => {
                let req: ManageQueuedEditLeaseRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.queue.manage_edit_lease(req).await?,
                )?)
            }
            "move_queued_message" => {
                let req: MoveQueuedMessageRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.queue.move_queued_message(req).await?,
                )?)
            }
            "delete_queued_message" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let message_id = req_str(&params, &["messageId", "message_id"])?;
                Ok(serde_json::to_value(
                    kernel
                        .queue
                        .delete_queued_message(&thread_id, &message_id)
                        .await?,
                )?)
            }
            "respond_acp_permission" => {
                let request_id = req_str(&params, &["requestId", "request_id"])?;
                let option_id = req_str(&params, &["optionId", "option_id"])?;
                if kernel
                    .mesh_runtime
                    .try_respond_remote_permission(&request_id, &option_id)
                    .await?
                {
                    return Ok(Value::Null);
                }
                kernel.acp.respond_permission(&request_id, &option_id).await?;
                Ok(Value::Null)
            }
            "close_acp_session" => {
                let session_id = req_str(&params, &["sessionId", "session_id"])?;
                kernel.acp.close_session(&session_id).await?;
                Ok(Value::Null)
            }

            "get_mcp_hub_info" => Ok(serde_json::to_value(kernel.mcp_hub.info().await)?),
            "start_swarm_run" => {
                let req: SwarmStartRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(kernel.mcp_hub.start_swarm(req).await?)?)
            }
            "dispatch_swarm_worker" => {
                let req: DispatchSwarmWorkerRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.dispatch_swarm_worker(req).await?,
                )?)
            }
            "post_swarm_board_message" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let from = req_str(&params, &["from"])?;
                let engine: EngineId = parse_arg(&params, &["engine"])?;
                let text = req_str(&params, &["text"])?;
                Ok(serde_json::to_value(
                    kernel
                        .mcp_hub
                        .post_board(&thread_id, from, engine, text)
                        .await?,
                )?)
            }
            "steer_swarm_worker" => {
                let thread_id = req_str(&params, &["threadId", "thread_id"])?;
                let worker_slug = req_str(&params, &["workerSlug", "worker_slug"])?;
                let instruction = req_str(&params, &["instruction"])?;
                Ok(serde_json::to_value(
                    kernel
                        .mcp_hub
                        .steer_worker(&thread_id, &worker_slug, &instruction)
                        .await?,
                )?)
            }
            "delegate_child_task" => {
                let req: DelegateTaskRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.delegate_child_task(req).await?,
                )?)
            }
            "send_child_thread_message" => {
                let req: SendChildMessageRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.send_child_thread_message(req).await?,
                )?)
            }
            "reply_delegated_question" => {
                let req: ReplyDelegatedQuestionRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.reply_delegated_question(req).await?,
                )?)
            }
            "cancel_delegated_child" => {
                let child_thread_id = req_str(&params, &["childThreadId", "child_thread_id"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.cancel_delegated_child(&child_thread_id).await?,
                )?)
            }
            "handoff_thread" => {
                let req: HandoffThreadRequest = parse_arg(&params, &["req"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.handoff_thread(req).await?,
                )?)
            }
            "list_child_threads" => {
                let parent_thread_id = req_str(&params, &["parentThreadId", "parent_thread_id"])?;
                Ok(serde_json::to_value(
                    kernel.mcp_hub.list_child_threads(&parent_thread_id)?,
                )?)
            }

            "get_runtime_diagnostics" => {
                let log_limit =
                    parse_opt_arg::<usize>(&params, &["logLimit", "log_limit"])?.unwrap_or(100);
                Ok(serde_json::to_value(
                    kernel.runtime_diagnostics(log_limit).await?,
                )?)
            }
            "clear_runtime_logs" => {
                kernel.logs.clear();
                Ok(Value::Null)
            }

            "list_paired_devices" => Ok(serde_json::to_value(kernel.store.list_paired_devices()?)?),
            "revoke_paired_device" => {
                let endpoint_id = req_str(&params, &["endpointId", "endpoint_id"])?;
                Ok(serde_json::to_value(
                    kernel.store.revoke_paired_device(&endpoint_id)?,
                )?)
            }
            "delete_paired_device" => {
                let endpoint_id = req_str(&params, &["endpointId", "endpoint_id"])?;
                Ok(serde_json::to_value(
                    kernel.store.delete_paired_device(&endpoint_id)?,
                )?)
            }
            "list_remote_hosts" => Ok(serde_json::to_value(kernel.store.list_remote_hosts()?)?),
            "delete_remote_host" => {
                let endpoint_id = req_str(&params, &["endpointId", "endpoint_id"])?;
                Ok(serde_json::to_value(
                    kernel.store.delete_remote_host(&endpoint_id)?,
                )?)
            }

            other => bail!("unknown RPC method '{other}'"),
        }
    }
}

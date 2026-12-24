use crate::account::AccountManager;
use crate::acp::{AcpRouter, ThreadQueueCoordinator};
use crate::control_plane::{
    ControlPlaneRpc, InFlightIdempotencyMap, PendingApprovalsRegistry, PtyStreamHub,
};
use crate::diagnostics::{self, DiagnosticsContext, LogRingBuffer, SelfDebugManager};
use crate::extensions::ExtensionRegistry;
use crate::mcp_hub::McpHub;
use crate::remote::event_bus::SeqEventBus;
use crate::remote::manager::RemoteHostManager;
use crate::remote::mesh_runtime::MeshRuntime;
use crate::remote::p2p::KeelP2pServer;
use crate::remote::push;
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{BootstrapState, DeviceScope, RuntimeDiagnostics};
use anyhow::Result;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Tauri-independent Keel microkernel runtime shared identically by:
/// - Desktop Tauri app (`src-tauri/src/lib.rs`)
/// - Loopback HTTP/WS Control Plane (`src-tauri/src/control_plane/http_ws.rs`)
/// - Headless 7x24 daemon (`src-tauri/src/bin/keeld.rs`)
/// - Integration tests
pub struct KernelServices {
    pub store: Arc<Store>,
    pub workspace: Arc<crate::workspace::WorkspaceManager>,
    pub extensions: Arc<ExtensionRegistry>,
    pub acp: Arc<AcpRouter>,
    pub queue: Arc<ThreadQueueCoordinator>,
    pub mcp_hub: Arc<McpHub>,
    pub event_bus: Arc<SeqEventBus>,
    pub pty_stream: Arc<PtyStreamHub>,
    pub pending_approvals: Arc<PendingApprovalsRegistry>,
    pub idempotency: Arc<InFlightIdempotencyMap>,
    pub logs: Arc<LogRingBuffer>,
    pub self_debug: Arc<SelfDebugManager>,
    pub mesh_runtime: Arc<MeshRuntime>,
    pub account: Arc<AccountManager>,
    pub remote_manager: Arc<RemoteHostManager>,
    pub p2p_server: Arc<tokio::sync::RwLock<Option<Arc<KeelP2pServer>>>>,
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
        let pty_stream = Arc::new(PtyStreamHub::default());
        let pending_approvals = PendingApprovalsRegistry::new(store.clone());
        let idempotency = Arc::new(InFlightIdempotencyMap::default());

        let bus = SeqEventBus::default_capacity();
        bus.set_pty_stream(Some(pty_stream.clone()));
        bus.set_pending_approvals(Some(pending_approvals.clone()));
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
        let self_debug = Arc::new(
            SelfDebugManager::new(event_sink.clone()).with_host_data_dir(store.data_dir().clone()),
        );
        let mesh_runtime =
            Arc::new(MeshRuntime::new(store.clone(), event_sink.clone()).with_acp(acp.clone()));
        queue.set_mesh_runtime(mesh_runtime.clone());
        let account = AccountManager::new(store.clone(), mesh_runtime.clone(), event_sink.clone());
        let remote_manager = RemoteHostManager::new(store.clone(), event_sink.clone());
        let p2p_server = Arc::new(tokio::sync::RwLock::new(None));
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
            pty_stream,
            pending_approvals,
            idempotency,
            logs,
            self_debug,
            mesh_runtime,
            account,
            remote_manager,
            p2p_server,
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

    /// Attach the Orchestrator MCP Hub router directly to `keeld`'s shared Axum server
    /// and wire its stable URL, bridge binary, daemon Bearer token, and `data_dir` into the ACP Router.
    pub async fn attach_mcp_hub_to_daemon(
        &self,
        port: u16,
        url: String,
        auth_token: Option<String>,
    ) -> (axum::Router, crate::types::McpHubInfo) {
        let (router, info) = self.mcp_hub.attach_external_endpoint(port, url).await;
        self.acp.set_mcp_hub_daemon_config(
            info.url.clone(),
            info.bridge_binary.clone(),
            auth_token,
            Some(self.store.data_dir().display().to_string()),
        );
        (router, info)
    }

    /// Count live ACP turns currently executing across all sessions.
    pub async fn active_turn_count(&self) -> usize {
        self.acp.active_turn_count().await
    }

    /// Count currently alive PTY terminal sessions.
    pub fn active_pty_count(&self) -> usize {
        self.workspace
            .pty_list()
            .into_iter()
            .filter(|p| p.alive)
            .count()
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
            dev_url: diagnostics::dev_url(),
            mcp_hub,
            acp_sessions,
            pty_sessions,
            recent_logs,
            managed_instances,
            last_self_check,
        })
    }
}

/// Backward-compatible remote `iroh` P2P RPC dispatcher facade.
/// Delegates directly to `ControlPlaneRpc::dispatch_remote` so all ~269 control-plane methods
/// share one unified implementation with strict `DeviceScope`, local-only blocklist, and
/// `firewall: true` isolation enforcement.
pub struct KernelRpc;

impl KernelRpc {
    pub async fn dispatch(
        kernel: &Arc<KernelServices>,
        method: &str,
        params: Value,
        caller_scopes: &[DeviceScope],
    ) -> Result<Value> {
        ControlPlaneRpc::dispatch_remote(kernel, method, params, caller_scopes).await
    }
}

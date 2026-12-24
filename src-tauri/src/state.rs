use crate::account::AccountManager;
use crate::acp::{AcpRouter, ThreadQueueCoordinator};
use crate::diagnostics::{LogRingBuffer, SelfDebugManager};
use crate::extensions::ExtensionRegistry;
use crate::mcp_hub::McpHub;
use crate::remote::{KeelP2pServer, KernelServices, MeshRuntime, RemoteHostManager, SeqEventBus};
use crate::store::Store;
use crate::traits::EventSink;
use crate::workspace::WorkspaceManager;
use std::sync::{Arc, RwLock};
use tauri::Emitter;

/// Tauri-backed EventSink that forwards events once the Tauri AppHandle is bound.
pub struct TauriEventSink {
    handle: RwLock<Option<tauri::AppHandle>>,
}

impl TauriEventSink {
    pub fn new() -> Self {
        Self {
            handle: RwLock::new(None),
        }
    }

    pub fn bind(&self, app_handle: tauri::AppHandle) {
        if let Ok(mut guard) = self.handle.write() {
            *guard = Some(app_handle);
        }
    }
}

impl EventSink for TauriEventSink {
    fn emit_json(&self, event: &str, payload: serde_json::Value) {
        if let Ok(guard) = self.handle.read() {
            if let Some(app) = guard.as_ref() {
                let _ = app.emit(event, payload);
            }
        }
    }
}

pub struct AppState {
    pub data_dir: std::path::PathBuf,
    pub kernel: Arc<KernelServices>,
    pub store: Arc<Store>,
    pub workspace: Arc<WorkspaceManager>,
    pub extensions: Arc<ExtensionRegistry>,
    pub acp: Arc<AcpRouter>,
    pub queue: Arc<ThreadQueueCoordinator>,
    pub mcp_hub: Arc<McpHub>,
    pub event_bus: Arc<SeqEventBus>,
    pub events: Arc<TauriEventSink>,
    pub logs: Arc<LogRingBuffer>,
    pub self_debug: Arc<SelfDebugManager>,
    pub p2p_server: Arc<tokio::sync::RwLock<Option<Arc<KeelP2pServer>>>>,
    pub remote_manager: Arc<RemoteHostManager>,
    pub mesh_runtime: Arc<MeshRuntime>,
    pub account: Arc<AccountManager>,
}

use crate::control_plane::ControlPlaneRpc;
use crate::diagnostics::{LogRingBuffer, SelfDebugManager};
use crate::host_shell::daemon_supervisor::DaemonSupervisor;
use crate::remote::KernelServices;
use crate::traits::EventSink;
use crate::types::AppSettings;
use serde_json::Value;
use std::sync::{Arc, RwLock};
use tauri::Emitter;

/// Tauri-backed EventSink that forwards events once the Tauri AppHandle is bound.
pub struct TauriEventSink {
    handle: RwLock<Option<tauri::AppHandle>>,
}

impl Default for TauriEventSink {
    fn default() -> Self {
        Self::new()
    }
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

/// Thin Tauri desktop host state.
///
/// In default Phase 2 `daemon` mode, `embedded_kernel` is `None` so the GUI host carries zero
/// SQLite / ACP / MCP / Mesh overhead and can destroy its WebView on close while `keeld` stays
/// resident 7x24. Under `KEEL_EMBEDDED_KERNEL=1` or `AppSettings.embedded_kernel_fallback = true`,
/// `embedded_kernel` holds the single-process `KernelServices` escape hatch.
pub struct AppState {
    pub data_dir: std::path::PathBuf,
    pub events: Arc<TauriEventSink>,
    pub logs: Arc<LogRingBuffer>,
    pub self_debug: Arc<SelfDebugManager>,
    pub daemon_supervisor: Arc<DaemonSupervisor>,
    pub embedded_kernel: Option<Arc<KernelServices>>,
}

impl AppState {
    pub fn is_embedded_mode(&self) -> bool {
        self.embedded_kernel.is_some()
    }

    pub fn embedded_kernel(&self) -> Result<&Arc<KernelServices>, String> {
        self.embedded_kernel.as_ref().ok_or_else(|| {
            "Keel desktop host is running in detached keeld daemon mode; invoke control-plane RPCs over keeld HTTP/WS transport (or enable KEEL_EMBEDDED_KERNEL=1)".to_string()
        })
    }

    /// Dispatch a read-only control-plane RPC across either the embedded kernel or detached `keeld`.
    pub async fn dispatch_host_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(ref kernel) = self.embedded_kernel {
            ControlPlaneRpc::dispatch_local(kernel, method, params)
                .await
                .map_err(|e| e.to_string())
        } else {
            self.daemon_supervisor
                .call_rpc(method, params)
                .await
                .map_err(|e| e.to_string())
        }
    }

    /// Load `AppSettings` for desktop host utilities (`updater_check`, `updater_install`) without
    /// touching SQLite directly in `HOST_ONLY_COMMANDS`.
    pub async fn load_host_settings(&self) -> Result<AppSettings, String> {
        if let Ok(val) = self
            .dispatch_host_rpc("get_settings", Value::Object(serde_json::Map::new()))
            .await
        {
            if let Ok(settings) = serde_json::from_value::<AppSettings>(val) {
                return Ok(settings);
            }
        }
        let dir = self.data_dir.clone();
        if let Ok(Ok(Some(settings))) =
            tokio::task::spawn_blocking(move || crate::store::files::read_config_toml(&dir)).await
        {
            return Ok(settings);
        }
        Ok(AppSettings::default())
    }
}

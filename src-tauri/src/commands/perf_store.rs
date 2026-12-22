use crate::acp::engine_catalog::ENGINE_CATALOG;
use crate::acp::registry;
use crate::remote::SeqEventBus;
use crate::state::AppState;
use crate::store::messages::{
    collect_perf_diagnostics, load_thread_messages_page, DEFAULT_STREAM_PAGE_LIMIT,
};
use crate::traits::StoreApi;
use crate::types::{AppSettings, EngineId, EngineInfo};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tauri::State;
use tokio::process::Command;

pub use crate::store::messages::{PerfDiagnostics, ThreadMessageCount, ThreadStreamPage};

/// Event name emitted on `state.event_bus` when asynchronous engine probing completes.
pub const EVENT_ACP_ENGINES_PROBED: &str = "acp:engines_probed";

/// Warm cache TTL for probed engine snapshots.
const ENGINE_PROBE_CACHE_TTL: Duration = Duration::from_secs(30);

/// Per-binary `--version` probe timeout so a slow/hung CLI never stalls the background refresh.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_millis(1800);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnginesProbedEvent {
    pub engines: Vec<EngineInfo>,
    pub probed_at: String,
    pub duration_ms: u64,
    pub from_cache: bool,
}

#[derive(Debug, Clone)]
struct EngineProbeCacheEntry {
    fingerprint: String,
    engines: Vec<EngineInfo>,
    probed_at: Instant,
}

static ENGINE_PROBE_CACHE: OnceLock<RwLock<Option<EngineProbeCacheEntry>>> = OnceLock::new();
static ENGINE_PROBE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

fn cache_slot() -> &'static RwLock<Option<EngineProbeCacheEntry>> {
    ENGINE_PROBE_CACHE.get_or_init(|| RwLock::new(None))
}

struct InFlightGuard;

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        ENGINE_PROBE_IN_FLIGHT.store(false, Ordering::Release);
    }
}

/// Clear the process-wide warm engine probe cache (e.g. after updating ACP overrides in settings).
pub fn invalidate_engine_probe_cache() {
    if let Ok(mut guard) = cache_slot().write() {
        *guard = None;
    }
}

fn settings_probe_fingerprint(settings: &AppSettings) -> String {
    let mut keys: Vec<&String> = settings.acp_overrides.keys().collect();
    keys.sort();
    let mut parts = Vec::with_capacity(keys.len() + 1);
    parts.push(settings.data_dir.clone());
    for key in keys {
        if let Some(ov) = settings.acp_overrides.get(key) {
            parts.push(format!(
                "{}:{}:{}:{}",
                key,
                ov.enabled,
                ov.binary_path,
                ov.extra_args.join("\u{1f}")
            ));
        }
    }
    parts.join("|")
}

fn apply_running_overlay(engines: &mut [EngineInfo], running: &HashSet<EngineId>) {
    for info in engines.iter_mut() {
        if !info.enabled {
            info.status = "disabled".to_string();
        } else if info.installed && info.supports_acp && running.contains(&info.id) {
            info.status = "running".to_string();
        } else if info.status == "running" {
            // Recompute resting status when session is no longer active.
            info.status = if info.supports_acp {
                "ready".to_string()
            } else if info.adapter_required {
                "adapter_needed".to_string()
            } else {
                "missing".to_string()
            };
        }
    }
}

/// Pure filesystem-only engine resolution across all 18 catalog entries (zero subprocesses).
fn resolve_fast_engine_snapshot(
    settings: &AppSettings,
    running: &HashSet<EngineId>,
    stale_versions: &HashMap<(EngineId, String), String>,
) -> Vec<EngineInfo> {
    ENGINE_CATALOG
        .iter()
        .map(|spec| {
            let mut info = registry::resolve_engine_sync(spec.id, settings, running).info;
            if info.version.is_none() {
                if let Some(ref path) = info.resolved_path {
                    if let Some(ver) = stale_versions.get(&(info.id, path.clone())) {
                        info.version = Some(ver.clone());
                    }
                }
            }
            info
        })
        .collect()
}

async fn probe_single_binary_version(binary_path: String) -> Option<String> {
    let mut cmd = Command::new(&binary_path);
    cmd.arg("--version")
        .env("PATH", registry::augmented_path_env())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let output = tokio::time::timeout(VERSION_PROBE_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;

    let raw = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&output.stderr).into_owned()
    };

    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            if line.chars().count() > 64 {
                let truncated: String = line.chars().take(63).collect();
                format!("{truncated}…")
            } else {
                line.to_string()
            }
        })
}

/// Concurrently probe version strings for all installed engines using `futures_util::future::join_all`.
async fn probe_versions_concurrently(mut engines: Vec<EngineInfo>) -> Vec<EngineInfo> {
    let futures = engines
        .iter()
        .enumerate()
        .filter_map(|(idx, info)| {
            info.resolved_path
                .clone()
                .map(|path| async move { (idx, probe_single_binary_version(path).await) })
        })
        .collect::<Vec<_>>();

    let results = join_all(futures).await;
    for (idx, version) in results {
        if let Some(slot) = engines.get_mut(idx) {
            slot.version = version;
        }
    }
    engines
}

/// Core testable implementation of `probe_engines_async`.
///
/// - If a fresh warm cache entry exists for the current settings, returns it immediately.
/// - Otherwise returns a fast filesystem-only snapshot right away (zero subprocesses) and spawns
///   a background concurrent `join_all` probe that updates the cache and emits
///   `"acp:engines_probed"` on `event_bus`.
pub async fn probe_engines_async_inner(
    settings: AppSettings,
    running: HashSet<EngineId>,
    event_bus: Arc<SeqEventBus>,
) -> Result<Vec<EngineInfo>, String> {
    let fingerprint = settings_probe_fingerprint(&settings);

    // 1. Check warm cache first and also preserve any previously discovered version strings.
    let mut stale_versions: HashMap<(EngineId, String), String> = HashMap::new();
    if let Ok(guard) = cache_slot().read() {
        if let Some(entry) = guard.as_ref() {
            for info in &entry.engines {
                if let (Some(ref path), Some(ref ver)) = (&info.resolved_path, &info.version) {
                    stale_versions.insert((info.id, path.clone()), ver.clone());
                }
            }
            if entry.fingerprint == fingerprint
                && entry.probed_at.elapsed() < ENGINE_PROBE_CACHE_TTL
            {
                let mut cached = entry.engines.clone();
                apply_running_overlay(&mut cached, &running);
                return Ok(cached);
            }
        }
    }

    // 2. Build fast immediate snapshot off the async runtime thread (stat/which only, no spawns).
    let settings_for_fast = settings.clone();
    let running_for_fast = running.clone();
    let immediate = tokio::task::spawn_blocking(move || {
        resolve_fast_engine_snapshot(&settings_for_fast, &running_for_fast, &stale_versions)
    })
    .await
    .map_err(|e| format!("fast engine snapshot failed: {e}"))?;

    // 3. Kick off a single coalesced background concurrent version probe.
    if ENGINE_PROBE_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let bg_snapshot = immediate.clone();
        let bg_fingerprint = fingerprint;
        let bg_running = running;
        tokio::spawn(async move {
            let _guard = InFlightGuard;
            let started = Instant::now();
            let mut refreshed = probe_versions_concurrently(bg_snapshot).await;
            apply_running_overlay(&mut refreshed, &bg_running);

            if let Ok(mut cache) = cache_slot().write() {
                *cache = Some(EngineProbeCacheEntry {
                    fingerprint: bg_fingerprint,
                    engines: refreshed.clone(),
                    probed_at: Instant::now(),
                });
            }

            let payload = EnginesProbedEvent {
                engines: refreshed,
                probed_at: chrono::Utc::now().to_rfc3339(),
                duration_ms: started.elapsed().as_millis() as u64,
                from_cache: false,
            };
            if let Ok(val) = serde_json::to_value(&payload) {
                let _ = event_bus.publish(EVENT_ACP_ENGINES_PROBED, val);
            }
        });
    }

    Ok(immediate)
}

/// Load a cursor-paginated slice of normalized thread messages (`thread_messages`).
#[tauri::command]
pub async fn load_thread_stream(
    state: State<'_, AppState>,
    thread_id: String,
    limit: Option<usize>,
    before_seq: Option<i64>,
) -> Result<ThreadStreamPage, String> {
    let trimmed = thread_id.trim().to_string();
    if trimmed.is_empty() {
        return Err("thread_id must not be empty".to_string());
    }
    let page_limit = limit.unwrap_or(DEFAULT_STREAM_PAGE_LIMIT);
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || {
        load_thread_messages_page(&data_dir, &trimmed, page_limit, before_seq)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Non-blocking engine probe: returns a warm cached or immediate filesystem snapshot right away
/// and refreshes CLI versions concurrently in the background via `futures_util::future::join_all`,
/// emitting `"acp:engines_probed"` on `state.event_bus` when finished.
#[tauri::command]
pub async fn probe_engines_async(state: State<'_, AppState>) -> Result<Vec<EngineInfo>, String> {
    let settings = state.store.get_settings().unwrap_or_default();
    let running: HashSet<EngineId> = state
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed")
        .map(|s| s.engine)
        .collect();
    probe_engines_async_inner(settings, running, state.event_bus.clone()).await
}

/// Collect SQLite storage metrics (DB/WAL size, thread/message counts, journal mode) and live
/// ACP/PTY concurrency counts.
#[tauri::command]
pub async fn get_perf_diagnostics(state: State<'_, AppState>) -> Result<PerfDiagnostics, String> {
    let active_acp_sessions = state.acp.connected_session_count().await;
    let active_ptys = state.workspace.pty_list().len();
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || {
        collect_perf_diagnostics(&data_dir, active_acp_sessions, active_ptys)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::messages::append_thread_message;
    use crate::types::StreamItem;
    use tempfile::TempDir;

    #[test]
    fn test_tauri_generate_handler_compiles_for_perf_store_commands() {
        let _builder = tauri::Builder::default().invoke_handler(tauri::generate_handler![
            load_thread_stream,
            probe_engines_async,
            get_perf_diagnostics,
        ]);
    }

    #[tokio::test]
    async fn test_probe_engines_async_returns_immediately_emits_event_and_warms_cache() {
        invalidate_engine_probe_cache();

        let bus = Arc::new(SeqEventBus::new(64));
        let (_replay, mut rx) = bus.subscribe_from(0);
        let settings = AppSettings::default();
        let mut running = HashSet::new();
        running.insert(EngineId::Agy);

        // Cold call returns fast snapshot immediately without blocking on subprocesses.
        let immediate = probe_engines_async_inner(settings.clone(), running.clone(), bus.clone())
            .await
            .expect("cold async probe succeeds");
        assert_eq!(immediate.len(), ENGINE_CATALOG.len());
        let agy_info = immediate
            .iter()
            .find(|e| e.id == EngineId::Agy)
            .expect("AGY present in snapshot");
        if agy_info.installed && agy_info.supports_acp {
            assert_eq!(agy_info.status, "running");
        }

        // Wait for background concurrent join_all refresh to emit `acp:engines_probed`.
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("background probe should emit acp:engines_probed in time")
            .expect("event bus recv succeeds");
        assert_eq!(ev.event, EVENT_ACP_ENGINES_PROBED);
        let parsed: EnginesProbedEvent =
            serde_json::from_value(ev.payload).expect("valid EnginesProbedEvent payload");
        assert_eq!(parsed.engines.len(), ENGINE_CATALOG.len());
        assert!(!parsed.from_cache);

        // Warm call hits cache and applies updated running-engine overlay immediately.
        let empty_running = HashSet::new();
        let warm = probe_engines_async_inner(settings, empty_running, bus)
            .await
            .expect("warm async probe succeeds");
        assert_eq!(warm.len(), ENGINE_CATALOG.len());
        let agy_warm = warm.iter().find(|e| e.id == EngineId::Agy).unwrap();
        assert_ne!(agy_warm.status, "running");

        // Verify deterministic running overlay transitions independent of host binaries.
        let mut synthetic = vec![EngineInfo {
            id: EngineId::Agy,
            name: "Antigravity".into(),
            vendor: "antigravity".into(),
            binary: "agy".into(),
            resolved_path: Some("/usr/local/bin/agy".into()),
            installed: true,
            enabled: true,
            supports_acp: true,
            adapter_required: false,
            install_hint: String::new(),
            version: Some("1.0.0".into()),
            protocol: "acp".into(),
            default_args: vec!["acp".into()],
            status: "ready".into(),
            description: String::new(),
        }];
        apply_running_overlay(&mut synthetic, &running);
        assert_eq!(synthetic[0].status, "running");
        apply_running_overlay(&mut synthetic, &HashSet::new());
        assert_eq!(synthetic[0].status, "ready");
    }

    #[test]
    fn test_load_thread_stream_and_diagnostics_backing_helpers() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();

        append_thread_message(
            data_dir,
            "thr-perf",
            &StreamItem::User {
                id: "u1".into(),
                time: "10:00".into(),
                text: "hello perf".into(),
                mention: None,
                attachments: Vec::new(),
            },
        )
        .unwrap();

        let page = load_thread_messages_page(data_dir, "thr-perf", 20, None).unwrap();
        assert_eq!(page.thread_id, "thr-perf");
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.total_count, 1);
        assert!(!page.has_more);
        assert_eq!(page.oldest_seq, Some(1));

        let diag = collect_perf_diagnostics(data_dir, 1, 0).unwrap();
        assert_eq!(diag.total_messages, 1);
        assert_eq!(diag.active_acp_sessions, 1);
        assert_eq!(diag.active_ptys, 0);
    }
}

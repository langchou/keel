//! Track L Tauri IPC Commands: Engine Auth/Health Probing, Cross-Engine Handoff Preview,
//! 1-Click Login Command Recipes, and Structured ACP Turn Error Classification Preview.

use crate::acp::resilience::{
    build_engine_handoff_context, classify_acp_error, login_command_for_engine,
    probe_all_engines_health, probe_single_engine_health, AcpTurnError, EngineHandoffSummary,
    EngineHealthProbeResult, EngineLoginCommandSpec,
};
use crate::state::AppState;
use crate::traits::StoreApi;
use crate::types::{EngineId, ProjectRun, StreamItem};
use std::collections::HashSet;
use tauri::State;

/// Probe one or all 18 local AI coding engines for installation, binary version,
/// secret-safe authentication readiness, capabilities, and actionable login hints.
#[tauri::command]
pub async fn probe_engine_health(
    state: State<'_, AppState>,
    engine: Option<EngineId>,
) -> Result<Vec<EngineHealthProbeResult>, String> {
    let settings = state.store.get_settings().unwrap_or_default();
    let mut running_engines: HashSet<EngineId> = state
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed")
        .map(|s| s.engine)
        .collect();

    if state.acp.get_agy_daemon_status().await.running {
        running_engines.insert(EngineId::Agy);
    }

    match engine {
        Some(target) => Ok(vec![
            probe_single_engine_health(target, &settings, &running_engines).await,
        ]),
        None => Ok(probe_all_engines_health(&settings, &running_engines).await),
    }
}

/// Preview the deterministic `<= 32 KiB` cross-engine context rehydration summary for switching
/// an active thread to `target_engine` (returns `None` if the thread does not exist or has no context).
#[tauri::command]
pub async fn preview_engine_handoff(
    state: State<'_, AppState>,
    thread_id: String,
    target_engine: EngineId,
) -> Result<Option<EngineHandoffSummary>, String> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(None);
    }

    let Some(thread) = state.store.get_thread(tid).map_err(|e| e.to_string())? else {
        return Ok(None);
    };

    let active_plan = state.acp.get_plan(tid).await;
    if thread.stream.is_empty()
        && thread.files.is_empty()
        && active_plan.is_empty()
        && thread
            .swarm_goal
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Ok(None);
    }

    let default_engine = state
        .store
        .get_settings()
        .map(|s| s.default_engine)
        .unwrap_or(EngineId::Agy);
    let from_engine = infer_thread_source_engine(&thread, default_engine);

    Ok(Some(build_engine_handoff_context(
        &thread,
        from_engine,
        target_engine,
        &active_plan,
    )))
}

/// Return the 1-click terminal login/install command recipe for any built-in Keel engine.
#[tauri::command]
pub async fn get_engine_login_command(engine: EngineId) -> Result<EngineLoginCommandSpec, String> {
    Ok(login_command_for_engine(engine))
}

/// Deterministically classify raw ACP error output and optional stderr tail into a structured `AcpTurnError`.
#[tauri::command]
pub async fn classify_turn_error_preview(
    raw_error: String,
    stderr_tail: Option<String>,
    partial_saved: Option<bool>,
) -> Result<AcpTurnError, String> {
    Ok(classify_acp_error(
        &raw_error,
        None,
        stderr_tail.as_deref(),
        partial_saved.unwrap_or(false),
    ))
}

fn infer_thread_source_engine(thread: &ProjectRun, fallback: EngineId) -> EngineId {
    for item in thread.stream.iter().rev() {
        if let StreamItem::Assistant { engine, .. } = item {
            return *engine;
        }
    }
    thread.acp_engine.unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::resilience::AcpTurnErrorKind;

    #[tokio::test]
    async fn command_helpers_classify_and_return_login_specs() {
        let spec = get_engine_login_command(EngineId::Cdx)
            .await
            .expect("login spec");
        assert_eq!(spec.engine_id, EngineId::Cdx);
        assert_eq!(spec.command, "codex");
        assert_eq!(spec.args, vec!["login"]);

        let classified = classify_turn_error_preview(
            "HTTP 429 Too Many Requests. Retry-After: 18".to_string(),
            Some("upstream throttle".to_string()),
            Some(true),
        )
        .await
        .expect("classified");
        assert_eq!(
            classified.kind,
            AcpTurnErrorKind::RateLimit {
                retry_after_sec: Some(18)
            }
        );
        assert!(classified.partial_saved);
        assert_eq!(classified.raw_stderr_tail.as_deref(), Some("upstream throttle"));
    }
}

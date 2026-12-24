//! Track L Tauri IPC Commands: Engine Auth/Health Probing, Cross-Engine Handoff Preview,
//! 1-Click Login Command Recipes, and Structured ACP Turn Error Classification Preview.

use crate::acp::resilience::{
    classify_acp_error, login_command_for_engine, AcpTurnError, EngineHandoffSummary,
    EngineHealthProbeResult, EngineLoginCommandSpec,
};
use crate::state::AppState;
use crate::types::EngineId;
use tauri::State;

/// Probe one or all 18 local AI coding engines for installation, binary version,
/// secret-safe authentication readiness, capabilities, and actionable login hints.
#[tauri::command]
pub async fn probe_engine_health(
    state: State<'_, AppState>,
    engine: Option<EngineId>,
) -> Result<Vec<EngineHealthProbeResult>, String> {
    Ok(
        crate::control_plane::dispatch_acp_queue::probe_engine_health_cmd(
            state.embedded_kernel()?,
            engine,
        )
            .await,
    )
}

/// Preview the deterministic `<= 32 KiB` cross-engine context rehydration summary for switching
/// an active thread to `target_engine` (returns `None` if the thread does not exist or has no context).
#[tauri::command]
pub async fn preview_engine_handoff(
    state: State<'_, AppState>,
    thread_id: String,
    target_engine: EngineId,
) -> Result<Option<EngineHandoffSummary>, String> {
    crate::control_plane::dispatch_acp_queue::preview_engine_handoff_cmd(
        state.embedded_kernel()?,
        &thread_id,
        target_engine,
    )
    .await
    .map_err(|e| e.to_string())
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

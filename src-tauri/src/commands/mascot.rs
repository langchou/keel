use crate::mascot::{
    self, MascotApplyRequest, MascotApplyResult, MascotDashboard, MascotQuickBotRequest,
    MascotQuickBotResult, MascotUndoResult,
};
use crate::state::AppState;
use crate::traits::StoreApi;
use tauri::State;

#[tauri::command]
pub async fn mascot_get_dashboard(state: State<'_, AppState>) -> Result<MascotDashboard, String> {
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || mascot::build_dashboard(&store, None))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mascot_refresh_ai_insights(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<MascotDashboard, String> {
    mascot::refresh_ai_insights(&state.store, &state.acp, force.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mascot_apply_suggestion(
    state: State<'_, AppState>,
    req: MascotApplyRequest,
) -> Result<MascotApplyResult, String> {
    let prev_effective = state
        .store
        .get_settings()
        .ok()
        .map(|s| crate::acp::effective_permission_mode_from_settings(&s));
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || mascot::apply_suggestion(&store, req))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if let Ok(saved) = state.store.get_settings() {
        let next_effective = crate::acp::effective_permission_mode_from_settings(&saved);
        if prev_effective != Some(next_effective) {
            state
                .acp
                .sync_permission_mode_to_live_sessions(&saved)
                .await;
        }
    }
    Ok(res)
}

#[tauri::command]
pub async fn mascot_undo_adaptation(
    state: State<'_, AppState>,
    history_id: String,
) -> Result<MascotUndoResult, String> {
    let prev_effective = state
        .store
        .get_settings()
        .ok()
        .map(|s| crate::acp::effective_permission_mode_from_settings(&s));
    let store = state.store.clone();
    let res = tokio::task::spawn_blocking(move || mascot::undo_adaptation(&store, &history_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if let Ok(saved) = state.store.get_settings() {
        let next_effective = crate::acp::effective_permission_mode_from_settings(&saved);
        if prev_effective != Some(next_effective) {
            state
                .acp
                .sync_permission_mode_to_live_sessions(&saved)
                .await;
        }
    }
    Ok(res)
}

#[tauri::command]
pub async fn mascot_set_pet_visible(
    state: State<'_, AppState>,
    visible: bool,
) -> Result<bool, String> {
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || mascot::set_pet_visible(&store, visible))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mascot_quick_create_bot(
    state: State<'_, AppState>,
    req: MascotQuickBotRequest,
) -> Result<MascotQuickBotResult, String> {
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || mascot::quick_create_bot(&store, req))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
use crate::control_plane::dispatch_todos_qa;
#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
use crate::traits::EventSink;
#[cfg(feature = "desktop-gui")]
use crate::types::{
    AddBotTodoCommentResponse, BotTodoRecord, MarkBotTodoDeliverableReadResponse, ProjectRun,
};
use crate::types::{BotTodoDetail, DeleteBotTodoResponse};
use serde_json::json;
#[cfg(feature = "desktop-gui")]
use tauri::State;

pub(crate) fn emit_todo_updated(events: &dyn EventSink, detail: &BotTodoDetail) {
    events.emit_json(
        "todo:updated",
        json!({
            "todo": detail.todo,
            "latestActivity": detail.activities.last(),
        }),
    );
}

pub(crate) fn emit_todo_deleted(
    events: &dyn EventSink,
    deleted: &DeleteBotTodoResponse,
    bot_id: &str,
    thread_id: Option<&str>,
    repo_id: Option<&str>,
    firewall_tainted: bool,
) {
    events.emit_json(
        "todo:deleted",
        json!({
            "todoId": deleted.deleted_id,
            "seq": deleted.seq,
            "botId": bot_id,
            "threadId": thread_id,
            "repoId": repo_id,
            "firewallTainted": firewall_tainted,
        }),
    );
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn list_bot_todos(
    state: State<'_, AppState>,
    bot_id: Option<String>,
    thread_id: Option<String>,
    status_filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<BotTodoRecord>, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::list_bot_todos_cmd(kernel, bot_id, thread_id, status_filter, limit)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn get_bot_todo_detail(
    state: State<'_, AppState>,
    todo_ref: String,
    bot_id: Option<String>,
) -> Result<Option<BotTodoDetail>, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::get_bot_todo_detail_cmd(kernel, todo_ref, bot_id)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn create_bot_todo(
    state: State<'_, AppState>,
    bot_id: String,
    thread_id: String,
    title: String,
    acceptance_criteria: Option<String>,
    status: Option<String>,
    priority: Option<String>,
) -> Result<BotTodoDetail, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::create_bot_todo_cmd(
        kernel,
        bot_id,
        thread_id,
        title,
        acceptance_criteria,
        status,
        priority,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_bot_todo(
    state: State<'_, AppState>,
    todo_ref: String,
    status: Option<String>,
    title: Option<String>,
    acceptance_criteria: Option<String>,
    assignee_bot_id: Option<String>,
    body: Option<String>,
    force_reason: Option<String>,
    expected_version: Option<i64>,
    waiting_note: Option<String>,
) -> Result<BotTodoDetail, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::update_bot_todo_cmd(
        kernel,
        todo_ref,
        status,
        title,
        acceptance_criteria,
        assignee_bot_id,
        body,
        force_reason,
        expected_version,
        waiting_note,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn add_bot_todo_comment(
    state: State<'_, AppState>,
    todo_ref: String,
    body: String,
    wake_bot: Option<bool>,
) -> Result<AddBotTodoCommentResponse, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::add_bot_todo_comment_cmd(kernel, todo_ref, body, wake_bot)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn mark_bot_todo_deliverable_read(
    state: State<'_, AppState>,
    todo_ref: String,
    bot_id: Option<String>,
) -> Result<MarkBotTodoDeliverableReadResponse, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::mark_bot_todo_deliverable_read_cmd(kernel, todo_ref, bot_id)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn wake_bot_todo(
    state: State<'_, AppState>,
    todo_ref: String,
    note: Option<String>,
) -> Result<AddBotTodoCommentResponse, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::wake_bot_todo_cmd(kernel, todo_ref, note)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn retry_delegated_child(
    state: State<'_, AppState>,
    child_thread_id: String,
    prompt: Option<String>,
) -> Result<ProjectRun, String> {
    let kernel = state.embedded_kernel()?;
    kernel
        .mcp_hub
        .retry_delegated_child(&child_thread_id, prompt)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn delete_bot_todo(
    state: State<'_, AppState>,
    todo_ref: String,
) -> Result<DeleteBotTodoResponse, String> {
    let kernel = state.embedded_kernel()?;
    dispatch_todos_qa::delete_bot_todo_cmd(kernel, todo_ref)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(all(test, feature = "desktop-gui"))]
mod tests {
    use super::*;

    #[test]
    fn test_tauri_generate_handler_compiles_for_all_bot_todo_commands() {
        let _builder = tauri::Builder::default().invoke_handler(tauri::generate_handler![
            list_bot_todos,
            get_bot_todo_detail,
            create_bot_todo,
            update_bot_todo,
            add_bot_todo_comment,
            mark_bot_todo_deliverable_read,
            wake_bot_todo,
            retry_delegated_child,
            delete_bot_todo,
        ]);
    }
}

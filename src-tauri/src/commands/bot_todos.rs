use crate::state::AppState;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AddBotTodoActivityParams, AddBotTodoCommentResponse, BotTodoDetail, BotTodoRecord,
    CreateBotTodoParams, DeleteBotTodoResponse, EngineId, EnqueueThreadPromptRequest,
    ListBotTodosParams, PromptDeliveryPreference, QueuedMessageSource, UpdateBotTodoParams,
};
use serde_json::json;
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

pub(crate) fn emit_todo_deleted(events: &dyn EventSink, deleted: &DeleteBotTodoResponse, bot_id: &str) {
    events.emit_json(
        "todo:deleted",
        json!({
            "todoId": deleted.deleted_id,
            "seq": deleted.seq,
            "botId": bot_id,
        }),
    );
}

#[tauri::command]
pub async fn list_bot_todos(
    state: State<'_, AppState>,
    bot_id: Option<String>,
    thread_id: Option<String>,
    status_filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<BotTodoRecord>, String> {
    let store = state.store.clone();
    let req = ListBotTodosParams {
        bot_id,
        thread_id,
        status_filter,
        limit,
    };
    tokio::task::spawn_blocking(move || store.bot_todo_list(req))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_bot_todo_detail(
    state: State<'_, AppState>,
    todo_ref: String,
    bot_id: Option<String>,
) -> Result<Option<BotTodoDetail>, String> {
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || store.bot_todo_get_detail(&todo_ref, bot_id.as_deref()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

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
    let store = state.store.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let bots = store.list_shared_bots().unwrap_or_default();
        let matched_bot = bots.iter().find(|b| {
            b.id == bot_id.trim()
                || b.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(bot_id.trim().trim_start_matches('@'))
        });

        let resolved_bot_id = matched_bot
            .map(|b| b.id.clone())
            .unwrap_or_else(|| bot_id.trim().to_string());
        let resolved_handle = matched_bot
            .map(|b| b.handle.clone())
            .unwrap_or_else(|| format!("@{}", resolved_bot_id.trim_start_matches('@')));
        let resolved_name = matched_bot
            .map(|b| b.name.clone())
            .unwrap_or_else(|| resolved_handle.clone());

        let resolved_thread_id = if !thread_id.trim().is_empty() {
            thread_id.trim().to_string()
        } else if let Some(bot_tid) = matched_bot
            .and_then(|b| b.thread_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            bot_tid.to_string()
        } else {
            format!("bot-board:{resolved_bot_id}")
        };

        let repo_id = store
            .get_thread(&resolved_thread_id)
            .ok()
            .flatten()
            .map(|t| t.repo)
            .filter(|r| !r.trim().is_empty() && r != "global" && r != "global-space");

        let req = CreateBotTodoParams {
            bot_id: resolved_bot_id,
            bot_handle: resolved_handle,
            bot_name: resolved_name,
            thread_id: resolved_thread_id,
            repo_id,
            title,
            acceptance_criteria: acceptance_criteria.unwrap_or_default(),
            status,
            priority,
            created_by: Some("user".to_string()),
            actor_id: None,
            actor_name: Some("你".to_string()),
            actor_handle: None,
            initial_body: None,
            child_thread_id: None,
            question_set_id: None,
            client_op_id: None,
            firewall_tainted: false,
        };
        store.bot_todo_create(req)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    emit_todo_updated(state.events.as_ref(), &outcome.detail);
    Ok(outcome.detail)
}

#[tauri::command]
pub async fn update_bot_todo(
    state: State<'_, AppState>,
    todo_ref: String,
    status: Option<String>,
    title: Option<String>,
    acceptance_criteria: Option<String>,
    assignee_bot_id: Option<String>,
    body: Option<String>,
) -> Result<BotTodoDetail, String> {
    let store = state.store.clone();
    let detail = tokio::task::spawn_blocking(move || {
        let (assignee_id, assignee_handle, assignee_name) = if let Some(ref raw_assignee) =
            assignee_bot_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            let bots = store.list_shared_bots().unwrap_or_default();
            if let Some(bot) = bots.iter().find(|b| {
                b.id == *raw_assignee
                    || b.handle
                        .trim()
                        .trim_start_matches('@')
                        .eq_ignore_ascii_case(raw_assignee.trim_start_matches('@'))
            }) {
                (
                    Some(bot.id.clone()),
                    Some(bot.handle.clone()),
                    Some(bot.name.clone()),
                )
            } else {
                (Some((*raw_assignee).to_string()), None, None)
            }
        } else {
            (None, None, None)
        };

        let req = UpdateBotTodoParams {
            todo_ref,
            status,
            title,
            acceptance_criteria,
            assignee_bot_id: assignee_id,
            assignee_bot_handle: assignee_handle,
            assignee_bot_name: assignee_name,
            body,
            actor_kind: Some("user".to_string()),
            actor_name: Some("你".to_string()),
            ..Default::default()
        };
        store.bot_todo_update(req)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    emit_todo_updated(state.events.as_ref(), &detail);
    Ok(detail)
}

#[tauri::command]
pub async fn add_bot_todo_comment(
    state: State<'_, AppState>,
    todo_ref: String,
    body: String,
    wake_bot: Option<bool>,
) -> Result<AddBotTodoCommentResponse, String> {
    let clean_body = body.trim().to_string();
    if clean_body.is_empty() {
        return Err("评论内容不能为空".to_string());
    }
    let store = state.store.clone();
    let req = AddBotTodoActivityParams {
        todo_ref,
        bot_id_hint: None,
        actor_kind: "user".to_string(),
        actor_id: None,
        actor_name: "你".to_string(),
        actor_handle: None,
        kind: "comment".to_string(),
        from_status: None,
        to_status: None,
        body: clean_body.clone(),
        thread_id: None,
        child_thread_id: None,
        question_set_id: None,
        meta: json!({ "silent": wake_bot == Some(false) }),
    };

    let detail = tokio::task::spawn_blocking(move || store.bot_todo_add_activity(req))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    emit_todo_updated(state.events.as_ref(), &detail);

    // Default (`wake_bot !== false`): enqueue an invisible `AgentWake` to wake the owning Bot
    // without polluting the main chat stream with raw system/user bubbles.
    let should_wake = wake_bot.unwrap_or(true);
    let mut enqueued_message_id: Option<String> = None;
    if should_wake
        && !detail.todo.thread_id.trim().is_empty()
        && !detail.todo.thread_id.starts_with("bot-board:")
    {
        let store_wake = state.store.clone();
        let target_tid = detail.todo.thread_id.clone();
        let target_bot_id = detail.todo.bot_id.clone();
        let todo_repo_id = detail.todo.repo_id.clone();
        let (engine, cwd, model_override, effort_override) =
            tokio::task::spawn_blocking(move || {
                let thread = store_wake.get_thread(&target_tid).ok().flatten();
                let bots = store_wake.list_shared_bots().unwrap_or_default();
                let bot = bots.iter().find(|b| b.id == target_bot_id);
                let default_engine = store_wake
                    .get_settings()
                    .map(|s| s.default_engine)
                    .unwrap_or(EngineId::Agy);
                let engine = thread
                    .as_ref()
                    .and_then(|t| t.acp_engine)
                    .or_else(|| bot.map(|b| EngineId::from_str_lossy(&b.engine)))
                    .unwrap_or(default_engine);
                let cwd = thread
                    .as_ref()
                    .and_then(|t| t.worktree_path.clone())
                    .or_else(|| {
                        let target_repo = thread
                            .as_ref()
                            .map(|t| t.repo.as_str())
                            .or(todo_repo_id.as_deref())?;
                        store_wake
                            .list_repos()
                            .ok()?
                            .into_iter()
                            .find(|r| r.id == target_repo || r.name == target_repo)
                            .map(|r| r.path)
                    });
                (
                    engine,
                    cwd,
                    bot.and_then(|b| b.model_id.clone()),
                    bot.and_then(|b| b.effort.clone()),
                )
            })
            .await
            .map_err(|e| e.to_string())?;

        let wake_text = format!(
            "[系统唤醒 · 事项评论]\n事项 #{}（{}）收到主人新评论：\n\n{}\n\n请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [{}](keel://todo/{})）。",
            detail.todo.seq,
            detail.todo.title,
            clean_body,
            detail.todo.title,
            detail.todo.seq
        );

        match state
            .queue
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: detail.todo.thread_id.clone(),
                engine,
                text: wake_text,
                client_operation_id: None,
                source: QueuedMessageSource::AgentWake,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd,
                agent_handle: Some(detail.todo.bot_handle.clone()),
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override,
                effort_override,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: detail.todo.firewall_tainted,
            })
            .await
        {
            Ok(resp) => {
                enqueued_message_id = resp.card.map(|c| c.id);
            }
            Err(err) => {
                tracing::warn!(
                    todo_id = %detail.todo.id,
                    thread_id = %detail.todo.thread_id,
                    "Failed to enqueue AgentWake for todo comment: {err}"
                );
            }
        }
    }

    Ok(AddBotTodoCommentResponse {
        detail,
        enqueued_message_id,
    })
}

#[tauri::command]
pub async fn delete_bot_todo(
    state: State<'_, AppState>,
    todo_ref: String,
) -> Result<DeleteBotTodoResponse, String> {
    let store = state.store.clone();
    let (deleted, existing_bot_id) = tokio::task::spawn_blocking(move || {
        let existing_bot_id = store
            .bot_todo_get_detail(&todo_ref, None)
            .ok()
            .flatten()
            .map(|d| d.todo.bot_id)
            .unwrap_or_default();
        let deleted = store.bot_todo_delete(&todo_ref)?;
        Ok::<_, anyhow::Error>((deleted, existing_bot_id))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    emit_todo_deleted(state.events.as_ref(), &deleted, &existing_bot_id);
    Ok(deleted)
}

#[cfg(test)]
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
            delete_bot_todo,
        ]);
    }
}

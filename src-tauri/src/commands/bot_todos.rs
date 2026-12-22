use crate::state::AppState;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AddBotTodoActivityParams, AddBotTodoCommentResponse, BotTodoDetail, BotTodoRecord,
    CreateBotTodoParams, DeleteBotTodoResponse, EngineId, EnqueueThreadPromptRequest,
    ListBotTodosParams, MarkBotTodoDeliverableReadResponse, ProjectRun, PromptDeliveryPreference,
    QueuedMessageSource, UpdateBotTodoParams,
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
    let store = state.store.clone();
    let mesh = state.mesh_runtime.clone();
    let (detail, reassigned_target) = tokio::task::spawn_blocking(move || {
        let existing_before = store.bot_todo_get_detail(&todo_ref, None)?.map(|d| d.todo);
        let (assignee_id, assignee_handle, assignee_name, target_bot_for_wake) = if let Some(
            ref raw_assignee,
        ) =
            assignee_bot_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let bots = store.list_shared_bots().unwrap_or_default();
            if let Some(bot) = bots.iter().find(|b| {
                b.id == *raw_assignee
                    || b.handle
                        .trim()
                        .trim_start_matches('@')
                        .eq_ignore_ascii_case(raw_assignee.trim_start_matches('@'))
            }) {
                // Firewall check: never reassign a firewalled or tainted Todo to a remote Bot.
                if let Some(ref prev) = existing_before {
                    let is_remote = mesh.is_remote_host(&bot.host_node_id);
                    if is_remote {
                        let repo_fw = prev.repo_id.as_deref().is_some_and(|rid| {
                            store
                                .list_repos()
                                .unwrap_or_default()
                                .iter()
                                .any(|r| r.firewall && (r.id == rid || r.name.eq_ignore_ascii_case(rid)))
                        });
                        if prev.firewall_tainted || repo_fw {
                            anyhow::bail!(
                                "FIREWALL_BLOCKED: 事项 #{} 受记忆隔离防火墙保护，禁止转派给远端 Bot '{}'。",
                                prev.seq,
                                bot.handle
                            );
                        }
                    }
                }
                let changed = existing_before
                    .as_ref()
                    .is_some_and(|prev| prev.bot_id != bot.id);
                (
                    Some(bot.id.clone()),
                    Some(bot.handle.clone()),
                    Some(bot.name.clone()),
                    changed.then(|| bot.clone()),
                )
            } else {
                (Some((*raw_assignee).to_string()), None, None, None)
            }
        } else {
            (None, None, None, None)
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
            force_reason,
            expected_version,
            waiting_note,
            ..Default::default()
        };
        let updated = store.bot_todo_update(req)?;
        Ok::<_, anyhow::Error>((updated, target_bot_for_wake))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    emit_todo_updated(state.events.as_ref(), &detail);

    // Reassigning to a new Bot automatically dispatches an invisible `AgentWake`.
    if let Some(target_bot) = reassigned_target {
        let target_tid = target_bot
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| detail.todo.thread_id.clone());
        if !target_tid.is_empty() && !target_tid.starts_with("bot-board:") {
            let engine = EngineId::from_str_lossy(&target_bot.engine);
            let wake_text = format!(
                "[系统唤醒 · 事项转派]\n主人已将事项 #{}（{}）转派给你负责。\n完成标准：{}\n\n请查看事项详情并推进落实，完结后调用 `bot_todo(update, status=\"done\", resolution_summary=...)`。",
                detail.todo.seq,
                detail.todo.title,
                if detail.todo.acceptance_criteria.trim().is_empty() {
                    "（未填写）"
                } else {
                    detail.todo.acceptance_criteria.trim()
                }
            );
            let _ = state
                .queue
                .enqueue_prompt(EnqueueThreadPromptRequest {
                    thread_id: target_tid,
                    engine,
                    text: wake_text,
                    client_operation_id: None,
                    source: QueuedMessageSource::AgentWake,
                    delivery: PromptDeliveryPreference::Auto,
                    mention: None,
                    cwd: None,
                    agent_handle: Some(target_bot.handle.clone()),
                    custom_agent_id: None,
                    attachments: Vec::new(),
                    model_override: target_bot.model_id.clone(),
                    effort_override: target_bot.effort.clone(),
                    skip_orchestration_hint: true,
                    steer_into_turn_id: None,
                    firewall_tainted: detail.todo.firewall_tainted,
                })
                .await;
        }
    }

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
pub async fn mark_bot_todo_deliverable_read(
    state: State<'_, AppState>,
    todo_ref: String,
    bot_id: Option<String>,
) -> Result<MarkBotTodoDeliverableReadResponse, String> {
    let store = state.store.clone();
    let resp = tokio::task::spawn_blocking(move || {
        store.bot_todo_mark_deliverable_read(&todo_ref, bot_id.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    for todo in &resp.updated_todos {
        state.events.emit_json(
            "todo:updated",
            json!({
                "todo": todo,
                "latestActivity": serde_json::Value::Null,
            }),
        );
    }

    Ok(resp)
}

#[tauri::command]
pub async fn wake_bot_todo(
    state: State<'_, AppState>,
    todo_ref: String,
    note: Option<String>,
) -> Result<AddBotTodoCommentResponse, String> {
    let store = state.store.clone();
    let detail = tokio::task::spawn_blocking(move || {
        store
            .bot_todo_get_detail(&todo_ref, None)?
            .ok_or_else(|| anyhow::anyhow!("未找到事项 `{todo_ref}`"))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    let store_wake = state.store.clone();
    let target_bot_id = detail.todo.bot_id.clone();
    let fallback_tid = detail.todo.thread_id.clone();
    let todo_repo_id = detail.todo.repo_id.clone();
    let fallback_bot_handle = detail.todo.bot_handle.clone();
    let (resolved_tid, engine, cwd, model_override, effort_override, bot_handle) =
        tokio::task::spawn_blocking(move || {
            let bots = store_wake.list_shared_bots().unwrap_or_default();
            let bot = bots.iter().find(|b| b.id == target_bot_id);
            let target_tid = bot
                .and_then(|b| b.thread_id.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| fallback_tid.clone());
            let thread = store_wake.get_thread(&target_tid).ok().flatten();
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
                target_tid,
                engine,
                cwd,
                bot.and_then(|b| b.model_id.clone()),
                bot.and_then(|b| b.effort.clone()),
                bot.map(|b| b.handle.clone())
                    .unwrap_or(fallback_bot_handle),
            )
        })
        .await
        .map_err(|e| e.to_string())?;

    if resolved_tid.trim().is_empty() || resolved_tid.starts_with("bot-board:") {
        return Err("该事项尚未关联可唤醒的 Bot 主会话".to_string());
    }

    let extra_note = note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|n| format!("\n补充说明：{n}"))
        .unwrap_or_default();
    let wake_text = format!(
        "[系统唤醒 · 事项跟进]\n主人请求立即跟进事项 #{}（{}，当前状态：{}）。\n完成标准：{}{}\n\n请检查最新进展并推进执行；如需更新状态或交付结论请调用 `bot_todo(update)`。",
        detail.todo.seq,
        detail.todo.title,
        detail.todo.status,
        if detail.todo.acceptance_criteria.trim().is_empty() {
            "（未填写）"
        } else {
            detail.todo.acceptance_criteria.trim()
        },
        extra_note
    );

    let resp = state
        .queue
        .enqueue_prompt(EnqueueThreadPromptRequest {
            thread_id: resolved_tid,
            engine,
            text: wake_text,
            client_operation_id: None,
            source: QueuedMessageSource::AgentWake,
            delivery: PromptDeliveryPreference::Auto,
            mention: None,
            cwd,
            agent_handle: Some(bot_handle),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override,
            effort_override,
            skip_orchestration_hint: true,
            steer_into_turn_id: None,
            firewall_tainted: detail.todo.firewall_tainted,
        })
        .await
        .map_err(|e| e.to_string())?;

    Ok(AddBotTodoCommentResponse {
        detail,
        enqueued_message_id: resp.card.map(|c| c.id),
    })
}

#[tauri::command]
pub async fn retry_delegated_child(
    state: State<'_, AppState>,
    child_thread_id: String,
    prompt: Option<String>,
) -> Result<ProjectRun, String> {
    state
        .mcp_hub
        .retry_delegated_child(&child_thread_id, prompt)
        .await
        .map_err(|e| e.to_string())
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
            mark_bot_todo_deliverable_read,
            wake_bot_todo,
            retry_delegated_child,
            delete_bot_todo,
        ]);
    }
}

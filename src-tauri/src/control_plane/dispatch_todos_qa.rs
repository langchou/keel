use crate::commands::bot_todos::{emit_todo_deleted, emit_todo_updated};
use crate::commands::plan_qa::{
    add_document_annotation_in_dir, build_annotation_revision_prompt_in_dir,
    create_structured_question_set, delete_document_annotation_in_dir,
    deliver_structured_question_answers, list_artifact_revisions_in_dir,
    list_document_annotations_in_dir, list_pending_structured_questions_in_dir,
    list_structured_questions_in_dir, resolve_document_annotation_in_dir,
    submit_structured_question_answers_in_dir_with_status, AddDocumentAnnotationRequest,
    CreateStructuredQuestionsRequest, StructuredQuestionAnswer, StructuredQuestionSet,
};
use crate::control_plane::dispatcher::{
    opt_bool, opt_i64, opt_str, opt_usize, parse_arg, req_bool, req_str,
};
use crate::remote::rpc::KernelServices;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AddBotTodoActivityParams, AddBotTodoCommentResponse, BotTodoDetail, BotTodoRecord,
    CreateBotTodoParams, DeleteBotTodoResponse, EngineId, EnqueueThreadPromptRequest,
    ListBotTodosParams, MarkBotTodoDeliverableReadResponse, PromptDeliveryPreference,
    QueuedMessageSource, UpdateBotTodoParams,
};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) async fn list_bot_todos_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: Option<String>,
    thread_id: Option<String>,
    status_filter: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<BotTodoRecord>> {
    let store = kernel.store.clone();
    let req = ListBotTodosParams {
        bot_id,
        thread_id,
        status_filter,
        limit,
    };
    tokio::task::spawn_blocking(move || store.bot_todo_list(req)).await?
}

pub(crate) async fn get_bot_todo_detail_cmd(
    kernel: &Arc<KernelServices>,
    todo_ref: String,
    bot_id: Option<String>,
) -> Result<Option<BotTodoDetail>> {
    let store = kernel.store.clone();
    tokio::task::spawn_blocking(move || store.bot_todo_get_detail(&todo_ref, bot_id.as_deref()))
        .await?
}

pub(crate) async fn create_bot_todo_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: String,
    thread_id: String,
    title: String,
    acceptance_criteria: Option<String>,
    status: Option<String>,
    priority: Option<String>,
) -> Result<BotTodoDetail> {
    let store = kernel.store.clone();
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
        // Reuse canonical `FirewallSnapshot` for 1:1 parity across `boundRepos`, `config_json`,
        // `scope_summary`, `bot.thread_id`, and repo/thread taint flags.
        let fw_snap = crate::control_plane::dispatcher::FirewallSnapshot::from_store_sync(&store);
        let firewall_tainted = fw_snap.is_thread_firewalled(&resolved_thread_id)
            || fw_snap.is_bot_firewalled(&resolved_bot_id)
            || fw_snap.is_bot_firewalled(&resolved_handle)
            || repo_id
                .as_deref()
                .is_some_and(|r| fw_snap.matches_repo_ref(r));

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
            firewall_tainted,
        };
        store.bot_todo_create(req)
    })
    .await??;

    emit_todo_updated(kernel.event_bus.as_ref(), &outcome.detail);
    Ok(outcome.detail)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_bot_todo_cmd(
    kernel: &Arc<KernelServices>,
    todo_ref: String,
    status: Option<String>,
    title: Option<String>,
    acceptance_criteria: Option<String>,
    assignee_bot_id: Option<String>,
    body: Option<String>,
    force_reason: Option<String>,
    expected_version: Option<i64>,
    waiting_note: Option<String>,
) -> Result<BotTodoDetail> {
    let store = kernel.store.clone();
    let mesh = kernel.mesh_runtime.clone();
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
                if let Some(ref prev) = existing_before {
                    let is_remote = mesh.is_remote_host(&bot.host_node_id);
                    if is_remote {
                        let repo_fw = prev.repo_id.as_deref().is_some_and(|rid| {
                            store.list_repos().unwrap_or_default().iter().any(|r| {
                                r.firewall
                                    && (r.id == rid || r.name.eq_ignore_ascii_case(rid))
                            })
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
    .await??;

    emit_todo_updated(kernel.event_bus.as_ref(), &detail);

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
            let _ = kernel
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

pub(crate) async fn add_bot_todo_comment_cmd(
    kernel: &Arc<KernelServices>,
    todo_ref: String,
    body: String,
    wake_bot: Option<bool>,
) -> Result<AddBotTodoCommentResponse> {
    let clean_body = body.trim().to_string();
    if clean_body.is_empty() {
        anyhow::bail!("评论内容不能为空");
    }
    let store = kernel.store.clone();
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

    let detail = tokio::task::spawn_blocking(move || store.bot_todo_add_activity(req)).await??;
    emit_todo_updated(kernel.event_bus.as_ref(), &detail);

    let should_wake = wake_bot.unwrap_or(true);
    let mut enqueued_message_id: Option<String> = None;
    if should_wake
        && !detail.todo.thread_id.trim().is_empty()
        && !detail.todo.thread_id.starts_with("bot-board:")
    {
        let store_wake = kernel.store.clone();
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
            .await?;

        let wake_text = format!(
            "[系统唤醒 · 事项评论]\n事项 #{}（{}）收到主人新评论：\n\n{}\n\n请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`，并在主聊天给出简短回复（可引用 [{}](keel://todo/{})）。",
            detail.todo.seq,
            detail.todo.title,
            clean_body,
            detail.todo.title,
            detail.todo.seq
        );

        match kernel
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

pub(crate) async fn mark_bot_todo_deliverable_read_cmd(
    kernel: &Arc<KernelServices>,
    todo_ref: String,
    bot_id: Option<String>,
) -> Result<MarkBotTodoDeliverableReadResponse> {
    let store = kernel.store.clone();
    let resp = tokio::task::spawn_blocking(move || {
        store.bot_todo_mark_deliverable_read(&todo_ref, bot_id.as_deref())
    })
    .await??;

    for todo in &resp.updated_todos {
        kernel.event_bus.emit_json(
            "todo:updated",
            json!({
                "todo": todo,
                "latestActivity": Value::Null,
            }),
        );
    }
    Ok(resp)
}

pub(crate) async fn wake_bot_todo_cmd(
    kernel: &Arc<KernelServices>,
    todo_ref: String,
    note: Option<String>,
) -> Result<AddBotTodoCommentResponse> {
    let store = kernel.store.clone();
    let detail = tokio::task::spawn_blocking(move || {
        store
            .bot_todo_get_detail(&todo_ref, None)?
            .ok_or_else(|| anyhow!("未找到事项 `{todo_ref}`"))
    })
    .await??;

    let store_wake = kernel.store.clone();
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
        .await?;

    if resolved_tid.trim().is_empty() || resolved_tid.starts_with("bot-board:") {
        anyhow::bail!("该事项尚未关联可唤醒的 Bot 主会话");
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

    let resp = kernel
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
        .await?;

    Ok(AddBotTodoCommentResponse {
        detail,
        enqueued_message_id: resp.card.map(|c| c.id),
    })
}

pub(crate) async fn delete_bot_todo_cmd(
    kernel: &Arc<KernelServices>,
    todo_ref: String,
) -> Result<DeleteBotTodoResponse> {
    let store = kernel.store.clone();
    let (deleted, existing_meta) = tokio::task::spawn_blocking(move || {
        let existing_meta = store
            .bot_todo_get_detail(&todo_ref, None)
            .ok()
            .flatten()
            .map(|d| {
                (
                    d.todo.bot_id,
                    Some(d.todo.thread_id),
                    d.todo.repo_id,
                    d.todo.firewall_tainted,
                )
            })
            .unwrap_or_else(|| (String::new(), None, None, false));
        let deleted = store.bot_todo_delete(&todo_ref)?;
        Ok::<_, anyhow::Error>((deleted, existing_meta))
    })
    .await??;

    let (bot_id, thread_id, repo_id, firewall_tainted) = existing_meta;
    emit_todo_deleted(
        kernel.event_bus.as_ref(),
        &deleted,
        &bot_id,
        thread_id.as_deref(),
        repo_id.as_deref(),
        firewall_tainted,
    );
    Ok(deleted)
}

pub(crate) async fn submit_structured_question_answers_cmd(
    kernel: &Arc<KernelServices>,
    question_set_id: String,
    answers: Vec<StructuredQuestionAnswer>,
) -> Result<StructuredQuestionSet> {
    let data_dir = kernel.store.data_dir().clone();
    let (mut result, newly_answered) = tokio::task::spawn_blocking(move || {
        submit_structured_question_answers_in_dir_with_status(&data_dir, &question_set_id, answers)
    })
    .await??;

    if !newly_answered {
        result.delivered_in_turn = Some(false);
        return Ok(result);
    }

    let delivered_in_turn = deliver_structured_question_answers(&result);
    result.delivered_in_turn = Some(delivered_in_turn);

    if let Some(ref linked_todo_id) = result.todo_id.clone() {
        let answers_slice = result.answers.as_deref().unwrap_or(&[]);
        let mut answer_lines: Vec<String> = Vec::with_capacity(result.questions.len());
        let mut answered_count = 0usize;
        for q in &result.questions {
            let ans = answers_slice.iter().find(|a| a.question_id == q.id);
            let mut chosen: Vec<String> = Vec::new();
            if let Some(a) = ans {
                for oid in &a.selected_options {
                    if let Some(opt) = q.options.iter().find(|o| o.id == *oid || o.label == *oid) {
                        chosen.push(opt.label.clone());
                    } else {
                        chosen.push(oid.clone());
                    }
                }
                if let Some(other) = a
                    .free_text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    chosen.push(other.to_string());
                }
            }
            if !chosen.is_empty() {
                answered_count += 1;
            }
            let val = if chosen.is_empty() {
                "（未作答）".to_string()
            } else {
                chosen.join("；")
            };
            answer_lines.push(format!("{} → {}", q.question, val));
        }
        let answers_body = answer_lines.join("\n");
        let prompt_quote = result
            .questions
            .last()
            .or_else(|| result.questions.first())
            .map(|q| q.question.clone());
        let total_questions = result.questions.len();

        let store_for_todo = kernel.store.clone();
        let todo_id_clone = linked_todo_id.clone();
        let qset_id_clone = result.id.clone();
        let answers_body_clone = answers_body.clone();
        let prompt_quote_clone = prompt_quote.clone();

        let updated_detail = tokio::task::spawn_blocking(move || {
            store_for_todo.bot_todo_record_question_answered(
                &todo_id_clone,
                &qset_id_clone,
                total_questions,
                answered_count,
                prompt_quote_clone.as_deref(),
                &answers_body_clone,
            )
        })
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();

        if let Some(detail) = updated_detail {
            emit_todo_updated(kernel.event_bus.as_ref(), &detail);

            if !delivered_in_turn {
                let target_thread_id = if detail.todo.thread_id.trim().is_empty() {
                    result.thread_id.clone()
                } else {
                    detail.todo.thread_id.clone()
                };
                if !target_thread_id.starts_with("bot-board:") {
                    let store_wake = kernel.store.clone();
                    let tid_for_lookup = target_thread_id.clone();
                    let bot_id_for_lookup = detail.todo.bot_id.clone();
                    let todo_repo_for_lookup = detail.todo.repo_id.clone();
                    let (engine, cwd, model_override, effort_override) =
                        tokio::task::spawn_blocking(move || {
                            let thread = store_wake.get_thread(&tid_for_lookup).ok().flatten();
                            let bots = store_wake.list_shared_bots().unwrap_or_default();
                            let bot = bots.iter().find(|b| b.id == bot_id_for_lookup);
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
                                    let repo_key = thread
                                        .as_ref()
                                        .map(|t| t.repo.as_str())
                                        .or(todo_repo_for_lookup.as_deref())?;
                                    store_wake
                                        .list_repos()
                                        .ok()?
                                        .into_iter()
                                        .find(|r| r.id == repo_key || r.name == repo_key)
                                        .map(|r| r.path)
                                });
                            (
                                engine,
                                cwd,
                                bot.and_then(|b| b.model_id.clone()),
                                bot.and_then(|b| b.effort.clone()),
                            )
                        })
                        .await?;

                    let wake_text = format!(
                        "[系统唤醒 · 事项拍板回执]\n主人在右侧事项 #{}（{}）完成了决策拍板（{}/{}）：\n{}\n\n请根据主人的拍板结论继续推进任务，或调用 `bot_todo(update)` 更新/关闭该事项，并在主聊天给出简短汇报（可附内联链接 [{}](keel://todo/{})）。",
                        detail.todo.seq,
                        detail.todo.title,
                        answered_count,
                        total_questions,
                        answers_body,
                        detail.todo.title,
                        detail.todo.seq
                    );

                    if let Err(err) = kernel
                        .queue
                        .enqueue_prompt(EnqueueThreadPromptRequest {
                            thread_id: target_thread_id.clone(),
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
                        tracing::warn!(
                            todo_id = %detail.todo.id,
                            thread_id = %target_thread_id,
                            "Failed to enqueue invisible AgentWake for sidebar decision answer: {err}"
                        );
                    }
                }
            }
        }
    }

    kernel.event_bus.emit_json(
        "qa:questions_answered",
        json!({
            "threadId": result.thread_id,
            "questionSet": result,
            "deliveredInTurn": delivered_in_turn,
        }),
    );

    kernel.queue.schedule_drain(result.thread_id.clone());
    Ok(result)
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "list_bot_todos" => match opt_usize(params, &["limit"]) {
            Ok(limit) => {
                let bot_id = opt_str(params, &["botId", "bot_id"]);
                let thread_id = opt_str(params, &["threadId", "thread_id"]);
                let status_filter = opt_str(params, &["statusFilter", "status_filter"]);
                list_bot_todos_cmd(kernel, bot_id, thread_id, status_filter, limit)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "get_bot_todo_detail" => match req_str(params, &["todoRef", "todo_ref"]) {
            Ok(todo_ref) => {
                let bot_id = opt_str(params, &["botId", "bot_id"]);
                get_bot_todo_detail_cmd(kernel, todo_ref, bot_id)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "create_bot_todo" => match (
            req_str(params, &["botId", "bot_id"]),
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["title"]),
        ) {
            (Ok(bot_id), Ok(thread_id), Ok(title)) => {
                let acceptance_criteria =
                    opt_str(params, &["acceptanceCriteria", "acceptance_criteria"]);
                let status = opt_str(params, &["status"]);
                let priority = opt_str(params, &["priority"]);
                create_bot_todo_cmd(
                    kernel,
                    bot_id,
                    thread_id,
                    title,
                    acceptance_criteria,
                    status,
                    priority,
                )
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "update_bot_todo" => match (
            req_str(params, &["todoRef", "todo_ref"]),
            opt_i64(params, &["expectedVersion", "expected_version"]),
        ) {
            (Ok(todo_ref), Ok(expected_version)) => {
                let status = opt_str(params, &["status"]);
                let title = opt_str(params, &["title"]);
                let acceptance_criteria =
                    opt_str(params, &["acceptanceCriteria", "acceptance_criteria"]);
                let assignee_bot_id = opt_str(params, &["assigneeBotId", "assignee_bot_id"]);
                let body = opt_str(params, &["body"]);
                let force_reason = opt_str(params, &["forceReason", "force_reason"]);
                let waiting_note = opt_str(params, &["waitingNote", "waiting_note"]);
                update_bot_todo_cmd(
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
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "add_bot_todo_comment" => match (
            req_str(params, &["todoRef", "todo_ref"]),
            req_str(params, &["body"]),
        ) {
            (Ok(todo_ref), Ok(body)) => {
                let wake_bot = opt_bool(params, &["wakeBot", "wake_bot"]);
                add_bot_todo_comment_cmd(kernel, todo_ref, body, wake_bot)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "mark_bot_todo_deliverable_read" => match req_str(params, &["todoRef", "todo_ref"]) {
            Ok(todo_ref) => {
                let bot_id = opt_str(params, &["botId", "bot_id"]);
                mark_bot_todo_deliverable_read_cmd(kernel, todo_ref, bot_id)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "wake_bot_todo" => match req_str(params, &["todoRef", "todo_ref"]) {
            Ok(todo_ref) => {
                let note = opt_str(params, &["note"]);
                wake_bot_todo_cmd(kernel, todo_ref, note)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "delete_bot_todo" => match req_str(params, &["todoRef", "todo_ref"]) {
            Ok(todo_ref) => delete_bot_todo_cmd(kernel, todo_ref)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "list_document_annotations" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => {
                let target_type = opt_str(params, &["targetType", "target_type"]);
                let target_id = opt_str(params, &["targetId", "target_id"]);
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    list_document_annotations_in_dir(
                        &data_dir,
                        &thread_id,
                        target_type.as_deref(),
                        target_id.as_deref(),
                    )
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "add_document_annotation" => {
            match parse_arg::<AddDocumentAnnotationRequest>(params, &["req"]) {
                Ok(req) => {
                    let data_dir = kernel.store.data_dir().clone();
                    tokio::task::spawn_blocking(move || {
                        add_document_annotation_in_dir(&data_dir, req)
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "resolve_document_annotation" => match (
            req_str(params, &["id"]),
            req_bool(params, &["resolved"]),
        ) {
            (Ok(id), Ok(resolved)) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    resolve_document_annotation_in_dir(&data_dir, &id, resolved)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "delete_document_annotation" => match req_str(params, &["id"]) {
            Ok(id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    delete_document_annotation_in_dir(&data_dir, &id)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "build_annotation_revision_prompt" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["targetType", "target_type"]),
            req_str(params, &["targetId", "target_id"]),
        ) {
            (Ok(thread_id), Ok(target_type), Ok(target_id)) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    build_annotation_revision_prompt_in_dir(
                        &data_dir,
                        &thread_id,
                        &target_type,
                        &target_id,
                    )
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "list_artifact_revisions" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["artifactId", "artifact_id"]),
        ) {
            (Ok(thread_id), Ok(artifact_id)) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    list_artifact_revisions_in_dir(&data_dir, &thread_id, &artifact_id)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "list_structured_questions" => match req_str(params, &["threadId", "thread_id"]) {
            Ok(thread_id) => {
                let data_dir = kernel.store.data_dir().clone();
                tokio::task::spawn_blocking(move || {
                    list_structured_questions_in_dir(&data_dir, &thread_id)
                })
                .await
                .map_err(|e| anyhow!(e))
                .and_then(|r| r)
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "list_pending_structured_questions" => {
            let data_dir = kernel.store.data_dir().clone();
            tokio::task::spawn_blocking(move || {
                list_pending_structured_questions_in_dir(&data_dir)
            })
            .await
            .map_err(|e| anyhow!(e))
            .and_then(|r| r)
            .and_then(|v| Ok(serde_json::to_value(v)?))
        }
        "create_structured_questions" => {
            match parse_arg::<CreateStructuredQuestionsRequest>(params, &["req"]) {
                Ok(req) => {
                    let data_dir = kernel.store.data_dir().clone();
                    tokio::task::spawn_blocking(move || {
                        create_structured_question_set(
                            &data_dir,
                            &req.thread_id,
                            &req.title,
                            req.context_markdown.as_deref(),
                            req.questions,
                        )
                    })
                    .await
                    .map_err(|e| anyhow!(e))
                    .and_then(|r| r)
                    .and_then(|v| Ok(serde_json::to_value(v)?))
                }
                Err(e) => Err(e),
            }
        }
        "submit_structured_question_answers" => match (
            req_str(params, &["questionSetId", "question_set_id"]),
            parse_arg::<Vec<StructuredQuestionAnswer>>(params, &["answers"]),
        ) {
            (Ok(question_set_id), Ok(answers)) => {
                submit_structured_question_answers_cmd(kernel, question_set_id, answers)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

use crate::bot_scheduler::{
    bot_scheduler_status_for_store, execute_bot_with_acp, list_bot_runs_from_db,
    read_bot_disk_profile_for_store, save_bot_disk_profile_for_store, BotDiskProfile,
    BotRunRecord, BotSchedulerStatus,
};
use crate::control_plane::dispatcher::{
    opt_bool, opt_str, opt_usize, parse_arg, req_str,
};
use crate::remote::rpc::KernelServices;
use crate::types::{
    DelegateTaskRequest, DispatchSwarmWorkerRequest, EngineId, HandoffThreadRequest,
    ReplyDelegatedQuestionRequest, SendChildMessageRequest, SharedBotRecord, SwarmStartRequest,
    UpsertSharedBotRequest,
};
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::sync::Arc;

pub(crate) async fn upsert_shared_bot_cmd(
    kernel: &Arc<KernelServices>,
    req: UpsertSharedBotRequest,
) -> Result<SharedBotRecord> {
    let saved = kernel.store.upsert_shared_bot(req)?;
    if kernel.mesh_runtime.is_remote_host(&saved.host_node_id) {
        let rt = kernel.mesh_runtime.clone();
        let saved_bg = saved.clone();
        tokio::spawn(async move {
            rt.sync_shared_bot_to_remote(&saved_bg).await;
        });
    }
    Ok(saved)
}

pub(crate) async fn delete_shared_bot_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: &str,
) -> Result<()> {
    let existing = kernel.store.get_shared_bot(bot_id).ok().flatten();
    kernel.store.delete_shared_bot(bot_id)?;
    if let Some(bot) = existing {
        if kernel.mesh_runtime.is_remote_host(&bot.host_node_id) {
            let rt = kernel.mesh_runtime.clone();
            tokio::spawn(async move {
                rt.delete_shared_bot_on_remote(&bot).await;
            });
        }
    }
    Ok(())
}

pub(crate) fn bot_scheduler_status_cmd(kernel: &Arc<KernelServices>) -> BotSchedulerStatus {
    bot_scheduler_status_for_store(&kernel.store)
}

pub(crate) async fn list_bot_runs_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<BotRunRecord>> {
    let data_dir = kernel.store.data_dir().to_path_buf();
    tokio::task::spawn_blocking(move || list_bot_runs_from_db(&data_dir, bot_id.as_deref(), limit))
        .await
        .map_err(|e| anyhow!("failed to join bot_runs query task: {e}"))?
}

pub(crate) async fn execute_shared_bot_live_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: &str,
    prompt: Option<String>,
) -> Result<BotRunRecord> {
    execute_bot_with_acp(
        kernel.store.clone(),
        kernel.acp.clone(),
        kernel.event_bus.clone(),
        bot_id,
        prompt,
        "manual",
    )
    .await
}

pub(crate) async fn read_bot_disk_profile_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: String,
    handle: Option<String>,
) -> Result<BotDiskProfile> {
    read_bot_disk_profile_for_store(&kernel.store, bot_id, handle).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn save_bot_disk_profile_cmd(
    kernel: &Arc<KernelServices>,
    bot_id: String,
    handle: String,
    soul_md: Option<String>,
    memory_md: Option<String>,
    timezone: Option<String>,
    config_json: Option<String>,
    reset_circuit: Option<bool>,
) -> Result<BotDiskProfile> {
    save_bot_disk_profile_for_store(
        &kernel.store,
        bot_id,
        handle,
        soul_md,
        memory_md,
        timezone,
        config_json,
        reset_circuit,
    )
    .await
}

pub(crate) async fn try_dispatch(
    kernel: &Arc<KernelServices>,
    method: &str,
    params: &Value,
) -> Option<Result<Value>> {
    let res: Result<Value> = match method {
        "get_mcp_hub_info" => serde_json::to_value(kernel.mcp_hub.info().await).map_err(Into::into),
        "start_swarm_run" => match parse_arg::<SwarmStartRequest>(params, &["req"]) {
            Ok(req) => kernel
                .mcp_hub
                .start_swarm(req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "dispatch_swarm_worker" => {
            match parse_arg::<DispatchSwarmWorkerRequest>(params, &["req"]) {
                Ok(req) => kernel
                    .mcp_hub
                    .dispatch_swarm_worker(req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "post_swarm_board_message" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["from"]),
            parse_arg::<EngineId>(params, &["engine"]),
            req_str(params, &["text"]),
        ) {
            (Ok(thread_id), Ok(from), Ok(engine), Ok(text)) => kernel
                .mcp_hub
                .post_board(&thread_id, from, engine, text)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => Err(e),
        },
        "steer_swarm_worker" => match (
            req_str(params, &["threadId", "thread_id"]),
            req_str(params, &["workerSlug", "worker_slug"]),
            req_str(params, &["instruction"]),
        ) {
            (Ok(thread_id), Ok(worker_slug), Ok(instruction)) => kernel
                .mcp_hub
                .steer_worker(&thread_id, &worker_slug, &instruction)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        },
        "delegate_child_task" => match parse_arg::<DelegateTaskRequest>(params, &["req"]) {
            Ok(req) => kernel
                .mcp_hub
                .delegate_child_task(req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "send_child_thread_message" => match parse_arg::<SendChildMessageRequest>(params, &["req"])
        {
            Ok(req) => kernel
                .mcp_hub
                .send_child_thread_message(req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "reply_delegated_question" => {
            match parse_arg::<ReplyDelegatedQuestionRequest>(params, &["req"]) {
                Ok(req) => kernel
                    .mcp_hub
                    .reply_delegated_question(req)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?)),
                Err(e) => Err(e),
            }
        }
        "cancel_delegated_child" => match req_str(params, &["childThreadId", "child_thread_id"]) {
            Ok(child_thread_id) => kernel
                .mcp_hub
                .cancel_delegated_child(&child_thread_id)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "handoff_thread" => match parse_arg::<HandoffThreadRequest>(params, &["req"]) {
            Ok(req) => kernel
                .mcp_hub
                .handoff_thread(req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "list_child_threads" => match req_str(params, &["parentThreadId", "parent_thread_id"]) {
            Ok(parent_thread_id) => kernel
                .mcp_hub
                .list_child_threads(&parent_thread_id)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "retry_delegated_child" => match req_str(params, &["childThreadId", "child_thread_id"]) {
            Ok(child_thread_id) => {
                let prompt = opt_str(params, &["prompt"]);
                kernel
                    .mcp_hub
                    .retry_delegated_child(&child_thread_id, prompt)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "list_shared_bots" => kernel
            .store
            .list_shared_bots()
            .and_then(|v| Ok(serde_json::to_value(v)?)),
        "upsert_shared_bot" => match parse_arg::<UpsertSharedBotRequest>(params, &["req"]) {
            Ok(req) => upsert_shared_bot_cmd(kernel, req)
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            Err(e) => Err(e),
        },
        "delete_shared_bot" => match req_str(params, &["botId", "bot_id"]) {
            Ok(bot_id) => delete_shared_bot_cmd(kernel, &bot_id)
                .await
                .map(|_| Value::Null),
            Err(e) => Err(e),
        },
        "run_shared_bot" => match req_str(params, &["botId", "bot_id"]) {
            Ok(bot_id) => {
                let prompt = opt_str(params, &["prompt"]);
                kernel
                    .mesh_runtime
                    .run_shared_bot(&bot_id, prompt)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "bot_scheduler_status" => {
            serde_json::to_value(bot_scheduler_status_cmd(kernel)).map_err(Into::into)
        }
        "list_bot_runs" => match opt_usize(params, &["limit"]) {
            Ok(limit) => {
                let bot_id = opt_str(params, &["botId", "bot_id"]);
                list_bot_runs_cmd(kernel, bot_id, limit)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "execute_shared_bot_live" => match req_str(params, &["botId", "bot_id"]) {
            Ok(bot_id) => {
                let prompt = opt_str(params, &["prompt"]);
                execute_shared_bot_live_cmd(kernel, &bot_id, prompt)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "read_bot_disk_profile" => match req_str(params, &["botId", "bot_id"]) {
            Ok(bot_id) => {
                let handle = opt_str(params, &["handle"]);
                read_bot_disk_profile_cmd(kernel, bot_id, handle)
                    .await
                    .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            Err(e) => Err(e),
        },
        "save_bot_disk_profile" => match (
            req_str(params, &["botId", "bot_id"]),
            req_str(params, &["handle"]),
        ) {
            (Ok(bot_id), Ok(handle)) => {
                let soul_md = opt_str(params, &["soulMd", "soul_md"]);
                let memory_md = opt_str(params, &["memoryMd", "memory_md"]);
                let timezone = opt_str(params, &["timezone"]);
                let config_json = opt_str(params, &["configJson", "config_json"]);
                let reset_circuit = opt_bool(params, &["resetCircuit", "reset_circuit"]);
                save_bot_disk_profile_cmd(
                    kernel,
                    bot_id,
                    handle,
                    soul_md,
                    memory_md,
                    timezone,
                    config_json,
                    reset_circuit,
                )
                .await
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        _ => return None,
    };
    Some(res)
}

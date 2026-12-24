use crate::types::{
    AddBotTodoActivityParams, AgentMemoryItem, AppSettings, BotTodoCreateOutcome, BotTodoDetail,
    BotTodoRecord, CreateBotTodoParams, CreateGlobalAgentRequest, DeleteBotTodoResponse,
    GlobalAgent, ListBotTodosParams, LivingArtifact, MemoryQueryRequest, MemoryUpsertRequest,
    ProjectRun, RepoWorkspace, SharedBotRecord, StreamItem, SwarmBoardPost, ThreadUiMetaPatch,
    UpdateBotTodoParams, UpdateGlobalAgentRequest, WorkerNode,
};
use anyhow::{bail, Result};
use serde_json::Value;
use std::collections::HashSet;

/// Event emitter abstraction so backend modules (ACP, MCP Hub, Lazy PTY) can
/// broadcast real-time updates to Tauri webviews while remaining 100% unit-testable.
pub trait EventSink: Send + Sync {
    fn emit_json(&self, event: &str, payload: Value);

    /// Internal control-plane hook invoked when an ACP permission request is resolved or timed out.
    fn on_permission_resolved(&self, _request_id: &str) {}

    /// Internal control-plane hook invoked when all pending permissions for a session are cleared.
    fn on_session_permissions_cleared(&self, _session_id: &str) {}

    /// Internal control-plane hook invoked when all pending permissions for a thread are cleared.
    fn on_thread_permissions_cleared(&self, _thread_id: &str) {}
}

pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn emit_json(&self, _event: &str, _payload: Value) {}
}

/// Shared contract exposed by `Store` for `acp` and `mcp_hub` modules.
/// Keeping this trait stable lets `acp-mcp` and `store-workspace` develop
/// concurrently with compile-time interface safety.
pub trait StoreApi: Send + Sync {
    fn get_settings(&self) -> Result<AppSettings>;
    fn list_repos(&self) -> Result<Vec<RepoWorkspace>>;
    fn get_thread(&self, thread_id: &str) -> Result<Option<ProjectRun>>;
    fn list_threads(&self) -> Result<Vec<ProjectRun>> {
        Ok(Vec::new())
    }
    fn list_child_threads(&self, parent_thread_id: &str) -> Result<Vec<ProjectRun>>;
    fn save_thread(&self, thread: &ProjectRun) -> Result<()>;
    fn patch_thread_ui_meta(
        &self,
        _thread_id: &str,
        _patch: &ThreadUiMetaPatch,
    ) -> Result<bool> {
        Ok(false)
    }
    fn list_unresolved_decision_thread_ids(&self) -> Result<HashSet<String>> {
        let mut out = HashSet::new();
        for t in self.list_threads()? {
            if t.stream.iter().any(|item| {
                matches!(
                    item,
                    StreamItem::ProductDecision { resolved: None, .. }
                )
            }) {
                out.insert(t.id);
            }
        }
        Ok(out)
    }
    fn update_thread_title_if_eligible(
        &self,
        _thread_id: &str,
        _title: &str,
        _title_source: &str,
        _force: bool,
    ) -> Result<bool> {
        Ok(false)
    }
    fn append_stream_item(&self, thread_id: &str, item: StreamItem) -> Result<()>;
    /// Upsert or remove the transient `"live-progress"` checkpoint item in `threads.stream_json`
    /// without mutating normalized `thread_messages` (used for throttled running subthread progress).
    fn upsert_live_progress_stream_item(
        &self,
        _thread_id: &str,
        _item: Option<StreamItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn publish_artifact(&self, thread_id: &str, artifact: LivingArtifact) -> Result<LivingArtifact>;
    fn post_swarm_board(&self, thread_id: &str, post: SwarmBoardPost) -> Result<SwarmBoardPost>;
    fn list_swarm_board(&self, thread_id: &str) -> Result<Vec<SwarmBoardPost>>;
    fn upsert_worker(&self, thread_id: &str, worker: WorkerNode) -> Result<()>;
    fn list_global_agents(&self) -> Result<Vec<GlobalAgent>>;
    fn get_global_agent_by_handle(&self, handle: &str) -> Result<Option<GlobalAgent>>;
    fn create_global_agent(&self, req: CreateGlobalAgentRequest) -> Result<GlobalAgent>;
    fn update_global_agent(&self, req: UpdateGlobalAgentRequest) -> Result<GlobalAgent>;
    fn delete_global_agent(&self, agent_id: &str) -> Result<()>;
    fn list_shared_bots(&self) -> Result<Vec<SharedBotRecord>> {
        Ok(Vec::new())
    }
    fn query_memories(&self, req: &MemoryQueryRequest) -> Result<Vec<AgentMemoryItem>>;
    fn upsert_memory(&self, req: &MemoryUpsertRequest) -> Result<AgentMemoryItem>;

    /* ── Bot TodoList & Activity Timeline (v1.2) ── */
    fn bot_todo_create(&self, _req: CreateBotTodoParams) -> Result<BotTodoCreateOutcome> {
        bail!("bot_todo_create is not supported by this StoreApi implementation")
    }
    fn bot_todo_update(&self, _req: UpdateBotTodoParams) -> Result<BotTodoDetail> {
        bail!("bot_todo_update is not supported by this StoreApi implementation")
    }
    fn bot_todo_add_activity(&self, _req: AddBotTodoActivityParams) -> Result<BotTodoDetail> {
        bail!("bot_todo_add_activity is not supported by this StoreApi implementation")
    }
    fn bot_todo_list(&self, _req: ListBotTodosParams) -> Result<Vec<BotTodoRecord>> {
        Ok(Vec::new())
    }
    fn bot_todo_get_detail(
        &self,
        _todo_ref: &str,
        _bot_id_hint: Option<&str>,
    ) -> Result<Option<BotTodoDetail>> {
        Ok(None)
    }
    fn bot_todo_delete(&self, _todo_ref: &str) -> Result<DeleteBotTodoResponse> {
        bail!("bot_todo_delete is not supported by this StoreApi implementation")
    }
    fn bot_todo_find_recent_active_for_thread(
        &self,
        _thread_id: &str,
        _max_age_secs: i64,
    ) -> Result<Option<BotTodoRecord>> {
        Ok(None)
    }
    fn bot_todo_link_subtask(
        &self,
        _todo_ref: &str,
        _child_thread_id: &str,
        _actor_name: &str,
        _actor_handle: Option<&str>,
        _body: &str,
    ) -> Result<Option<BotTodoDetail>> {
        Ok(None)
    }
    fn bot_todo_on_subtask_settled(
        &self,
        _child_thread_id: &str,
        _outcome_status: &str,
        _actor_name: &str,
        _actor_handle: Option<&str>,
        _summary: &str,
    ) -> Result<Option<BotTodoDetail>> {
        Ok(None)
    }
    fn bot_todo_attach_question_set(
        &self,
        _todo_ref: &str,
        _question_set_id: &str,
        _question_count: usize,
        _title: &str,
        _actor_name: &str,
        _actor_handle: Option<&str>,
    ) -> Result<Option<BotTodoDetail>> {
        Ok(None)
    }
    fn bot_todo_record_question_answered(
        &self,
        _todo_id: &str,
        _question_set_id: &str,
        _total_questions: usize,
        _answered_count: usize,
        _prompt_quote: Option<&str>,
        _answers_body: &str,
    ) -> Result<Option<BotTodoDetail>> {
        Ok(None)
    }

    /* ── Firewall Taint Tracking (External Extension Isolation) ── */
    fn is_thread_firewall_tainted(&self, _thread_id: &str) -> Result<bool> {
        Ok(false)
    }
    fn set_thread_firewall_tainted(&self, _thread_id: &str, _tainted: bool) -> Result<()> {
        Ok(())
    }
    fn set_thread_active_turn_firewall_tainted(
        &self,
        _thread_id: &str,
        _tainted: bool,
    ) -> Result<()> {
        Ok(())
    }
    fn mark_bot_todo_firewall_tainted(&self, _todo_id: &str) -> Result<()> {
        Ok(())
    }
}

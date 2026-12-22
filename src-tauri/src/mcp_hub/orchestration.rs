use crate::mcp_hub::{extract_assistant_text, sanitize_slug, truncate_label, SwarmRuntime};
use crate::types::{
    AcpPromptRequest, DelegateTaskRequest, EngineId, EnqueueThreadPromptRequest,
    HandoffThreadRequest, PendingDelegationQuestion, ProjectRun, PromptAttachment,
    PromptDeliveryPreference, QueuedMessageSource, ReplyDelegatedQuestionRequest, RepoWorkspace,
    SendChildMessageRequest, StreamItem,
};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{OnceLock, RwLock as StdRwLock};
use std::time::{Duration, Instant};

/// Hard recursion ceiling: root/supervisor (0) -> worker (1) -> helper (2); depth >= 2 cannot fan out further.
pub const MAX_DELEGATION_DEPTH: usize = 2;

/// Maximum automatic/manual in-place retry attempts on the same delegated child worktree
/// before tripping the retry circuit breaker.
pub const MAX_IN_PLACE_RETRY_ATTEMPTS: usize = 3;

/// Compact per-child summary budget for reactive parent wakes (keeps parent turns crisp).
const MAX_CHILD_WAKE_SUMMARY_CHARS: usize = 400;

/// Per-child override set for callers opting into `wake_policy: "immediate"` instead of
/// default Quiescence coalesced waking when sibling async subtasks are still running.
static IMMEDIATE_WAKE_CHILDREN: OnceLock<StdRwLock<HashSet<String>>> = OnceLock::new();

/// Per-child in-flight guard preventing concurrent `retry_delegated_child` calls on the same worktree.
static RETRYING_CHILDREN: OnceLock<StdRwLock<HashSet<String>>> = OnceLock::new();

fn immediate_wake_children() -> &'static StdRwLock<HashSet<String>> {
    IMMEDIATE_WAKE_CHILDREN.get_or_init(|| StdRwLock::new(HashSet::new()))
}

struct RetryInFlightGuard {
    child_id: String,
}

impl RetryInFlightGuard {
    fn try_acquire(child_id: &str) -> Result<Self> {
        let set = RETRYING_CHILDREN.get_or_init(|| StdRwLock::new(HashSet::new()));
        let mut guard = set
            .write()
            .map_err(|_| anyhow!("RETRY_LOCK_POISONED"))?;
        if !guard.insert(child_id.to_string()) {
            bail!(
                "RETRY_ALREADY_IN_PROGRESS: 子任务 '{}' 正在执行原址重试，请勿重复并发触发。",
                child_id
            );
        }
        Ok(Self {
            child_id: child_id.to_string(),
        })
    }
}

impl Drop for RetryInFlightGuard {
    fn drop(&mut self) {
        if let Some(set) = RETRYING_CHILDREN.get() {
            if let Ok(mut guard) = set.write() {
                guard.remove(&self.child_id);
            }
        }
    }
}

fn set_child_immediate_wake(child_id: &str, immediate: bool) {
    if let Ok(mut guard) = immediate_wake_children().write() {
        if immediate {
            guard.insert(child_id.to_string());
        } else {
            guard.remove(child_id);
        }
    }
}

fn is_child_immediate_wake(child_id: &str) -> bool {
    immediate_wake_children()
        .read()
        .map(|g| g.contains(child_id))
        .unwrap_or(false)
}

fn count_in_place_retries(child: &ProjectRun) -> usize {
    child
        .stream
        .iter()
        .filter(|item| match item {
            StreamItem::User { text, .. } => text.trim_start().starts_with("[原址重试 #"),
            _ => false,
        })
        .count()
}

/// Startup self-healing: converges any stale `delegated_status = 'running'` subagent threads
/// left behind in SQLite by an unexpected crash/restart into `'interrupted'` so they no longer
/// deadlock Todo close guards or show phantom spinners and can be resumed via `retry_task`.
pub fn recover_stale_running_subagents(data_dir: &Path) -> Result<usize> {
    let db_path = data_dir.join("keel.db");
    if !db_path.is_file() {
        return Ok(0);
    }
    let conn = rusqlite::Connection::open(&db_path)?;
    let _ = conn.busy_timeout(Duration::from_millis(5000));
    let affected = conn.execute(
        "UPDATE threads
         SET delegated_status = 'interrupted',
             project_state = 'ready',
             ambient = 'amber',
             tests_label = '已中断（可原址重试）'
         WHERE thread_source = 'subagent'
           AND LOWER(COALESCE(delegated_status, '')) = 'running'",
        [],
    )?;
    if affected > 0 {
        tracing::info!(
            recovered_subagents = affected,
            "Recovered stale running delegated subagent threads to 'interrupted' on startup"
        );
    }
    Ok(affected)
}

fn safe_repo_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()
        && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(trimmed)))
    .then(|| trimmed.to_string())
}

#[derive(Debug, Clone)]
pub enum ChildWakeKind {
    Done,
    Failed,
    Cancelled,
    Question {
        question_id: String,
        question: String,
        options: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct ChildWakeEvent {
    pub child_thread_id: String,
    pub slug: String,
    pub role: String,
    pub engine: EngineId,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub kind: ChildWakeKind,
    pub summary: String,
    pub add: i64,
    pub del: i64,
    pub elapsed: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DelegateTaskOutcome {
    pub child_thread: ProjectRun,
    pub mode: String,
    pub status: String,
    pub outcome: Option<String>,
    pub add: i64,
    pub del: i64,
    pub elapsed: Option<String>,
}

fn clean_opt(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn derive_slug(raw_slug: Option<&str>, raw_role: Option<&str>, prompt: &str, short_id: &str) -> String {
    if let Some(s) = raw_slug.map(sanitize_slug).filter(|s| !s.is_empty()) {
        return s;
    }
    if let Some(s) = raw_role.map(sanitize_slug).filter(|s| !s.is_empty()) {
        return s;
    }
    let from_prompt = sanitize_slug(
        &prompt
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join("-"),
    );
    if !from_prompt.is_empty() {
        return from_prompt.chars().take(24).collect();
    }
    format!("task-{short_id}")
}

fn normalize_path_cmp(raw: &str) -> String {
    raw.trim().trim_end_matches(['/', '\\']).to_string()
}

fn find_registered_repo<'a>(
    repos: &'a [RepoWorkspace],
    query: &str,
) -> Option<&'a RepoWorkspace> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let q_norm_path = normalize_path_cmp(q);
    repos
        .iter()
        .find(|r| r.id == q)
        .or_else(|| repos.iter().find(|r| r.name.eq_ignore_ascii_case(q)))
        .or_else(|| {
            repos
                .iter()
                .find(|r| !r.path.trim().is_empty() && normalize_path_cmp(&r.path) == q_norm_path)
        })
}

fn compute_delegation_depth(
    store: &std::sync::Arc<dyn crate::traits::StoreApi>,
    thread: &ProjectRun,
) -> usize {
    let mut depth = 0usize;
    let mut visited = HashSet::new();
    visited.insert(thread.id.clone());
    let mut cursor = thread.parent_thread_id.clone();
    while let Some(pid) = cursor {
        if !visited.insert(pid.clone()) {
            break;
        }
        depth += 1;
        if depth >= 8 {
            break;
        }
        cursor = store
            .get_thread(&pid)
            .ok()
            .flatten()
            .and_then(|t| t.parent_thread_id);
    }
    depth
}

fn build_delegation_card(
    child: &ProjectRun,
    repo_name: Option<String>,
    node_name: Option<String>,
    status: &str,
    summary: String,
    elapsed: Option<String>,
    add: i64,
    del: i64,
) -> StreamItem {
    let isolation = if child.worktree_path.is_some() && child.branch_name.is_some() {
        "worktree".to_string()
    } else {
        "shared".to_string()
    };
    let repo_id = if child.repo != "global-space" && !child.repo.trim().is_empty() {
        Some(child.repo.clone())
    } else {
        None
    };
    StreamItem::DelegationCard {
        id: format!("del-{}", child.id),
        child_thread_id: child.id.clone(),
        role: child
            .delegated_role
            .clone()
            .unwrap_or_else(|| child.slug.clone()),
        slug: child.slug.clone(),
        engine: child
            .delegated_engine
            .or(child.acp_engine)
            .unwrap_or(EngineId::Agy),
        model: child.delegated_model.clone(),
        effort: child.delegated_effort.clone(),
        isolation,
        branch: child.branch_name.clone(),
        worktree_path: child.worktree_path.clone(),
        repo_id,
        repo_name,
        node_name,
        status: status.to_string(),
        summary,
        question: child.pending_question.as_ref().map(|q| q.question.clone()),
        question_id: child.pending_question.as_ref().map(|q| q.id.clone()),
        elapsed,
        add,
        del,
        time: chrono::Local::now().format("%H:%M").to_string(),
    }
}

fn is_active_child_status(status: Option<&str>) -> bool {
    matches!(status, Some("running") | Some("waiting_reply"))
}

impl SwarmRuntime {
    fn is_remote_host_node(&self, host_node_id: Option<&str>) -> bool {
        let Some(trimmed) = host_node_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if trimmed.eq_ignore_ascii_case("local") || trimmed.eq_ignore_ascii_case("self") {
            return false;
        }
        if let Some(ref mesh) = self.mesh_runtime {
            return mesh.is_remote_host(trimmed);
        }
        true
    }

    fn resolve_repo_display_name(&self, repo_id: &str) -> Option<String> {
        let trimmed = repo_id.trim();
        if trimmed.is_empty() || trimmed == "global-space" {
            return None;
        }
        self.store
            .list_repos()
            .ok()
            .and_then(|repos| repos.into_iter().find(|r| r.id == trimmed).map(|r| r.name))
    }

    pub fn list_child_threads(&self, parent_thread_id: &str) -> Result<Vec<ProjectRun>> {
        self.store.list_child_threads(parent_thread_id)
    }

    pub fn emit_quiescence(&self, parent_thread_id: &str) -> (usize, Vec<String>) {
        let children = self
            .store
            .list_child_threads(parent_thread_id)
            .unwrap_or_default();
        let pending_slugs: Vec<String> = children
            .into_iter()
            .filter(|c| is_active_child_status(c.delegated_status.as_deref()))
            .map(|c| c.slug)
            .collect();
        let pending_count = pending_slugs.len();
        self.events.emit_json(
            "orchestration:quiescence",
            json!({
                "parentThreadId": parent_thread_id,
                "pendingCount": pending_count,
                "pendingSlugs": pending_slugs,
            }),
        );
        (pending_count, pending_slugs)
    }

    fn upsert_parent_delegation_card(&self, parent_thread_id: &str, card: &StreamItem) {
        let card_id = match card {
            StreamItem::DelegationCard { id, .. } => id.as_str(),
            _ => return,
        };
        // Serialize read-modify-write so parallel `@Bot` spawns & simultaneous child completions
        // never clobber sibling DelegationCards in SQLite.
        let _guard = self
            .parent_stream_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Ok(Some(mut parent)) = self.store.get_thread(parent_thread_id) else {
            return;
        };
        if let Some(slot) = parent.stream.iter_mut().find(|item| match item {
            StreamItem::DelegationCard { id, .. } => id == card_id,
            _ => false,
        }) {
            *slot = card.clone();
        } else {
            parent.stream.push(card.clone());
        }
        let _ = self.store.save_thread(&parent);
    }

    async fn resolve_ready_engine(
        &self,
        requested: Option<EngineId>,
        fallback_thread: Option<&ProjectRun>,
    ) -> EngineId {
        let probed = self.acp.probe_engines().await;
        let ready_engines: Vec<EngineId> = probed
            .iter()
            .filter(|e| e.enabled && e.supports_acp)
            .map(|e| e.id)
            .collect();

        if let Some(req_eng) = requested {
            if ready_engines.is_empty() || ready_engines.contains(&req_eng) {
                return req_eng;
            }
            return ready_engines[0];
        }
        if let Some(thread_eng) = fallback_thread.and_then(|t| t.acp_engine) {
            if ready_engines.is_empty() || ready_engines.contains(&thread_eng) {
                return thread_eng;
            }
            return ready_engines[0];
        }
        ready_engines.first().copied().unwrap_or(EngineId::Agy)
    }

    /// Create a durable parent-child delegated thread (`sub-<short>`), optionally isolate in a
    /// git worktree, attach a live `StreamItem::DelegationCard` to the parent stream, and run
    /// its ACP turn (`mode: "async"` with reactive parent wake, or `mode: "wait"` synchronously).
    pub async fn delegate_child_task(
        &self,
        req: DelegateTaskRequest,
    ) -> Result<DelegateTaskOutcome> {
        self.delegate_child_task_with_taint(req, false).await
    }

    pub async fn delegate_child_task_with_taint(
        &self,
        req: DelegateTaskRequest,
        force_firewall_tainted: bool,
    ) -> Result<DelegateTaskOutcome> {
        self.delegate_child_task_with_options(req, force_firewall_tainted, None)
            .await
    }

    pub async fn delegate_child_task_with_options(
        &self,
        req: DelegateTaskRequest,
        force_firewall_tainted: bool,
        wake_policy: Option<String>,
    ) -> Result<DelegateTaskOutcome> {
        let parent_id = req.parent_thread_id.trim().to_string();
        if parent_id.is_empty() {
            bail!("parent_thread_id 不能为空。");
        }
        let prompt_trimmed = req.prompt.trim().to_string();
        if prompt_trimmed.is_empty() {
            bail!("委派子任务的 prompt 不能为空。");
        }

        let parent = self
            .store
            .get_thread(&parent_id)?
            .ok_or_else(|| anyhow!("未找到父会话 '{parent_id}'。"))?;

        // Recursion guardrail: block fan-out beyond MAX_DELEGATION_DEPTH
        let parent_depth = compute_delegation_depth(&self.store, &parent);
        if parent_depth >= MAX_DELEGATION_DEPTH {
            bail!(
                "已达到最大委派深度（{MAX_DELEGATION_DEPTH} 层），禁止继续递归委派子任务。"
            );
        }

        let short_id = uuid::Uuid::new_v4().to_string()[..8].to_string();
        let child_id = format!("sub-{short_id}");

        let base_slug = derive_slug(
            req.slug.as_deref(),
            req.role.as_deref(),
            &prompt_trimmed,
            &short_id[..6],
        );
        let existing_slugs: Vec<String> = self
            .store
            .list_child_threads(&parent_id)
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.slug.to_lowercase())
            .collect();
        let slug = if existing_slugs.contains(&base_slug.to_lowercase()) {
            format!("{base_slug}-{}", &short_id[..4])
        } else {
            base_slug
        };

        let role = clean_opt(req.role).unwrap_or_else(|| slug.clone());
        let delegated_agent_handle = clean_opt(req.agent_handle).map(|h| {
            let trimmed = h.trim().trim_start_matches('@');
            format!("@{trimmed}")
        });
        let wake_parent = req.wake_parent.unwrap_or(true);
        let turn_attachments = req.attachments;

        let shared_bots = self.store.list_shared_bots().unwrap_or_default();
        let parent_bot = shared_bots.iter().find(|b| {
            b.thread_id.as_deref() == Some(parent_id.as_str())
                || parent
                    .delegated_agent_handle
                    .as_deref()
                    .is_some_and(|h| h.eq_ignore_ascii_case(&b.handle))
        });
        let parent_is_supervisor = parent_bot.is_some_and(|b| b.is_supervisor);

        // Self-delegation guardrail: never allow a bot/supervisor to delegate recursively to itself
        if let Some(ref target_handle) = delegated_agent_handle {
            let parent_handle = parent_bot
                .map(|b| b.handle.as_str())
                .or(parent.delegated_agent_handle.as_deref());
            if let Some(ph) = parent_handle {
                if ph.trim().trim_start_matches('@').eq_ignore_ascii_case(
                    target_handle.trim().trim_start_matches('@'),
                ) {
                    bail!("不能向自身（{target_handle}）递归委派任务。");
                }
            }
        }

        let clean_target_handle = delegated_agent_handle
            .as_deref()
            .map(|h| h.trim().trim_start_matches('@').to_ascii_lowercase());
        let matched_bot = clean_target_handle.as_deref().and_then(|clean| {
            shared_bots.iter().find(|b| {
                b.handle
                    .trim()
                    .trim_start_matches('@')
                    .to_ascii_lowercase()
                    == clean
            })
        });

        // Detect remote Bot / remote Mesh node target BEFORE engine resolution so remote
        // delegations are NEVER downgraded by local `probe_engines()` or clamped to the
        // parent thread's local engine (e.g. parent on `PI` delegating to remote `@ops-hk` on `CLAUDE`).
        let target_is_remote = self.is_remote_host_node(req.target_node.as_deref())
            || matched_bot.is_some_and(|b| self.is_remote_host_node(Some(b.host_node_id.as_str())));

        // Respect specialist Bot's own engine/model/effort when explicitly requested OR when a
        // Supervisor Bot routes to a user-configured specialist Bot.
        let respect_agent_config = req
            .respect_agent_config
            .unwrap_or_else(|| parent_is_supervisor && matched_bot.is_some());

        let ext_settings = crate::acp::load_ext_settings_for_store(&self.store);
        let (engine, model, effort) = if target_is_remote {
            let bot_eng = matched_bot
                .as_ref()
                .map(|b| b.engine.trim())
                .filter(|s| !s.is_empty())
                .map(EngineId::from_str_lossy);
            let eng = req
                .engine
                .or(bot_eng)
                .or(parent.acp_engine)
                .unwrap_or(EngineId::Agy);
            let same_engine_as_bot = bot_eng.is_some_and(|be| be == eng);
            let explicit_model = clean_opt(req.model);
            let explicit_effort = clean_opt(req.effort);
            let bot_model = if same_engine_as_bot {
                matched_bot.as_ref().and_then(|b| clean_opt(b.model_id.clone()))
            } else {
                None
            };
            let bot_effort = if same_engine_as_bot {
                matched_bot.as_ref().and_then(|b| clean_opt(b.effort.clone()))
            } else {
                None
            };
            let explicit_model_differs = match (explicit_model.as_deref(), bot_model.as_deref()) {
                (Some(m), Some(bm)) => !m.eq_ignore_ascii_case(bm),
                (Some(_), None) => true,
                _ => false,
            };
            let resolved_model = explicit_model.or(bot_model);
            let resolved_effort = explicit_effort.or_else(|| {
                if explicit_model_differs {
                    None
                } else {
                    bot_effort
                }
            });
            (eng, resolved_model, resolved_effort)
        } else if respect_agent_config {
            let matched_agent = delegated_agent_handle.as_deref().and_then(|h| {
                let without_at = h.trim_start_matches('@');
                self.store
                    .get_global_agent_by_handle(h)
                    .ok()
                    .flatten()
                    .or_else(|| {
                        self.store
                            .get_global_agent_by_handle(without_at)
                            .ok()
                            .flatten()
                    })
            });

            let requested_eng = req
                .engine
                .or_else(|| {
                    matched_bot
                        .as_ref()
                        .map(|b| b.engine.trim())
                        .filter(|s| !s.is_empty())
                        .map(EngineId::from_str_lossy)
                })
                .or_else(|| matched_agent.as_ref().map(|a| a.engine));
            let eng = self.resolve_ready_engine(requested_eng, Some(&parent)).await;
            let mut resolved_model = clean_opt(req.model)
                .or_else(|| matched_bot.as_ref().and_then(|b| clean_opt(b.model_id.clone())));
            let mut resolved_effort = clean_opt(req.effort)
                .or_else(|| matched_bot.as_ref().and_then(|b| clean_opt(b.effort.clone())));

            if resolved_model.is_none() && parent.acp_engine == Some(eng) {
                if let Some((parent_model, parent_effort)) = self
                    .acp
                    .active_session_model_effort(&parent_id, eng)
                    .await
                {
                    resolved_model = parent_model;
                    if resolved_effort.is_none() {
                        resolved_effort = parent_effort;
                    }
                }
            }
            (eng, resolved_model, resolved_effort)
        } else {
            match ext_settings.subagent_model_policy.as_str() {
                "main_agent" => {
                    let eng = self.resolve_ready_engine(req.engine, Some(&parent)).await;
                    (eng, clean_opt(req.model), clean_opt(req.effort))
                }
                "fast_preferred" => {
                    // Keep child strictly on parent's authorized engine when bound (no cross-provider jumps).
                    let eng = self
                        .resolve_ready_engine(parent.acp_engine.or(req.engine), Some(&parent))
                        .await;
                    if req.engine.is_some() && req.engine != Some(eng) {
                        tracing::info!(
                            child = %child_id,
                            requested_engine = ?req.engine,
                            enforced_engine = %eng.as_str(),
                            "subagent_model_policy='fast_preferred': clamped delegated child to parent engine"
                        );
                    }
                    (eng, clean_opt(req.model), clean_opt(req.effort))
                }
                _ => {
                    // Conservative default (`same_as_parent`): child strictly inherits parent's
                    // authorized engine, model, and effort — never consumes unauthorized models.
                    let eng = self
                        .resolve_ready_engine(parent.acp_engine.or(req.engine), Some(&parent))
                        .await;
                    let (parent_model, parent_effort) = self
                        .acp
                        .active_session_model_effort(&parent_id, eng)
                        .await
                        .unwrap_or((None, None));
                    if req.engine.is_some() || req.model.is_some() || req.effort.is_some() {
                        tracing::info!(
                            child = %child_id,
                            requested_engine = ?req.engine,
                            requested_model = ?req.model,
                            requested_effort = ?req.effort,
                            inherited_engine = %eng.as_str(),
                            inherited_model = ?parent_model,
                            "subagent_model_policy='same_as_parent': clamped delegated child to inherit parent model/effort"
                        );
                    }
                    (eng, parent_model, parent_effort)
                }
            }
        };

        // Cross-repo target resolution with strict registered-workspace allowlist
        let registered_repos = self.store.list_repos().unwrap_or_default();
        let requested_repo_raw = clean_opt(req.repo);
        let (target_repo_id, target_repo_name, repo_path) = if let Some(ref raw_repo) =
            requested_repo_raw
        {
            if raw_repo.eq_ignore_ascii_case("global-space")
                && req.allow_global_space.unwrap_or(false)
            {
                ("global-space".to_string(), None, None)
            } else if let Some(matched) = find_registered_repo(&registered_repos, raw_repo) {
                let p = safe_repo_path(&matched.path);
                (matched.id.clone(), Some(matched.name.clone()), p)
            } else {
                bail!(
                    "未找到已登记的工作区仓库 '{}'。请先调用 list_workspaces 查看可用仓库，或通过 ask_user_questions 请用户确认/添加项目目录。",
                    raw_repo
                );
            }
        } else if req.allow_global_space.unwrap_or(false) {
            ("global-space".to_string(), None, None)
        } else if let Some(bot) = matched_bot {
            // If specialist Bot binds to exactly one registered local repo, auto-target it
            let meta = crate::bot_scheduler::parse_bot_metadata(&bot.description, None);
            let single_bound = if meta.bound_repos.len() == 1 {
                find_registered_repo(&registered_repos, &meta.bound_repos[0])
            } else {
                None
            };
            if let Some(matched) = single_bound {
                let p = safe_repo_path(&matched.path);
                (matched.id.clone(), Some(matched.name.clone()), p)
            } else {
                let inherited_path = self
                    .resolve_thread_repo_path(&parent_id, None)
                    .or_else(|| parent.worktree_path.as_deref().and_then(safe_repo_path));
                let inherited_name = registered_repos
                    .iter()
                    .find(|r| r.id == parent.repo)
                    .map(|r| r.name.clone());
                (parent.repo.clone(), inherited_name, inherited_path)
            }
        } else {
            let inherited_path = self
                .resolve_thread_repo_path(&parent_id, None)
                .or_else(|| parent.worktree_path.as_deref().and_then(safe_repo_path));
            let inherited_name = registered_repos
                .iter()
                .find(|r| r.id == parent.repo)
                .map(|r| r.name.clone());
            (parent.repo.clone(), inherited_name, inherited_path)
        };

        let resolved_linked_todo = req
            .todo_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|tref| self.store.bot_todo_get_detail(tref, None).ok().flatten())
            .map(|d| (d.todo.id, d.todo.seq, d.todo.repo_id, d.todo.firewall_tainted));

        let target_repo_is_firewalled = registered_repos
            .iter()
            .find(|r| r.id == target_repo_id || r.name.eq_ignore_ascii_case(&target_repo_id))
            .is_some_and(|r| r.firewall);
        let parent_tainted = self.store.is_thread_firewall_tainted(&parent_id)?;
        let linked_todo_is_tainted = resolved_linked_todo
            .as_ref()
            .is_some_and(|(_, _, _, tainted)| *tainted);
        let child_firewall_tainted = force_firewall_tainted
            || parent_tainted
            || linked_todo_is_tainted
            || target_repo_is_firewalled;

        // Strict repository firewall guardrail: firewalled repos (or Todos bound to firewalled repos)
        // must NEVER be delegated to a remote Mesh node or remote-hosted Bot. Checked BEFORE
        // creating any local worktree or persisting a child thread!
        let remote_host_name = if target_is_remote {
            matched_bot
                .map(|b| b.host_node_name.clone())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    req.target_node
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
        } else {
            None
        };
        if target_is_remote {
            let repo_is_firewalled = |repo_key: &str| {
                registered_repos
                    .iter()
                    .find(|r| r.id == repo_key || r.name.eq_ignore_ascii_case(repo_key))
                    .is_some_and(|r| r.firewall)
            };
            if repo_is_firewalled(&target_repo_id) {
                bail!(
                    "FIREWALL_BLOCKED: 仓库 '{target_repo_id}' 已开启防火墙（firewall=true），禁止派发至远端 Bot 或远端节点。"
                );
            }
            if repo_is_firewalled(&parent.repo) {
                bail!(
                    "FIREWALL_BLOCKED: 父会话所在仓库 '{}' 已开启防火墙（firewall=true），禁止派发至远端 Bot 或远端节点。",
                    parent.repo
                );
            }
            if let Some((_, seq, Some(ref todo_repo), _)) = resolved_linked_todo {
                if repo_is_firewalled(todo_repo) {
                    bail!(
                        "FIREWALL_BLOCKED: 关联事项 #{seq} 属于防火墙仓库 '{todo_repo}'，禁止派发至远端 Bot 或远端节点。"
                    );
                }
            }
        }

        let want_worktree = !target_is_remote
            && req
                .isolation
                .as_deref()
                .map(|s| s.trim().eq_ignore_ascii_case("worktree"))
                .unwrap_or(false);

        let is_git_repo = !target_is_remote
            && repo_path
                .as_deref()
                .map(|p| Path::new(p).join(".git").exists())
                .unwrap_or(false);

        let mut branch_name: Option<String> = None;
        let mut worktree_path: Option<String> = if target_is_remote {
            None
        } else {
            repo_path.clone()
        };

        if want_worktree && is_git_repo {
            if let Some(ref base_repo) = repo_path {
                let wt_branch = format!("keel/{slug}-{}", &short_id[..6]);
                match crate::workspace::git::create_worktree(base_repo, &wt_branch, None) {
                    Ok(wt) => {
                        branch_name = Some(wt.branch);
                        worktree_path = Some(wt.path);
                    }
                    Err(first_err) => {
                        // Retry once with a fresh short suffix in case of branch-name collision.
                        let retry_suffix = &uuid::Uuid::new_v4().to_string()[..4];
                        let retry_branch = format!("{wt_branch}-{retry_suffix}");
                        match crate::workspace::git::create_worktree(base_repo, &retry_branch, None)
                        {
                            Ok(wt) => {
                                branch_name = Some(wt.branch);
                                worktree_path = Some(wt.path);
                            }
                            Err(second_err) => {
                                // Fail-Closed: NEVER silently fall back to `base_repo` when
                                // worktree isolation was explicitly requested!
                                bail!(
                                    "WORKTREE_CREATE_FAILED: 无法为子任务 '{slug}' 创建隔离 Git Worktree（已拒绝降级回主目录）。首次失败：{first_err}；重试失败：{second_err}"
                                );
                            }
                        }
                    }
                }
            }
        }

        let mode = match req
            .mode
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .as_deref()
        {
            Some("wait") | Some("sync") => "wait".to_string(),
            _ => "async".to_string(),
        };

        let now = chrono::Local::now().format("%H:%M").to_string();
        let initial_user_item = StreamItem::User {
            id: format!("u-{}", uuid::Uuid::new_v4()),
            time: now,
            text: prompt_trimmed.clone(),
            mention: None,
            attachments: turn_attachments.clone(),
        };

        let child = ProjectRun {
            id: child_id.clone(),
            slug: slug.clone(),
            title_source: None,
            repo: target_repo_id,
            project_state: "running".to_string(),
            ambient: "emerald".to_string(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path,
            branch_name,
            acp_session_id: None,
            acp_engine: Some(engine),
            parent_thread_id: Some(parent_id.clone()),
            thread_source: Some("subagent".to_string()),
            delegated_role: Some(role),
            delegated_status: Some("running".to_string()),
            delegated_engine: Some(engine),
            delegated_model: model,
            delegated_effort: effort,
            delegated_agent_handle,
            linked_todo_id: resolved_linked_todo.as_ref().map(|(id, _, _, _)| id.clone()),
            linked_todo_seq: resolved_linked_todo.as_ref().map(|(_, seq, _, _)| *seq),
            pending_question: None,
            tests_label: "运行中".to_string(),
            tests_log: String::new(),
            swarm_goal: None,
            swarm_board: Vec::new(),
            swarm_snapshots: Vec::new(),
            artifacts: Vec::new(),
            workers: Vec::new(),
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: Vec::new(),
            notes: Vec::new(),
            stream: vec![initial_user_item],
        };

        self.store.save_thread(&child)?;
        if child_firewall_tainted {
            self.store.set_thread_firewall_tainted(&child_id, true)?;
        }
        if let Some((ref todo_id, _, _, _)) = resolved_linked_todo {
            let actor_name = parent_bot
                .map(|b| b.name.clone())
                .unwrap_or_else(|| parent.slug.clone());
            let actor_handle = parent_bot
                .map(|b| b.handle.clone())
                .or_else(|| parent.delegated_agent_handle.clone());
            let delegate_body = format_delegation_todo_activity_body(
                matched_bot.map(|b| b.name.as_str()),
                matched_bot
                    .map(|b| b.handle.as_str())
                    .or(child.delegated_agent_handle.as_deref()),
                child.delegated_role.as_deref(),
                &child.slug,
                engine,
                child.delegated_model.as_deref(),
                &child.id,
                wake_parent,
            );
            if let Ok(Some(updated_detail)) = self.store.bot_todo_link_subtask(
                todo_id,
                &child.id,
                &actor_name,
                actor_handle.as_deref(),
                &delegate_body,
            ) {
                crate::commands::bot_todos::emit_todo_updated(
                    self.events.as_ref(),
                    &updated_detail,
                );
            }
        }
        if !wake_parent {
            self.no_wake_children.write().await.insert(child_id.clone());
        }
        let immediate_wake = wake_policy
            .as_deref()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("immediate"));
        set_child_immediate_wake(&child_id, immediate_wake);

        let initial_card = build_delegation_card(
            &child,
            target_repo_name,
            remote_host_name,
            "running",
            truncate_label(&prompt_trimmed, 180),
            None,
            0,
            0,
        );
        self.upsert_parent_delegation_card(&parent_id, &initial_card);

        self.events.emit_json(
            "orchestration:child_update",
            json!({
                "parentThreadId": parent_id,
                "childThread": child,
                "card": initial_card,
            }),
        );
        self.emit_quiescence(&parent_id);
        self.notify_change();

        if mode == "wait" {
            let (final_child, status, outcome_text, add, del, elapsed) = self
                .run_delegated_child_turn(child_id.clone(), prompt_trimmed, false, turn_attachments)
                .await;
            let resolved_child = final_child
                .or_else(|| self.store.get_thread(&child_id).ok().flatten())
                .unwrap_or(child);
            return Ok(DelegateTaskOutcome {
                child_thread: resolved_child,
                mode,
                status,
                outcome: Some(outcome_text),
                add,
                del,
                elapsed: Some(elapsed),
            });
        }

        let runtime_bg = self.clone();
        let child_id_bg = child_id.clone();
        tokio::spawn(async move {
            runtime_bg
                .run_delegated_child_turn(
                    child_id_bg,
                    prompt_trimmed,
                    wake_parent,
                    turn_attachments,
                )
                .await;
        });

        Ok(DelegateTaskOutcome {
            child_thread: child,
            mode,
            status: "running".to_string(),
            outcome: None,
            add: 0,
            del: 0,
            elapsed: None,
        })
    }

    async fn run_delegated_child_turn(
        &self,
        child_thread_id: String,
        prompt: String,
        wake_parent_on_settle: bool,
        attachments: Vec<PromptAttachment>,
    ) -> (Option<ProjectRun>, String, String, i64, i64, String) {
        let started = Instant::now();

        // If a previous turn on this child (e.g., an `ask_parent` turn) is still unwinding,
        // wait briefly so we never collide on the child's active ACP turn.
        let busy_deadline = Instant::now() + Duration::from_secs(15);
        while self.acp.is_thread_busy(&child_thread_id).await {
            if self.acp.is_thread_cancelled(&child_thread_id).await
                || Instant::now() >= busy_deadline
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }

        let Some(initial_child) = self.store.get_thread(&child_thread_id).ok().flatten() else {
            return (
                None,
                "failed".to_string(),
                format!("子任务线程 '{child_thread_id}' 不存在。"),
                0,
                0,
                "1s".to_string(),
            );
        };

        let engine = initial_child
            .delegated_engine
            .or(initial_child.acp_engine)
            .unwrap_or(EngineId::Agy);
        let cwd = initial_child
            .worktree_path
            .as_deref()
            .and_then(safe_repo_path)
            .or_else(|| self.resolve_thread_repo_path(&child_thread_id, None));

        let prompt_req = AcpPromptRequest {
            thread_id: child_thread_id.clone(),
            engine,
            text: prompt,
            mention: None,
            cwd,
            agent_handle: initial_child.delegated_agent_handle.clone(),
            custom_agent_id: None,
            attachments,
            model_override: initial_child.delegated_model.clone(),
            effort_override: initial_child.delegated_effort.clone(),
            skip_orchestration_hint: false,
        };

        let remote_bot = self
            .mesh_runtime
            .as_ref()
            .and_then(|mesh| mesh.resolve_remote_bot_for_prompt(&prompt_req));
        let remote_host_label = remote_bot.as_ref().map(|b| b.host_node_name.clone());

        let res = if let (Some(mesh), Some(bot)) = (self.mesh_runtime.as_ref(), remote_bot) {
            mesh.send_remote_bot_prompt(prompt_req, bot).await
        } else {
            self.acp.send_prompt(prompt_req).await
        };

        let elapsed = format!("{}s", started.elapsed().as_secs().max(1));

        let mut child = match self.store.get_thread(&child_thread_id).ok().flatten() {
            Some(c) => c,
            None => initial_child,
        };

        // Sync actual resolved active model & effort from the live child ACP session back onto
        // the child `ProjectRun` & parent `DelegationCard` so the UI always reflects reality.
        if let Some((live_model, live_effort)) =
            self.acp.active_session_model_effort(&child_thread_id, engine).await
        {
            if live_model.is_some() {
                child.delegated_model = live_model;
            }
            child.delegated_effort = live_effort;
        } else if let Ok(ref resp) = res {
            if let StreamItem::Assistant {
                metrics: Some(ref m),
                ..
            } = resp.assistant_item
            {
                if child.delegated_model.is_none() && m.model.is_some() {
                    child.delegated_model = m.model.clone();
                }
                if child.delegated_effort.is_none() && m.effort.is_some() {
                    child.delegated_effort = m.effort.clone();
                }
            }
        }

        let mut add = child.files.iter().map(|f| f.add).sum::<i64>();
        let mut del = child.files.iter().map(|f| f.del).sum::<i64>();
        if child.branch_name.is_some() {
            if let Some(ref wt_path) = child.worktree_path {
                if Path::new(wt_path).is_dir() {
                    if let Ok(diff) = crate::workspace::diff::run_git_diff(Path::new(wt_path)) {
                        add = diff.total_add;
                        del = diff.total_del;
                        child.files = diff.files;
                    }
                }
            }
        }

        // Preserve explicit cancellation (either direct cancel_task or parent cascading cancel)
        let was_cancelled = self.acp.is_thread_cancelled(&child_thread_id).await
            || child.delegated_status.as_deref() == Some("cancelled");
        if was_cancelled {
            set_child_immediate_wake(&child_thread_id, false);
            child.delegated_status = Some("cancelled".to_string());
            child.pending_question = None;
            child.project_state = "ready".to_string();
            child.ambient = "amber".to_string();
            child.stream.retain(|s| {
                !matches!(s, StreamItem::AutoSummary { id, .. } if id == "live-progress")
            });
            let _ = self.store.save_thread(&child);
            let child_actor = child
                .delegated_role
                .as_deref()
                .unwrap_or(&child.slug);
            if let Ok(Some(updated_detail)) = self.store.bot_todo_on_subtask_settled(
                &child.id,
                "cancelled",
                child_actor,
                child.delegated_agent_handle.as_deref(),
                &format!("子任务 @{} 已取消。", child.slug),
            ) {
                crate::commands::bot_todos::emit_todo_updated(
                    self.events.as_ref(),
                    &updated_detail,
                );
            }
            if let Some(ref parent_id) = child.parent_thread_id {
                let rname = self.resolve_repo_display_name(&child.repo);
                let card = build_delegation_card(
                    &child,
                    rname,
                    remote_host_label.clone(),
                    "cancelled",
                    "任务已取消。".to_string(),
                    Some(elapsed.clone()),
                    add,
                    del,
                );
                self.upsert_parent_delegation_card(parent_id, &card);
                self.events.emit_json(
                    "orchestration:child_update",
                    json!({
                        "parentThreadId": parent_id,
                        "childThread": child,
                        "card": card,
                    }),
                );
                self.emit_quiescence(parent_id);
                self.flush_quiescence_wakes_if_ready(parent_id).await;
            }
            self.notify_change();
            return (
                Some(child),
                "cancelled".to_string(),
                "任务已取消。".to_string(),
                add,
                del,
                elapsed,
            );
        }

        // Preserve `waiting_reply` when the child invoked `ask_parent` during this turn!
        if child.delegated_status.as_deref() == Some("waiting_reply")
            && child.pending_question.is_some()
        {
            let q_text = child
                .pending_question
                .as_ref()
                .map(|q| q.question.clone())
                .unwrap_or_default();
            let _ = self.store.save_thread(&child);
            if let Some(ref parent_id) = child.parent_thread_id {
                let rname = self.resolve_repo_display_name(&child.repo);
                let card = build_delegation_card(
                    &child,
                    rname,
                    None,
                    "waiting_reply",
                    truncate_label(&q_text, 220),
                    Some(elapsed.clone()),
                    add,
                    del,
                );
                self.upsert_parent_delegation_card(parent_id, &card);
                self.events.emit_json(
                    "orchestration:child_update",
                    json!({
                        "parentThreadId": parent_id,
                        "childThread": child,
                        "card": card,
                    }),
                );
                self.emit_quiescence(parent_id);
            }
            self.notify_change();
            return (
                Some(child),
                "waiting_reply".to_string(),
                q_text,
                add,
                del,
                elapsed,
            );
        }

        let (status, wake_kind, summary_text) = match res {
            Ok(resp) => {
                let text = extract_assistant_text(&resp.assistant_item);
                child.delegated_status = Some("done".to_string());
                child.pending_question = None;
                child.project_state = "ready".to_string();
                child.ambient = "emerald".to_string();
                child.tests_label = format!("完成 ({elapsed})");
                ("done".to_string(), ChildWakeKind::Done, text)
            }
            Err(err) => {
                let text = format!("执行遇到问题：{err}");
                child.delegated_status = Some("failed".to_string());
                child.pending_question = None;
                child.project_state = "ready".to_string();
                child.ambient = "amber".to_string();
                child.tests_label = "执行失败".to_string();
                ("failed".to_string(), ChildWakeKind::Failed, text)
            }
        };

        let _ = self.store.save_thread(&child);

        {
            let child_actor = child
                .delegated_role
                .as_deref()
                .unwrap_or(&child.slug);
            let status_zh = if status == "done" { "已完成" } else { "执行失败" };
            let clean_child_slug = child.slug.trim().trim_start_matches('@');
            let compact_summary = compact_activity_summary(&summary_text, 180);
            let settled_body = if compact_summary.is_empty() {
                format!("子任务 @{clean_child_slug} {status_zh}（{elapsed}）")
            } else {
                format!("子任务 @{clean_child_slug} {status_zh}（{elapsed}）：{compact_summary}")
            };
            if let Ok(Some(updated_detail)) = self.store.bot_todo_on_subtask_settled(
                &child.id,
                &status,
                child_actor,
                child.delegated_agent_handle.as_deref(),
                &settled_body,
            ) {
                crate::commands::bot_todos::emit_todo_updated(
                    self.events.as_ref(),
                    &updated_detail,
                );
            }
        }

        if let Some(ref parent_id) = child.parent_thread_id {
            let rname = self.resolve_repo_display_name(&child.repo);
            let card = build_delegation_card(
                &child,
                rname,
                remote_host_label,
                &status,
                truncate_label(&summary_text, 280),
                Some(elapsed.clone()),
                add,
                del,
            );
            self.upsert_parent_delegation_card(parent_id, &card);
            self.events.emit_json(
                "orchestration:child_update",
                json!({
                    "parentThreadId": parent_id,
                    "childThread": child,
                    "card": card,
                }),
            );
            self.emit_quiescence(parent_id);

            if wake_parent_on_settle && !self.acp.is_thread_cancelled(parent_id).await {
                let ev = ChildWakeEvent {
                    child_thread_id: child.id.clone(),
                    slug: child.slug.clone(),
                    role: child
                        .delegated_role
                        .clone()
                        .unwrap_or_else(|| child.slug.clone()),
                    engine,
                    branch: child.branch_name.clone(),
                    worktree_path: child.worktree_path.clone(),
                    kind: wake_kind,
                    summary: truncate_label(&summary_text, MAX_CHILD_WAKE_SUMMARY_CHARS),
                    add,
                    del,
                    elapsed: Some(elapsed.clone()),
                };
                self.enqueue_parent_wake(parent_id, ev).await;
            } else {
                set_child_immediate_wake(&child.id, false);
                self.flush_quiescence_wakes_if_ready(parent_id).await;
            }
        } else {
            set_child_immediate_wake(&child.id, false);
        }

        self.notify_change();
        (Some(child), status, summary_text, add, del, elapsed)
    }

    /// Orca-style child-to-parent question gate: marks child `waiting_reply`, updates parent
    /// `DelegationCard`, and enqueues a high-priority reactive wake on the parent thread.
    pub async fn ask_parent(
        &self,
        child_thread_id: &str,
        question: String,
        options: Vec<String>,
    ) -> Result<Value> {
        self.ask_parent_with_taint(child_thread_id, question, options, false)
            .await
    }

    pub async fn ask_parent_with_taint(
        &self,
        child_thread_id: &str,
        question: String,
        options: Vec<String>,
        force_firewall_tainted: bool,
    ) -> Result<Value> {
        let q_trimmed = question.trim().to_string();
        if q_trimmed.is_empty() {
            bail!("ask_parent 需要提供非空的问题内容 (question)。");
        }

        let mut child = self
            .store
            .get_thread(child_thread_id)?
            .ok_or_else(|| anyhow!("未找到子任务线程 '{child_thread_id}'。"))?;

        let parent_id = child
            .parent_thread_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "会话 '{child_thread_id}' 不是受委派的子任务线程（无 parent_thread_id），无法调用 ask_parent。"
                )
            })?;

        let question_id = format!("q-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let clean_options: Vec<String> = options
            .into_iter()
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect();

        let pending_q = PendingDelegationQuestion {
            id: question_id.clone(),
            from_slug: child.slug.clone(),
            question: q_trimmed.clone(),
            options: clean_options.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };

        let child_engine = child
            .delegated_engine
            .or(child.acp_engine)
            .unwrap_or(EngineId::Agy);
        if let Some((live_model, live_effort)) =
            self.acp.active_session_model_effort(&child.id, child_engine).await
        {
            if live_model.is_some() {
                child.delegated_model = live_model;
            }
            child.delegated_effort = live_effort;
        }

        child.pending_question = Some(pending_q);
        child.delegated_status = Some("waiting_reply".to_string());
        child.project_state = "decision".to_string();
        child.ambient = "amber".to_string();
        self.store.save_thread(&child)?;
        if force_firewall_tainted {
            self.store.set_thread_firewall_tainted(&child.id, true)?;
            if let Some(ref todo_id) = child.linked_todo_id {
                self.store.mark_bot_todo_firewall_tainted(todo_id)?;
            }
        }

        let add = child.files.iter().map(|f| f.add).sum::<i64>();
        let del = child.files.iter().map(|f| f.del).sum::<i64>();
        let rname = self.resolve_repo_display_name(&child.repo);
        let card = build_delegation_card(
            &child,
            rname,
            None,
            "waiting_reply",
            truncate_label(&q_trimmed, 220),
            None,
            add,
            del,
        );
        self.upsert_parent_delegation_card(&parent_id, &card);

        self.events.emit_json(
            "orchestration:child_update",
            json!({
                "parentThreadId": parent_id,
                "childThread": child,
                "card": card,
            }),
        );
        self.emit_quiescence(&parent_id);
        self.notify_change();

        let should_wake_parent = !self.no_wake_children.read().await.contains(&child.id);
        if should_wake_parent && !self.acp.is_thread_cancelled(&parent_id).await {
            let ev = ChildWakeEvent {
                child_thread_id: child.id.clone(),
                slug: child.slug.clone(),
                role: child
                    .delegated_role
                    .clone()
                    .unwrap_or_else(|| child.slug.clone()),
                engine: child
                    .delegated_engine
                    .or(child.acp_engine)
                    .unwrap_or(EngineId::Agy),
                branch: child.branch_name.clone(),
                worktree_path: child.worktree_path.clone(),
                kind: ChildWakeKind::Question {
                    question_id: question_id.clone(),
                    question: q_trimmed.clone(),
                    options: clean_options.clone(),
                },
                summary: truncate_label(&q_trimmed, 600),
                add,
                del,
                elapsed: None,
            };
            self.enqueue_parent_wake(&parent_id, ev).await;
        }

        Ok(json!({
            "ok": true,
            "childThreadId": child.id,
            "parentThreadId": parent_id,
            "questionId": question_id,
            "question": q_trimmed,
            "options": clean_options,
            "hint": "Question delivered to parent; end your turn now and Keel will wake you with the answer.",
        }))
    }

    /// Answer a child's pending `ask_parent` gate, transitioning it back to `running` and
    /// waking its ACP session with the reply.
    pub async fn reply_delegated_question(
        &self,
        req: ReplyDelegatedQuestionRequest,
    ) -> Result<ProjectRun> {
        self.reply_delegated_question_with_taint(req, false).await
    }

    pub async fn reply_delegated_question_with_taint(
        &self,
        req: ReplyDelegatedQuestionRequest,
        force_firewall_tainted: bool,
    ) -> Result<ProjectRun> {
        let child_id = req.child_thread_id.trim().to_string();
        let answer = req.answer.trim().to_string();
        if child_id.is_empty() || answer.is_empty() {
            bail!("reply_delegated_question 需要有效的 child_thread_id 和 answer。");
        }

        let mut child = self
            .store
            .get_thread(&child_id)?
            .ok_or_else(|| anyhow!("未找到子任务线程 '{child_id}'。"))?;

        let from_label = clean_opt(req.from);
        let is_direct_user = from_label
            .as_deref()
            .map(|s| matches!(s.to_lowercase().as_str(), "you" | "user" | "human"))
            .unwrap_or(false);
        let parent_tainted = if let Some(ref pid) = child.parent_thread_id {
            !is_direct_user && self.store.is_thread_firewall_tainted(pid)?
        } else {
            false
        };
        let should_taint_child = force_firewall_tainted || parent_tainted;

        child.pending_question = None;
        child.delegated_status = Some("running".to_string());
        child.project_state = "running".to_string();
        child.ambient = "emerald".to_string();
        child.stream.push(StreamItem::User {
            id: format!("u-{}", uuid::Uuid::new_v4()),
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: answer.clone(),
            mention: from_label.clone(),
            attachments: Vec::new(),
        });
        self.store.save_thread(&child)?;
        if should_taint_child {
            self.store.set_thread_firewall_tainted(&child_id, true)?;
            if let Some(ref todo_id) = child.linked_todo_id {
                self.store.mark_bot_todo_firewall_tainted(todo_id)?;
            }
        }
        self.acp.clear_thread_cancelled(&child_id).await;

        let add = child.files.iter().map(|f| f.add).sum::<i64>();
        let del = child.files.iter().map(|f| f.del).sum::<i64>();
        if let Some(ref parent_id) = child.parent_thread_id {
            let rname = self.resolve_repo_display_name(&child.repo);
            let card = build_delegation_card(
                &child,
                rname,
                None,
                "running",
                format!("已回复并继续执行：{}", truncate_label(&answer, 140)),
                None,
                add,
                del,
            );
            self.upsert_parent_delegation_card(parent_id, &card);
            self.events.emit_json(
                "orchestration:child_update",
                json!({
                    "parentThreadId": parent_id,
                    "childThread": child,
                    "card": card,
                }),
            );
            self.emit_quiescence(parent_id);
        }
        self.notify_change();

        let prompt = format!("[协调者/用户回复]\n{answer}");
        let wake_parent = !self.no_wake_children.read().await.contains(&child_id);
        let runtime_bg = self.clone();
        let cid_bg = child_id.clone();
        tokio::spawn(async move {
            runtime_bg
                .run_delegated_child_turn(cid_bg, prompt, wake_parent, Vec::new())
                .await;
        });

        Ok(child)
    }

    /// Send a follow-up steering message to a delegated child thread in any state
    /// (reopening if settled). Wakes parent on completion when triggered by parent/agent;
    /// settles cleanly without parent wake when steered directly by the user (`from == "You"`).
    pub async fn send_child_thread_message(
        &self,
        req: SendChildMessageRequest,
    ) -> Result<ProjectRun> {
        self.send_child_thread_message_with_taint(req, false).await
    }

    pub async fn send_child_thread_message_with_taint(
        &self,
        req: SendChildMessageRequest,
        force_firewall_tainted: bool,
    ) -> Result<ProjectRun> {
        let child_id = req.child_thread_id.trim().to_string();
        let text = req.text.trim().to_string();
        if child_id.is_empty() || text.is_empty() {
            bail!("send_child_thread_message 需要有效的 child_thread_id 和 text。");
        }

        let mut child = self
            .store
            .get_thread(&child_id)?
            .ok_or_else(|| anyhow!("未找到子任务线程 '{child_id}'。"))?;

        let from_clean = clean_opt(req.from);
        let is_direct_user = from_clean
            .as_deref()
            .map(|s| matches!(s.to_lowercase().as_str(), "you" | "user" | "human"))
            .unwrap_or(false);
        let parent_tainted = if let Some(ref pid) = child.parent_thread_id {
            !is_direct_user && self.store.is_thread_firewall_tainted(pid)?
        } else {
            false
        };
        let should_taint_child = force_firewall_tainted || parent_tainted;

        child.delegated_status = Some("running".to_string());
        child.pending_question = None;
        child.project_state = "running".to_string();
        child.ambient = "emerald".to_string();
        child.stream.push(StreamItem::User {
            id: format!("u-{}", uuid::Uuid::new_v4()),
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: text.clone(),
            mention: from_clean.clone(),
            attachments: Vec::new(),
        });
        self.store.save_thread(&child)?;
        if should_taint_child {
            self.store.set_thread_firewall_tainted(&child_id, true)?;
            if let Some(ref todo_id) = child.linked_todo_id {
                self.store.mark_bot_todo_firewall_tainted(todo_id)?;
            }
        }
        self.acp.clear_thread_cancelled(&child_id).await;

        let add = child.files.iter().map(|f| f.add).sum::<i64>();
        let del = child.files.iter().map(|f| f.del).sum::<i64>();
        if let Some(ref parent_id) = child.parent_thread_id {
            let rname = self.resolve_repo_display_name(&child.repo);
            let card = build_delegation_card(
                &child,
                rname,
                None,
                "running",
                truncate_label(&text, 180),
                None,
                add,
                del,
            );
            self.upsert_parent_delegation_card(parent_id, &card);
            self.events.emit_json(
                "orchestration:child_update",
                json!({
                    "parentThreadId": parent_id,
                    "childThread": child,
                    "card": card,
                }),
            );
            self.emit_quiescence(parent_id);
        }
        self.notify_change();

        let prompt = if is_direct_user {
            text
        } else {
            let sender = from_clean.as_deref().unwrap_or("parent");
            format!("[来自 {sender} 的补充指令]\n{text}")
        };
        let wake_parent = !is_direct_user && !self.no_wake_children.read().await.contains(&child_id);

        let runtime_bg = self.clone();
        let cid_bg = child_id.clone();
        tokio::spawn(async move {
            runtime_bg
                .run_delegated_child_turn(cid_bg, prompt, wake_parent, Vec::new())
                .await;
        });

        Ok(child)
    }

    /// Cancel a delegated child thread's live ACP session (and any nested children), mark it
    /// `cancelled`, and update its parent's DelegationCard & quiescence state.
    pub async fn cancel_delegated_child(&self, child_thread_id: &str) -> Result<ProjectRun> {
        let child_id = child_thread_id.trim();
        if child_id.is_empty() {
            bail!("child_thread_id 不能为空。");
        }
        set_child_immediate_wake(child_id, false);

        let _ = self.acp.cancel_thread_sessions(child_id).await;
        if let Some(ref mesh) = self.mesh_runtime {
            let _ = mesh.cancel_remote_bot_thread(child_id).await;
        }

        let mut child = self
            .store
            .get_thread(child_id)?
            .ok_or_else(|| anyhow!("未找到子任务线程 '{child_id}'。"))?;

        child.delegated_status = Some("cancelled".to_string());
        child.pending_question = None;
        child.project_state = "ready".to_string();
        child.ambient = "amber".to_string();
        child.stream.retain(|s| {
            !matches!(s, StreamItem::AutoSummary { id, .. } if id == "live-progress")
        });
        self.store.save_thread(&child)?;

        let child_actor = child
            .delegated_role
            .as_deref()
            .unwrap_or(&child.slug);
        if let Ok(Some(updated_detail)) = self.store.bot_todo_on_subtask_settled(
            &child.id,
            "cancelled",
            child_actor,
            child.delegated_agent_handle.as_deref(),
            &format!("子任务 @{} 已取消。", child.slug),
        ) {
            crate::commands::bot_todos::emit_todo_updated(
                self.events.as_ref(),
                &updated_detail,
            );
        }

        let add = child.files.iter().map(|f| f.add).sum::<i64>();
        let del = child.files.iter().map(|f| f.del).sum::<i64>();
        if let Some(ref parent_id) = child.parent_thread_id {
            let rname = self.resolve_repo_display_name(&child.repo);
            let card = build_delegation_card(
                &child,
                rname,
                None,
                "cancelled",
                "任务已取消。".to_string(),
                None,
                add,
                del,
            );
            self.upsert_parent_delegation_card(parent_id, &card);
            self.events.emit_json(
                "orchestration:child_update",
                json!({
                    "parentThreadId": parent_id,
                    "childThread": child,
                    "card": card,
                }),
            );
            self.emit_quiescence(parent_id);
            self.flush_quiescence_wakes_if_ready(parent_id).await;
        }
        self.notify_change();

        Ok(child)
    }

    /// Retry a failed/interrupted/cancelled delegated child thread in-place, reusing its exact
    /// worktree/branch/repo/todo context, protected by a hard 3-attempt circuit breaker.
    pub async fn retry_delegated_child(
        &self,
        child_thread_id: &str,
        prompt_override: Option<String>,
    ) -> Result<ProjectRun> {
        let child_id = child_thread_id.trim().to_string();
        if child_id.is_empty() {
            bail!("child_thread_id 不能为空。");
        }
        let _retry_guard = RetryInFlightGuard::try_acquire(&child_id)?;

        let mut child = self
            .store
            .get_thread(&child_id)?
            .ok_or_else(|| anyhow!("未找到子任务线程 '{child_id}'。"))?;

        if child.thread_source.as_deref() != Some("subagent") {
            bail!("会话 '{child_id}' 不是受委派的子任务线程，无法执行原址重试。");
        }

        if let Some(tid) = child
            .linked_todo_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(Some(detail)) = self.store.bot_todo_get_detail(tid, None) {
                if detail.todo.status == "cancelled"
                    || detail.todo.closed_by.as_deref() == Some("user")
                {
                    bail!(
                        "USER_CANCELLED_LOCKED: 关联事项 #{} 已由用户关闭或取消（status={}），禁止原址重试该子任务。",
                        detail.todo.seq,
                        detail.todo.status
                    );
                }
            }
        }

        let current_status = child
            .delegated_status
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if matches!(current_status.as_str(), "running" | "waiting_reply") {
            bail!("子任务 @{} 当前仍处于 {current_status} 状态，无需原址重试。", child.slug);
        }

        let prior_retries = count_in_place_retries(&child);
        if prior_retries >= MAX_IN_PLACE_RETRY_ATTEMPTS {
            child.tests_label = format!("重试已熔断 ({prior_retries}/{MAX_IN_PLACE_RETRY_ATTEMPTS})");
            let _ = self.store.save_thread(&child);
            bail!(
                "RETRY_CIRCUIT_OPEN: 子任务 @{} 已连续原址重试 {} 次仍未成功，已触发熔断停止自动重试。",
                child.slug,
                MAX_IN_PLACE_RETRY_ATTEMPTS
            );
        }

        if let Some(ref wt) = child.worktree_path {
            if child.branch_name.is_some() && !Path::new(wt).is_dir() {
                bail!(
                    "WORKTREE_MISSING: 子任务 @{} 原 Worktree 目录不存在（{}），无法原址重试。",
                    child.slug,
                    wt
                );
            }
        }

        let attempt = prior_retries + 1;
        let original_goal = child
            .stream
            .iter()
            .find_map(|item| match item {
                StreamItem::User { text, .. } => {
                    let clean = text.trim();
                    if !clean.is_empty() && !clean.starts_with("[原址重试 #") {
                        Some(clean.to_string())
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .unwrap_or_else(|| format!("继续完成子任务 @{} 的未完目标。", child.slug));

        let extra_instruction = clean_opt(prompt_override);
        let retry_prompt = if let Some(extra) = extra_instruction {
            format!(
                "[原址重试 #{attempt}/{MAX_IN_PLACE_RETRY_ATTEMPTS}]\n请沿当前工作区/Worktree 断点继续完成任务并补充处理以下说明：\n{extra}"
            )
        } else {
            format!(
                "[原址重试 #{attempt}/{MAX_IN_PLACE_RETRY_ATTEMPTS}]\n上一次执行中断或失败，请检查当前工作区已有进度并从断点继续完成原任务：\n{original_goal}"
            )
        };

        child.delegated_status = Some("running".to_string());
        child.pending_question = None;
        child.project_state = "running".to_string();
        child.ambient = "emerald".to_string();
        child.tests_label = format!("重试中 ({attempt}/{MAX_IN_PLACE_RETRY_ATTEMPTS})");
        child.stream.push(StreamItem::User {
            id: format!("u-retry-{}", &uuid::Uuid::new_v4().to_string()[..8]),
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: retry_prompt.clone(),
            mention: None,
            attachments: Vec::new(),
        });
        self.store.save_thread(&child)?;
        self.acp.clear_thread_cancelled(&child_id).await;

        let add = child.files.iter().map(|f| f.add).sum::<i64>();
        let del = child.files.iter().map(|f| f.del).sum::<i64>();
        if let Some(ref parent_id) = child.parent_thread_id {
            let rname = self.resolve_repo_display_name(&child.repo);
            let card = build_delegation_card(
                &child,
                rname,
                None,
                "running",
                format!("原址重试 ({attempt}/{MAX_IN_PLACE_RETRY_ATTEMPTS})…"),
                None,
                add,
                del,
            );
            self.upsert_parent_delegation_card(parent_id, &card);
            self.events.emit_json(
                "orchestration:child_update",
                json!({
                    "parentThreadId": parent_id,
                    "childThread": child,
                    "card": card,
                }),
            );
            self.emit_quiescence(parent_id);
        }
        self.notify_change();

        let wake_parent = !self.no_wake_children.read().await.contains(&child_id);
        let runtime_bg = self.clone();
        let cid_bg = child_id.clone();
        tokio::spawn(async move {
            runtime_bg
                .run_delegated_child_turn(cid_bg, retry_prompt, wake_parent, Vec::new())
                .await;
        });

        Ok(child)
    }

    /// Create an independent top-level `handoff` thread (`parent_thread_id: None`,
    /// `thread_source: Some("handoff")`), supporting optional cross-Bot (`target_bot`),
    /// cross-repo (`repo`), linked Todo (`todo_id`), and Fail-Closed git worktree isolation,
    /// with ZERO callback wake to the source thread.
    pub async fn handoff_thread(&self, req: HandoffThreadRequest) -> Result<ProjectRun> {
        self.handoff_thread_with_taint(req, false).await
    }

    pub async fn handoff_thread_with_taint(
        &self,
        req: HandoffThreadRequest,
        force_firewall_tainted: bool,
    ) -> Result<ProjectRun> {
        let source_id = req.source_thread_id.trim().to_string();
        let goal = req.goal.trim().to_string();
        if source_id.is_empty() || goal.is_empty() {
            bail!("handoff_thread 需要有效的 source_thread_id 和 goal。");
        }

        let source = self
            .store
            .get_thread(&source_id)?
            .ok_or_else(|| anyhow!("未找到源会话 '{source_id}'。"))?;
        let registered_repos = self.store.list_repos().unwrap_or_default();
        let shared_bots = self.store.list_shared_bots().unwrap_or_default();

        // Optional cross-Bot resolution
        let target_bot = clean_opt(req.target_bot).map(|raw_target| {
            let norm = raw_target.trim().trim_start_matches('@').to_ascii_lowercase();
            shared_bots
                .iter()
                .find(|b| {
                    b.id == raw_target
                        || b.handle
                            .trim()
                            .trim_start_matches('@')
                            .to_ascii_lowercase()
                            == norm
                })
                .cloned()
                .ok_or_else(|| anyhow!("未找到目标专职 Bot '{raw_target}'。"))
        }).transpose()?;

        // Optional cross-repo resolution
        let requested_repo = clean_opt(req.repo);
        let (target_repo_id, repo_path) = if let Some(ref raw_repo) = requested_repo {
            if let Some(matched) = find_registered_repo(&registered_repos, raw_repo) {
                (matched.id.clone(), safe_repo_path(&matched.path))
            } else {
                bail!("未找到已登记的目标仓库 '{raw_repo}'。");
            }
        } else {
            let path = self
                .resolve_thread_repo_path(&source_id, None)
                .or_else(|| source.worktree_path.as_deref().and_then(safe_repo_path));
            (source.repo.clone(), path)
        };

        let resolved_todo = clean_opt(req.todo_id)
            .and_then(|tref| self.store.bot_todo_get_detail(&tref, None).ok().flatten())
            .map(|d| (d.todo.id, d.todo.seq, d.todo.repo_id, d.todo.firewall_tainted));

        let source_tainted = self.store.is_thread_firewall_tainted(&source_id)?;
        let is_fw_repo = |repo_key: &str| {
            registered_repos
                .iter()
                .any(|r| r.firewall && (r.id == repo_key || r.name.eq_ignore_ascii_case(repo_key)))
        };
        let source_repo_firewalled = is_fw_repo(&source.repo);
        let target_repo_firewalled = is_fw_repo(&target_repo_id);
        let todo_firewalled = resolved_todo.as_ref().is_some_and(|(_, _, r, tainted)| {
            *tainted || r.as_deref().is_some_and(is_fw_repo)
        });
        let handoff_firewall_tainted = force_firewall_tainted
            || source_tainted
            || source_repo_firewalled
            || target_repo_firewalled
            || todo_firewalled;

        if let Some(ref bot) = target_bot {
            if handoff_firewall_tainted && self.is_remote_host_node(Some(bot.host_node_id.as_str()))
            {
                bail!(
                    "FIREWALL_BLOCKED: 当前会话/仓库受记忆防火墙保护，禁止移交给远端 Bot '{}'。",
                    bot.handle
                );
            }
        }

        let short_id = uuid::Uuid::new_v4().to_string()[..8].to_string();
        let handoff_id = format!("ho-{short_id}");

        let slug_base = req
            .branch_name
            .as_deref()
            .and_then(|b| b.rsplit('/').next())
            .map(sanitize_slug)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| derive_slug(None, None, &goal, &short_id[..6]));
        let slug = if slug_base.is_empty() {
            format!("handoff-{}", &short_id[..6])
        } else {
            slug_base
        };

        let target_bot_engine = target_bot
            .as_ref()
            .map(|b| b.engine.trim())
            .filter(|s| !s.is_empty())
            .map(EngineId::from_str_lossy);
        let engine = self
            .resolve_ready_engine(req.engine.or(target_bot_engine), Some(&source))
            .await;
        let model = clean_opt(req.model)
            .or_else(|| target_bot.as_ref().and_then(|b| clean_opt(b.model_id.clone())));
        let effort = clean_opt(req.effort)
            .or_else(|| target_bot.as_ref().and_then(|b| clean_opt(b.effort.clone())));
        let summary = clean_opt(req.summary);

        let want_worktree = req
            .isolation
            .as_deref()
            .map(|s| s.trim().eq_ignore_ascii_case("worktree"))
            .unwrap_or(false);

        let is_git_repo = repo_path
            .as_deref()
            .map(|p| Path::new(p).join(".git").exists())
            .unwrap_or(false);

        let mut branch_name = clean_opt(req.branch_name.clone());
        let mut worktree_path = repo_path.clone();

        if want_worktree && is_git_repo {
            if let Some(ref base_repo) = repo_path {
                let wt_branch = branch_name
                    .clone()
                    .unwrap_or_else(|| format!("handoff/{slug}-{}", &short_id[..6]));
                match crate::workspace::git::create_worktree(base_repo, &wt_branch, None) {
                    Ok(wt) => {
                        branch_name = Some(wt.branch);
                        worktree_path = Some(wt.path);
                    }
                    Err(first_err) => {
                        let retry_branch =
                            format!("{wt_branch}-{}", &uuid::Uuid::new_v4().to_string()[..4]);
                        match crate::workspace::git::create_worktree(base_repo, &retry_branch, None)
                        {
                            Ok(wt) => {
                                branch_name = Some(wt.branch);
                                worktree_path = Some(wt.path);
                            }
                            Err(second_err) => {
                                bail!(
                                    "WORKTREE_CREATE_FAILED: 无法为交接会话 '{slug}' 创建隔离 Git Worktree（已拒绝降级回主目录）。首次失败：{first_err}；重试失败：{second_err}"
                                );
                            }
                        }
                    }
                }
            }
        }

        let target_bot_handle = target_bot.as_ref().map(|b| b.handle.clone());
        let handoff_prompt = if let Some(ref sum) = summary {
            format!(
                "[会话交接 · 来自 {}]\n\n上下文摘要：\n{}\n\n交接目标：\n{}",
                source.slug, sum, goal
            )
        } else {
            format!("[会话交接 · 来自 {}]\n\n交接目标：\n{}", source.slug, goal)
        };

        let user_item = StreamItem::User {
            id: format!("u-{}", uuid::Uuid::new_v4()),
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: handoff_prompt.clone(),
            mention: target_bot_handle.clone(),
            attachments: Vec::new(),
        };

        let handoff = ProjectRun {
            id: handoff_id.clone(),
            slug,
            title_source: None,
            repo: target_repo_id,
            project_state: "running".to_string(),
            ambient: "emerald".to_string(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path: worktree_path.clone(),
            branch_name,
            acp_session_id: None,
            acp_engine: Some(engine),
            parent_thread_id: None,
            thread_source: Some("handoff".to_string()),
            delegated_role: target_bot.as_ref().map(|b| b.name.clone()),
            delegated_status: None,
            delegated_engine: None,
            delegated_model: model.clone(),
            delegated_effort: effort.clone(),
            delegated_agent_handle: target_bot_handle.clone(),
            linked_todo_id: resolved_todo.as_ref().map(|(id, _, _, _)| id.clone()),
            linked_todo_seq: resolved_todo.as_ref().map(|(_, seq, _, _)| *seq),
            pending_question: None,
            tests_label: "交接中".to_string(),
            tests_log: String::new(),
            swarm_goal: None,
            swarm_board: Vec::new(),
            swarm_snapshots: Vec::new(),
            artifacts: Vec::new(),
            workers: Vec::new(),
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: Vec::new(),
            notes: Vec::new(),
            stream: vec![user_item],
        };

        self.store.save_thread(&handoff)?;
        if handoff_firewall_tainted {
            self.store
                .set_thread_firewall_tainted(&handoff_id, true)?;
        }

        self.events.emit_json(
            "orchestration:handoff_created",
            json!({
                "sourceThreadId": source_id,
                "thread": handoff,
            }),
        );
        self.notify_change();

        // Launch the handoff thread's first turn in the background — ZERO wake back to source!
        let runtime_bg = self.clone();
        let handoff_id_bg = handoff_id.clone();
        let agent_handle_bg = target_bot_handle;
        tokio::spawn(async move {
            let started = Instant::now();
            let prompt_req = AcpPromptRequest {
                thread_id: handoff_id_bg.clone(),
                engine,
                text: handoff_prompt,
                mention: agent_handle_bg.clone(),
                cwd: worktree_path,
                agent_handle: agent_handle_bg,
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override: model,
                effort_override: effort,
                skip_orchestration_hint: false,
            };
            let remote_bot = runtime_bg
                .mesh_runtime
                .as_ref()
                .and_then(|mesh| mesh.resolve_remote_bot_for_prompt(&prompt_req));
            let res = if let (Some(mesh), Some(bot)) = (runtime_bg.mesh_runtime.as_ref(), remote_bot)
            {
                mesh.send_remote_bot_prompt(prompt_req, bot).await
            } else {
                runtime_bg.acp.send_prompt(prompt_req).await
            };

            let elapsed = format!("{}s", started.elapsed().as_secs().max(1));
            if let Ok(Some(mut updated)) = runtime_bg.store.get_thread(&handoff_id_bg) {
                match res {
                    Ok(resp) => {
                        updated.project_state = "ready".to_string();
                        updated.ambient = "emerald".to_string();
                        updated.tests_label = format!("完成 ({elapsed})");
                        let _ = runtime_bg.store.save_thread(&updated);
                        runtime_bg.events.emit_json(
                            "swarm:stream_item",
                            json!({
                                "threadId": handoff_id_bg,
                                "item": resp.assistant_item,
                            }),
                        );
                    }
                    Err(err) => {
                        updated.project_state = "ready".to_string();
                        updated.ambient = "amber".to_string();
                        updated.tests_label = "执行失败".to_string();
                        let _ = runtime_bg.store.save_thread(&updated);
                        tracing::warn!(
                            handoff = %handoff_id_bg,
                            "Handoff initial turn failed: {err}"
                        );
                    }
                }
            }
            runtime_bg.notify_change();
        });

        Ok(handoff)
    }

    fn count_active_children(&self, parent_thread_id: &str) -> usize {
        self.store
            .list_child_threads(parent_thread_id)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| is_active_child_status(c.delegated_status.as_deref()))
            .count()
    }

    async fn spawn_parent_wake_drainer_if_needed(&self, parent_thread_id: &str) {
        let should_spawn = {
            let mut drainers = self.active_wake_drainers.lock().await;
            drainers.insert(parent_thread_id.to_string())
        };

        if should_spawn {
            let runtime_bg = self.clone();
            let pid = parent_thread_id.to_string();
            tokio::spawn(async move {
                runtime_bg.drain_parent_wakes_loop(pid).await;
            });
        }
    }

    /// If buffered child completions were waiting for Quiescence and all sibling subtasks
    /// have now settled (e.g. via cancellation or non-waking child completion), trigger one
    /// consolidated wake so buffered completions are never stranded.
    async fn flush_quiescence_wakes_if_ready(&self, parent_thread_id: &str) {
        if self.acp.is_thread_cancelled(parent_thread_id).await {
            return;
        }
        let has_buffered = self
            .pending_wakes
            .read()
            .await
            .get(parent_thread_id)
            .is_some_and(|v| !v.is_empty());
        if has_buffered && self.count_active_children(parent_thread_id) == 0 {
            self.spawn_parent_wake_drainer_if_needed(parent_thread_id)
                .await;
        }
    }

    /// Enqueue a child completion/failure/question event with Quiescence coalesced waking:
    /// - `ask_parent` (`ChildWakeKind::Question`) and `wake_policy: "immediate"` children wake immediately.
    /// - Ordinary parallel async subtasks buffer silently while sibling subtasks are still active,
    ///   and trigger ONE consolidated parent wake when `remaining_active == 0`.
    async fn enqueue_parent_wake(&self, parent_thread_id: &str, event: ChildWakeEvent) {
        let urgent_wake = matches!(event.kind, ChildWakeKind::Question { .. })
            || is_child_immediate_wake(&event.child_thread_id);
        {
            let mut guard = self.pending_wakes.write().await;
            guard
                .entry(parent_thread_id.to_string())
                .or_default()
                .push(event);
        }

        if urgent_wake || self.count_active_children(parent_thread_id) == 0 {
            self.spawn_parent_wake_drainer_if_needed(parent_thread_id)
                .await;
        }
    }

    async fn drain_parent_wakes_loop(&self, parent_thread_id: String) {
        loop {
            // Brief debounce to coalesce simultaneous child completions into one parent wake turn
            tokio::time::sleep(Duration::from_millis(150)).await;

            if self.acp.is_thread_cancelled(&parent_thread_id).await {
                self.pending_wakes.write().await.remove(&parent_thread_id);
                let mut drainers = self.active_wake_drainers.lock().await;
                drainers.remove(&parent_thread_id);
                return;
            }

            // Quiescence check serialized under `active_wake_drainers` lock so a settling sibling
            // cannot finish between `count_active_children` and `drainers.remove` (no Lost Wakeup).
            {
                let mut drainers = self.active_wake_drainers.lock().await;
                let active_remaining = self.count_active_children(&parent_thread_id);
                if active_remaining > 0 {
                    let has_urgent = self
                        .pending_wakes
                        .read()
                        .await
                        .get(&parent_thread_id)
                        .is_some_and(|list| {
                            list.iter().any(|ev| {
                                matches!(ev.kind, ChildWakeKind::Question { .. })
                                    || is_child_immediate_wake(&ev.child_thread_id)
                            })
                        });
                    if !has_urgent {
                        drainers.remove(&parent_thread_id);
                        return;
                    }
                }
            }

            // When the authoritative ThreadQueueCoordinator is attached, skip blind busy polling:
            // enqueue the coalesced wake message as `source = 'agent_wake'` so it shares the
            // exact serialized per-thread drainer & blocking rules with user messages.
            if self.queue.is_none() {
                // Legacy fallback path (used only in isolated in-memory unit tests without SQLite queue)
                let busy_deadline = Instant::now() + Duration::from_secs(120);
                while self.acp.is_thread_busy(&parent_thread_id).await {
                    if self.acp.is_thread_cancelled(&parent_thread_id).await {
                        self.pending_wakes.write().await.remove(&parent_thread_id);
                        let mut drainers = self.active_wake_drainers.lock().await;
                        drainers.remove(&parent_thread_id);
                        return;
                    }
                    if Instant::now() >= busy_deadline {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }
            }

            // Atomically drain queued events (checking under drainer lock before exit to avoid TOCTOU)
            let batch = {
                let mut wakes = self.pending_wakes.write().await;
                wakes.remove(&parent_thread_id).unwrap_or_default()
            };
            for ev in &batch {
                if !matches!(ev.kind, ChildWakeKind::Question { .. }) {
                    set_child_immediate_wake(&ev.child_thread_id, false);
                }
            }

            if batch.is_empty() {
                let mut drainers = self.active_wake_drainers.lock().await;
                let has_more = self
                    .pending_wakes
                    .read()
                    .await
                    .get(&parent_thread_id)
                    .is_some_and(|v| !v.is_empty());
                if !has_more {
                    drainers.remove(&parent_thread_id);
                    return;
                }
                continue;
            }

            if self.acp.is_thread_cancelled(&parent_thread_id).await {
                self.pending_wakes.write().await.remove(&parent_thread_id);
                let mut drainers = self.active_wake_drainers.lock().await;
                drainers.remove(&parent_thread_id);
                return;
            }

            let Ok(Some(parent)) = self.store.get_thread(&parent_thread_id) else {
                let mut drainers = self.active_wake_drainers.lock().await;
                drainers.remove(&parent_thread_id);
                return;
            };

            let parent_engine = self.resolve_ready_engine(parent.acp_engine, Some(&parent)).await;
            let parent_cwd = parent
                .worktree_path
                .as_deref()
                .and_then(safe_repo_path)
                .or_else(|| self.resolve_thread_repo_path(&parent_thread_id, None));

            let remaining_children: Vec<ProjectRun> = self
                .store
                .list_child_threads(&parent_thread_id)
                .unwrap_or_default()
                .into_iter()
                .filter(|c| is_active_child_status(c.delegated_status.as_deref()))
                .collect();

            let wake_prompt = compose_parent_wake_prompt(&batch, &remaining_children);
            let batch_firewall_tainted = batch.iter().any(|ev| {
                self.store
                    .is_thread_firewall_tainted(&ev.child_thread_id)
                    .unwrap_or(true)
            });

            if let Some(ref queue) = self.queue {
                if let Err(err) = queue
                    .enqueue_prompt(EnqueueThreadPromptRequest {
                        thread_id: parent_thread_id.clone(),
                        engine: parent_engine,
                        text: wake_prompt,
                        client_operation_id: None,
                        source: QueuedMessageSource::AgentWake,
                        delivery: PromptDeliveryPreference::Auto,
                        mention: None,
                        cwd: parent_cwd,
                        agent_handle: None,
                        custom_agent_id: None,
                        attachments: Vec::new(),
                        model_override: None,
                        effort_override: None,
                        skip_orchestration_hint: true,
                        steer_into_turn_id: None,
                        firewall_tainted: batch_firewall_tainted,
                    })
                    .await
                {
                    tracing::warn!(
                        parent = %parent_thread_id,
                        "Reactive parent wake enqueue failed: {err}"
                    );
                }
            } else {
                struct DirectWakeTaintReset {
                    store: std::sync::Arc<dyn crate::traits::StoreApi>,
                    thread_id: String,
                }
                impl Drop for DirectWakeTaintReset {
                    fn drop(&mut self) {
                        let _ = self
                            .store
                            .set_thread_active_turn_firewall_tainted(&self.thread_id, false);
                    }
                }
                let direct_taint_result = if batch_firewall_tainted {
                    self.store
                        .set_thread_active_turn_firewall_tainted(&parent_thread_id, true)
                        .map(|()| {
                            Some(DirectWakeTaintReset {
                                store: self.store.clone(),
                                thread_id: parent_thread_id.clone(),
                            })
                        })
                } else {
                    Ok(None)
                };
                let _direct_taint_guard = match direct_taint_result {
                    Ok(guard) => guard,
                    Err(err) => {
                        tracing::error!(
                            parent = %parent_thread_id,
                            "Firewall taint guard arm failed for direct parent wake (fail-closed): {err}"
                        );
                        self.emit_quiescence(&parent_thread_id);
                        self.notify_change();
                        continue;
                    }
                };
                match self
                    .acp
                    .send_prompt(AcpPromptRequest {
                        thread_id: parent_thread_id.clone(),
                        engine: parent_engine,
                        text: wake_prompt,
                        mention: None,
                        cwd: parent_cwd,
                        agent_handle: None,
                        custom_agent_id: None,
                        attachments: Vec::new(),
                        model_override: None,
                        effort_override: None,
                        skip_orchestration_hint: true,
                    })
                    .await
                {
                    Ok(resp) => {
                        self.events.emit_json(
                            "swarm:stream_item",
                            json!({
                                "threadId": parent_thread_id,
                                "item": resp.assistant_item,
                            }),
                        );
                    }
                    Err(err) => {
                        tracing::warn!(
                            parent = %parent_thread_id,
                            "Reactive parent wake turn failed: {err}"
                        );
                    }
                }
            }

            self.emit_quiescence(&parent_thread_id);
            self.notify_change();
        }
    }
}

fn compose_parent_wake_prompt(
    events: &[ChildWakeEvent],
    remaining_active: &[ProjectRun],
) -> String {
    let mut lines: Vec<String> = vec![
        "[系统唤醒 · 子任务进展回报]".to_string(),
        "以下受委派的子任务线程有新进展，请审阅并决定下一步行动：".to_string(),
        String::new(),
    ];

    let mut has_question = false;
    for ev in events {
        let status_label = match &ev.kind {
            ChildWakeKind::Done => "已完成 (done)",
            ChildWakeKind::Failed => "执行失败 (failed)",
            ChildWakeKind::Cancelled => "已取消 (cancelled)",
            ChildWakeKind::Question { .. } => {
                has_question = true;
                "等待回复 (waiting_reply)"
            }
        };

        let mut meta_parts = vec![
            format!("childThreadId: {}", ev.child_thread_id),
            format!("engine: {}", ev.engine.as_str()),
            format!("status: {status_label}"),
        ];
        if let Some(ref br) = ev.branch {
            meta_parts.push(format!("branch: {br}"));
        }
        if let Some(ref el) = ev.elapsed {
            meta_parts.push(format!("elapsed: {el}"));
        }
        if ev.add > 0 || ev.del > 0 {
            meta_parts.push(format!("diff: +{} / -{}", ev.add, ev.del));
        }

        lines.push(format!(
            "### @{}（{}）— {}",
            ev.slug,
            ev.role,
            meta_parts.join(" | ")
        ));

        match &ev.kind {
            ChildWakeKind::Question {
                question_id,
                question,
                options,
            } => {
                lines.push(format!("待回复问题 (questionId: {question_id})：{question}"));
                if !options.is_empty() {
                    lines.push(format!("候选选项：{}", options.join(" / ")));
                }
                lines.push(format!(
                    "→ 请调用 `reply_child(child_thread_id=\"{}\", question_id=\"{}\", answer=...)` 回复该子任务；若需用户亲自拍板，可向用户说明并等待。",
                    ev.child_thread_id, question_id
                ));
            }
            _ => {
                lines.push(format!("结果摘要：\n{}", ev.summary));
            }
        }
        lines.push(String::new());
    }

    if !remaining_active.is_empty() {
        let active_list: Vec<String> = remaining_active
            .iter()
            .map(|c| {
                format!(
                    "@{} ({})",
                    c.slug,
                    c.delegated_status.as_deref().unwrap_or("running")
                )
            })
            .collect();
        lines.push(format!(
            "当前仍有 {} 个子任务未完结：{}。",
            remaining_active.len(),
            active_list.join("、")
        ));
        if has_question {
            lines.push(
                "处理完上述提问后可直接结束本轮，其余运行中的子任务完成后会自动再次唤醒你。"
                    .to_string(),
            );
        } else {
            lines.push(
                "如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。".to_string(),
            );
        }
    } else if !has_question {
        lines.push(
            "所有子任务均已收敛完成。请直接向用户汇总整体交付结果、改动要点与验证结论。"
                .to_string(),
        );
    }

    lines.join("\n")
}

/// Strip block-level Markdown prefixes (`# `, `> `, `- `, `* `, `+ `, `• `, `1. `)
/// from the start of a line without corrupting inline emphasis like `**bold**` or `*italic*`.
fn strip_markdown_block_prefix(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_start();
        // ATX headings: one or more `#` followed by whitespace or end-of-line
        if trimmed.starts_with('#') {
            let after_hashes = trimmed.trim_start_matches('#');
            if after_hashes.is_empty() || after_hashes.starts_with(char::is_whitespace) {
                s = after_hashes;
                continue;
            }
        }
        // Blockquote prefix: `>` followed by whitespace or end-of-line
        if let Some(rest) = trimmed.strip_prefix('>') {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                s = rest;
                continue;
            }
        }
        // Unordered bullet markers: `- `, `* `, `+ `, `• ` (must be followed by whitespace so `**bold**` stays intact)
        if let Some(first) = trimmed.chars().next() {
            if matches!(first, '-' | '*' | '+' | '•') {
                let rest = &trimmed[first.len_utf8()..];
                if rest.starts_with(char::is_whitespace) {
                    s = rest;
                    continue;
                }
            }
        }
        // Ordered list markers: `1. ` / `1) `
        let digit_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digit_len > 0 && digit_len <= 4 {
            let after_digits = &trimmed[digit_len..];
            if let Some(rest) = after_digits
                .strip_prefix('.')
                .or_else(|| after_digits.strip_prefix(')'))
            {
                if rest.starts_with(char::is_whitespace) {
                    s = rest;
                    continue;
                }
            }
        }
        return trimmed.trim_end();
    }
}

/// Sanitize an untrusted/single-line metadata token (bot name, handle, model, role, slug, child_id):
/// flatten any `\r`/`\n`, strip heading/block prefixes, collapse whitespace, and truncate in a single pass.
fn sanitize_inline_token(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut char_count = 0usize;
    let mut truncated = false;
    'lines: for line in raw.lines() {
        let clean = strip_markdown_block_prefix(line);
        if clean.is_empty() || clean.starts_with("```") || clean.starts_with("~~~") {
            continue;
        }
        for word in clean.split_whitespace() {
            if !out.is_empty() {
                if char_count >= max_chars {
                    truncated = true;
                    break 'lines;
                }
                out.push(' ');
                char_count += 1;
            }
            for ch in word.chars() {
                if char_count >= max_chars {
                    truncated = true;
                    break 'lines;
                }
                out.push(ch);
                char_count += 1;
            }
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

/// Collapse multi-line Markdown text (e.g. `##` headings, bullets, code fences, newlines)
/// into a clean single-line summary safe for Todo activity cards without breaking `**bold**`.
pub(crate) fn compact_activity_summary(raw: &str, max_chars: usize) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    for line in raw.lines() {
        let cleaned = strip_markdown_block_prefix(line);
        if cleaned.is_empty() || cleaned.starts_with("```") || cleaned.starts_with("~~~") {
            continue;
        }
        parts.push(cleaned);
        if parts.len() >= 4 {
            break;
        }
    }
    let joined = parts.join(" · ");
    truncate_label(&joined, max_chars)
}

/// Build a concise 1–2 line Todo `delegated` activity summary without ever dumping
/// raw multi-line prompts or Markdown headings into `bot_todo_activities.body`.
pub(crate) fn format_delegation_todo_activity_body(
    bot_name: Option<&str>,
    bot_handle: Option<&str>,
    role: Option<&str>,
    slug: &str,
    engine: EngineId,
    model: Option<&str>,
    child_id: &str,
    wake_parent: bool,
) -> String {
    let clean_name = bot_name
        .map(|s| sanitize_inline_token(s, 48))
        .filter(|s| !s.is_empty());
    let clean_handle = bot_handle
        .map(|s| sanitize_inline_token(s, 48))
        .filter(|s| !s.is_empty());
    let clean_role = role
        .map(|s| compact_activity_summary(s, 48))
        .filter(|s| !s.is_empty());
    let clean_slug_raw = sanitize_inline_token(slug, 48);
    let clean_slug = clean_slug_raw.trim_start_matches('@').trim();
    let clean_model = model
        .map(|s| sanitize_inline_token(s, 64))
        .filter(|s| !s.is_empty());
    let clean_cid = sanitize_inline_token(child_id, 48);

    let target = match (clean_name.as_deref(), clean_handle.as_deref()) {
        (Some(name), Some(handle)) if !name.eq_ignore_ascii_case(handle) => {
            format!("{name} ({handle})")
        }
        (Some(name), _) => name.to_string(),
        (None, Some(handle)) => handle.to_string(),
        (None, None) => {
            if let Some(ref r) = clean_role {
                r.clone()
            } else if !clean_slug.is_empty() {
                format!("@{clean_slug}")
            } else {
                "子任务".to_string()
            }
        }
    };

    let mut meta_parts: Vec<String> = Vec::with_capacity(3);
    if let Some(ref r) = clean_role {
        let already_in_target = r.eq_ignore_ascii_case(&target)
            || clean_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(r))
            || clean_handle.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(r));
        if !already_in_target {
            meta_parts.push(r.clone());
        } else if !clean_slug.is_empty() && !clean_slug.eq_ignore_ascii_case(&target) {
            meta_parts.push(clean_slug.to_string());
        }
    } else if !clean_slug.is_empty() && !target.contains(clean_slug) {
        meta_parts.push(clean_slug.to_string());
    }

    let engine_model = match clean_model.as_deref() {
        Some(m) => format!("{}/{}", engine.display_name(), m),
        None => engine.display_name().to_string(),
    };
    meta_parts.push(engine_model);

    if !clean_cid.is_empty() {
        meta_parts.push(clean_cid);
    }

    let suffix = if wake_parent {
        "等待回执自动唤醒"
    } else {
        "后台独立执行"
    };

    format!(
        "已开独立会话派发给 {target}（{}），{suffix}",
        meta_parts.join(" · ")
    )
}

impl super::McpHub {
    /// Exposes in-place child subtask retry through `McpHub` without modifying `mcp_hub/mod.rs`.
    pub async fn retry_delegated_child(
        &self,
        child_thread_id: &str,
        prompt_override: Option<String>,
    ) -> Result<ProjectRun> {
        self.swarm
            .retry_delegated_child(child_thread_id, prompt_override)
            .await
    }
}

#[cfg(test)]
mod todo_activity_summary_tests {
    use super::*;

    #[test]
    fn test_delegation_todo_activity_body_is_concise_and_single_line() {
        let body = format_delegation_todo_activity_body(
            Some("研发调度官"),
            Some("@dev-lead"),
            Some("fix-sidebar-bot-scroll"),
            "fix-sidebar-bot-scroll",
            EngineId::Agy,
            Some("gemini-4-neon"),
            "sub-fbd6eb8d",
            true,
        );
        assert!(!body.contains('\n'), "delegated body must not contain newlines: {body}");
        assert!(!body.contains("##"), "delegated body must not contain markdown headings: {body}");
        assert!(body.contains("研发调度官 (@dev-lead)"));
        assert!(body.contains("Antigravity/gemini-4-neon"));
        assert!(body.contains("sub-fbd6eb8d"));
        assert!(body.ends_with("等待回执自动唤醒"));
    }

    #[test]
    fn test_delegation_todo_activity_body_adhoc_worker_without_bot() {
        let body = format_delegation_todo_activity_body(
            None,
            None,
            Some("独立 Code Review"),
            "review-todo-ui",
            EngineId::Claude,
            None,
            "sub-11223344",
            false,
        );
        assert_eq!(
            body,
            "已开独立会话派发给 独立 Code Review（review-todo-ui · Claude Code · sub-11223344），后台独立执行"
        );
    }

    #[test]
    fn test_delegation_todo_activity_body_sanitizes_newlines_and_empty_fallbacks() {
        let empty_body = format_delegation_todo_activity_body(
            Some("  "),
            None,
            None,
            "  ",
            EngineId::Cdx,
            Some("gpt-5\n## injected"),
            "sub-0001\r\n",
            true,
        );
        assert!(!empty_body.contains('\n'));
        assert!(!empty_body.contains('\r'));
        assert!(!empty_body.contains("##"));
        assert!(!empty_body.contains("@@"));
        assert!(empty_body.starts_with("已开独立会话派发给 子任务（"));

        let at_slug_body = format_delegation_todo_activity_body(
            None,
            None,
            None,
            "@fix-sidebar",
            EngineId::Agy,
            None,
            "sub-0002",
            true,
        );
        assert!(at_slug_body.contains("派发给 @fix-sidebar（"));
        assert!(!at_slug_body.contains("@@"));
    }

    #[test]
    fn test_compact_activity_summary_preserves_bold_and_strips_fences_and_nested_headings() {
        let raw = "```rust\n## 排查与修复结论\n- ## 根因定位\n- **结论**：修复了 Sidebar 高度约束\n1. 通过全量单测\n```";
        let compact = compact_activity_summary(raw, 160);
        assert!(!compact.contains('\n'));
        assert!(!compact.contains("```"));
        assert!(!compact.contains("##"));
        assert_eq!(
            compact,
            "排查与修复结论 · 根因定位 · **结论**：修复了 Sidebar 高度约束 · 通过全量单测"
        );
    }

    #[test]
    fn test_recover_stale_running_subagents_marks_only_running_as_interrupted() {
        use crate::traits::StoreApi;
        let tmp = tempfile::TempDir::new().unwrap();
        let store = crate::store::Store::open_in_dir(tmp.path().to_path_buf()).unwrap();

        let mut running_child = store
            .create_thread(crate::types::CreateThreadRequest {
                id: Some("sub-stale-run".into()),
                slug: "stale-worker".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        running_child.thread_source = Some("subagent".into());
        running_child.delegated_status = Some("running".into());
        running_child.project_state = "running".into();
        store.save_thread(&running_child).unwrap();

        let mut done_child = store
            .create_thread(crate::types::CreateThreadRequest {
                id: Some("sub-done-keep".into()),
                slug: "done-worker".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        done_child.thread_source = Some("subagent".into());
        done_child.delegated_status = Some("done".into());
        done_child.project_state = "ready".into();
        store.save_thread(&done_child).unwrap();

        let recovered = recover_stale_running_subagents(tmp.path()).unwrap();
        assert_eq!(recovered, 1);

        let after_running = store.get_thread("sub-stale-run").unwrap().unwrap();
        assert_eq!(after_running.delegated_status.as_deref(), Some("interrupted"));
        assert_eq!(after_running.project_state, "ready");

        let after_done = store.get_thread("sub-done-keep").unwrap().unwrap();
        assert_eq!(after_done.delegated_status.as_deref(), Some("done"));
    }

    #[test]
    fn test_quiescence_immediate_wake_flag_and_coalesced_wake_format() {
        let child_id = format!("sub-imm-{}", uuid::Uuid::new_v4());
        {
            let mut guard = immediate_wake_children().write().unwrap();
            guard.insert(child_id.clone());
        }
        assert!(immediate_wake_children().read().unwrap().contains(&child_id));
        {
            let mut guard = immediate_wake_children().write().unwrap();
            guard.remove(&child_id);
        }
        assert!(!immediate_wake_children().read().unwrap().contains(&child_id));

        let msg = compose_parent_wake_prompt(
            &[
                ChildWakeEvent {
                    child_thread_id: "sub-a".into(),
                    slug: "backend-worker".into(),
                    role: "后端开发".into(),
                    engine: EngineId::Agy,
                    branch: Some("keel/sub-a".into()),
                    worktree_path: None,
                    kind: ChildWakeKind::Done,
                    summary: "完成 API 改造与单测".into(),
                    add: 120,
                    del: 15,
                    elapsed: Some("42s".into()),
                },
                ChildWakeEvent {
                    child_thread_id: "sub-b".into(),
                    slug: "frontend-worker".into(),
                    role: "前端开发".into(),
                    engine: EngineId::Claude,
                    branch: Some("keel/sub-b".into()),
                    worktree_path: None,
                    kind: ChildWakeKind::Done,
                    summary: "完成 UI 联调".into(),
                    add: 80,
                    del: 10,
                    elapsed: Some("55s".into()),
                },
            ],
            &[],
        );
        assert!(msg.contains("@backend-worker"));
        assert!(msg.contains("@frontend-worker"));
        assert!(msg.contains("所有子任务均已收敛完成"));
    }
}

pub mod orchestration;
pub mod server;
pub mod tools;

use crate::acp::AcpRouter;
use crate::diagnostics::DiagnosticsContext;
use crate::mcp_hub::orchestration::ChildWakeEvent;
use crate::mcp_hub::server::McpServerState;
use crate::mcp_hub::tools::{extract_mentions, TOOL_NAMES};
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPromptRequest, AutoStep, DelegateTaskRequest, DispatchSwarmWorkerRequest, EngineId,
    HandoffThreadRequest, McpHubInfo, ProjectRun, ReplyDelegatedQuestionRequest,
    SendChildMessageRequest, StreamItem, SwarmBoardPost, SwarmRunResponse, SwarmStartRequest,
    TurnMetrics, WorkerNode, WorkerStatus,
};
use anyhow::{bail, Result};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch, Mutex, RwLock};
use tokio::task::JoinSet;

struct HubRuntime {
    running: bool,
    port: u16,
    url: String,
    bridge_binary: Option<String>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl Default for HubRuntime {
    fn default() -> Self {
        Self {
            running: false,
            port: 0,
            url: "http://127.0.0.1:0/mcp".to_string(),
            bridge_binary: find_bridge_binary(),
            shutdown_tx: None,
        }
    }
}

/// Shared acyclic runtime handle used by both `McpHub` and Axum HTTP MCP tool handlers
/// (`dispatch_task`, `swarm_status`, `swarm_wait`, `board_post`, `task_done`).
#[derive(Clone)]
pub struct SwarmRuntime {
    pub store: Arc<dyn StoreApi>,
    pub acp: Arc<AcpRouter>,
    pub events: Arc<dyn EventSink>,
    pub mesh_runtime: Option<Arc<crate::remote::MeshRuntime>>,
    pub queue: Option<Arc<crate::acp::ThreadQueueCoordinator>>,
    pub swarm_notify: watch::Sender<u64>,
    pub active_summary_ids: Arc<RwLock<HashMap<String, String>>>,
    pub active_run_started_at: Arc<RwLock<HashMap<String, Instant>>>,
    pub pending_wakes: Arc<RwLock<HashMap<String, Vec<ChildWakeEvent>>>>,
    pub active_wake_drainers: Arc<Mutex<HashSet<String>>>,
    pub parent_stream_lock: Arc<std::sync::Mutex<()>>,
    pub no_wake_children: Arc<RwLock<HashSet<String>>>,
    /// Active ephemeral legacy Swarm worker keys (`<thread>::swarm::<slug>`) spawned from
    /// firewall-tainted turns, tracked until each worker finishes so taint cannot drop early.
    pub tainted_swarm_workers: Arc<std::sync::RwLock<HashSet<String>>>,
}

impl SwarmRuntime {
    pub fn new(
        store: Arc<dyn StoreApi>,
        acp: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        let (swarm_notify, _rx_anchor) = watch::channel(0u64);
        Self {
            store,
            acp,
            events,
            mesh_runtime: None,
            queue: None,
            swarm_notify,
            active_summary_ids: Arc::new(RwLock::new(HashMap::new())),
            active_run_started_at: Arc::new(RwLock::new(HashMap::new())),
            pending_wakes: Arc::new(RwLock::new(HashMap::new())),
            active_wake_drainers: Arc::new(Mutex::new(HashSet::new())),
            parent_stream_lock: Arc::new(std::sync::Mutex::new(())),
            no_wake_children: Arc::new(RwLock::new(HashSet::new())),
            tainted_swarm_workers: Arc::new(std::sync::RwLock::new(HashSet::new())),
        }
    }

    pub fn is_ephemeral_worker_tainted(&self, thread_id: &str) -> bool {
        let trimmed = thread_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.tainted_swarm_workers
            .read()
            .map(|guard| guard.contains(trimmed))
            .unwrap_or(true)
    }

    pub fn notify_change(&self) {
        let _ = self.swarm_notify.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.swarm_notify.subscribe()
    }

    pub fn resolve_thread_repo_path(
        &self,
        thread_id: &str,
        explicit_repo_id: Option<&str>,
    ) -> Option<String> {
        let repo_id = explicit_repo_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.store
                    .get_thread(thread_id)
                    .ok()
                    .flatten()
                    .map(|t| t.repo)
            })?;
        if repo_id.is_empty()
            || repo_id.eq_ignore_ascii_case("global")
            || repo_id.eq_ignore_ascii_case("global-space")
            || repo_id.eq_ignore_ascii_case("free")
            || repo_id == "自由空间"
        {
            return None;
        }
        let repos = self.store.list_repos().ok()?;
        repos
            .into_iter()
            .find(|r| r.id == repo_id || r.name == repo_id)
            .map(|r| r.path)
            .filter(|p| {
                let trimmed = p.trim();
                !trimmed.is_empty()
                    && !crate::workspace::path_guard::is_unsafe_workspace_scan_root(Path::new(
                        trimmed,
                    ))
            })
    }

    /// Save & broadcast a single shared-board post, waking any mentioned `Wait`/`Gate` workers
    /// and notifying `swarm_wait` listeners (does NOT spawn follow-up steering).
    pub fn post_board_internal(
        &self,
        thread_id: &str,
        from: String,
        engine: EngineId,
        text: String,
    ) -> Result<(SwarmBoardPost, Vec<String>, Vec<String>)> {
        let mentions = extract_mentions(&text);
        let post = SwarmBoardPost {
            id: format!("sb-{}", uuid::Uuid::new_v4()),
            from,
            engine,
            time: chrono::Local::now().format("%H:%M").to_string(),
            text,
        };
        let saved = self.store.post_swarm_board(thread_id, post)?;

        let mut awakened: Vec<String> = Vec::new();
        if !mentions.is_empty() {
            if let Ok(Some(thread)) = self.store.get_thread(thread_id) {
                for mention in &mentions {
                    let needle = mention.to_lowercase();
                    if let Some(mut worker) = thread
                        .workers
                        .iter()
                        .find(|w| w.slug.to_lowercase() == needle || w.id.to_lowercase() == needle)
                        .cloned()
                    {
                        if matches!(worker.status, WorkerStatus::Wait | WorkerStatus::Gate) {
                            worker.status = WorkerStatus::Run;
                            let _ = self.store.upsert_worker(thread_id, worker.clone());
                            self.events.emit_json(
                                "swarm:worker_update",
                                json!({
                                    "threadId": thread_id,
                                    "worker": worker,
                                    "reason": "mention_wakeup",
                                }),
                            );
                        }
                        awakened.push(worker.slug);
                    }
                }
            }
        }

        self.events.emit_json(
            "swarm:board_post",
            json!({
                "threadId": thread_id,
                "post": saved,
                "mentions": mentions,
                "awakened": awakened,
            }),
        );
        self.notify_change();

        Ok((saved, mentions, awakened))
    }

    /// Update the thread's active `AutoSummary` card in-place in SQLite and emit
    /// `"swarm:summary_update"` so the center chat card reflects real live worker progress.
    pub async fn refresh_active_summary(&self, thread_id: &str, finalized: bool) {
        let Ok(Some(mut thread)) = self.store.get_thread(thread_id) else {
            return;
        };

        let target_id = {
            let guard = self.active_summary_ids.read().await;
            guard.get(thread_id).cloned()
        }
        .or_else(|| {
            thread.stream.iter().rev().find_map(|item| match item {
                StreamItem::AutoSummary { id, .. } => Some(id.clone()),
                _ => None,
            })
        });

        let Some(summary_id) = target_id else {
            return;
        };

        let workers = &thread.workers;
        let total = workers.len();
        let done_count = workers
            .iter()
            .filter(|w| w.status == WorkerStatus::Done)
            .count();
        let gate_count = workers
            .iter()
            .filter(|w| w.status == WorkerStatus::Gate)
            .count();

        let elapsed_secs = self
            .active_run_started_at
            .read()
            .await
            .get(thread_id)
            .map(|t| t.elapsed().as_secs().max(1))
            .unwrap_or(1);

        let headline = if finalized {
            if gate_count > 0 {
                format!("Swarm 需关注 · {total} 个成员")
            } else {
                format!("Swarm 已完成 · {total} 个成员")
            }
        } else if total <= 1
            && workers
                .first()
                .is_some_and(|w| w.slug == "coordinator" && w.status == WorkerStatus::Run)
        {
            "Swarm 协同中 · 协调规划中".to_string()
        } else {
            format!("Swarm 协同中 · {total} 个成员（{done_count}/{total} 已完成）")
        };

        let duration = if finalized {
            if gate_count > 0 {
                format!("需关注 · {elapsed_secs}s")
            } else {
                format!("已完成 {elapsed_secs}s")
            }
        } else {
            "运行中".to_string()
        };

        let now = chrono::Local::now().format("%H:%M").to_string();
        let mut steps: Vec<AutoStep> = Vec::new();
        for w in workers.iter().take(6) {
            let (tag, status_detail) = match w.status {
                WorkerStatus::Run => ("进行中", "正在推进".to_string()),
                WorkerStatus::Wait => ("等待中", "等待上游完成".to_string()),
                WorkerStatus::Done => {
                    let diff_note = if w.add > 0 || w.del > 0 {
                        format!("+{} / -{} · {}", w.add, w.del, w.elapsed)
                    } else if !w.elapsed.is_empty() && w.elapsed != "运行中" {
                        format!("已完成 · {}", w.elapsed)
                    } else {
                        "已完成".to_string()
                    };
                    ("已完成", diff_note)
                }
                WorkerStatus::Gate => ("需关注", "执行遇到问题，可点击查看详情".to_string()),
            };
            steps.push(AutoStep {
                id: format!("as-{summary_id}-{}", w.id),
                actors: vec![w.engine],
                tag: tag.to_string(),
                summary: format!("@{}（{}）· {status_detail}", w.slug, w.group),
                time: now.clone(),
            });
        }
        if steps.is_empty() {
            let goal_short = thread
                .swarm_goal
                .as_deref()
                .map(|g| truncate_label(g, 48))
                .unwrap_or_else(|| "协同任务".to_string());
            steps.push(AutoStep {
                id: format!("as-{summary_id}-init"),
                actors: vec![EngineId::Agy],
                tag: "规划".to_string(),
                summary: format!("正在拆解「{goal_short}」并安排分工"),
                time: now,
            });
        }

        let updated_summary = StreamItem::AutoSummary {
            id: summary_id.clone(),
            headline,
            duration,
            steps,
        };

        if let Some(slot) = thread.stream.iter_mut().find(|item| match item {
            StreamItem::AutoSummary { id, .. } => *id == summary_id,
            _ => false,
        }) {
            *slot = updated_summary.clone();
        } else {
            thread.stream.push(updated_summary.clone());
        }
        let _ = self.store.save_thread(&thread);

        self.events.emit_json(
            "swarm:summary_update",
            json!({
                "threadId": thread_id,
                "item": updated_summary,
            }),
        );
    }

    /// Spawn a real concurrent Swarm worker (used by BOTH MCP `dispatch_task` AND Tauri `dispatch_swarm_worker`).
    pub async fn spawn_worker(
        &self,
        req: DispatchSwarmWorkerRequest,
        specialist_handle: Option<String>,
    ) -> Result<WorkerNode> {
        self.spawn_worker_with_taint(req, specialist_handle, false)
            .await
    }

    pub async fn spawn_worker_with_taint(
        &self,
        req: DispatchSwarmWorkerRequest,
        specialist_handle: Option<String>,
        force_firewall_tainted: bool,
    ) -> Result<WorkerNode> {
        let clean_slug = sanitize_slug(&req.slug);
        if clean_slug.is_empty() {
            bail!("成员标识 (slug) 不能为空。");
        }
        let brief_trimmed = req.brief.trim();
        if brief_trimmed.is_empty() {
            bail!("请提供清晰的任务简报 (brief)，再派发并行成员。");
        }

        let stage = req.stage.unwrap_or(2).clamp(1, 3);
        let group = req
            .group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| match stage {
                1 => "方案拆解".to_string(),
                3 => "独立验收".to_string(),
                _ => "并行实现".to_string(),
            });

        // Pick requested ready engine, or fall back to an available ready ACP engine
        let probed = self.acp.probe_engines().await;
        let ready_engines: Vec<EngineId> = probed
            .iter()
            .filter(|e| e.enabled && e.supports_acp)
            .map(|e| e.id)
            .collect();

        let thread_opt = self.store.get_thread(&req.thread_id).ok().flatten();
        let engine = if let Some(requested) = req.engine {
            if ready_engines.is_empty() || ready_engines.contains(&requested) {
                requested
            } else {
                ready_engines[0]
            }
        } else if let Some(thread_eng) = thread_opt.as_ref().and_then(|t| t.acp_engine) {
            if ready_engines.contains(&thread_eng) {
                thread_eng
            } else {
                ready_engines.first().copied().unwrap_or(thread_eng)
            }
        } else {
            ready_engines.first().copied().unwrap_or(EngineId::Agy)
        };

        let worker_id = format!("w-{clean_slug}");
        let repo_path = self.resolve_thread_repo_path(&req.thread_id, None);
        let is_git_repo = repo_path
            .as_deref()
            .map(|p| Path::new(p).join(".git").exists())
            .unwrap_or(false);
        let want_worktree = req.isolated_worktree.unwrap_or(stage == 2);

        let mut branch = format!("swarm/{clean_slug}");
        let mut worktree_path = repo_path.clone();

        if is_git_repo && want_worktree {
            if let Some(ref base_repo) = repo_path {
                let short_id = &uuid::Uuid::new_v4().to_string()[..6];
                let wt_branch = format!("swarm/{clean_slug}-{short_id}");
                match crate::workspace::git::create_worktree(base_repo, &wt_branch, None) {
                    Ok(wt) => {
                        branch = wt.branch;
                        worktree_path = Some(wt.path);
                    }
                    Err(err) => {
                        tracing::warn!(
                            worker = %clean_slug,
                            "Could not create git worktree (running in main repo cwd): {err}"
                        );
                        worktree_path = Some(base_repo.clone());
                    }
                }
            }
        }

        // Normalize dependency slugs to existing worker IDs when present on the thread
        let existing_workers = thread_opt
            .as_ref()
            .map(|t| t.workers.clone())
            .unwrap_or_default();
        let deps: Vec<String> = req
            .deps
            .unwrap_or_default()
            .into_iter()
            .filter_map(|raw| {
                let needle = raw.trim().trim_start_matches('@');
                if needle.is_empty() {
                    return None;
                }
                existing_workers
                    .iter()
                    .find(|w| {
                        w.id.eq_ignore_ascii_case(needle) || w.slug.eq_ignore_ascii_case(needle)
                    })
                    .map(|w| w.id.clone())
                    .or_else(|| Some(needle.to_string()))
            })
            .collect();

        let worker = WorkerNode {
            id: worker_id,
            stage,
            group: group.clone(),
            slug: clean_slug.clone(),
            engine,
            branch,
            worktree_path,
            status: WorkerStatus::Run,
            elapsed: "运行中".to_string(),
            deps,
            add: 0,
            del: 0,
        };

        self.store.upsert_worker(&req.thread_id, worker.clone())?;
        if let Ok(Some(mut thread)) = self.store.get_thread(&req.thread_id) {
            if thread.project_state != "running" {
                thread.project_state = "running".to_string();
            }
            if thread.selected_worker_id.is_empty() {
                thread.selected_worker_id = worker.id.clone();
            }
            let _ = self.store.save_thread(&thread);
        }

        self.events.emit_json(
            "swarm:worker_update",
            json!({
                "threadId": req.thread_id,
                "worker": worker,
                "brief": brief_trimmed,
            }),
        );
        self.notify_change();

        let _ = self.post_board_internal(
            &req.thread_id,
            "coordinator".to_string(),
            engine,
            format!("@{clean_slug}（{group}）：{}", truncate_label(brief_trimmed, 200)),
        );
        self.refresh_active_summary(&req.thread_id, false).await;

        let workspace_note = worker
            .worktree_path
            .as_deref()
            .map(|p| format!("工作目录：{p}\n"))
            .unwrap_or_default();
        let worker_prompt = format!(
            "你是 Keel Swarm 的并行执行成员 @{slug}（分工：{group}）。\n\
             {workspace_note}\
             任务简报：\n{brief_trimmed}\n\n\
             协同规范：\n\
             - 严格在你负责的文件和职责范围内工作，不要越界改动其他成员负责的文件。\n\
             - 遇到关键进展、接口约定或阻塞时，可调用 `board_post`（from=\"{slug}\"）同步给团队。\n\
             - 完成后直接用 3–5 句简明中文汇报完成的改动、验证结果与风险。",
            slug = worker.slug,
            group = worker.group,
        );

        let worker_tainted = force_firewall_tainted
            || self.store.is_thread_firewall_tainted(&req.thread_id)?;
        let worker_thread_key = format!("{}::swarm::{}", req.thread_id, worker.slug);
        if worker_tainted {
            if let Ok(mut guard) = self.tainted_swarm_workers.write() {
                guard.insert(worker_thread_key.clone());
            }
        }

        let runtime_bg = self.clone();
        let tid_bg = req.thread_id.clone();
        let worker_bg = worker.clone();
        tokio::spawn(async move {
            runtime_bg
                .run_single_worker_turn(tid_bg, worker_bg, worker_prompt, specialist_handle)
                .await;
        });

        Ok(worker)
    }

    async fn run_single_worker_turn(
        &self,
        thread_id: String,
        mut worker: WorkerNode,
        prompt: String,
        specialist_handle: Option<String>,
    ) {
        let started = Instant::now();
        let worker_thread_key = format!("{thread_id}::swarm::{}", worker.slug);
        // Note: `tainted_swarm_workers` entries remain sticky for the lifetime of the worker's
        // ACP session so subsequent `steer_worker_background` turns inherit taint without race.
        let res = self
            .acp
            .send_prompt(AcpPromptRequest {
                thread_id: worker_thread_key,
                engine: worker.engine,
                text: prompt,
                mention: None,
                cwd: worker.worktree_path.clone(),
                agent_handle: specialist_handle,
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
            })
            .await;

        worker.elapsed = format!("{}s", started.elapsed().as_secs().max(1));
        if let Some(ref wt_path) = worker.worktree_path {
            if Path::new(wt_path).is_dir() {
                if let Ok(diff) = crate::workspace::diff::run_git_diff(Path::new(wt_path)) {
                    worker.add = diff.total_add;
                    worker.del = diff.total_del;
                }
            }
        }

        let summary_text = match res {
            Ok(resp) => {
                worker.status = WorkerStatus::Done;
                extract_assistant_text(&resp.assistant_item)
            }
            Err(err) => {
                worker.status = WorkerStatus::Gate;
                format!("执行遇到问题：{err}")
            }
        };

        let _ = self.store.upsert_worker(&thread_id, worker.clone());
        self.events.emit_json(
            "swarm:worker_update",
            json!({
                "threadId": thread_id,
                "worker": worker,
            }),
        );
        let _ = self.post_board_internal(
            &thread_id,
            worker.slug.clone(),
            worker.engine,
            truncate_label(&summary_text, 280),
        );
        self.refresh_active_summary(&thread_id, false).await;
        self.notify_change();
    }

    /// Deliver an asynchronous follow-up steering prompt to an existing worker's ACP session.
    pub fn steer_worker_background(
        &self,
        thread_id: &str,
        mut worker: WorkerNode,
        prompt_text: String,
        reason: &str,
    ) {
        if worker.status != WorkerStatus::Run {
            worker.status = WorkerStatus::Run;
            let _ = self.store.upsert_worker(thread_id, worker.clone());
            self.events.emit_json(
                "swarm:worker_update",
                json!({
                    "threadId": thread_id,
                    "worker": worker,
                    "reason": reason,
                }),
            );
            self.notify_change();
        }

        let worker_thread_key = format!("{thread_id}::swarm::{}", worker.slug);
        let worker_tainted = self.is_ephemeral_worker_tainted(&worker_thread_key)
            || self
                .store
                .is_thread_firewall_tainted(thread_id)
                .unwrap_or(true);
        if worker_tainted {
            if let Ok(mut guard) = self.tainted_swarm_workers.write() {
                guard.insert(worker_thread_key);
            }
        }

        let runtime_bg = self.clone();
        let tid = thread_id.to_string();
        tokio::spawn(async move {
            runtime_bg
                .run_single_worker_turn(tid, worker, prompt_text, None)
                .await;
        });
    }
}

struct LaunchGuard {
    set: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.try_lock() {
            guard.remove(&self.key);
            return;
        }
        let set = self.set.clone();
        let key = self.key.clone();
        tokio::spawn(async move {
            set.lock().await.remove(&key);
        });
    }
}

/// Embedded local Orchestrator MCP Server injected into heterogeneous ACP agents.
/// Tools: dispatch_task, agent_search, board_post, board_read, swarm_status, swarm_wait,
///        artifact_publish, request_human_decision, task_done, memory_query, memory_remember,
///        runtime_diagnostics.
pub struct McpHub {
    swarm: SwarmRuntime,
    diagnostics: Option<DiagnosticsContext>,
    runtime: Arc<RwLock<HubRuntime>>,
    starting_swarms: Arc<Mutex<HashSet<String>>>,
    recent_swarm_starts: Arc<Mutex<HashMap<String, (String, Instant, SwarmRunResponse)>>>,
}

impl McpHub {
    pub fn new(
        store: Arc<dyn StoreApi>,
        acp: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            swarm: SwarmRuntime::new(store, acp, events),
            diagnostics: None,
            runtime: Arc::new(RwLock::new(HubRuntime::default())),
            starting_swarms: Arc::new(Mutex::new(HashSet::new())),
            recent_swarm_starts: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_diagnostics(mut self, diagnostics: DiagnosticsContext) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }

    pub fn with_mesh_runtime(mut self, mesh_runtime: Arc<crate::remote::MeshRuntime>) -> Self {
        self.swarm.mesh_runtime = Some(mesh_runtime);
        self
    }

    pub fn with_queue(mut self, queue: Arc<crate::acp::ThreadQueueCoordinator>) -> Self {
        self.swarm.queue = Some(queue);
        self
    }

    pub async fn start(self: &Arc<Self>) -> Result<McpHubInfo> {
        {
            let rt = self.runtime.read().await;
            if rt.running && rt.port > 0 {
                drop(rt);
                return Ok(self.info().await);
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let url = format!("http://127.0.0.1:{port}/mcp");
        let bridge_binary = find_bridge_binary();

        let router = server::build_router(McpServerState {
            swarm: self.swarm.clone(),
            diagnostics: self.diagnostics.clone(),
            port,
        });

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            if let Err(err) = server.await {
                tracing::warn!("Keel Orchestrator MCP Hub server exited with error: {err}");
            }
        });

        {
            let mut rt = self.runtime.write().await;
            rt.running = true;
            rt.port = port;
            rt.url = url;
            rt.bridge_binary = bridge_binary;
            rt.shutdown_tx = Some(shutdown_tx);
        }

        Ok(self.info().await)
    }

    /// Build the `/mcp` + `/health` Axum router for hosting directly inside `keeld`'s unified
    /// daemon server (constant port/socket for the entire lifetime of `keeld`, zero port drift).
    pub async fn attach_external_endpoint(
        self: &Arc<Self>,
        port: u16,
        url: String,
    ) -> (axum::Router, McpHubInfo) {
        let bridge_binary = find_bridge_binary();
        let router = server::build_router(McpServerState {
            swarm: self.swarm.clone(),
            diagnostics: self.diagnostics.clone(),
            port,
        });
        {
            let mut rt = self.runtime.write().await;
            rt.running = true;
            rt.port = port;
            rt.url = url;
            rt.bridge_binary = bridge_binary;
            rt.shutdown_tx = None;
        }
        (router, self.info().await)
    }

    pub async fn stop(&self) {
        let tx = {
            let mut rt = self.runtime.write().await;
            rt.running = false;
            rt.shutdown_tx.take()
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
    }

    pub async fn info(&self) -> McpHubInfo {
        let rt = self.runtime.read().await;
        let connected_sessions = self.swarm.acp.connected_session_count().await;
        McpHubInfo {
            running: rt.running,
            url: rt.url.clone(),
            port: rt.port,
            bridge_binary: rt.bridge_binary.clone(),
            tools: TOOL_NAMES.iter().map(|s| s.to_string()).collect(),
            connected_sessions,
        }
    }

    /// Spawn a new concurrent Swarm worker on demand (exposed via Tauri `dispatch_swarm_worker`).
    pub async fn dispatch_swarm_worker(
        &self,
        req: DispatchSwarmWorkerRequest,
    ) -> Result<WorkerNode> {
        self.swarm.spawn_worker(req, None).await
    }

    pub async fn delegate_child_task(&self, req: DelegateTaskRequest) -> Result<ProjectRun> {
        Ok(self.swarm.delegate_child_task(req).await?.child_thread)
    }

    pub async fn send_child_thread_message(
        &self,
        req: SendChildMessageRequest,
    ) -> Result<ProjectRun> {
        self.swarm.send_child_thread_message(req).await
    }

    pub async fn reply_delegated_question(
        &self,
        req: ReplyDelegatedQuestionRequest,
    ) -> Result<ProjectRun> {
        self.swarm.reply_delegated_question(req).await
    }

    pub async fn cancel_delegated_child(&self, child_thread_id: &str) -> Result<ProjectRun> {
        self.swarm.cancel_delegated_child(child_thread_id).await
    }

    pub async fn handoff_thread(&self, req: HandoffThreadRequest) -> Result<ProjectRun> {
        self.swarm.handoff_thread(req).await
    }

    pub fn list_child_threads(&self, parent_thread_id: &str) -> Result<Vec<ProjectRun>> {
        self.swarm.list_child_threads(parent_thread_id)
    }

    /// Launch a real concurrent Swarm run:
    /// - Default (`/swarm <goal>`, `worker_specs` empty/None): launches a real Coordinator agent
    ///   that decomposes the goal, spawns parallel workers via `dispatch_task`, waits via
    ///   `swarm_wait`, updates `AutoSummary` in-place, and posts its final Chinese summary!
    /// - Explicit `worker_specs`: executes the requested multi-worker DAG concurrently with
    ///   live in-place `AutoSummary` updates.
    pub async fn start_swarm(&self, req: SwarmStartRequest) -> Result<SwarmRunResponse> {
        let goal_trimmed = req.goal.trim();
        if goal_trimmed.is_empty() {
            bail!("请先明确本次 Swarm 要完成的具体目标，再启动协同。");
        }

        // Per-thread idempotency check: prevent duplicate cards/posts on accidental double trigger
        {
            let recent = self.recent_swarm_starts.lock().await;
            if let Some((prev_goal, ts, cached_resp)) = recent.get(&req.thread_id) {
                if prev_goal == goal_trimmed && ts.elapsed() < Duration::from_secs(3) {
                    return Ok(cached_resp.clone());
                }
            }
        }
        {
            let mut inflight = self.starting_swarms.lock().await;
            if !inflight.insert(req.thread_id.clone()) {
                bail!("该会话的 Swarm 正在启动中，请稍候。");
            }
        }
        let _launch_guard = LaunchGuard {
            set: self.starting_swarms.clone(),
            key: req.thread_id.clone(),
        };

        let run_id = format!("swarm-{}", uuid::Uuid::new_v4());
        let now = chrono::Local::now().format("%H:%M").to_string();

        // 1. Discover actually installed & ACP-ready engines (never schedule missing engines)
        let probed = self.swarm.acp.probe_engines().await;
        let ready_engines: Vec<EngineId> = probed
            .iter()
            .filter(|e| e.enabled && e.supports_acp)
            .map(|e| e.id)
            .collect();

        if ready_engines.is_empty() {
            bail!(
                "启动 Swarm 需要至少 1 个就绪的本地 ACP 智能体。请先前往「设置 → 智能体接入」完成配置与握手测试。"
            );
        }

        let lead = if ready_engines.contains(&req.lead_engine) {
            req.lead_engine
        } else {
            ready_engines[0]
        };

        // 2. Resolve real workspace directory & clear any stale workers from a completed prior run
        let repo_path = self
            .swarm
            .resolve_thread_repo_path(&req.thread_id, req.repo_id.as_deref());
        let is_git_repo = repo_path
            .as_deref()
            .map(|p| Path::new(p).join(".git").exists())
            .unwrap_or(false);

        if let Ok(Some(mut thread)) = self.swarm.store.get_thread(&req.thread_id) {
            let has_active_workers = thread
                .workers
                .iter()
                .any(|w| w.status == WorkerStatus::Run);
            if !has_active_workers && !thread.workers.is_empty() {
                thread.workers.clear();
                let _ = self.swarm.store.save_thread(&thread);
            }
        }

        let has_explicit_specs = req
            .worker_specs
            .as_ref()
            .is_some_and(|specs| !specs.is_empty());

        let resp = if !has_explicit_specs {
            self.start_coordinator_swarm(
                &req,
                run_id,
                now,
                lead,
                &ready_engines,
                repo_path,
                is_git_repo,
            )
            .await?
        } else {
            self.start_explicit_dag_swarm(&req, run_id, now, lead, repo_path, is_git_repo)
                .await?
        };

        self.recent_swarm_starts.lock().await.insert(
            req.thread_id.clone(),
            (goal_trimmed.to_string(), Instant::now(), resp.clone()),
        );

        Ok(resp)
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_coordinator_swarm(
        &self,
        req: &SwarmStartRequest,
        run_id: String,
        now: String,
        lead: EngineId,
        ready_engines: &[EngineId],
        repo_path: Option<String>,
        is_git_repo: bool,
    ) -> Result<SwarmRunResponse> {
        let goal_trimmed = req.goal.trim();
        let coordinator = WorkerNode {
            id: "w-coordinator".to_string(),
            stage: 1,
            group: "协调规划".to_string(),
            slug: "coordinator".to_string(),
            engine: lead,
            branch: "main".to_string(),
            worktree_path: repo_path.clone(),
            status: WorkerStatus::Run,
            elapsed: "运行中".to_string(),
            deps: vec![],
            add: 0,
            del: 0,
        };

        self.swarm
            .store
            .upsert_worker(&req.thread_id, coordinator.clone())?;
        self.swarm.events.emit_json(
            "swarm:worker_update",
            json!({
                "threadId": req.thread_id,
                "worker": coordinator,
            }),
        );
        self.swarm.notify_change();

        let (kickoff_post, _, _) = self.swarm.post_board_internal(
            &req.thread_id,
            "coordinator".to_string(),
            lead,
            format!(
                "已启动多智能体协同「{}」，正在分析目标并拆解并行分工。",
                truncate_label(goal_trimmed, 120)
            ),
        )?;

        let summary_id = format!("auto-{}", uuid::Uuid::new_v4());
        let auto_summary = StreamItem::AutoSummary {
            id: summary_id.clone(),
            headline: "Swarm 协同中 · 协调规划中".to_string(),
            duration: "运行中".to_string(),
            steps: vec![AutoStep {
                id: format!("as-{summary_id}-w-coordinator"),
                actors: vec![lead],
                tag: "规划".to_string(),
                summary: format!(
                    "@coordinator（协调规划）· 正在拆解「{}」并安排成员分工",
                    truncate_label(goal_trimmed, 48)
                ),
                time: now,
            }],
        };

        self.swarm
            .active_summary_ids
            .write()
            .await
            .insert(req.thread_id.clone(), summary_id);
        self.swarm
            .active_run_started_at
            .write()
            .await
            .insert(req.thread_id.clone(), Instant::now());

        let _ = self
            .swarm
            .store
            .append_stream_item(&req.thread_id, auto_summary.clone());

        if let Ok(Some(mut thread)) = self.swarm.store.get_thread(&req.thread_id) {
            thread.swarm_goal = Some(req.goal.clone());
            thread.project_state = "running".to_string();
            thread.selected_worker_id = coordinator.id.clone();
            let _ = self.swarm.store.save_thread(&thread);
        }

        let ready_list = ready_engines
            .iter()
            .map(|e| format!("{} ({})", e.display_name(), e.as_str()))
            .collect::<Vec<_>>()
            .join("、");
        let workspace_desc = repo_path
            .as_deref()
            .unwrap_or("当前默认目录");
        let git_hint = if is_git_repo {
            "当前为 Git 仓库：给同时改代码的实现成员可传 isolated_worktree=true，只读调研/验收成员传 isolated_worktree=false。"
        } else {
            "当前目录非 Git 仓库：所有成员在主目录协作，请严格拆分不重叠的文件所有权。"
        };

        let coordinator_prompt = format!(
            "你是 Keel Swarm 的总协调者 (@coordinator)。\n\
             协同目标：{goal_trimmed}\n\
             工作区目录：{workspace_desc}\n\
             本机就绪智能体：{ready_list}\n\
             {git_hint}\n\n\
             请按以下流程真正组织多智能体协同完成目标：\n\
             1. 快速了解任务与工作区，将目标拆解为 2–3 个职责清晰、文件边界不重叠的并行或分阶段成员（例如后端/前端实现、独立验收等）。\n\
             2. 立即调用 `dispatch_task` 工具真正启动并行成员（必填 `slug`、`brief`，建议同时填 `group`、`stage` 1/2/3、`engine`、`isolated_worktree`）。`brief` 需写清负责范围、文件边界与完成标准。\n\
             3. 派发完成后，调用 `swarm_wait`（可结合 `swarm_status` / `board_read`）等待并收集各成员的真实产出，必要时用 `board_post` 协调交接或补派验收成员。\n\
             4. 所有关键工作收尾后，直接输出清晰、精炼的中文最终总结（说明拆解方式、各成员完成情况、核心改动与验证结论）。"
        );

        let swarm_bg = self.swarm.clone();
        let tid_bg = req.thread_id.clone();
        let coord_bg = coordinator.clone();
        tokio::spawn(async move {
            run_coordinator_background(swarm_bg, tid_bg, coord_bg, coordinator_prompt).await;
        });

        Ok(SwarmRunResponse {
            run_id,
            thread_id: req.thread_id.clone(),
            goal: req.goal.clone(),
            workers: vec![coordinator],
            board: vec![kickoff_post],
            auto_summary,
        })
    }

    async fn start_explicit_dag_swarm(
        &self,
        req: &SwarmStartRequest,
        run_id: String,
        now: String,
        lead: EngineId,
        repo_path: Option<String>,
        is_git_repo: bool,
    ) -> Result<SwarmRunResponse> {
        let goal_trimmed = req.goal.trim();
        let (mut workers, worker_prompts) = build_swarm_plan(req, lead);

        if is_git_repo {
            if let Some(ref base_repo) = repo_path {
                for worker in &mut workers {
                    if worker.stage == 2 {
                        let branch = format!("swarm/{}-{}", worker.slug, &run_id[6..12]);
                        match crate::workspace::git::create_worktree(base_repo, &branch, None) {
                            Ok(wt) => {
                                worker.branch = wt.branch;
                                worker.worktree_path = Some(wt.path);
                            }
                            Err(err) => {
                                tracing::warn!(
                                    worker = %worker.slug,
                                    "Could not create git worktree (running in main repo cwd): {err}"
                                );
                                worker.worktree_path = Some(base_repo.clone());
                            }
                        }
                    } else {
                        worker.worktree_path = Some(base_repo.clone());
                    }
                }
            }
        } else if let Some(ref base_repo) = repo_path {
            for worker in &mut workers {
                worker.worktree_path = Some(base_repo.clone());
            }
        }

        for worker in &workers {
            let _ = self.swarm.store.upsert_worker(&req.thread_id, worker.clone());
            self.swarm.events.emit_json(
                "swarm:worker_update",
                json!({
                    "threadId": req.thread_id,
                    "worker": worker,
                }),
            );
        }
        self.swarm.notify_change();

        let active_mentions: Vec<String> = workers
            .iter()
            .filter(|w| w.deps.is_empty())
            .map(|w| format!("@{}", w.slug))
            .collect();
        let review_mentions: Vec<String> = workers
            .iter()
            .filter(|w| !w.deps.is_empty())
            .map(|w| format!("@{}", w.slug))
            .collect();

        let kickoff_text = format!(
            "已启动协同任务「{}」：{} 开始并行执行{}。",
            goal_trimmed,
            if active_mentions.is_empty() {
                "@all".to_string()
            } else {
                active_mentions.join(" ")
            },
            if review_mentions.is_empty() {
                String::new()
            } else {
                format!("，完成后由 {} 验收汇总", review_mentions.join(" "))
            }
        );

        let (lead_post, _, _) = self.swarm.post_board_internal(
            &req.thread_id,
            "coordinator".to_string(),
            lead,
            kickoff_text,
        )?;

        let summary_id = format!("auto-{}", uuid::Uuid::new_v4());
        let steps: Vec<AutoStep> = workers
            .iter()
            .take(6)
            .map(|w| AutoStep {
                id: format!("as-{summary_id}-{}", w.id),
                actors: vec![w.engine],
                tag: if w.status == WorkerStatus::Run {
                    "进行中".to_string()
                } else {
                    "等待中".to_string()
                },
                summary: format!(
                    "@{}（{}）· {}",
                    w.slug,
                    w.group,
                    if w.status == WorkerStatus::Run {
                        "正在推进"
                    } else {
                        "等待上游完成"
                    }
                ),
                time: now.clone(),
            })
            .collect();

        let auto_summary = StreamItem::AutoSummary {
            id: summary_id.clone(),
            headline: format!("Swarm 协同中 · {} 个成员（0/{} 已完成）", workers.len(), workers.len()),
            duration: "运行中".to_string(),
            steps,
        };

        self.swarm
            .active_summary_ids
            .write()
            .await
            .insert(req.thread_id.clone(), summary_id);
        self.swarm
            .active_run_started_at
            .write()
            .await
            .insert(req.thread_id.clone(), Instant::now());

        let _ = self
            .swarm
            .store
            .append_stream_item(&req.thread_id, auto_summary.clone());

        if let Ok(Some(mut thread)) = self.swarm.store.get_thread(&req.thread_id) {
            thread.swarm_goal = Some(req.goal.clone());
            thread.project_state = "running".to_string();
            if let Some(first_running) = workers
                .iter()
                .find(|w| w.status == WorkerStatus::Run)
                .or_else(|| workers.first())
            {
                thread.selected_worker_id = first_running.id.clone();
            }
            let _ = self.swarm.store.save_thread(&thread);
        }

        let swarm_bg = self.swarm.clone();
        let thread_id_bg = req.thread_id.clone();
        let goal_bg = req.goal.clone();
        let workers_bg = workers.clone();

        tokio::spawn(async move {
            run_swarm_dag_background(swarm_bg, thread_id_bg, goal_bg, workers_bg, worker_prompts)
                .await;
        });

        Ok(SwarmRunResponse {
            run_id,
            thread_id: req.thread_id.clone(),
            goal: req.goal.clone(),
            workers,
            board: vec![lead_post],
            auto_summary,
        })
    }

    /// Post a message to the shared Swarm board. When posted by `"You"` with `@worker` or `@all`,
    /// automatically delivers `[协同留言板指示]` to each matched worker's ACP session in the background
    /// without duplicating the board post.
    pub async fn post_board(
        &self,
        thread_id: &str,
        from: String,
        engine: EngineId,
        text: String,
    ) -> Result<SwarmBoardPost> {
        let is_human = from.trim().eq_ignore_ascii_case("you");
        let (saved, mentions, _) =
            self.swarm
                .post_board_internal(thread_id, from, engine, text.clone())?;

        if is_human && !mentions.is_empty() {
            if let Ok(Some(thread)) = self.swarm.store.get_thread(thread_id) {
                let target_all = mentions.iter().any(|m| m.eq_ignore_ascii_case("all"));
                let mut seen_ids: HashSet<String> = HashSet::new();
                let targets: Vec<WorkerNode> = if target_all {
                    thread.workers
                } else {
                    thread
                        .workers
                        .into_iter()
                        .filter(|w| {
                            mentions.iter().any(|m| {
                                w.slug.eq_ignore_ascii_case(m) || w.id.eq_ignore_ascii_case(m)
                            })
                        })
                        .filter(|w| seen_ids.insert(w.id.clone()))
                        .collect()
                };

                for worker in targets {
                    self.swarm.steer_worker_background(
                        thread_id,
                        worker,
                        format!("[协同留言板指示]\n{text}"),
                        "board_mention_steer",
                    );
                }
            }
        }

        Ok(saved)
    }

    pub async fn steer_worker(
        &self,
        thread_id: &str,
        worker_slug: &str,
        instruction: &str,
    ) -> Result<SwarmBoardPost> {
        let clean_slug = worker_slug.trim().trim_start_matches('@');
        let (post, _, _) = self.swarm.post_board_internal(
            thread_id,
            "You".to_string(),
            EngineId::Agy,
            format!("@{clean_slug} {instruction}"),
        )?;

        let target_worker = if let Ok(Some(thread)) = self.swarm.store.get_thread(thread_id) {
            let needle = clean_slug.to_lowercase();
            thread
                .workers
                .into_iter()
                .find(|w| w.slug.to_lowercase() == needle || w.id.to_lowercase() == needle)
        } else {
            None
        };

        if let Some(worker) = target_worker {
            self.swarm.steer_worker_background(
                thread_id,
                worker,
                format!("[人工干预指令]\n{instruction}"),
                "human_steer",
            );
        }

        Ok(post)
    }
}

async fn run_coordinator_background(
    swarm: SwarmRuntime,
    thread_id: String,
    mut coordinator: WorkerNode,
    prompt: String,
) {
    let overall_start = Instant::now();
    let coord_thread_key = format!("{thread_id}::swarm::coordinator");
    let res = swarm
        .acp
        .send_prompt(AcpPromptRequest {
            thread_id: coord_thread_key,
            engine: coordinator.engine,
            text: prompt,
            mention: None,
            cwd: coordinator.worktree_path.clone(),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await;

    let total_secs = overall_start.elapsed().as_secs().max(1);
    coordinator.elapsed = format!("{total_secs}s");

    let (coord_ok, final_reply, final_metrics) = match res {
        Ok(resp) => {
            coordinator.status = WorkerStatus::Done;
            let text = extract_assistant_text(&resp.assistant_item);
            let metrics = extract_assistant_metrics(&resp.assistant_item);
            (true, text, metrics)
        }
        Err(err) => {
            coordinator.status = WorkerStatus::Gate;
            (false, format!("协调执行遇到问题：{err}"), None)
        }
    };

    let _ = swarm.store.upsert_worker(&thread_id, coordinator.clone());
    swarm.events.emit_json(
        "swarm:worker_update",
        json!({
            "threadId": thread_id,
            "worker": coordinator,
        }),
    );

    if !final_reply.trim().is_empty() {
        let _ = swarm.post_board_internal(
            &thread_id,
            "coordinator".to_string(),
            coordinator.engine,
            truncate_label(&final_reply, 280),
        );
    }

    // Finalize the AutoSummary card in-place
    swarm.refresh_active_summary(&thread_id, true).await;

    // Append Coordinator's final Chinese summary into the center chat stream & emit `swarm:stream_item`
    if !final_reply.trim().is_empty() {
        let assistant_item = StreamItem::Assistant {
            id: format!("a-swarm-{}", uuid::Uuid::new_v4()),
            engine: coordinator.engine,
            author: Some("Swarm 协调者".to_string()),
            badge: Some("协同总结".to_string()),
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: final_reply,
            thought: None,
            thought_sec: None,
            tool_calls: None,
            artifact_id: None,
            artifact_ids: None,
            memory_refs: None,
            memory_write: None,
            metrics: final_metrics,
        };
        let _ = swarm
            .store
            .append_stream_item(&thread_id, assistant_item.clone());
        swarm.events.emit_json(
            "swarm:stream_item",
            json!({
                "threadId": thread_id,
                "item": assistant_item,
            }),
        );
    }

    let any_gate = swarm
        .store
        .get_thread(&thread_id)
        .ok()
        .flatten()
        .map(|t| t.workers.iter().any(|w| w.status == WorkerStatus::Gate))
        .unwrap_or(false);
    let all_ok = coord_ok && !any_gate;

    if let Ok(Some(mut thread)) = swarm.store.get_thread(&thread_id) {
        thread.project_state = if all_ok {
            "ready".to_string()
        } else {
            "decision".to_string()
        };
        thread.ambient = if all_ok {
            "emerald".to_string()
        } else {
            "amber".to_string()
        };
        thread.tests_label = if all_ok {
            format!("完成 ({total_secs}s)")
        } else {
            "需关注".to_string()
        };
        let _ = swarm.store.save_thread(&thread);
    }

    swarm.notify_change();
}

async fn run_swarm_dag_background(
    swarm: SwarmRuntime,
    thread_id: String,
    goal: String,
    workers: Vec<WorkerNode>,
    prompts: HashMap<String, String>,
) {
    let overall_start = Instant::now();
    let (wave1, wave2): (Vec<WorkerNode>, Vec<WorkerNode>) =
        workers.into_iter().partition(|w| w.deps.is_empty());

    let mut wave1_summaries: Vec<String> = Vec::new();
    let mut all_ok = true;

    // Execute Wave 1 workers concurrently via JoinSet
    let mut join_set: JoinSet<(WorkerNode, Result<String, String>)> = JoinSet::new();
    for worker in wave1 {
        let acp_w = swarm.acp.clone();
        let tid = thread_id.clone();
        let prompt = prompts
            .get(&worker.id)
            .cloned()
            .unwrap_or_else(|| format!("任务目标：{goal}\n你的分工：{}（{}）", worker.slug, worker.group));
        join_set.spawn(async move {
            let started = Instant::now();
            let mut updated = worker.clone();
            let worker_thread_key = format!("{tid}::swarm::{}", worker.slug);
            let res = acp_w
                .send_prompt(AcpPromptRequest {
                    thread_id: worker_thread_key,
                    engine: worker.engine,
                    text: prompt,
                    mention: None,
                    cwd: worker.worktree_path.clone(),
                    agent_handle: None,
                    custom_agent_id: None,
                    attachments: Vec::new(),
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: true,
                })
                .await;
            updated.elapsed = format!("{}s", started.elapsed().as_secs().max(1));
            if let Some(ref wt_path) = updated.worktree_path {
                if Path::new(wt_path).is_dir() {
                    if let Ok(diff) = crate::workspace::diff::run_git_diff(Path::new(wt_path)) {
                        updated.add = diff.total_add;
                        updated.del = diff.total_del;
                    }
                }
            }
            match res {
                Ok(r) => {
                    updated.status = WorkerStatus::Done;
                    (updated, Ok(extract_assistant_text(&r.assistant_item)))
                }
                Err(err) => {
                    updated.status = WorkerStatus::Gate;
                    (updated, Err(err.to_string()))
                }
            }
        });
    }

    while let Some(joined) = join_set.join_next().await {
        if let Ok((worker, outcome)) = joined {
            let text = match outcome {
                Ok(s) => {
                    wave1_summaries.push(format!("[{}] {}", worker.slug, truncate_label(&s, 220)));
                    truncate_label(&s, 280)
                }
                Err(err) => {
                    all_ok = false;
                    format!("执行遇到问题：{err}")
                }
            };
            let _ = swarm.store.upsert_worker(&thread_id, worker.clone());
            swarm.events.emit_json(
                "swarm:worker_update",
                json!({
                    "threadId": thread_id,
                    "worker": worker,
                }),
            );
            let _ = swarm.post_board_internal(&thread_id, worker.slug.clone(), worker.engine, text);
            swarm.refresh_active_summary(&thread_id, false).await;
        }
    }

    // Execute dependent Wave 2 workers (e.g., cross-review) with upstream summaries
    if !wave2.is_empty() {
        let context_block = if wave1_summaries.is_empty() {
            String::new()
        } else {
            format!("\n\n上游节点汇报：\n{}", wave1_summaries.join("\n"))
        };

        let mut join_set2: JoinSet<(WorkerNode, Result<String, String>)> = JoinSet::new();
        for mut worker in wave2 {
            worker.status = WorkerStatus::Run;
            let _ = swarm.store.upsert_worker(&thread_id, worker.clone());
            swarm.events.emit_json(
                "swarm:worker_update",
                json!({
                    "threadId": thread_id,
                    "worker": worker,
                }),
            );
            swarm.notify_change();

            let acp_w = swarm.acp.clone();
            let tid = thread_id.clone();
            let base_prompt = prompts.get(&worker.id).cloned().unwrap_or_else(|| {
                format!("任务目标：{goal}\n请对上游并行节点的工作成果进行交叉审查与汇总。")
            });
            let full_prompt = format!("{base_prompt}{context_block}");
            join_set2.spawn(async move {
                let started = Instant::now();
                let mut updated = worker.clone();
                let worker_thread_key = format!("{tid}::swarm::{}", worker.slug);
                let res = acp_w
                    .send_prompt(AcpPromptRequest {
                        thread_id: worker_thread_key,
                        engine: worker.engine,
                        text: full_prompt,
                        mention: None,
                        cwd: worker.worktree_path.clone(),
                        agent_handle: None,
                        custom_agent_id: None,
                        attachments: Vec::new(),
                        model_override: None,
                        effort_override: None,
                        skip_orchestration_hint: true,
                    })
                    .await;
                updated.elapsed = format!("{}s", started.elapsed().as_secs().max(1));
                match res {
                    Ok(r) => {
                        updated.status = WorkerStatus::Done;
                        (updated, Ok(extract_assistant_text(&r.assistant_item)))
                    }
                    Err(err) => {
                        updated.status = WorkerStatus::Gate;
                        (updated, Err(err.to_string()))
                    }
                }
            });
        }

        while let Some(joined) = join_set2.join_next().await {
            if let Ok((worker, outcome)) = joined {
                let text = match outcome {
                    Ok(s) => truncate_label(&s, 280),
                    Err(err) => {
                        all_ok = false;
                        format!("验收节点失败：{err}")
                    }
                };
                let _ = swarm.store.upsert_worker(&thread_id, worker.clone());
                swarm.events.emit_json(
                    "swarm:worker_update",
                    json!({
                        "threadId": thread_id,
                        "worker": worker,
                    }),
                );
                let _ =
                    swarm.post_board_internal(&thread_id, worker.slug.clone(), worker.engine, text);
                swarm.refresh_active_summary(&thread_id, false).await;
            }
        }
    }

    // Finalize AutoSummary in-place and update thread status
    swarm.refresh_active_summary(&thread_id, true).await;

    let total_secs = overall_start.elapsed().as_secs().max(1);
    if let Ok(Some(mut thread)) = swarm.store.get_thread(&thread_id) {
        thread.project_state = if all_ok {
            "ready".to_string()
        } else {
            "decision".to_string()
        };
        thread.ambient = if all_ok {
            "emerald".to_string()
        } else {
            "amber".to_string()
        };
        thread.tests_label = if all_ok {
            format!("完成 ({total_secs}s)")
        } else {
            "需关注".to_string()
        };
        let _ = swarm.store.save_thread(&thread);
    }
    swarm.notify_change();
}

pub(crate) fn extract_assistant_text(item: &StreamItem) -> String {
    match item {
        StreamItem::Assistant { text, .. } => text.clone(),
        _ => "已完成本阶段任务。".to_string(),
    }
}

fn extract_assistant_metrics(item: &StreamItem) -> Option<TurnMetrics> {
    match item {
        StreamItem::Assistant { metrics, .. } => metrics.clone(),
        _ => None,
    }
}

pub(crate) fn sanitize_slug(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('@').to_lowercase();
    let mut out = String::with_capacity(trimmed.len());
    let mut last_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
            last_dash = false;
        } else if (ch == '-' || ch.is_whitespace() || ch == '/' || ch == '.')
            && !out.is_empty()
            && !last_dash
        {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub(crate) fn truncate_label(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(max_chars).collect();
        format!("{head}…")
    }
}

fn build_swarm_plan(
    req: &SwarmStartRequest,
    lead: EngineId,
) -> (Vec<WorkerNode>, HashMap<String, String>) {
    let mut prompts = HashMap::new();

    if let Some(specs) = &req.worker_specs {
        if !specs.is_empty() {
            let mut slug_to_id: HashMap<String, String> = HashMap::new();
            for (idx, spec) in specs.iter().enumerate() {
                slug_to_id.insert(spec.slug.clone(), format!("w-{}", idx + 1));
            }

            let nodes = specs
                .iter()
                .enumerate()
                .map(|(idx, spec)| {
                    let id = format!("w-{}", idx + 1);
                    prompts.insert(id.clone(), spec.prompt.clone());
                    let resolved_deps: Vec<String> = spec
                        .deps
                        .iter()
                        .map(|d| slug_to_id.get(d).cloned().unwrap_or_else(|| d.clone()))
                        .collect();
                    let status = if resolved_deps.is_empty() {
                        WorkerStatus::Run
                    } else {
                        WorkerStatus::Wait
                    };
                    WorkerNode {
                        id,
                        stage: spec.stage.clamp(1, 3),
                        group: spec.group.clone(),
                        slug: spec.slug.clone(),
                        engine: spec.engine,
                        branch: format!("swarm/{}", spec.slug),
                        worktree_path: None,
                        status,
                        elapsed: if resolved_deps.is_empty() {
                            "运行中".to_string()
                        } else {
                            "等待中".to_string()
                        },
                        deps: resolved_deps,
                        add: 0,
                        del: 0,
                    }
                })
                .collect();
            return (nodes, prompts);
        }
    }

    let goal = req.goal.trim();
    prompts.insert(
        "w-coordinator".to_string(),
        format!("协同目标：{goal}"),
    );
    (
        vec![WorkerNode {
            id: "w-coordinator".to_string(),
            stage: 1,
            group: "协调规划".to_string(),
            slug: "coordinator".to_string(),
            engine: lead,
            branch: "main".to_string(),
            worktree_path: None,
            status: WorkerStatus::Run,
            elapsed: "运行中".to_string(),
            deps: vec![],
            add: 0,
            del: 0,
        }],
        prompts,
    )
}

pub fn find_bridge_binary() -> Option<String> {
    let exe_name = if cfg!(windows) {
        "keel-mcp-bridge.exe"
    } else {
        "keel-mcp-bridge"
    };
    find_binary_by_name(exe_name)
}

fn find_binary_by_name(exe_name: &str) -> Option<String> {
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling.to_string_lossy().to_string());
            }
            if let Some(parent_dir) = dir.parent() {
                let parent_candidate = parent_dir.join(exe_name);
                if parent_candidate.is_file() {
                    return Some(parent_candidate.to_string_lossy().to_string());
                }
            }
        }
    }

    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        let base = PathBuf::from(manifest);
        for rel in [
            format!("target/debug/{exe_name}"),
            format!("target/release/{exe_name}"),
        ] {
            let cand = base.join(rel);
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }

    which::which(exe_name)
        .ok()
        .map(|p| p.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests;

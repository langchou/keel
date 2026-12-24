use crate::acp::memory_policy::{
    firewalled_repo_set, is_memory_allowed_for_read, validate_memory_write_with_taint,
};
use crate::diagnostics::{self, DiagnosticsContext};
use crate::mcp_hub::SwarmRuntime;
use crate::traits::StoreApi;
use crate::types::{
    CreateGlobalAgentRequest, DecisionOption, DelegateTaskRequest, DispatchSwarmWorkerRequest,
    EngineId, GlobalAgent, HandoffThreadRequest, LivingArtifact, MemoryProjects,
    MemoryQueryRequest, MemoryScope, MemoryTier, MemoryUpsertRequest,
    ReplyDelegatedQuestionRequest, SendChildMessageRequest, StreamItem, UpdateGlobalAgentRequest,
    WorkerNode, WorkerStatus,
};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

pub const MAX_COMPACT_ROSTER: usize = 20;

pub const TOOL_NAMES: &[&str] = &[
    "dispatch_task",
    "agent_search",
    "board_post",
    "board_read",
    "swarm_status",
    "swarm_wait",
    "artifact_publish",
    "request_human_decision",
    "task_done",
    "memory_query",
    "memory_remember",
    "runtime_diagnostics",
    "delegate_task",
    "thread_send",
    "ask_parent",
    "reply_child",
    "cancel_task",
    "thread_handoff",
    "list_available_models",
    "agent_upsert",
    "agent_delete",
    "keel_mesh_list_nodes",
    "keel_mesh_find_capability",
    "keel_mesh_exec_borrowed",
    "keel_mesh_open_tunnel",
    "keel_mesh_create_enroll_ticket",
    "ask_user_questions",
    "list_workspaces",
    "list_bots",
    "list_active_tasks",
    "bot_todo",
];

fn format_handle(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('@');
    format!("@{trimmed}")
}

/// Build the token-budgeted compact specialist roster (`@handle — name`, capped at 20 lines)
/// embedded inside the `dispatch_task` tool description for prompt-cache stability and
/// progressive disclosure (never dumps full instructions, skills, or memory into the lead context).
pub fn build_compact_roster(agents: &[GlobalAgent]) -> String {
    if agents.is_empty() {
        return String::new();
    }

    let mut lines: Vec<String> = Vec::with_capacity(agents.len().min(MAX_COMPACT_ROSTER) + 2);
    lines.push("Available specialists (compact roster — full instructions & memory load only inside the dispatched specialist session):".to_string());

    for agent in agents.iter().take(MAX_COMPACT_ROSTER) {
        let handle = format_handle(&agent.handle);
        let short_name = agent.name.trim();
        let role = agent.role.trim();
        let mut line = format!("- {handle} — {short_name}");
        if !role.is_empty() && !role.eq_ignore_ascii_case(short_name) {
            let clipped_role: String = role.chars().take(60).collect();
            line.push_str(&format!(" ({clipped_role})"));
        }
        if let Some(trigger) = agent
            .auto_trigger
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let clipped_trigger: String = trigger.chars().take(48).collect();
            line.push_str(&format!(" [auto: {clipped_trigger}]"));
        }
        lines.push(line);
    }

    if agents.len() > MAX_COMPACT_ROSTER {
        let remaining = agents.len() - MAX_COMPACT_ROSTER;
        lines.push(format!(
            "(+{remaining} more specialists — call agent_search(query) to find them)"
        ));
    }

    lines.join("\n")
}

pub fn tools_list_json(store: &Arc<dyn StoreApi>, _cached_models_brief: &str) -> Value {
    let ext_settings = crate::acp::load_ext_settings_for_store(store);
    let agents = store.list_global_agents().unwrap_or_default();
    build_tools_array(&ext_settings, &agents, None, false, false)
}

/// Context-scoped `tools/list` builder that preserves ALL 31 tools when `thread_id` is `None`
/// (backwards compatibility for global inspection & tests) while tailoring active sessions to the
/// minimal tool surface needed for their context (cutting normal chat tool schemas by ~80% and
/// stabilizing the prompt KV cache).
///
/// Note: `execute_tool` remains unrestricted for all 31 tools regardless of `tools/list` scoping.
pub async fn tools_list_json_for_thread(
    swarm: &SwarmRuntime,
    diagnostics: Option<&DiagnosticsContext>,
    thread_id: Option<&str>,
) -> Value {
    let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return tools_list_json(&swarm.store, "");
    };

    // Ephemeral background LLM utility threads require zero MCP tools.
    if tid.starts_with("titlegen::") {
        return Value::Array(Vec::new());
    }

    let thread = swarm.store.get_thread(tid).ok().flatten();
    let ext_settings = crate::acp::load_ext_settings_for_store(&swarm.store);

    let is_subagent = thread
        .as_ref()
        .and_then(|t| t.thread_source.as_deref())
        == Some("subagent");

    let all_bots = swarm.store.list_shared_bots().unwrap_or_default();

    let is_supervisor_thread = !is_subagent
        && all_bots.iter().any(|b| {
            let bot_handle = b.handle.trim().trim_start_matches('@');
            b.is_supervisor
                && (b.thread_id.as_deref() == Some(tid)
                    || thread.as_ref().is_some_and(|t| {
                        t.delegated_agent_handle.as_deref().is_some_and(|h| {
                            let normalized = h.trim().trim_start_matches('@');
                            !normalized.is_empty()
                                && !bot_handle.is_empty()
                                && normalized.eq_ignore_ascii_case(bot_handle)
                        })
                    }))
        });

    let is_specialist_bot_thread = !is_subagent
        && !is_supervisor_thread
        && all_bots.iter().any(|b| {
            let bot_handle = b.handle.trim().trim_start_matches('@');
            !b.is_supervisor
                && (b.thread_id.as_deref() == Some(tid)
                    || thread.as_ref().is_some_and(|t| {
                        t.delegated_agent_handle.as_deref().is_some_and(|h| {
                            let normalized = h.trim().trim_start_matches('@');
                            !normalized.is_empty()
                                && !bot_handle.is_empty()
                                && normalized.eq_ignore_ascii_case(bot_handle)
                        })
                    }))
        });

    let is_bot_or_supervisor_thread = is_supervisor_thread || is_specialist_bot_thread;

    let is_swarm = !is_subagent
        && (tid.contains("::swarm::")
            || thread.as_ref().is_some_and(|t| {
                t.swarm_goal
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty())
            }));

    let mut allowed: HashSet<&'static str> = HashSet::with_capacity(20);
    // Core chat tools shared across every interactive session.
    allowed.insert("artifact_publish");
    allowed.insert("memory_query");
    allowed.insert("memory_remember");
    allowed.insert("ask_user_questions");

    let mut need_agents = false;

    if is_subagent {
        allowed.insert("ask_parent");
    } else if is_supervisor_thread {
        // Designated Supervisor Bot (Chief of Staff): full cross-workspace perception & dispatch toolbelt
        need_agents = true;
        allowed.insert("bot_todo");
        allowed.insert("list_workspaces");
        allowed.insert("list_bots");
        allowed.insert("list_active_tasks");
        allowed.insert("agent_search");
        allowed.insert("delegate_task");
        allowed.insert("thread_send");
        allowed.insert("reply_child");
        allowed.insert("cancel_task");
        allowed.insert("retry_task");
        allowed.insert("thread_handoff");

        if ext_settings.subagent_model_policy == "main_agent" {
            allowed.insert("list_available_models");
        }

        let mesh_active = if let Some(ref mr) = swarm.mesh_runtime {
            mr.is_mesh_node_running().await
                || mr.has_persisted_live_state()
                || !mr.store().list_mesh_nodes(None).unwrap_or_default().is_empty()
        } else {
            false
        };
        if mesh_active {
            allowed.insert("keel_mesh_list_nodes");
            allowed.insert("keel_mesh_find_capability");
            allowed.insert("keel_mesh_exec_borrowed");
            allowed.insert("keel_mesh_open_tunnel");
            allowed.insert("keel_mesh_create_enroll_ticket");
        }
    } else if is_swarm {
        need_agents = true;
        allowed.insert("dispatch_task");
        allowed.insert("board_post");
        allowed.insert("board_read");
        allowed.insert("swarm_status");
        allowed.insert("swarm_wait");
        allowed.insert("task_done");
        allowed.insert("agent_search");
        allowed.insert("request_human_decision");
    } else {
        // Normal single-agent chat: lean 6-tool base + conditional capabilities only when active.
        need_agents = true;
        allowed.insert("delegate_task");
        allowed.insert("thread_handoff");
        if is_specialist_bot_thread {
            allowed.insert("bot_todo");
            allowed.insert("reply_child");
            allowed.insert("thread_send");
            allowed.insert("cancel_task");
            allowed.insert("retry_task");
            allowed.insert("list_workspaces");
        }

        let has_children = !swarm
            .store
            .list_child_threads(tid)
            .unwrap_or_default()
            .is_empty();
        if has_children || ext_settings.proactive_delegation == "auto" {
            allowed.insert("thread_send");
            allowed.insert("reply_child");
            allowed.insert("cancel_task");
            allowed.insert("retry_task");
        }

        if ext_settings.subagent_model_policy == "main_agent" {
            allowed.insert("list_available_models");
        }

        let mesh_active = if let Some(ref mr) = swarm.mesh_runtime {
            mr.is_mesh_node_running().await
                || mr.has_persisted_live_state()
                || !mr.store().list_mesh_nodes(None).unwrap_or_default().is_empty()
        } else {
            false
        };
        if mesh_active {
            allowed.insert("keel_mesh_list_nodes");
            allowed.insert("keel_mesh_find_capability");
            allowed.insert("keel_mesh_exec_borrowed");
            allowed.insert("keel_mesh_open_tunnel");
            allowed.insert("keel_mesh_create_enroll_ticket");
        }

        let is_self_debug_or_keel_repo = diagnostics.is_some_and(|d| {
            crate::diagnostics::instance_label().is_some()
                || !d.self_debug.list_instances().is_empty()
        }) || thread.as_ref().is_some_and(|t| {
            let repo = t.repo.trim().to_ascii_lowercase();
            repo == "keel" || repo.ends_with("/keel")
        });
        if is_self_debug_or_keel_repo {
            allowed.insert("runtime_diagnostics");
        }
    }

    let agents = if need_agents {
        let list = swarm.store.list_global_agents().unwrap_or_default();
        if !is_subagent && !is_swarm && list.len() > MAX_COMPACT_ROSTER {
            allowed.insert("agent_search");
        }
        list
    } else {
        Vec::new()
    };

    build_tools_array(
        &ext_settings,
        &agents,
        Some(&allowed),
        is_supervisor_thread,
        is_bot_or_supervisor_thread,
    )
}

fn build_tools_array(
    ext_settings: &crate::commands::permissions_mcp::ExtendedAppSettings,
    agents: &[GlobalAgent],
    allowed_filter: Option<&HashSet<&'static str>>,
    is_supervisor_thread: bool,
    is_bot_or_supervisor_thread: bool,
) -> Value {
    let roster = build_compact_roster(agents);
    let dispatch_desc = if roster.is_empty() {
        "Dispatch a short task brief to a specialist or parallel Swarm WorkerNode in the DAG. Pass a concise brief + file refs, not the whole transcript.".to_string()
    } else {
        format!(
            "Dispatch a short task brief to a specialist or parallel Swarm WorkerNode in the DAG. Pass a concise brief + file refs, not the whole transcript.\n\n{roster}"
        )
    };

    let delegation_policy_line = if is_supervisor_thread {
        "Supervisor delegation policy (proactive isolated dispatch): Proactively dispatch code tasks to target repos with isolation='worktree' (or 'shared' for read-only investigation), route specialist work via agent='@handle', and use mode='async' to fan out tasks in parallel; answer simple Q&A directly in-thread.".to_string()
    } else {
        match ext_settings.proactive_delegation.as_str() {
            "auto" => {
                let mut triggers: Vec<&str> = Vec::new();
                if ext_settings.auto_review_after_diff {
                    triggers.push("code review/audit");
                }
                if ext_settings.auto_verify_tests {
                    triggers.push("independent verification");
                }
                if ext_settings.parallel_split_policy != "conservative" {
                    triggers.push("multi-module research or parallel implementation");
                }
                if triggers.is_empty() {
                    "Delegation policy: Only call delegate_task when the user explicitly requests delegation or work directly matches a configured specialist in the roster below. Keep routine tasks directly in-thread.".to_string()
                } else {
                    format!(
                        "Proactive delegation policy: Proactively call delegate_task when the user asks for {}, or work matching a configured specialist in the roster below (pass agent='@handle' so the child loads that specialist's full instructions, skills & L2 memory). Keep simple Q&A and small single-step edits directly in-thread.",
                        triggers.join(", ")
                    )
                }
            }
            "manual" => {
                "Delegation policy (manual only): Do NOT call delegate_task proactively; only delegate when the user explicitly requests delegation or @mentions a specialist.".to_string()
            }
            _ => {
                "Delegation policy (conservative / ask first): Keep work directly in-thread by default to avoid unexpected subscription usage. Do NOT call delegate_task proactively on your own — only delegate when the user explicitly requests it, @mentions a specialist, or approves after you ask first.".to_string()
            }
        }
    };

    let model_policy_line = match ext_settings.subagent_model_policy.as_str() {
        "main_agent" => {
            "Model & effort selection policy: YOU decide each subagent's engine, model, and effort according to task complexity — use a lighter/faster model or 'low'/'medium' effort for quick search, exploration, or simple edits; use top reasoning models with 'high'/'xhigh' effort for complex architecture, deep implementation, or strict review/verification; omit 'effort' for models that have no effort levels. Call list_available_models whenever you need exact live model/effort IDs."
        }
        "fast_preferred" => {
            "Model & effort selection policy (fast on same engine): Stay on the parent thread's authorized engine (do not switch providers/subscriptions); prefer lower effort or lighter models on that same engine."
        }
        _ => {
            "Model & effort selection policy (inherit parent — conservative): OMIT engine, model, and effort so the child strictly inherits the parent thread's authorized model/effort. Overrides to unauthorized models are ignored by policy."
        }
    };

    let delegate_base = format!(
        "Delegate a sub-task to a durable child thread (optionally isolated in its own git worktree, with per-child specialist persona). Prefer mode='async' and end your turn without polling — Keel automatically wakes you with results or questions.\n{delegation_policy_line}\n{model_policy_line}"
    );
    // Keep tool descriptions KV-cache-stable: never embed volatile `cached_models_brief`
    // (agents with `subagent_model_policy == "main_agent"` have `list_available_models`).
    let delegate_desc = if roster.is_empty() {
        delegate_base
    } else {
        format!("{delegate_base}\n\n{roster}")
    };

    let mut tools = match json!([
        {
            "name": "dispatch_task",
            "description": dispatch_desc,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "Target thread ID (optional when X-Keel-Thread-Id header is present)" },
                    "id": { "type": "string", "description": "Optional stable worker node ID" },
                    "agent": { "type": "string", "description": "Optional global specialist @handle from the compact roster" },
                    "brief": { "type": "string", "description": "Short task brief + file boundaries & acceptance criteria; when provided, spawns a real concurrent ACP worker immediately" },
                    "slug": { "type": "string", "description": "Short worker slug (defaults to agent handle when agent is provided)" },
                    "engine": { "type": "string", "description": "ACP engine ID: AGY | CDX | CLAUDE | OPENCODE | GOOSE | GEMINI" },
                    "group": { "type": "string", "description": "Logical stage group name (e.g. 方案拆解, 并行实现, 独立验收)" },
                    "stage": { "type": "integer", "minimum": 1, "maximum": 3, "description": "DAG stage (1=plan/research, 2=impl, 3=verify)" },
                    "isolated_worktree": { "type": "boolean", "description": "Whether to isolate this worker in its own git worktree (defaults to true for stage 2)" },
                    "spawn": { "type": "boolean", "description": "Set false to only register metadata without spawning an ACP session" },
                    "deps": { "type": "array", "items": { "type": "string" }, "description": "Upstream worker IDs or slugs" },
                    "branch": { "type": "string", "description": "Git branch name for this worker" },
                    "worktree_path": { "type": "string", "description": "Optional isolated git worktree path" },
                    "status": { "type": "string", "enum": ["done", "run", "gate", "wait"] },
                    "elapsed": { "type": "string", "description": "Elapsed time label" }
                }
            }
        },
        {
            "name": "agent_search",
            "description": "Search user global specialists by handle, name, role, or skill. Returns compact roster lines (@handle — name) without dumping full instructions or memory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Keyword to match against specialist handle, name, role, or skills" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Maximum compact roster matches to return (default 10)" }
                }
            }
        },
        {
            "name": "board_post",
            "description": "Post a message to the shared Swarm message board and trigger @mention wakeup records.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "from": { "type": "string", "description": "Author handle or worker slug" },
                    "engine": { "type": "string", "description": "Author engine ID (default AGY)" },
                    "text": { "type": "string", "description": "Board message body; supports @mentions" }
                },
                "required": ["from", "text"]
            }
        },
        {
            "name": "board_read",
            "description": "Read messages from the shared Swarm message board for a thread.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "since_id": { "type": "string", "description": "Optional post ID to read only messages after it" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }
        },
        {
            "name": "swarm_status",
            "description": "Inspect the live Swarm worker roster, status counts (run/wait/done/gate/total), goal, and shared board message count.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "Optional target thread ID (defaults to active thread header)" }
                }
            }
        },
        {
            "name": "swarm_wait",
            "description": "Sleep with zero polling until a Swarm worker changes status or a new shared board message arrives (or timeout), returning the fresh roster and latest board posts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "Optional target thread ID (defaults to active thread header)" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 300, "description": "Max seconds to wait before returning (default 90)" },
                    "since_board_count": { "type": "integer", "minimum": 0, "description": "Wake immediately if board count already exceeds this number" }
                }
            }
        },
        {
            "name": "artifact_publish",
            "description": "Publish a Living Artifact (interactive HTML UI, image, SVG diagram, or Markdown doc) into the workbench.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "id": { "type": "string" },
                    "title": { "type": "string" },
                    "kind": { "type": "string", "enum": ["ui", "image", "diagram", "doc"] },
                    "badge": { "type": "string" },
                    "version": { "type": "string" },
                    "source": { "type": "string", "description": "Raw HTML/SVG/Markdown/image data URI source" }
                },
                "required": ["title", "source"]
            }
        },
        {
            "name": "request_human_decision",
            "description": "Escalate a genuine product or external-compatibility decision to the human in the center conversation stream.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "id": { "type": "string" },
                    "title": { "type": "string", "description": "Concise decision question" },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "primary": { "type": "boolean" }
                            },
                            "required": ["id", "label"]
                        }
                    }
                },
                "required": ["title", "options"]
            }
        },
        {
            "name": "task_done",
            "description": "Mark a Swarm WorkerNode as done, record diff line statistics (+add/-del), and broadcast update.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "worker_id": { "type": "string", "description": "Worker ID or slug" },
                    "slug": { "type": "string", "description": "Alias for worker_id" },
                    "add": { "type": "integer", "description": "Lines added" },
                    "del": { "type": "integer", "description": "Lines deleted" },
                    "elapsed": { "type": "string", "description": "Elapsed duration label" },
                    "summary": { "type": "string", "description": "Optional completion summary" }
                }
            }
        },
        {
            "name": "memory_query",
            "description": "Query Keel's 3-tier memory store respecting project memory firewall and per-agent memory scope (off/project/global).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "query": { "type": "string" },
                    "agent_id": { "type": "string" },
                    "agent_handle": { "type": "string" },
                    "tier": { "type": "string", "enum": ["L1", "L2", "L3"] },
                    "repo": { "type": "string" },
                    "include_cross_project": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }
        },
        {
            "name": "memory_remember",
            "description": "Persist a durable memory item into Keel's SQLite + FTS5 store. Enforces project memory firewall (firewalled repos cannot write to cross-project memory).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string" },
                    "id": { "type": "string" },
                    "agent_id": { "type": "string" },
                    "agent_handle": { "type": "string" },
                    "tier": { "type": "string", "enum": ["L1", "L2", "L3"] },
                    "scope": { "type": "string", "description": "Scope label such as '*', 'repo-a -> repo-b', or repo name" },
                    "text": { "type": "string", "description": "Concise durable fact or preference" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "source_repo": { "type": "string" },
                    "target_repo": { "type": "string" },
                    "enabled": { "type": "boolean" }
                },
                "required": ["text"]
            }
        },
        {
            "name": "runtime_diagnostics",
            "description": "Inspect live Keel self-bootstrap diagnostics: process identity, recent Rust kernel logs, managed self-debug sandbox instances & their recent stdout/stderr logs, and the latest self-check result.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_logs": { "type": "boolean", "description": "Include recent Rust kernel log entries (default true)" },
                    "log_limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Max kernel/sandbox log lines to return (default 50)" },
                    "level_filter": { "type": "string", "description": "Optional kernel log level filter (e.g. WARN, ERROR, INFO)" },
                    "instance_id": { "type": "string", "description": "Optional self-debug sandbox instance ID to fetch logs for (defaults to latest instance)" }
                }
            }
        },
        {
            "name": "delegate_task",
            "description": delegate_desc,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "parent_thread_id": { "type": "string", "description": "Parent thread ID (defaults to X-Keel-Thread-Id header)" },
                    "agent": { "type": "string", "description": "Optional global specialist @handle from the compact roster (loads its full instructions, skills, default engine & L2 memory inside the child session)" },
                    "prompt": { "type": "string", "description": "Clear, self-contained task brief, scope, file boundaries, and acceptance criteria" },
                    "slug": { "type": "string", "description": "Short lowercase slug for the child thread (e.g. 'backend-api', 'verifier')" },
                    "role": { "type": "string", "description": "Human-readable role label (e.g. '后端实现', '独立验收')" },
                    "engine": { "type": "string", "description": "Optional ACP engine ID: AGY | CDX | CLAUDE | OPENCODE | GOOSE | GEMINI" },
                    "model": { "type": "string", "description": "Optional per-child model override (does not change global user preference)" },
                    "effort": { "type": "string", "description": "Optional per-child reasoning/thinking effort override (e.g. 'low', 'medium', 'high', 'xhigh')" },
                    "isolation": { "type": "string", "enum": ["shared", "worktree"], "description": "'worktree' isolates edits; 'shared' (default) shares workspace" },
                    "repo": { "type": "string", "description": "Target repo id/name/path (from list_workspaces)" },
                    "target_node": { "type": "string", "description": "Target Mesh node id/name/capability" },
                    "allow_global_space": { "type": "boolean", "description": "Run without binding a repo" },
                    "mode": { "type": "string", "enum": ["async", "wait"], "description": "'async' (default) wakes parent; 'wait' blocks" }
                },
                "required": ["prompt"]
            }
        },
        {
            "name": "thread_send",
            "description": "Send a follow-up steering message to a delegated child thread in any state (reopening it if already settled).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_thread_id": { "type": "string", "description": "Target child thread ID (e.g. 'sub-...')" },
                    "text": { "type": "string", "description": "Follow-up instruction or feedback" },
                    "from": { "type": "string", "description": "Optional sender label (defaults to 'parent')" }
                },
                "required": ["child_thread_id", "text"]
            }
        },
        {
            "name": "ask_parent",
            "description": "Ask the parent thread (or human) a blocking question from inside a delegated child thread. Marks this child as waiting_reply and wakes the parent; end your turn right after calling this tool.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_thread_id": { "type": "string", "description": "Child thread ID (defaults to current X-Keel-Thread-Id header)" },
                    "question": { "type": "string", "description": "Concise, concrete question or decision needed to unblock work" },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional suggested answer choices"
                    }
                },
                "required": ["question"]
            }
        },
        {
            "name": "reply_child",
            "description": "Answer a delegated child thread's pending ask_parent question, resuming the child with your answer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_thread_id": { "type": "string", "description": "Child thread ID waiting for a reply" },
                    "question_id": { "type": "string", "description": "Optional questionId from the wake payload" },
                    "answer": { "type": "string", "description": "Decision or answer to deliver to the child thread" },
                    "from": { "type": "string", "description": "Optional sender label (defaults to 'parent')" }
                },
                "required": ["child_thread_id", "answer"]
            }
        },
        {
            "name": "cancel_task",
            "description": "Cancel a running or waiting delegated child thread (and any nested sub-children).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_thread_id": { "type": "string", "description": "Child thread ID to cancel" }
                },
                "required": ["child_thread_id"]
            }
        },
        {
            "name": "thread_handoff",
            "description": "Spin off an independent top-level follow-up thread (threadSource='handoff') with distilled context and goal, optionally in a new git worktree, with zero callback wake to the source thread.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_thread_id": { "type": "string", "description": "Source thread ID (defaults to current X-Keel-Thread-Id header)" },
                    "goal": { "type": "string", "description": "Goal and concrete instructions for the new independent thread" },
                    "summary": { "type": "string", "description": "Optional distilled context/findings from the source thread" },
                    "engine": { "type": "string", "description": "Optional ACP engine ID for the new thread" },
                    "model": { "type": "string", "description": "Optional model override for the new thread" },
                    "effort": { "type": "string", "description": "Optional effort override for the new thread" },
                    "isolation": { "type": "string", "enum": ["shared", "worktree"], "description": "Optional git worktree isolation for the new thread" },
                    "branch_name": { "type": "string", "description": "Optional branch name when isolation='worktree'" }
                },
                "required": ["goal"]
            }
        },
        {
            "name": "list_available_models",
            "description": "Discover real live models and exact per-model reasoning/thinking effort options for all ACP-ready engines (never hardcoded). Call this before delegate_task when choosing the optimal engine, model, and effort for a subagent.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "engine": { "type": "string", "description": "Optional engine filter: AGY | CDX | CLAUDE | OPENCODE | GOOSE | GEMINI" },
                    "refresh": { "type": "boolean", "description": "Set true to force a fresh live ACP probe instead of using cached model options (default false)" }
                }
            }
        },
        {
            "name": "agent_upsert",
            "description": "Create or update a persistent Keel global specialist agent (saved to SQLite and ~/.keel/agents/*.toml, immediately synced to the UI & specialist roster). Use this when the user asks in conversation to create, customize, or update an agent/specialist.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Optional existing agent ID to update directly" },
                    "handle": { "type": "string", "description": "Specialist handle such as '@reviewer' or 'sec-auditor' (required when creating; also used to match existing agent for in-place update)" },
                    "name": { "type": "string", "description": "Human-readable display name (e.g. '安全审计专家')" },
                    "role": { "type": "string", "description": "Short role description shown in the compact specialist roster" },
                    "engine": { "type": "string", "description": "Default ACP engine ID: AGY | CDX | CLAUDE | OPENCODE | GOOSE | GEMINI" },
                    "instructions": { "type": "string", "description": "Full specialist system instructions, checklists, and operating principles" },
                    "auto_trigger": { "type": "string", "description": "Optional automatic delegation hint (e.g. 'before_pr', 'code_review', 'security_audit')" },
                    "clear_auto_trigger": { "type": "boolean", "description": "Set true on update to remove auto_trigger" },
                    "skills": { "type": "array", "items": { "type": "string" }, "description": "Optional list of specialist skill tags" },
                    "memory_scope": { "type": "string", "enum": ["off", "project", "global"], "description": "Memory read/write scope for this specialist (default 'project')" },
                    "global_memory_enabled": { "type": "boolean", "description": "Shorthand boolean for cross-project global memory when memory_scope is omitted" },
                    "memory_projects": { "description": "Either 'all' or an array of repository IDs allowed for cross-project memory" }
                }
            }
        },
        {
            "name": "agent_delete",
            "description": "Delete an existing Keel global specialist agent by id or @handle (removes from SQLite, ~/.keel/agents/*.toml, and syncs the UI immediately).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Global agent ID to delete" },
                    "handle": { "type": "string", "description": "Global agent @handle to delete (e.g. '@sec-auditor')" }
                }
            }
        },
        {
            "name": "keel_mesh_list_nodes",
            "description": "List nodes in the Personal Mesh with role, privilege-clamped effective scopes (SuperNode ceiling enforced), OS/arch, path telemetry, capabilities, and bound repositories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_revoked": { "type": "boolean", "description": "Include revoked mesh nodes in output (default false)" },
                    "online_only": { "type": "boolean", "description": "Return only currently online nodes (default false)" },
                    "role": { "type": "string", "enum": ["admin", "workstation", "super_node", "mobile", "runner"], "description": "Optional role filter" }
                }
            }
        },
        {
            "name": "keel_mesh_find_capability",
            "description": "Rank online Personal Mesh nodes matching required capability tags (e.g. 'xcodebuild', 'docker', 'cargo', 'os:macos'), optional repository locality, disk headroom, and required scope while enforcing SuperNode privilege ceilings and repository firewall isolation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "required_tags": { "type": "array", "items": { "type": "string" }, "description": "All capability/tool/OS tags the node must possess" },
                    "preferred_tags": { "type": "array", "items": { "type": "string" }, "description": "Preferred bonus capability tags" },
                    "project_key": { "type": "string", "description": "Optional repository ID/name or canonical ProjectKey for locality bonus and firewall checks" },
                    "required_scope": { "type": "string", "description": "Required mesh scope (default 'exec'; SuperNode never qualifies for mesh_admin/approve/desktop_view/desktop_control)" },
                    "min_free_disk_mb": { "type": "integer", "minimum": 0, "description": "Minimum free ephemeral disk headroom in MiB (default 0)" },
                    "max_rtt_ms": { "type": "integer", "minimum": 1, "description": "Optional maximum RTT ceiling in milliseconds" },
                    "allow_ephemeral_borrow": { "type": "boolean", "description": "Allow nodes without primary repo binding to borrow ephemerally (default true)" }
                }
            }
        },
        {
            "name": "keel_mesh_exec_borrowed",
            "description": "Execute a borrowed command on an authorized Personal Mesh node. Strictly enforces SuperNode privilege ceiling, LocalInboundPolicy allowRemoteExec, revoked-node blocking, and repository firewall guard (firewalled repos never leave the local machine).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Target mesh node ID" },
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "repo": { "type": "string", "description": "Optional repository ID/name (defaults to active thread's repo for firewall checks)" },
                    "thread_id": { "type": "string", "description": "Optional thread ID used to resolve repository firewall status" },
                    "requested_scope": { "type": "string", "description": "Optional explicit scope assertion checked against the role privilege ceiling" },
                    "caller_role": { "type": "string", "description": "Optional caller node role checked against LocalInboundPolicy" }
                },
                "required": ["node_id", "command"]
            }
        },
        {
            "name": "keel_mesh_open_tunnel",
            "description": "Open a live loopback-only TCP port forward (keel/tunnel/1) to an allowlisted loopback port (127.0.0.1 / ::1 ONLY). Strictly rejects cloud metadata (169.254.169.254), LAN IPs, hostnames, and unlisted remote ports.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Target mesh node ID" },
                    "remote_port": { "type": "integer", "minimum": 1, "maximum": 65535, "description": "Allowlisted loopback port on the target node" },
                    "remote_host": { "type": "string", "description": "Target loopback IP literal ('127.0.0.1' or '::1' ONLY; default '127.0.0.1')" },
                    "local_port": { "type": "integer", "minimum": 0, "maximum": 65535, "description": "Optional local loopback port to bind (0 or omitted binds ephemeral port)" },
                    "label": { "type": "string", "description": "Optional human-readable tunnel label" },
                    "caller_role": { "type": "string", "description": "Optional caller role checked against SuperNode inbound tunnel ceiling" }
                },
                "required": ["node_id", "remote_port"]
            }
        }
    ]) {
        Value::Array(arr) => arr,
        _ => Vec::new(),
    };

    if allowed_filter.is_some_and(|set| set.contains("retry_task")) {
        tools.push(json!({
            "name": "retry_task",
            "description": "Retry a failed/interrupted/cancelled delegated child thread in-place on its original worktree (3-attempt circuit breaker).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_thread_id": { "type": "string", "description": "Child thread ID to retry in-place" },
                    "prompt": { "type": "string", "description": "Optional additional steering note for the retry attempt" }
                },
                "required": ["child_thread_id"]
            }
        }));
    }

    tools.push(json!({
        "name": "keel_mesh_create_enroll_ticket",
        "description": "Generate a single-use 10-minute Keel Connect enrollment ticket (EnrollTicketV2) plus a ready-to-run one-line Linux installer/enroller command (`oneLineInstallCommand`) and local bundled script SSH fallback (`sshPipeFallbackCommand` + `localInstallScriptPath`). Use this when onboarding an external Linux server via SSH right inside conversation, then verify the node joined with `keel_mesh_list_nodes`. Enforces RemoteControlledGuardMode and SuperNode privilege ceilings.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "target_role": {
                    "type": "string",
                    "enum": ["super_node", "workstation", "mobile", "runner"],
                    "description": "Intended mesh role for the new device (default 'super_node' for headless Linux servers)"
                },
                "host_name": {
                    "type": "string",
                    "description": "Optional human-readable display name for the remote server (defaults to the remote machine's hostname)"
                },
                "ttl_secs": {
                    "type": "integer",
                    "minimum": 60,
                    "maximum": 600,
                    "description": "Ticket lifetime in seconds (60-600, default 600)"
                },
                "relay_url": {
                    "type": "string",
                    "description": "Optional self-hosted iroh-relay HTTPS URL to configure on the remote server"
                },
                "scopes": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional requested scopes (strictly clamped to the role privilege ceiling)"
                }
            }
        }
    }));

    let mut ask_user_questions_props = json!({
        "thread_id": { "type": "string", "description": "Target thread ID (optional when X-Keel-Thread-Id header is present)" },
        "title": { "type": "string", "description": "Short form title" },
        "context_markdown": { "type": "string", "description": "Optional Markdown context" },
        "wait_for_answer": { "type": "boolean" },
        "timeout_secs": { "type": "integer" },
        "questions": {
            "type": "array",
            "minItems": 1,
            "items": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "prompt": { "type": "string", "description": "Question text shown to the user" },
                    "question": { "type": "string", "description": "Alias for prompt" },
                    "description": { "type": "string" },
                    "multiSelect": { "type": "boolean" },
                    "allowFreeText": { "type": "boolean" },
                    "required": { "type": "boolean" },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "description": { "type": "string" },
                                "recommended": { "type": "boolean" }
                            },
                            "required": ["label"]
                        }
                    }
                }
            }
        }
    });
    let ask_user_questions_desc = if is_bot_or_supervisor_thread {
        if let Some(obj) = ask_user_questions_props.as_object_mut() {
            obj.insert(
                "todo_id".to_string(),
                json!({
                    "type": "string",
                    "description": "Todo #seq or ID; mounts decision card non-blockingly in the right-panel Todo detail and returns immediately"
                }),
            );
        }
        "Mount a non-blocking structured decision card in the right-panel Todo detail and return immediately without blocking main chat."
    } else {
        "Ask the user a structured Q&A card in the thread; waits in-turn and returns answers directly."
    };

    tools.push(json!({
        "name": "ask_user_questions",
        "description": ask_user_questions_desc,
        "inputSchema": {
            "type": "object",
            "properties": ask_user_questions_props,
            "required": ["title", "questions"]
        }
    }));

    tools.push(json!({
        "name": "list_workspaces",
        "description": "List all registered local Keel workspace repositories (id, name, path, default branch, firewall flag, active thread count) without reading file contents. Use this before cross-repo delegate_task.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "include_git_status": {
                    "type": "boolean",
                    "description": "Include concise uncommitted file count per git repo (default true)"
                }
            }
        }
    }));

    tools.push(json!({
        "name": "list_bots",
        "description": "List all user-created specialist Bots (handle, name, purpose, host node, engine/model, status, bound repos) available for delegation, automatically excluding the calling supervisor itself.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Optional keyword filter across handle, name, purpose, or host node"
                }
            }
        }
    }));

    tools.push(json!({
        "name": "list_active_tasks",
        "description": "List currently running or waiting-for-reply threads and delegated child tasks across workspaces so the Supervisor can monitor progress and avoid duplicate dispatches.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of tasks to return (default 15, max 50)"
                }
            }
        }
    }));

    tools.push(json!({
        "name": "bot_todo",
        "description": "Manage Bot Todos (create/update/comment/list/get); embed markdownLink inline.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["create", "update", "comment", "list", "get"] },
                "todo_id": { "type": "string", "description": "ID or #seq" },
                "title": { "type": "string" },
                "acceptance_criteria": { "type": "string", "description": "AC" },
                "status": { "type": "string", "enum": ["todo", "in_progress", "waiting", "done", "cancelled"] },
                "resolution_summary": { "type": "string", "description": "Deliverable summary & paths on done" },
                "body": { "type": "string", "description": "Progress/comment" },
                "child_thread_id": { "type": "string" },
                "assignee_bot": { "type": "string" },
                "force_reason": { "type": "string", "description": "Override close guard" },
                "dedup_key": { "type": "string" },
                "include_closed": { "type": "boolean" }
            },
            "required": ["action"]
        }
    }));

    if is_bot_or_supervisor_thread {
        if let Some(delegate_tool) = tools
            .iter_mut()
            .find(|t| t.get("name").and_then(Value::as_str) == Some("delegate_task"))
        {
            if let Some(props) = delegate_tool
                .pointer_mut("/inputSchema/properties")
                .and_then(Value::as_object_mut)
            {
                props.insert(
                    "todo_id".to_string(),
                    json!({
                        "type": "string",
                        "description": "Optional Todo #seq or ID to link this subtask in the right-stage Todo board"
                    }),
                );
                props.insert(
                    "wake_policy".to_string(),
                    json!({
                        "type": "string",
                        "enum": ["quiescence", "immediate"],
                        "description": "'quiescence' (default) coalesces parallel async completions; 'immediate' wakes right away"
                    }),
                );
            }
        }
        if let Some(handoff_tool) = tools
            .iter_mut()
            .find(|t| t.get("name").and_then(Value::as_str) == Some("thread_handoff"))
        {
            if let Some(props) = handoff_tool
                .pointer_mut("/inputSchema/properties")
                .and_then(Value::as_object_mut)
            {
                props.insert(
                    "target_bot".to_string(),
                    json!({ "type": "string", "description": "Optional target specialist Bot @handle or id" }),
                );
                props.insert(
                    "repo".to_string(),
                    json!({ "type": "string", "description": "Optional target workspace repo id/name/path" }),
                );
                props.insert(
                    "todo_id".to_string(),
                    json!({ "type": "string", "description": "Optional linked Todo #seq or ID" }),
                );
            }
        }
    }

    if let Some(allowed) = allowed_filter {
        tools.retain(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| allowed.contains(name))
        });
    }

    Value::Array(tools)
}

/// Extract normalized `@mention` handles (without leading `@`) in order of appearance.
pub fn extract_mentions(text: &str) -> Vec<String> {
    let mut mentions = Vec::new();
    let mut seen = HashSet::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'-'
                        || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start {
                    let handle = text[start..end].to_string();
                    if seen.insert(handle.to_lowercase()) {
                        mentions.push(handle);
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    mentions
}

fn str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = args.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn canonicalize_thread_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((parent, _)) = trimmed.split_once("::swarm::") {
        let parent_clean = parent.trim();
        if !parent_clean.is_empty() {
            return parent_clean.to_string();
        }
    }
    trimmed.to_string()
}

fn resolve_thread_id(args: &Value, default_thread_id: Option<&str>) -> Result<String> {
    if let Some(tid) = str_arg(args, &["thread_id", "threadId"]) {
        return Ok(canonicalize_thread_id(tid));
    }
    if let Some(tid) = default_thread_id.filter(|s| !s.trim().is_empty()) {
        return Ok(canonicalize_thread_id(tid));
    }
    Err(anyhow!(
        "missing required 'thread_id' argument (or X-Keel-Thread-Id header)"
    ))
}

fn lookup_agent_optional(args: &Value, store: &Arc<dyn StoreApi>) -> Option<GlobalAgent> {
    if let Some(handle) = str_arg(args, &["agent_handle", "agentHandle", "agent"]) {
        let stripped = handle.trim_start_matches('@');
        if let Some(found) = store
            .get_global_agent_by_handle(handle)
            .ok()
            .flatten()
            .or_else(|| store.get_global_agent_by_handle(stripped).ok().flatten())
            .or_else(|| {
                store
                    .get_global_agent_by_handle(&format!("@{stripped}"))
                    .ok()
                    .flatten()
            })
        {
            return Some(found);
        }
    }
    if let Some(agent_id) = str_arg(args, &["agent_id", "agentId"]) {
        if let Ok(all) = store.list_global_agents() {
            if let Some(found) = all.into_iter().find(|a| a.id == agent_id) {
                return Some(found);
            }
        }
    }
    None
}

fn resolve_thread_repo(
    args: &Value,
    default_thread_id: Option<&str>,
    store: &Arc<dyn StoreApi>,
) -> Option<String> {
    let tid = default_thread_id
        .filter(|s| !s.trim().is_empty())
        .or_else(|| str_arg(args, &["thread_id", "threadId"]))
        .map(canonicalize_thread_id)?;
    store
        .get_thread(&tid)
        .ok()
        .flatten()
        .map(|t| t.repo)
        .filter(|r| !r.trim().is_empty() && r != "free" && r != "自由空间")
}

/// Check whether any provided thread ID (both raw ephemeral worker keys and canonicalized
/// parent thread IDs) is firewall-tainted. Fails closed (`Err`) on storage errors so taint
/// isolation can never be bypassed by transient DB errors or spoofed `thread_id` tool arguments.
fn is_any_thread_tainted_fail_closed(
    swarm: &SwarmRuntime,
    default_thread_id: Option<&str>,
    extra_thread_id: Option<&str>,
) -> Result<bool> {
    let mut checked = HashSet::new();
    for raw in default_thread_id.into_iter().chain(extra_thread_id.into_iter()) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if swarm.is_ephemeral_worker_tainted(trimmed) {
            return Ok(true);
        }
        if checked.insert(trimmed.to_string())
            && swarm.store.is_thread_firewall_tainted(trimmed)?
        {
            return Ok(true);
        }
        let canonical = canonicalize_thread_id(trimmed);
        if checked.insert(canonical.clone())
            && swarm.store.is_thread_firewall_tainted(&canonical)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_worker_status(raw: Option<&str>, default: WorkerStatus) -> WorkerStatus {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("done") => WorkerStatus::Done,
        Some("run") | Some("running") => WorkerStatus::Run,
        Some("gate") => WorkerStatus::Gate,
        Some("wait") | Some("waiting") => WorkerStatus::Wait,
        _ => default,
    }
}

fn wrap_tool_result(payload: Value) -> Value {
    let pretty = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": pretty
            }
        ],
        "structuredContent": payload,
        "isError": false
    })
}

pub async fn execute_tool(
    tool_name: &str,
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
    diagnostics_ctx: Option<&DiagnosticsContext>,
) -> Result<Value> {
    match tool_name {
        "dispatch_task" => exec_dispatch_task(args, default_thread_id, swarm).await,
        "agent_search" => exec_agent_search(args, &swarm.store),
        "board_post" => exec_board_post(args, default_thread_id, swarm),
        "board_read" => exec_board_read(args, default_thread_id, &swarm.store),
        "swarm_status" => exec_swarm_status(args, default_thread_id, swarm),
        "swarm_wait" => exec_swarm_wait(args, default_thread_id, swarm).await,
        "artifact_publish" => exec_artifact_publish(args, default_thread_id, swarm),
        "request_human_decision" => exec_request_human_decision(args, default_thread_id, swarm),
        "task_done" => exec_task_done(args, default_thread_id, swarm).await,
        "memory_query" => exec_memory_query(args, default_thread_id, &swarm.store),
        "memory_remember" => exec_memory_remember(args, default_thread_id, swarm),
        "runtime_diagnostics" => exec_runtime_diagnostics(args, diagnostics_ctx),
        "delegate_task" => exec_delegate_task(args, default_thread_id, swarm).await,
        "thread_send" => exec_thread_send(args, default_thread_id, swarm).await,
        "ask_parent" => exec_ask_parent(args, default_thread_id, swarm).await,
        "reply_child" => exec_reply_child(args, default_thread_id, swarm).await,
        "cancel_task" => exec_cancel_task(args, swarm).await,
        "retry_task" => exec_retry_task(args, swarm).await,
        "thread_handoff" => exec_thread_handoff(args, default_thread_id, swarm).await,
        "list_available_models" => exec_list_available_models(args, swarm).await,
        "agent_upsert" => exec_agent_upsert(args, swarm),
        "agent_delete" => exec_agent_delete(args, swarm),
        "keel_mesh_list_nodes" => exec_mesh_list_nodes(args, swarm).await,
        "keel_mesh_find_capability" => exec_mesh_find_capability(args, default_thread_id, swarm).await,
        "keel_mesh_exec_borrowed" => exec_mesh_exec_borrowed(args, default_thread_id, swarm).await,
        "keel_mesh_open_tunnel" => exec_mesh_open_tunnel(args, swarm).await,
        "keel_mesh_create_enroll_ticket" => exec_mesh_create_enroll_ticket(args, swarm).await,
        "ask_user_questions" => exec_ask_user_questions(args, default_thread_id, swarm).await,
        "list_workspaces" => exec_list_workspaces(args, swarm),
        "list_bots" => exec_list_bots(args, default_thread_id, swarm),
        "list_active_tasks" => exec_list_active_tasks(args, swarm),
        "bot_todo" => exec_bot_todo(args, default_thread_id, swarm).await,
        other => Err(anyhow!("unknown MCP tool '{other}'")),
    }
}

async fn exec_dispatch_task(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let store = &swarm.store;
    let events = &swarm.events;
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let matched_agent = lookup_agent_optional(args, store);

    let slug = str_arg(args, &["slug", "name"])
        .map(str::to_string)
        .or_else(|| {
            str_arg(args, &["agent", "agent_handle", "agentHandle"])
                .map(|h| h.trim_start_matches('@').to_string())
        })
        .ok_or_else(|| anyhow!("dispatch_task requires 'slug' or 'agent'"))?;

    let brief = str_arg(args, &["brief", "prompt"]).map(str::to_string);
    let explicit_spawn = args.get("spawn").and_then(Value::as_bool);
    let should_spawn = brief.is_some() && explicit_spawn != Some(false);

    let deps: Vec<String> = args
        .get("deps")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let specialist_info = matched_agent.as_ref().map(|a| {
        json!({
            "handle": format_handle(&a.handle),
            "name": a.name,
            "engine": a.engine,
        })
    });

    if should_spawn {
        let brief_text = brief.clone().unwrap_or_default();
        let engine = str_arg(args, &["engine"])
            .map(EngineId::from_str_lossy)
            .or_else(|| matched_agent.as_ref().map(|a| a.engine));
        let group = str_arg(args, &["group"]).map(str::to_string);
        let stage = args
            .get("stage")
            .and_then(Value::as_u64)
            .map(|s| s.clamp(1, 3) as u8);
        let isolated_worktree = args
            .get("isolated_worktree")
            .or_else(|| args.get("isolatedWorktree"))
            .and_then(Value::as_bool);
        let specialist_handle = matched_agent.as_ref().map(|a| a.handle.clone());

        let caller_tainted =
            is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&thread_id))?;
        let worker = swarm
            .spawn_worker_with_taint(
                DispatchSwarmWorkerRequest {
                    thread_id: thread_id.clone(),
                    slug,
                    group,
                    engine,
                    stage,
                    brief: brief_text,
                    isolated_worktree,
                    deps: if deps.is_empty() { None } else { Some(deps) },
                },
                specialist_handle,
                caller_tainted,
            )
            .await?;

        return Ok(wrap_tool_result(json!({
            "ok": true,
            "spawned": true,
            "threadId": thread_id,
            "worker": worker,
            "specialist": specialist_info,
            "brief": brief,
        })));
    }

    // Metadata-only / legacy dispatch_task (no brief or `spawn: false`)
    let id = str_arg(args, &["id", "worker_id", "workerId"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("w-{}", slug));

    let engine = str_arg(args, &["engine"])
        .map(EngineId::from_str_lossy)
        .or_else(|| matched_agent.as_ref().map(|a| a.engine))
        .unwrap_or(EngineId::Agy);

    let group = str_arg(args, &["group"]).unwrap_or("core").to_string();

    let stage = args
        .get("stage")
        .and_then(Value::as_u64)
        .map(|s| s.clamp(1, 3) as u8)
        .unwrap_or(1);

    let branch = str_arg(args, &["branch"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("swarm/{slug}"));

    let worktree_path = str_arg(args, &["worktree_path", "worktreePath"]).map(str::to_string);
    let status = parse_worker_status(str_arg(args, &["status"]), WorkerStatus::Run);
    let elapsed = str_arg(args, &["elapsed"]).unwrap_or("0s").to_string();
    let add = args.get("add").and_then(Value::as_i64).unwrap_or(0);
    let del = args.get("del").and_then(Value::as_i64).unwrap_or(0);

    let worker = WorkerNode {
        id,
        stage,
        group,
        slug,
        engine,
        branch,
        worktree_path,
        status,
        elapsed,
        deps,
        add,
        del,
    };

    store.upsert_worker(&thread_id, worker.clone())?;

    events.emit_json(
        "swarm:worker_update",
        json!({
            "threadId": thread_id,
            "worker": worker,
            "brief": brief,
        }),
    );
    swarm.notify_change();

    Ok(wrap_tool_result(json!({
        "ok": true,
        "spawned": false,
        "threadId": thread_id,
        "worker": worker,
        "specialist": specialist_info,
        "brief": brief,
    })))
}

fn exec_agent_search(args: &Value, store: &Arc<dyn StoreApi>) -> Result<Value> {
    let query = str_arg(args, &["query", "q"]).unwrap_or("").to_lowercase();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, MAX_COMPACT_ROSTER))
        .unwrap_or(10);

    let all_agents = store.list_global_agents()?;
    let matches: Vec<Value> = all_agents
        .into_iter()
        .filter(|a| {
            if query.is_empty() {
                return true;
            }
            a.handle.to_lowercase().contains(&query)
                || a.name.to_lowercase().contains(&query)
                || a.role.to_lowercase().contains(&query)
                || a.skills
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
        })
        .take(limit)
        .map(|a| {
            let handle = format_handle(&a.handle);
            let line = format!("{handle} — {}", a.name.trim());
            json!({
                "handle": handle,
                "name": a.name,
                "engine": a.engine,
                "role": a.role,
                "line": line,
            })
        })
        .collect();

    Ok(wrap_tool_result(json!({
        "count": matches.len(),
        "agents": matches,
    })))
}

fn exec_board_post(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let from = str_arg(args, &["from", "author"])
        .ok_or_else(|| anyhow!("board_post requires 'from'"))?
        .to_string();
    let text = str_arg(args, &["text", "message"])
        .ok_or_else(|| anyhow!("board_post requires 'text'"))?
        .to_string();
    let engine = str_arg(args, &["engine"])
        .map(EngineId::from_str_lossy)
        .unwrap_or(EngineId::Agy);

    let (saved, mentions, awakened) = swarm.post_board_internal(&thread_id, from, engine, text)?;

    Ok(wrap_tool_result(json!({
        "ok": true,
        "threadId": thread_id,
        "post": saved,
        "mentions": mentions,
        "awakened": awakened,
    })))
}

fn swarm_counts_json(workers: &[WorkerNode]) -> Value {
    let mut run = 0usize;
    let mut wait = 0usize;
    let mut done = 0usize;
    let mut gate = 0usize;
    for w in workers {
        match w.status {
            WorkerStatus::Run => run += 1,
            WorkerStatus::Wait => wait += 1,
            WorkerStatus::Done => done += 1,
            WorkerStatus::Gate => gate += 1,
        }
    }
    json!({
        "run": run,
        "wait": wait,
        "done": done,
        "gate": gate,
        "total": workers.len(),
    })
}

fn worker_roster_fingerprint(workers: &[WorkerNode]) -> Vec<(String, WorkerStatus, i64, i64)> {
    workers
        .iter()
        .map(|w| (w.id.clone(), w.status.clone(), w.add, w.del))
        .collect()
}

fn exec_swarm_status(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let thread = swarm.store.get_thread(&thread_id)?;
    let goal = thread.as_ref().and_then(|t| t.swarm_goal.clone());
    let workers = thread.map(|t| t.workers).unwrap_or_default();
    let board = swarm.store.list_swarm_board(&thread_id)?;
    let counts = swarm_counts_json(&workers);

    Ok(wrap_tool_result(json!({
        "ok": true,
        "threadId": thread_id,
        "goal": goal,
        "workers": workers,
        "counts": counts,
        "boardCount": board.len(),
    })))
}

async fn exec_swarm_wait(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let timeout_secs = args
        .get("timeout_secs")
        .or_else(|| args.get("timeoutSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(90)
        .clamp(1, 300);
    let since_board_count = args
        .get("since_board_count")
        .or_else(|| args.get("sinceBoardCount"))
        .and_then(Value::as_u64)
        .map(|n| n as usize);

    let mut rx = swarm.subscribe();
    rx.borrow_and_update();

    let read_snapshot = || -> Result<(Option<String>, Vec<WorkerNode>, Vec<crate::types::SwarmBoardPost>)> {
        let thread = swarm.store.get_thread(&thread_id)?;
        let goal = thread.as_ref().and_then(|t| t.swarm_goal.clone());
        let workers = thread.map(|t| t.workers).unwrap_or_default();
        let board = swarm.store.list_swarm_board(&thread_id)?;
        Ok((goal, workers, board))
    };

    let (init_goal, init_workers, init_board) = read_snapshot()?;
    let init_fp = worker_roster_fingerprint(&init_workers);
    let init_board_len = init_board.len();

    let already_has_new_posts = since_board_count.is_some_and(|seen| init_board_len > seen);
    let non_coord_workers: Vec<&WorkerNode> = init_workers
        .iter()
        .filter(|w| w.slug != "coordinator")
        .collect();
    let all_non_coord_settled = since_board_count.is_none()
        && !non_coord_workers.is_empty()
        && non_coord_workers
            .iter()
            .all(|w| matches!(w.status, WorkerStatus::Done | WorkerStatus::Gate));

    let (goal, workers, board, timed_out, reason) = if already_has_new_posts {
        (init_goal, init_workers, init_board, false, "new_board_posts")
    } else if all_non_coord_settled {
        (
            init_goal,
            init_workers,
            init_board,
            false,
            "all_workers_settled",
        )
    } else {
        let sleep = tokio::time::sleep(Duration::from_secs(timeout_secs));
        tokio::pin!(sleep);
        let mut final_goal = init_goal;
        let mut final_workers = init_workers;
        let mut final_board = init_board;
        let mut did_timeout = false;
        let wake_reason;

        loop {
            tokio::select! {
                changed = rx.changed() => {
                    if changed.is_err() {
                        wake_reason = "closed";
                        break;
                    }
                    let (g, w, b) = read_snapshot()?;
                    let fp = worker_roster_fingerprint(&w);
                    let board_changed = b.len() != init_board_len
                        || since_board_count.is_some_and(|seen| b.len() > seen);
                    if fp != init_fp || board_changed {
                        final_goal = g;
                        final_workers = w;
                        final_board = b;
                        wake_reason = if fp != init_fp { "worker_updated" } else { "board_updated" };
                        break;
                    }
                }
                _ = &mut sleep => {
                    let (g, w, b) = read_snapshot()?;
                    final_goal = g;
                    final_workers = w;
                    final_board = b;
                    did_timeout = true;
                    wake_reason = "timeout";
                    break;
                }
            }
        }
        (final_goal, final_workers, final_board, did_timeout, wake_reason)
    };

    let board_count = board.len();
    let latest_posts = if let Some(seen) = since_board_count {
        if seen < board.len() {
            board[seen..].to_vec()
        } else {
            Vec::new()
        }
    } else if board.len() > 20 {
        board[board.len() - 20..].to_vec()
    } else {
        board
    };
    let counts = swarm_counts_json(&workers);

    Ok(wrap_tool_result(json!({
        "ok": true,
        "threadId": thread_id,
        "timedOut": timed_out,
        "reason": reason,
        "goal": goal,
        "workers": workers,
        "counts": counts,
        "boardCount": board_count,
        "posts": latest_posts,
    })))
}

fn exec_board_read(
    args: &Value,
    default_thread_id: Option<&str>,
    store: &Arc<dyn StoreApi>,
) -> Result<Value> {
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let mut posts = store.list_swarm_board(&thread_id)?;

    if let Some(since_id) = str_arg(args, &["since_id", "sinceId"]) {
        if let Some(pos) = posts.iter().position(|p| p.id == since_id) {
            posts = posts.split_off(pos + 1);
        }
    }

    if let Some(limit) = args.get("limit").and_then(Value::as_u64) {
        let lim = limit as usize;
        if posts.len() > lim {
            posts = posts.split_off(posts.len() - lim);
        }
    }

    Ok(wrap_tool_result(json!({
        "threadId": thread_id,
        "count": posts.len(),
        "posts": posts,
    })))
}

fn exec_artifact_publish(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let store = &swarm.store;
    let events = &swarm.events;
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let title = str_arg(args, &["title"])
        .ok_or_else(|| anyhow!("artifact_publish requires 'title'"))?
        .to_string();
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("artifact_publish requires 'source'"))?
        .to_string();

    let kind = str_arg(args, &["kind"]).unwrap_or("doc").to_string();
    let badge = str_arg(args, &["badge"])
        .map(str::to_string)
        .unwrap_or_else(|| match kind.as_str() {
            "ui" => "Interactive UI".to_string(),
            "image" => "Visual Asset".to_string(),
            "diagram" => "Architecture SVG".to_string(),
            _ => "Living Doc".to_string(),
        });
    let version = str_arg(args, &["version"]).unwrap_or("v1").to_string();
    let id = str_arg(args, &["id"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("art-{}", uuid::Uuid::new_v4()));

    let artifact = LivingArtifact {
        id,
        title,
        kind,
        badge,
        version,
        source,
    };

    let saved = store.publish_artifact(&thread_id, artifact)?;

    if let Some(data_dir) = crate::acp::resolve_store_data_dir(store) {
        if data_dir.join("keel.db").is_file() {
            let _ = crate::commands::plan_qa::record_artifact_revision(
                &data_dir,
                &thread_id,
                &saved.id,
                &saved.title,
                &saved.source,
            );
        }
    }

    events.emit_json(
        "swarm:artifact_published",
        json!({
            "threadId": thread_id,
            "artifact": saved,
        }),
    );

    Ok(wrap_tool_result(json!({
        "ok": true,
        "threadId": thread_id,
        "artifact": saved,
    })))
}

fn exec_request_human_decision(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let store = &swarm.store;
    let events = &swarm.events;
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let title = str_arg(args, &["title", "question"])
        .ok_or_else(|| anyhow!("request_human_decision requires 'title'"))?
        .to_string();

    let raw_options = args
        .get("options")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("request_human_decision requires 'options' array"))?;

    let mut options: Vec<DecisionOption> = Vec::new();
    for (idx, opt) in raw_options.iter().enumerate() {
        if let Some(s) = opt.as_str() {
            options.push(DecisionOption {
                id: format!("opt-{}", idx + 1),
                label: s.to_string(),
                primary: Some(idx == 0),
            });
        } else if let Some(obj) = opt.as_object() {
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("opt-{}", idx + 1));
            let label = obj
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let primary = obj.get("primary").and_then(Value::as_bool);
            options.push(DecisionOption { id, label, primary });
        }
    }

    if options.is_empty() {
        return Err(anyhow!(
            "request_human_decision requires at least one option"
        ));
    }

    let decision_id = str_arg(args, &["id"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("dec-{}", uuid::Uuid::new_v4()));

    let item = StreamItem::ProductDecision {
        id: decision_id.clone(),
        title,
        options,
        resolved: None,
    };

    store.append_stream_item(&thread_id, item.clone())?;

    if let Ok(Some(mut thread)) = store.get_thread(&thread_id) {
        thread.project_state = "decision".to_string();
        thread.ambient = "amber".to_string();
        let _ = store.save_thread(&thread);
    }

    events.emit_json(
        "swarm:decision_requested",
        json!({
            "threadId": thread_id,
            "decision": item,
        }),
    );

    Ok(wrap_tool_result(json!({
        "ok": true,
        "threadId": thread_id,
        "decisionId": decision_id,
        "decision": item,
    })))
}

async fn exec_task_done(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let store = &swarm.store;
    let events = &swarm.events;
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let target = str_arg(args, &["worker_id", "workerId", "id", "slug"])
        .ok_or_else(|| anyhow!("task_done requires 'worker_id' or 'slug'"))?;

    let add = args.get("add").and_then(Value::as_i64);
    let del = args.get("del").and_then(Value::as_i64);
    let elapsed = str_arg(args, &["elapsed"]).map(str::to_string);
    let summary = str_arg(args, &["summary"]).map(str::to_string);

    let existing = store.get_thread(&thread_id)?.and_then(|t| {
        t.workers
            .into_iter()
            .find(|w| w.id == target || w.slug == target)
    });

    let mut worker = existing.unwrap_or_else(|| WorkerNode {
        id: target.to_string(),
        stage: 1,
        group: "core".to_string(),
        slug: target.to_string(),
        engine: str_arg(args, &["engine"])
            .map(EngineId::from_str_lossy)
            .unwrap_or(EngineId::Agy),
        branch: format!("swarm/{target}"),
        worktree_path: None,
        status: WorkerStatus::Done,
        elapsed: "1s".to_string(),
        deps: vec![],
        add: 0,
        del: 0,
    });

    worker.status = WorkerStatus::Done;
    if let Some(a) = add {
        worker.add = a;
    }
    if let Some(d) = del {
        worker.del = d;
    }
    if let Some(e) = elapsed {
        worker.elapsed = e;
    }

    store.upsert_worker(&thread_id, worker.clone())?;

    events.emit_json(
        "swarm:worker_update",
        json!({
            "threadId": thread_id,
            "worker": worker,
            "summary": summary,
        }),
    );
    swarm.refresh_active_summary(&thread_id, false).await;
    swarm.notify_change();

    Ok(wrap_tool_result(json!({
        "ok": true,
        "threadId": thread_id,
        "worker": worker,
        "summary": summary,
    })))
}

fn exec_memory_query(
    args: &Value,
    default_thread_id: Option<&str>,
    store: &Arc<dyn StoreApi>,
) -> Result<Value> {
    // P0-1 / P1-1 Security Fix: Caller Bot / Agent identity MUST be derived strictly from the
    // trusted MCP session header (`default_thread_id`), NEVER from untrusted LLM tool arguments.
    let trusted_caller_tid = default_thread_id.map(canonicalize_thread_id);
    let trusted_caller_thread = trusted_caller_tid
        .as_deref()
        .and_then(|tid| store.get_thread(tid).ok().flatten());
    let caller_shared_bot = trusted_caller_tid.as_deref().and_then(|tid| {
        resolve_owning_shared_bot_for_thread(store, tid, trusted_caller_thread.as_ref(), None)
    });
    let caller_thread_agent = trusted_caller_thread
        .as_ref()
        .and_then(|t| t.delegated_agent_handle.as_deref())
        .and_then(|h| {
            let norm = h.trim().trim_start_matches('@');
            store.list_global_agents().ok()?.into_iter().find(|a| {
                a.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(norm)
            })
        });
    // Only fall back to `lookup_agent_optional(args)` when no trusted thread context exists
    // (direct unit/headless invocation). Live MCP calls always bind strictly to `caller_thread_agent`.
    let effective_agent = if default_thread_id.is_some() {
        caller_thread_agent.clone()
    } else {
        lookup_agent_optional(args, store)
    };
    if let Some(agent) = &effective_agent {
        if agent.memory_scope == MemoryScope::Off {
            return Ok(wrap_tool_result(json!({
                "count": 0,
                "items": [],
            })));
        }
    }

    let caller_bot_meta = caller_shared_bot
        .as_ref()
        .map(|bot| crate::bot_scheduler::parse_bot_metadata(&bot.description, effective_agent.as_ref()));

    if let Some(ref bmeta) = caller_bot_meta {
        if !bmeta.memory_enabled || bmeta.memory_scope == "off" {
            return Ok(wrap_tool_result(json!({
                "count": 0,
                "items": [],
            })));
        }
    }

    let current_repo = str_arg(args, &["repo"])
        .map(str::to_string)
        .or_else(|| resolve_thread_repo(args, default_thread_id, store));

    let requested_limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(10);

    // Caller SharedBot metadata takes precedence over any legacy GlobalAgent fallback so a
    // `memory_scope="project"` Bot can never escalate to cross-project reads.
    let include_cross = match (&caller_bot_meta, &effective_agent) {
        (Some(bmeta), _) => {
            bmeta.memory_scope == "global" || bmeta.memory_scope == "bot_private"
        }
        (None, Some(agent)) => agent.memory_scope == MemoryScope::Global,
        (None, None) => args
            .get("include_cross_project")
            .or_else(|| args.get("includeCrossProject"))
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };

    let resolved_agent_id = if caller_bot_meta
        .as_ref()
        .is_some_and(|m| m.memory_scope == "bot_private")
    {
        caller_shared_bot.as_ref().map(|b| b.id.clone())
    } else if default_thread_id.is_some() {
        caller_shared_bot
            .as_ref()
            .map(|b| b.id.clone())
            .or_else(|| effective_agent.as_ref().map(|a| a.id.clone()))
    } else {
        str_arg(args, &["agent_id", "agentId"])
            .map(str::to_string)
            .or_else(|| effective_agent.as_ref().map(|a| a.id.clone()))
    };

    let req = MemoryQueryRequest {
        query: str_arg(args, &["query", "q"]).map(str::to_string),
        agent_id: resolved_agent_id,
        tier: str_arg(args, &["tier"]).map(MemoryTier::from_str_lossy),
        repo: current_repo.clone(),
        include_cross_project: Some(include_cross),
        // Over-fetch slightly so firewall/scope post-filtering still honors requested limit
        limit: Some(requested_limit.saturating_mul(3).max(20)),
    };

    let repos = store.list_repos().unwrap_or_default();
    let firewalled = firewalled_repo_set(&repos);

    // Strictly authenticated caller owner ID (NEVER fallback to LLM-provided `req.agent_id`).
    let caller_owner_id: Option<String> = caller_shared_bot
        .as_ref()
        .map(|b| b.id.clone())
        .or_else(|| effective_agent.as_ref().map(|a| a.id.clone()));

    let mut items: Vec<_> = store
        .query_memories(&req)?
        .into_iter()
        .filter(|m| {
            // Strict bot_private read isolation: only the authenticated owning SharedBot / agent may read it.
            if m.scope.eq_ignore_ascii_case("bot_private") {
                match (m.agent_id.as_deref(), caller_owner_id.as_deref()) {
                    (Some(owner), Some(caller)) if owner == caller => {}
                    _ => return false,
                }
            }
            if caller_bot_meta
                .as_ref()
                .is_some_and(|meta| meta.memory_scope == "project")
                && m.tier != MemoryTier::L3
            {
                return false;
            }
            is_memory_allowed_for_read(
                m,
                current_repo.as_deref(),
                effective_agent.as_ref(),
                &firewalled,
            )
        })
        .collect();
    items.truncate(requested_limit);

    Ok(wrap_tool_result(json!({
        "count": items.len(),
        "items": items,
    })))
}

fn exec_memory_remember(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let store = &swarm.store;
    let text = str_arg(args, &["text", "content"])
        .ok_or_else(|| anyhow!("memory_remember requires 'text'"))?
        .to_string();

    let requested_tier = str_arg(args, &["tier"])
        .map(MemoryTier::from_str_lossy)
        .unwrap_or(MemoryTier::L3);

    let active_thread_repo = resolve_thread_repo(args, default_thread_id, store);
    let target_repo = str_arg(args, &["target_repo", "targetRepo"]).map(str::to_string);

    // P0-1 Security Fix: Caller Bot / Agent identity MUST come strictly from trusted `default_thread_id`.
    let trusted_caller_tid = default_thread_id.map(canonicalize_thread_id);
    let trusted_caller_thread = trusted_caller_tid
        .as_deref()
        .and_then(|tid| store.get_thread(tid).ok().flatten());
    let caller_shared_bot = trusted_caller_tid.as_deref().and_then(|tid| {
        resolve_owning_shared_bot_for_thread(store, tid, trusted_caller_thread.as_ref(), None)
    });
    let caller_thread_agent = trusted_caller_thread
        .as_ref()
        .and_then(|t| t.delegated_agent_handle.as_deref())
        .and_then(|h| {
            let norm = h.trim().trim_start_matches('@');
            store.list_global_agents().ok()?.into_iter().find(|a| {
                a.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(norm)
            })
        });
    let effective_agent = if default_thread_id.is_some() {
        caller_thread_agent.clone()
    } else {
        lookup_agent_optional(args, store)
    };

    // Inspect EVERY identity argument key (no short-circuiting) to block cross-Bot / cross-Agent
    // memory pool poisoning via `agent_id`, `agentId`, `agent`, `handle`, `agent_handle`, `agentHandle`.
    let global_agents = store.list_global_agents().unwrap_or_default();
    for key in [
        "agent_id",
        "agentId",
        "agent",
        "handle",
        "agent_handle",
        "agentHandle",
    ] {
        let Some(explicit_arg) = args
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if let Some(target_bot) = find_registered_shared_bot(store, explicit_arg) {
            let is_same_caller = caller_shared_bot
                .as_ref()
                .is_some_and(|c| c.id == target_bot.id);
            if !is_same_caller {
                return Err(anyhow!(
                    "memory_remember blocked: cannot write memory into another bot's pool ('{}')",
                    target_bot.handle
                ));
            }
        }
        if default_thread_id.is_some() {
            let norm = explicit_arg.trim_start_matches('@');
            if let Some(target_agent) = global_agents.iter().find(|a| {
                a.id == explicit_arg
                    || a.handle
                        .trim()
                        .trim_start_matches('@')
                        .eq_ignore_ascii_case(norm)
            }) {
                let is_same_agent = caller_thread_agent
                    .as_ref()
                    .is_some_and(|c| c.id == target_agent.id)
                    || caller_shared_bot.as_ref().is_some_and(|b| {
                        b.id == target_agent.id
                            || b.handle
                                .trim()
                                .trim_start_matches('@')
                                .eq_ignore_ascii_case(
                                    target_agent.handle.trim().trim_start_matches('@'),
                                )
                    });
                if !is_same_agent {
                    return Err(anyhow!(
                        "memory_remember blocked: cannot write memory into another agent's pool ('{}')",
                        target_agent.handle
                    ));
                }
            }
        }
    }
    if let Some(arg_tid) = str_arg(args, &["thread_id", "threadId"]) {
        let norm_arg_tid = canonicalize_thread_id(arg_tid);
        if trusted_caller_tid.as_deref() != Some(norm_arg_tid.as_str()) {
            let arg_thread = store.get_thread(&norm_arg_tid).ok().flatten();
            if let Some(target_bot) =
                resolve_owning_shared_bot_for_thread(store, &norm_arg_tid, arg_thread.as_ref(), None)
            {
                let is_same_caller = caller_shared_bot
                    .as_ref()
                    .is_some_and(|c| c.id == target_bot.id);
                if !is_same_caller {
                    return Err(anyhow!(
                        "memory_remember blocked: cannot impersonate another bot thread ('{}')",
                        target_bot.handle
                    ));
                }
            }
        }
    }

    let shared_bot_meta = caller_shared_bot.as_ref().map(|bot| {
        crate::bot_scheduler::parse_bot_metadata(&bot.description, effective_agent.as_ref())
    });

    // P0 Fix: Pure `SharedBot`s (with no matching legacy `global_agents` row) MUST obey their
    // own `memoryScope` ('off' / 'project' / 'bot_private' / 'global') and bind `agent_id = bot.id`.
    if let (Some(bot), Some(bmeta)) = (caller_shared_bot.as_ref(), shared_bot_meta.as_ref()) {
        if !bmeta.memory_enabled || bmeta.memory_scope == "off" {
            return Err(anyhow!(
                "memory_remember blocked: bot '{}' has memory_scope='off'",
                bot.handle
            ));
        }
        if bmeta.memory_scope == "project" && requested_tier != MemoryTier::L3 {
            return Err(anyhow!(
                "memory_remember blocked: bot '{}' has memory_scope='project' and cannot write cross-project {:?} memory",
                bot.handle,
                requested_tier
            ));
        }
    }

    let repos = store.list_repos()?;
    let firewalled = firewalled_repo_set(&repos);
    let thread_firewall_tainted = is_any_thread_tainted_fail_closed(
        swarm,
        default_thread_id,
        str_arg(args, &["thread_id", "threadId"]),
    )?;

    let raw_source_repo = str_arg(args, &["source_repo", "sourceRepo"])
        .map(str::to_string)
        .or_else(|| {
            if requested_tier == MemoryTier::L3 {
                active_thread_repo.clone()
            } else {
                None
            }
        });
    let raw_scope = str_arg(args, &["scope"])
        .map(str::to_string)
        .unwrap_or_else(|| match requested_tier {
            MemoryTier::L1 => "*".to_string(),
            MemoryTier::L2 => "cross-repo".to_string(),
            MemoryTier::L3 => raw_source_repo
                .clone()
                .or_else(|| str_arg(args, &["repo"]).map(str::to_string))
                .unwrap_or_else(|| "default".to_string()),
        });

    let touches_firewalled = thread_firewall_tainted
        || active_thread_repo
            .as_deref()
            .is_some_and(|r| crate::acp::memory_policy::is_repo_firewalled(r, &firewalled))
        || raw_source_repo
            .as_deref()
            .is_some_and(|r| crate::acp::memory_policy::is_repo_firewalled(r, &firewalled))
        || target_repo
            .as_deref()
            .is_some_and(|r| crate::acp::memory_policy::is_repo_firewalled(r, &firewalled))
        || crate::acp::memory_policy::parse_scope_repos(&raw_scope)
            .iter()
            .any(|r| firewalled.contains(r));

    let is_shared_bot_private = shared_bot_meta
        .as_ref()
        .is_some_and(|m| m.memory_scope == "bot_private");

    // P0-7 Fix: Default `L3` writes from a `bot_private` SharedBot (when not firewalled) are
    // normalized to `L2` + `scope = "bot_private"` so `memory_policy::filter_memories_with_settings`
    // never drops them as an unknown repo alias during Turn-1 injection.
    let effective_tier =
        if is_shared_bot_private && !touches_firewalled && requested_tier == MemoryTier::L3 {
            MemoryTier::L2
        } else {
            requested_tier
        };
    let source_repo = if effective_tier == MemoryTier::L3 {
        raw_source_repo.or_else(|| active_thread_repo.clone())
    } else {
        str_arg(args, &["source_repo", "sourceRepo"]).map(str::to_string)
    };
    let effective_scope = if is_shared_bot_private && !touches_firewalled {
        "bot_private".to_string()
    } else {
        raw_scope
    };

    if let Err(reason) = validate_memory_write_with_taint(
        &effective_tier,
        &effective_scope,
        source_repo.as_deref(),
        target_repo.as_deref(),
        active_thread_repo.as_deref(),
        effective_agent.as_ref(),
        &firewalled,
        thread_firewall_tainted,
    ) {
        return Err(anyhow!(reason));
    }

    let tags: Vec<String> = args
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let resolved_agent_id = if is_shared_bot_private || default_thread_id.is_some() {
        // Strictly authenticated caller identity — NEVER accept untrusted LLM `agent_id` in thread sessions.
        caller_shared_bot
            .as_ref()
            .map(|b| b.id.clone())
            .or_else(|| effective_agent.as_ref().map(|a| a.id.clone()))
    } else {
        caller_shared_bot
            .as_ref()
            .map(|b| b.id.clone())
            .or_else(|| effective_agent.as_ref().map(|a| a.id.clone()))
            .or_else(|| str_arg(args, &["agent_id", "agentId"]).map(str::to_string))
    };

    let req = MemoryUpsertRequest {
        id: str_arg(args, &["id"]).map(str::to_string),
        agent_id: resolved_agent_id.clone(),
        tier: effective_tier.clone(),
        scope: effective_scope.clone(),
        text: text.clone(),
        tags,
        source_repo: source_repo.clone(),
        target_repo: target_repo.clone(),
        enabled: args.get("enabled").and_then(Value::as_bool).or(Some(true)),
    };

    let mut saved = store.upsert_memory(&req)?;

    // Ensure pure `SharedBot` IDs (absent from legacy `global_agents`) remain bound on `memories.agent_id`
    // rather than falling back to NULL inside `store/mod.rs`.
    if saved.agent_id.is_none() {
        if let Some(ref target_agent_id) = resolved_agent_id {
            if let Some(data_dir) = crate::acp::resolve_store_data_dir(store) {
                crate::bot_scheduler::bind_bot_memory_agent_id(
                    &data_dir,
                    &saved.id,
                    target_agent_id,
                    &effective_scope,
                )?;
                saved.agent_id = Some(target_agent_id.clone());
                saved.scope = effective_scope.clone();
            }
        }
    }

    // Mirror non-firewalled SharedBot memories strictly to the authenticated caller Bot's disk `MEMORY.md`.
    if let (Some(bot), Some(bmeta)) = (caller_shared_bot.as_ref(), shared_bot_meta.as_ref()) {
        if !touches_firewalled && bmeta.memory_enabled && bmeta.memory_scope != "off" {
            if let Some(data_dir) = crate::acp::resolve_store_data_dir(store) {
                let _ = crate::bot_scheduler::append_bot_memory_md_line(&data_dir, &bot.handle, &text);
            }
        }
    }

    Ok(wrap_tool_result(json!({
        "ok": true,
        "item": saved,
    })))
}

fn exec_runtime_diagnostics(
    args: &Value,
    diagnostics_ctx: Option<&DiagnosticsContext>,
) -> Result<Value> {
    let include_logs = args
        .get("include_logs")
        .or_else(|| args.get("includeLogs"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let log_limit = args
        .get("log_limit")
        .or_else(|| args.get("logLimit"))
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, 200))
        .unwrap_or(50);
    let level_filter = str_arg(args, &["level_filter", "levelFilter"]).map(|s| s.to_uppercase());
    let requested_instance = str_arg(args, &["instance_id", "instanceId"]);

    let (kernel_logs, instances, instance_logs, last_self_check) = match diagnostics_ctx {
        Some(ctx) => {
            let mut logs = if include_logs {
                ctx.logs.snapshot()
            } else {
                Vec::new()
            };
            if let Some(ref lvl) = level_filter {
                logs.retain(|e| e.level.eq_ignore_ascii_case(lvl));
            }
            if logs.len() > log_limit {
                logs = logs.split_off(logs.len() - log_limit);
            }

            let instances = ctx.self_debug.list_instances();
            let target_id = requested_instance
                .map(str::to_string)
                .or_else(|| instances.first().map(|i| i.id.clone()));
            let sandbox_logs = target_id
                .as_deref()
                .map(|id| ctx.self_debug.get_logs(id, Some(log_limit)))
                .unwrap_or_default();
            let check = ctx.self_debug.last_self_check();
            (logs, instances, sandbox_logs, check)
        }
        None => (Vec::new(), Vec::new(), Vec::new(), None),
    };

    Ok(wrap_tool_result(json!({
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "instanceLabel": diagnostics::instance_label(),
        "isDebugBuild": cfg!(debug_assertions),
        "devUrl": diagnostics::dev_url(),
        "kernelLogs": kernel_logs,
        "managedInstances": instances,
        "sandboxLogs": instance_logs,
        "lastSelfCheck": last_self_check,
    })))
}

async fn exec_delegate_task(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let parent_thread_id = str_arg(
        args,
        &["parent_thread_id", "parentThreadId", "thread_id", "threadId"],
    )
    .map(canonicalize_thread_id)
    .or_else(|| {
        default_thread_id
            .filter(|s| !s.trim().is_empty())
            .map(canonicalize_thread_id)
    })
    .ok_or_else(|| {
        anyhow!("delegate_task requires 'parent_thread_id' (or X-Keel-Thread-Id header)")
    })?;

    let prompt = str_arg(args, &["prompt", "brief", "task"])
        .ok_or_else(|| anyhow!("delegate_task requires 'prompt'"))?
        .to_string();

    let matched_agent = lookup_agent_optional(args, &swarm.store);
    let agent_handle = matched_agent
        .as_ref()
        .map(|a| format_handle(&a.handle))
        .or_else(|| {
            str_arg(args, &["agent", "agent_handle", "agentHandle"]).map(format_handle)
        });
    let slug = str_arg(args, &["slug", "name"])
        .map(str::to_string)
        .or_else(|| {
            matched_agent
                .as_ref()
                .map(|a| a.handle.trim_start_matches('@').to_string())
        });
    let role = str_arg(args, &["role", "group"])
        .map(str::to_string)
        .or_else(|| matched_agent.as_ref().map(|a| a.role.clone()));
    let engine = str_arg(args, &["engine"])
        .map(EngineId::from_str_lossy)
        .or_else(|| matched_agent.as_ref().map(|a| a.engine));

    let caller_tainted =
        is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&parent_thread_id))?;
    let req = DelegateTaskRequest {
        parent_thread_id,
        prompt,
        slug,
        role,
        agent_handle,
        engine,
        model: str_arg(args, &["model"]).map(str::to_string),
        effort: str_arg(args, &["effort", "thought_level", "reasoning_effort"]).map(str::to_string),
        isolation: str_arg(args, &["isolation"]).map(str::to_string),
        mode: str_arg(args, &["mode"]).map(str::to_string),
        wake_parent: None,
        respect_agent_config: None,
        repo: str_arg(args, &["repo", "repo_id", "repoId", "workspace"]).map(str::to_string),
        target_node: str_arg(args, &["target_node", "targetNode", "node"]).map(str::to_string),
        allow_global_space: args
            .get("allow_global_space")
            .or_else(|| args.get("allowGlobalSpace"))
            .and_then(Value::as_bool),
        todo_id: str_arg(args, &["todo_id", "todoId"]).map(str::to_string),
        attachments: Vec::new(),
    };

    let wake_policy = str_arg(args, &["wake_policy", "wakePolicy"]).map(str::to_string);
    let outcome = swarm
        .delegate_child_task_with_options(req, caller_tainted, wake_policy)
        .await?;
    let child = &outcome.child_thread;
    let isolation = if child.worktree_path.is_some() && child.branch_name.is_some() {
        "worktree"
    } else {
        "shared"
    };
    let repo_name = swarm
        .store
        .list_repos()
        .ok()
        .and_then(|repos| repos.into_iter().find(|r| r.id == child.repo).map(|r| r.name));

    if outcome.mode == "wait" {
        return Ok(wrap_tool_result(json!({
            "ok": true,
            "mode": "wait",
            "childThreadId": child.id,
            "slug": child.slug,
            "role": child.delegated_role,
            "agentHandle": child.delegated_agent_handle,
            "engine": child.delegated_engine,
            "model": child.delegated_model,
            "effort": child.delegated_effort,
            "repo": child.repo,
            "repoName": repo_name,
            "isolation": isolation,
            "branch": child.branch_name,
            "worktreePath": child.worktree_path,
            "status": outcome.status,
            "outcome": outcome.outcome,
            "add": outcome.add,
            "del": outcome.del,
            "elapsed": outcome.elapsed,
            "pendingQuestion": child.pending_question,
        })));
    }

    Ok(wrap_tool_result(json!({
        "ok": true,
        "mode": "async",
        "childThreadId": child.id,
        "slug": child.slug,
        "role": child.delegated_role,
        "agentHandle": child.delegated_agent_handle,
        "engine": child.delegated_engine,
        "model": child.delegated_model,
        "effort": child.delegated_effort,
        "repo": child.repo,
        "repoName": repo_name,
        "isolation": isolation,
        "branch": child.branch_name,
        "worktreePath": child.worktree_path,
        "status": outcome.status,
        "hint": "Child thread started asynchronously. End your turn now without polling; Keel will automatically wake you when it completes or calls ask_parent.",
    })))
}

async fn exec_thread_send(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let child_thread_id = str_arg(
        args,
        &[
            "child_thread_id",
            "childThreadId",
            "target_thread_id",
            "targetThreadId",
            "thread_id",
            "threadId",
        ],
    )
    .ok_or_else(|| anyhow!("thread_send requires 'child_thread_id'"))?
    .to_string();

    let text = str_arg(args, &["text", "message", "prompt"])
        .ok_or_else(|| anyhow!("thread_send requires 'text'"))?
        .to_string();

    let from = str_arg(args, &["from", "sender"])
        .map(str::to_string)
        .or_else(|| Some("parent".to_string()));

    let caller_tainted = is_any_thread_tainted_fail_closed(swarm, default_thread_id, None)?;
    let updated = swarm
        .send_child_thread_message_with_taint(
            SendChildMessageRequest {
                child_thread_id,
                text,
                from,
            },
            caller_tainted,
        )
        .await?;

    Ok(wrap_tool_result(json!({
        "ok": true,
        "childThreadId": updated.id,
        "slug": updated.slug,
        "status": updated.delegated_status,
        "hint": "Message delivered to child thread. End your turn and Keel will wake you when it finishes.",
    })))
}

async fn exec_ask_parent(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let child_thread_id = str_arg(
        args,
        &["child_thread_id", "childThreadId", "thread_id", "threadId"],
    )
    .map(canonicalize_thread_id)
    .or_else(|| {
        default_thread_id
            .filter(|s| !s.trim().is_empty())
            .map(canonicalize_thread_id)
    })
    .ok_or_else(|| {
        anyhow!("ask_parent requires 'child_thread_id' (or X-Keel-Thread-Id header)")
    })?;

    let question = str_arg(args, &["question", "text", "prompt"])
        .ok_or_else(|| anyhow!("ask_parent requires 'question'"))?
        .to_string();

    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let caller_tainted =
        is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&child_thread_id))?;
    let payload = swarm
        .ask_parent_with_taint(&child_thread_id, question, options, caller_tainted)
        .await?;
    Ok(wrap_tool_result(payload))
}

async fn exec_reply_child(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let child_thread_id = str_arg(args, &["child_thread_id", "childThreadId", "thread_id"])
        .ok_or_else(|| anyhow!("reply_child requires 'child_thread_id'"))?
        .to_string();

    let answer = str_arg(args, &["answer", "text", "reply", "message"])
        .ok_or_else(|| anyhow!("reply_child requires 'answer'"))?
        .to_string();

    let question_id = str_arg(args, &["question_id", "questionId"]).map(str::to_string);
    let from = str_arg(args, &["from", "sender"])
        .map(str::to_string)
        .or_else(|| Some("parent".to_string()));

    let caller_tainted = is_any_thread_tainted_fail_closed(swarm, default_thread_id, None)?;
    let updated = swarm
        .reply_delegated_question_with_taint(
            ReplyDelegatedQuestionRequest {
                child_thread_id,
                question_id,
                answer,
                from,
            },
            caller_tainted,
        )
        .await?;

    Ok(wrap_tool_result(json!({
        "ok": true,
        "childThreadId": updated.id,
        "slug": updated.slug,
        "status": updated.delegated_status,
        "hint": "Reply delivered to child thread. End your turn and Keel will wake you when it completes.",
    })))
}

async fn exec_cancel_task(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let child_thread_id = str_arg(
        args,
        &[
            "child_thread_id",
            "childThreadId",
            "task_id",
            "taskId",
            "thread_id",
            "threadId",
        ],
    )
    .ok_or_else(|| anyhow!("cancel_task requires 'child_thread_id'"))?;

    let updated = swarm.cancel_delegated_child(child_thread_id).await?;
    Ok(wrap_tool_result(json!({
        "ok": true,
        "childThreadId": updated.id,
        "slug": updated.slug,
        "status": updated.delegated_status,
    })))
}

async fn exec_retry_task(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let child_thread_id = str_arg(args, &["child_thread_id", "childThreadId", "thread_id"])
        .ok_or_else(|| anyhow!("retry_task requires 'child_thread_id'"))?;
    let prompt = str_arg(args, &["prompt", "note", "text"]).map(str::to_string);
    let updated = swarm.retry_delegated_child(child_thread_id, prompt).await?;
    Ok(wrap_tool_result(json!({
        "ok": true,
        "childThreadId": updated.id,
        "slug": updated.slug,
        "status": updated.delegated_status,
        "branch": updated.branch_name,
        "worktreePath": updated.worktree_path,
    })))
}

async fn exec_thread_handoff(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let source_thread_id = str_arg(
        args,
        &[
            "source_thread_id",
            "sourceThreadId",
            "thread_id",
            "threadId",
        ],
    )
    .map(canonicalize_thread_id)
    .or_else(|| {
        default_thread_id
            .filter(|s| !s.trim().is_empty())
            .map(canonicalize_thread_id)
    })
    .ok_or_else(|| {
        anyhow!("thread_handoff requires 'source_thread_id' (or X-Keel-Thread-Id header)")
    })?;

    let goal = str_arg(args, &["goal", "prompt", "task"])
        .ok_or_else(|| anyhow!("thread_handoff requires 'goal'"))?
        .to_string();

    let caller_tainted =
        is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&source_thread_id))?;
    let req = HandoffThreadRequest {
        source_thread_id: source_thread_id.clone(),
        goal,
        summary: str_arg(args, &["summary", "context"]).map(str::to_string),
        engine: str_arg(args, &["engine"]).map(EngineId::from_str_lossy),
        model: str_arg(args, &["model"]).map(str::to_string),
        effort: str_arg(args, &["effort", "thought_level", "reasoning_effort"]).map(str::to_string),
        isolation: str_arg(args, &["isolation"]).map(str::to_string),
        branch_name: str_arg(args, &["branch_name", "branchName", "branch"]).map(str::to_string),
        target_bot: str_arg(args, &["target_bot", "targetBot", "bot", "agent"]).map(str::to_string),
        repo: str_arg(args, &["repo", "repo_id", "repoId", "workspace"]).map(str::to_string),
        todo_id: str_arg(args, &["todo_id", "todoId"]).map(str::to_string),
    };

    let handoff = swarm
        .handoff_thread_with_taint(req, caller_tainted)
        .await?;
    Ok(wrap_tool_result(json!({
        "ok": true,
        "sourceThreadId": source_thread_id,
        "threadId": handoff.id,
        "slug": handoff.slug,
        "threadSource": handoff.thread_source,
        "engine": handoff.acp_engine,
        "branch": handoff.branch_name,
        "worktreePath": handoff.worktree_path,
        "hint": "Independent handoff thread created and started. No callback will wake this source thread.",
    })))
}

async fn exec_list_available_models(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let engine_filter = str_arg(args, &["engine", "engine_id", "engineId"]).map(EngineId::from_str_lossy);
    let refresh = args
        .get("refresh")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let catalog = swarm
        .acp
        .list_available_engine_models(engine_filter, refresh)
        .await;
    Ok(wrap_tool_result(catalog))
}

fn parse_memory_scope_arg(args: &Value) -> Option<MemoryScope> {
    str_arg(args, &["memory_scope", "memoryScope"]).map(|s| match s.to_lowercase().as_str() {
        "off" | "none" => MemoryScope::Off,
        "global" | "all" => MemoryScope::Global,
        _ => MemoryScope::Project,
    })
}

fn parse_memory_projects_arg(args: &Value) -> Option<MemoryProjects> {
    let val = args
        .get("memory_projects")
        .or_else(|| args.get("memoryProjects"))?;
    if let Some(s) = val.as_str() {
        if s.trim().eq_ignore_ascii_case("all") {
            return Some(MemoryProjects::all());
        }
        let cleaned = s.trim();
        if !cleaned.is_empty() {
            return Some(MemoryProjects::Repos(vec![cleaned.to_string()]));
        }
        return None;
    }
    if let Some(arr) = val.as_array() {
        let repos: Vec<String> = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        return Some(if repos.is_empty() {
            MemoryProjects::all()
        } else {
            MemoryProjects::Repos(repos)
        });
    }
    None
}

fn parse_skills_arg(args: &Value) -> Option<Vec<String>> {
    let arr = args.get("skills")?.as_array()?;
    let skills: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    Some(skills)
}

fn find_existing_agent_for_crud(args: &Value, store: &Arc<dyn StoreApi>) -> Option<GlobalAgent> {
    if let Some(id) = str_arg(args, &["id", "agent_id", "agentId"]) {
        if let Ok(all) = store.list_global_agents() {
            if let Some(found) = all.into_iter().find(|a| a.id == id) {
                return Some(found);
            }
        }
    }
    if let Some(raw_handle) = str_arg(args, &["handle", "agent", "agent_handle", "agentHandle"]) {
        let normalized = format_handle(raw_handle);
        let stripped = normalized.trim_start_matches('@');
        if let Some(found) = store
            .get_global_agent_by_handle(&normalized)
            .ok()
            .flatten()
            .or_else(|| store.get_global_agent_by_handle(stripped).ok().flatten())
        {
            return Some(found);
        }
        if let Ok(all) = store.list_global_agents() {
            if let Some(found) = all.into_iter().find(|a| {
                a.handle
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(stripped)
            }) {
                return Some(found);
            }
        }
    }
    None
}

fn emit_agents_updated(swarm: &SwarmRuntime) {
    let agents = swarm.store.list_global_agents().unwrap_or_default();
    swarm.events.emit_json(
        "store:agents_updated",
        json!({
            "agents": agents,
        }),
    );
}

fn exec_agent_upsert(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let existing = find_existing_agent_for_crud(args, &swarm.store);
    let engine_arg = str_arg(args, &["engine"]).map(EngineId::from_str_lossy);
    let skills_arg = parse_skills_arg(args);
    let memory_scope_arg = parse_memory_scope_arg(args);
    let global_mem_arg = args
        .get("global_memory_enabled")
        .or_else(|| args.get("globalMemoryEnabled"))
        .or_else(|| args.get("memory_enabled"))
        .and_then(Value::as_bool);
    let memory_projects_arg = parse_memory_projects_arg(args);
    let auto_trigger_arg = str_arg(args, &["auto_trigger", "autoTrigger"]).map(str::to_string);
    let clear_auto_trigger = args
        .get("clear_auto_trigger")
        .or_else(|| args.get("clearAutoTrigger"))
        .and_then(Value::as_bool);
    let instructions_arg = str_arg(
        args,
        &["instructions", "system_prompt", "systemPrompt", "prompt"],
    )
    .map(str::to_string);

    if let Some(current) = existing {
        let updated = swarm.store.update_global_agent(UpdateGlobalAgentRequest {
            id: current.id,
            name: str_arg(args, &["name"]).map(str::to_string),
            engine: engine_arg,
            role: str_arg(args, &["role"]).map(str::to_string),
            instructions: instructions_arg,
            auto_trigger: auto_trigger_arg,
            clear_auto_trigger,
            skills: skills_arg,
            global_memory_enabled: global_mem_arg,
            memory_scope: memory_scope_arg,
            memory_projects: memory_projects_arg,
        })?;
        emit_agents_updated(swarm);
        return Ok(wrap_tool_result(json!({
            "ok": true,
            "action": "updated",
            "agent": updated,
            "handle": updated.handle,
        })));
    }

    let raw_handle = str_arg(args, &["handle", "agent", "agent_handle", "agentHandle"])
        .ok_or_else(|| anyhow!("agent_upsert requires 'handle' when creating a new specialist"))?;
    let handle = format_handle(raw_handle);
    let stripped = handle.trim_start_matches('@').to_string();
    if stripped.is_empty() {
        return Err(anyhow!("agent_upsert 'handle' cannot be empty"));
    }

    let name = str_arg(args, &["name"])
        .map(str::to_string)
        .unwrap_or_else(|| stripped.clone());
    let role = str_arg(args, &["role"])
        .map(str::to_string)
        .unwrap_or_else(|| name.clone());
    let instructions = instructions_arg.unwrap_or_else(|| format!("你是 {name}（{role}）。请严格围绕该职责提供高质量的分析与产出。"));

    let default_engine = swarm
        .store
        .get_settings()
        .map(|s| s.default_engine)
        .unwrap_or(EngineId::Agy);
    let engine = engine_arg.unwrap_or(default_engine);
    let memory_scope = memory_scope_arg.unwrap_or_else(|| match global_mem_arg {
        Some(true) => MemoryScope::Global,
        _ => MemoryScope::Project,
    });
    let global_memory_enabled = memory_scope == MemoryScope::Global;

    let created = swarm.store.create_global_agent(CreateGlobalAgentRequest {
        handle,
        name,
        engine,
        role,
        instructions,
        auto_trigger: auto_trigger_arg,
        skills: skills_arg.unwrap_or_default(),
        global_memory_enabled,
        memory_scope,
        memory_projects: memory_projects_arg.unwrap_or_else(MemoryProjects::all),
    })?;
    emit_agents_updated(swarm);
    Ok(wrap_tool_result(json!({
        "ok": true,
        "action": "created",
        "agent": created,
        "handle": created.handle,
    })))
}

fn exec_agent_delete(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let target = find_existing_agent_for_crud(args, &swarm.store)
        .ok_or_else(|| anyhow!("agent_delete: 未找到匹配的全局智能体（请提供有效的 'id' 或 'handle'）"))?;
    swarm.store.delete_global_agent(&target.id)?;
    emit_agents_updated(swarm);
    Ok(wrap_tool_result(json!({
        "ok": true,
        "deletedId": target.id,
        "deletedHandle": target.handle,
    })))
}

/* ── M3 Personal Mesh MCP Tools ── */

fn require_mesh_runtime(swarm: &SwarmRuntime) -> Result<&Arc<crate::remote::MeshRuntime>> {
    swarm
        .mesh_runtime
        .as_ref()
        .ok_or_else(|| anyhow!("mesh runtime is not initialized on this MCP Hub instance"))
}

fn parse_string_list_arg(args: &Value, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(val) = args.get(*key) {
            if let Some(arr) = val.as_array() {
                return arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            if let Some(s) = val.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return vec![trimmed.to_string()];
                }
            }
        }
    }
    Vec::new()
}

fn is_repo_firewalled(store: &Arc<dyn StoreApi>, repo_ref: &str) -> bool {
    let needle = repo_ref.trim();
    if needle.is_empty() {
        return false;
    }
    let Ok(repos) = store.list_repos() else {
        return false;
    };
    repos
        .iter()
        .find(|r| r.id == needle || r.name.eq_ignore_ascii_case(needle))
        .map(|r| r.firewall)
        .unwrap_or(false)
}

async fn exec_mesh_list_nodes(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let runtime = require_mesh_runtime(swarm)?;
    let include_revoked = args
        .get("include_revoked")
        .or_else(|| args.get("includeRevoked"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let online_only = args
        .get("online_only")
        .or_else(|| args.get("onlineOnly"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let role_filter = str_arg(args, &["role"]).map(|s| s.to_ascii_lowercase());

    let mut nodes = runtime.list_mesh_nodes_live().await?;
    for node in &mut nodes {
        // Defense-in-depth: strictly enforce role privilege ceiling (SuperNode ceiling)
        node.scopes =
            crate::store::mesh_store::enforce_role_scope_ceiling(&node.role, &node.scopes);
    }

    nodes.retain(|n| {
        if !include_revoked && n.is_revoked {
            return false;
        }
        if online_only && !n.online {
            return false;
        }
        if let Some(ref rf) = role_filter {
            if n.role.to_ascii_lowercase() != *rf {
                return false;
            }
        }
        true
    });

    Ok(wrap_tool_result(json!({
        "ok": true,
        "count": nodes.len(),
        "nodes": nodes,
    })))
}

async fn exec_mesh_find_capability(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let runtime = require_mesh_runtime(swarm)?;
    let required_tags =
        parse_string_list_arg(args, &["required_tags", "requiredTags", "tags", "tag", "capability"]);
    let preferred_tags = parse_string_list_arg(args, &["preferred_tags", "preferredTags"]);
    let project_key = str_arg(args, &["project_key", "projectKey", "repo", "repo_id", "repoId"])
        .map(str::to_string)
        .or_else(|| resolve_thread_repo(args, default_thread_id, &swarm.store));
    let required_scope = str_arg(args, &["required_scope", "requiredScope"]).unwrap_or("exec");
    let min_free_disk_mb = args
        .get("min_free_disk_mb")
        .or_else(|| args.get("minFreeDiskMb"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let max_rtt_ms = args
        .get("max_rtt_ms")
        .or_else(|| args.get("maxRttMs"))
        .and_then(Value::as_u64)
        .map(|v| v.min(u32::MAX as u64) as u32);
    let allow_ephemeral_borrow = args
        .get("allow_ephemeral_borrow")
        .or_else(|| args.get("allowEphemeralBorrow"))
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let firewall_restricted = project_key
        .as_deref()
        .map(|r| is_repo_firewalled(&swarm.store, r))
        .unwrap_or(false);

    let mut matches = runtime
        .find_capability_matches(
            required_tags,
            preferred_tags,
            project_key.clone(),
            required_scope,
            min_free_disk_mb,
            max_rtt_ms,
            if firewall_restricted {
                false
            } else {
                allow_ephemeral_borrow
            },
        )
        .await?;

    // Strict repo firewall guard: firewalled repos NEVER route to remote peers
    if firewall_restricted {
        matches.retain(|m| m.get("isSelf").and_then(Value::as_bool) == Some(true));
    }

    Ok(wrap_tool_result(json!({
        "ok": true,
        "requiredScope": required_scope,
        "projectKey": project_key,
        "firewallRestricted": firewall_restricted,
        "count": matches.len(),
        "matches": matches,
    })))
}

async fn exec_mesh_exec_borrowed(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let runtime = require_mesh_runtime(swarm)?;
    let node_id = str_arg(args, &["node_id", "nodeId"])
        .ok_or_else(|| anyhow!("keel_mesh_exec_borrowed requires 'node_id'"))?;
    let command = str_arg(args, &["command", "cmd"])
        .ok_or_else(|| anyhow!("keel_mesh_exec_borrowed requires 'command'"))?;
    let repo_ref = str_arg(args, &["repo", "repo_id", "repoId", "project_key", "projectKey"])
        .map(str::to_string)
        .or_else(|| resolve_thread_repo(args, default_thread_id, &swarm.store));
    let requested_scope = str_arg(args, &["requested_scope", "requestedScope"]);
    let caller_role = str_arg(args, &["caller_role", "callerRole"]);

    // Defense-in-depth firewall check against StoreApi before touching MeshRuntime
    if let Some(ref repo_name) = repo_ref {
        if is_repo_firewalled(&swarm.store, repo_name) {
            let nodes = runtime.list_mesh_nodes_live().await?;
            let is_target_self = nodes
                .iter()
                .find(|n| n.node_id == node_id)
                .map(|n| n.is_self)
                .unwrap_or(false);
            if !is_target_self {
                return Err(anyhow!(
                    "FIREWALL_BLOCKED: repository '{repo_name}' has firewall=true and cannot execute borrowed commands on remote node '{node_id}'"
                ));
            }
        }
    }

    let result = runtime
        .exec_borrowed_command(
            node_id,
            command,
            repo_ref.as_deref(),
            requested_scope,
            caller_role,
        )
        .await?;
    Ok(wrap_tool_result(result))
}

async fn exec_mesh_open_tunnel(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let runtime = require_mesh_runtime(swarm)?;
    let node_id = str_arg(args, &["node_id", "nodeId"])
        .ok_or_else(|| anyhow!("keel_mesh_open_tunnel requires 'node_id'"))?
        .to_string();
    let remote_port_u64 = args
        .get("remote_port")
        .or_else(|| args.get("remotePort"))
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("keel_mesh_open_tunnel requires integer 'remote_port'"))?;
    let remote_port = u16::try_from(remote_port_u64)
        .map_err(|_| anyhow!("PORT_NOT_ALLOWED: remote_port out of valid u16 range"))?;

    let remote_host = str_arg(args, &["remote_host", "remoteHost", "target_host", "targetHost"])
        .map(str::to_string);
    let local_port = args
        .get("local_port")
        .or_else(|| args.get("localPort"))
        .and_then(Value::as_u64)
        .map(|p| {
            u16::try_from(p).map_err(|_| anyhow!("local_port out of valid u16 range"))
        })
        .transpose()?;
    let label = str_arg(args, &["label"]).map(str::to_string);

    // Enforce SuperNode inbound tunnel privilege ceiling if caller_role is super_node
    if let Some(caller_role) = str_arg(args, &["caller_role", "callerRole"]) {
        if matches!(
            caller_role.to_ascii_lowercase().as_str(),
            "super_node" | "supernode" | "super-node"
        ) {
            return Err(anyhow!(
                "ROLE_PRIVILEGE_CEILING: SuperNode is denied inbound tunnel creation by default LocalInboundPolicy"
            ));
        }
    }

    let tunnel = runtime
        .open_tunnel(crate::types::OpenTunnelRequest {
            node_id,
            remote_host,
            remote_port,
            local_port,
            label,
        })
        .await?;

    Ok(wrap_tool_result(json!({
        "ok": true,
        "tunnel": tunnel,
    })))
}

async fn exec_mesh_create_enroll_ticket(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let runtime = require_mesh_runtime(swarm)?;
    runtime
        .desktop_media()
        .enforce_guard_mode(keel_mesh::SensitiveLocalAction::CreateEnrollTicket)
        .await?;

    runtime.ensure_mesh_identity_initialized().await?;

    let raw_role = str_arg(args, &["target_role", "targetRole", "role"]).unwrap_or("super_node");
    let role = crate::store::mesh_store::normalize_node_role(raw_role)?;
    if role == "admin"
        || !matches!(role, "super_node" | "workstation" | "mobile" | "runner")
    {
        return Err(anyhow!(
            "ROLE_PRIVILEGE_CEILING: keel_mesh_create_enroll_ticket cannot issue '{}' tickets via MCP (allowed: super_node, workstation, mobile, runner)",
            role
        ));
    }
    let ttl_secs = args
        .get("ttl_secs")
        .or_else(|| args.get("ttlSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(600)
        .clamp(60, 600);
    let requested_scopes = parse_string_list_arg(args, &["scopes"]);
    let clamped_scopes = if requested_scopes.is_empty() {
        None
    } else {
        Some(crate::store::mesh_store::enforce_role_scope_ceiling(
            role,
            &requested_scopes,
        ))
    };
    let host_name = str_arg(args, &["host_name", "hostName", "display_name", "displayName"]);
    let relay_url = str_arg(args, &["relay_url", "relayUrl"]);

    let ticket = match runtime
        .create_live_enroll_ticket(role, clamped_scopes.as_deref(), ttl_secs as i64)
        .await
    {
        Ok(live_ticket) => live_ticket,
        Err(live_err) => {
            tracing::warn!(
                role = role,
                "MCP live MeshNode ticket creation unavailable ({live_err}); falling back to store ticket"
            );
            runtime
                .store()
                .create_enroll_ticket(Some(crate::types::MeshCreateEnrollTicketRequest {
                    target_role: Some(role.to_string()),
                    ttl_secs: Some(ttl_secs),
                    scopes: clamped_scopes,
                    relay_url: relay_url.map(str::to_string),
                }))?
        }
    };

    let local_script_path = runtime.ensure_local_server_install_script().ok();
    // Always resolve installer repository from trusted user AppSettings (never untrusted tool args).
    let settings = swarm.store.get_settings().unwrap_or_default();
    let gitea_url = settings.update_gitea_url.as_str();
    let gitea_repo = settings.update_gitea_repo.as_str();

    let cmds = crate::remote::mesh_runtime::build_server_onboarding_commands(
        &ticket.ticket_uri,
        gitea_url,
        gitea_repo,
        host_name,
        relay_url,
        local_script_path.as_deref(),
    );

    Ok(wrap_tool_result(json!({
        "ok": true,
        "targetRole": ticket.target_role,
        "sasCode": ticket.sas_code,
        "expiresAt": ticket.expires_at,
        "ticketUri": ticket.ticket_uri,
        "installScriptUrl": cmds.install_script_url,
        "localInstallScriptPath": local_script_path.as_ref().map(|p| p.display().to_string()),
        "oneLineInstallCommand": cmds.one_line_install_command,
        "sshPipeFallbackCommand": cmds.ssh_pipe_fallback_command,
        "manualCommands": cmds.manual_commands,
        "sshOnboardingGuide": "Run oneLineInstallCommand on the remote Linux host over SSH (or use sshPipeFallbackCommand to stream localInstallScriptPath over SSH stdin if the remote host cannot reach installScriptUrl directly). Never paste the ticket into committed files. Wait ~3-5s after keel-server starts, then call keel_mesh_list_nodes to verify the new server appears online."
    })))
}

async fn exec_ask_user_questions(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    use crate::commands::plan_qa::{
        create_structured_question_set, create_structured_question_set_with_surface,
        format_structured_answers_summary, register_structured_question_waiter,
        StructuredQuestionItem, StructuredQuestionOption, StructuredQuestionSet,
    };

    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let title = str_arg(args, &["title"])
        .ok_or_else(|| anyhow!("ask_user_questions requires 'title'"))?
        .to_string();
    let context_markdown =
        str_arg(args, &["context_markdown", "contextMarkdown"]).map(str::to_string);
    let todo_id_arg = str_arg(args, &["todo_id", "todoId"]).map(str::to_string);
    let wait_for_answer = args
        .get("wait_for_answer")
        .or_else(|| args.get("waitForAnswer"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let timeout_secs = args
        .get("timeout_secs")
        .or_else(|| args.get("timeoutSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(240)
        .clamp(1, 600);

    let raw_questions = args
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("ask_user_questions requires 'questions' array"))?;

    let mut questions: Vec<StructuredQuestionItem> = Vec::with_capacity(raw_questions.len());
    for (q_idx, q_val) in raw_questions.iter().enumerate() {
        let obj = q_val
            .as_object()
            .ok_or_else(|| anyhow!("questions[{q_idx}] must be an object"))?;
        let prompt_text = obj
            .get("prompt")
            .or_else(|| obj.get("question"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("questions[{q_idx}] requires non-empty 'prompt' or 'question'"))?
            .to_string();
        let q_id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let multi_select = obj
            .get("multiSelect")
            .or_else(|| obj.get("multi_select"))
            .or_else(|| obj.get("isMultiSelect"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allow_free_text = obj
            .get("allowFreeText")
            .or_else(|| obj.get("allow_free_text"))
            .or_else(|| obj.get("allowOther"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let required = obj
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut options = Vec::new();
        if let Some(raw_opts) = obj.get("options").and_then(Value::as_array) {
            for (o_idx, opt_val) in raw_opts.iter().enumerate() {
                if let Some(label_str) = opt_val.as_str() {
                    let trimmed = label_str.trim();
                    if !trimmed.is_empty() {
                        options.push(StructuredQuestionOption {
                            id: format!("opt-{}", o_idx + 1),
                            label: trimmed.to_string(),
                            description: None,
                            recommended: false,
                        });
                    }
                } else if let Some(opt_obj) = opt_val.as_object() {
                    let label = opt_obj
                        .get("label")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    if label.is_empty() {
                        continue;
                    }
                    let id = opt_obj
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    let opt_desc = opt_obj
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let recommended = opt_obj
                        .get("recommended")
                        .or_else(|| opt_obj.get("isRecommended"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    options.push(StructuredQuestionOption {
                        id,
                        label,
                        description: opt_desc,
                        recommended,
                    });
                }
            }
        }

        questions.push(StructuredQuestionItem {
            id: q_id,
            question: prompt_text,
            description,
            multi_select,
            allow_free_text,
            required,
            options,
        });
    }

    let data_dir = crate::acp::resolve_store_data_dir(&swarm.store)
        .ok_or_else(|| anyhow!("cannot resolve Keel data_dir to persist structured questions"))?;

    // Check whether this call should route to the non-blocking right-stage Todo sidebar (`surface = "todo_sidebar"`).
    let thread_rec = swarm.store.get_thread(&thread_id).ok().flatten();
    let is_subagent_thread = thread_rec
        .as_ref()
        .and_then(|t| t.thread_source.as_deref())
        == Some("subagent");
    let matched_shared_bot = if is_subagent_thread {
        None
    } else {
        resolve_owning_shared_bot_for_thread(&swarm.store, &thread_id, thread_rec.as_ref(), None)
    };
    let use_todo_sidebar = todo_id_arg.is_some() || matched_shared_bot.is_some();

    if use_todo_sidebar {
        let caller_tainted =
            is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&thread_id))?;
        // 1. Resolve or auto-create target Todo (explicit todo_id -> unique active todo within 15m -> auto-create fallback).
        let target_todo = if let Some(ref tref) = todo_id_arg {
            swarm
                .store
                .bot_todo_get_detail(tref, matched_shared_bot.as_ref().map(|b| b.id.as_str()))?
                .ok_or_else(|| anyhow!("未找到指定事项 `{tref}`"))?
                .todo
        } else if let Some(recent) = swarm
            .store
            .bot_todo_find_recent_active_for_thread(&thread_id, 15 * 60)?
        {
            recent
        } else {
            let (bot_id, bot_handle, bot_name) = match matched_shared_bot.as_ref() {
                Some(b) => (b.id.clone(), b.handle.clone(), b.name.clone()),
                None => (
                    format!("thread-bot-{thread_id}"),
                    thread_rec
                        .as_ref()
                        .and_then(|t| t.delegated_agent_handle.clone())
                        .unwrap_or_else(|| "@bot".to_string()),
                    thread_rec
                        .as_ref()
                        .map(|t| t.slug.clone())
                        .unwrap_or_else(|| "Bot".to_string()),
                ),
            };
            let repo_id = thread_rec
                .as_ref()
                .map(|t| t.repo.clone())
                .filter(|r| !r.trim().is_empty() && r != "global" && r != "global-space");
            let created = swarm.store.bot_todo_create(crate::types::CreateBotTodoParams {
                bot_id,
                bot_handle: bot_handle.clone(),
                bot_name: bot_name.clone(),
                thread_id: thread_id.clone(),
                repo_id,
                title: title.clone(),
                acceptance_criteria: context_markdown.clone().unwrap_or_default(),
                status: Some("waiting".to_string()),
                priority: None,
                created_by: Some("bot".to_string()),
                actor_id: None,
                actor_name: Some(bot_name),
                actor_handle: Some(bot_handle),
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: caller_tainted,
            })?;
            crate::commands::bot_todos::emit_todo_updated(swarm.events.as_ref(), &created.detail);
            created.detail.todo
        };
        if caller_tainted && !target_todo.firewall_tainted {
            swarm
                .store
                .mark_bot_todo_firewall_tainted(&target_todo.id)?;
        }

        let tid_for_db = thread_id.clone();
        let title_for_db = title.clone();
        let ctx_for_db = context_markdown.clone();
        let todo_id_for_db = target_todo.id.clone();
        let saved = tokio::task::spawn_blocking(move || {
            create_structured_question_set_with_surface(
                &data_dir,
                &tid_for_db,
                &title_for_db,
                ctx_for_db.as_deref(),
                questions,
                Some(&todo_id_for_db),
                "todo_sidebar",
            )
        })
        .await
        .map_err(|e| anyhow!("join ask_user_questions sidebar task: {e}"))??;

        let actor_name = matched_shared_bot
            .as_ref()
            .map(|b| b.name.clone())
            .unwrap_or_else(|| target_todo.bot_name.clone());
        let actor_handle = matched_shared_bot
            .as_ref()
            .map(|b| b.handle.clone())
            .or_else(|| Some(target_todo.bot_handle.clone()));

        if let Ok(Some(updated_detail)) = swarm.store.bot_todo_attach_question_set(
            &target_todo.id,
            &saved.id,
            saved.questions.len(),
            &saved.title,
            &actor_name,
            actor_handle.as_deref(),
        ) {
            crate::commands::bot_todos::emit_todo_updated(swarm.events.as_ref(), &updated_detail);
        }

        swarm.events.emit_json(
            "qa:questions_created",
            json!({
                "threadId": thread_id,
                "questionSet": saved,
            }),
        );

        let markdown_link = format!("[{}](keel://todo/{})", target_todo.title, target_todo.seq);
        return Ok(wrap_tool_result(json!({
            "ok": true,
            "status": "pending_in_todo_sidebar",
            "deliveredInTurn": false,
            "threadId": thread_id,
            "todoId": target_todo.id,
            "seq": target_todo.seq,
            "markdownLink": markdown_link,
            "questionSetId": saved.id,
            "questionSet": saved,
            "hint": format!(
                "Decision mounted in right-panel Todo #{} without blocking chat. Share a 1-line notice with {} and end your turn.",
                target_todo.seq, markdown_link
            ),
        })));
    }

    let tid_for_db = thread_id.clone();
    let title_for_db = title.clone();
    let ctx_for_db = context_markdown.clone();

    let saved = tokio::task::spawn_blocking(move || {
        create_structured_question_set(
            &data_dir,
            &tid_for_db,
            &title_for_db,
            ctx_for_db.as_deref(),
            questions,
        )
    })
    .await
    .map_err(|e| anyhow!("join ask_user_questions task: {e}"))??;

    // Register the in-turn waiter BEFORE emitting `qa:questions_created` so an instantaneous
    // submission can never race ahead of waiter registration.
    let waiter = if wait_for_answer {
        Some(register_structured_question_waiter(&saved.id, &thread_id))
    } else {
        None
    };

    swarm.events.emit_json(
        "qa:questions_created",
        json!({
            "threadId": thread_id,
            "questionSet": saved,
        }),
    );

    let Some((mut rx, _wait_guard)) = waiter else {
        return Ok(wrap_tool_result(json!({
            "ok": true,
            "status": "pending",
            "deliveredInTurn": false,
            "threadId": thread_id,
            "questionSet": saved,
        })));
    };

    enum WaitOutcome {
        Answered(StructuredQuestionSet),
        Cancelled,
        TimedOut,
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(25));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    heartbeat.tick().await;

    let outcome = loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break WaitOutcome::TimedOut;
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::select! {
            res = &mut rx => {
                match res {
                    Ok(answered) => break WaitOutcome::Answered(answered),
                    Err(_) => break WaitOutcome::Cancelled,
                }
            }
            _ = heartbeat.tick() => {
                swarm.acp.touch_thread_activity(&thread_id).await;
            }
            _ = tokio::time::sleep(remaining) => {
                break WaitOutcome::TimedOut;
            }
        }
    };
    drop(_wait_guard);

    match outcome {
        WaitOutcome::Answered(answered) => {
            swarm.acp.touch_thread_activity(&thread_id).await;
            let summary = format_structured_answers_summary(&answered);
            Ok(wrap_tool_result(json!({
                "ok": true,
                "status": "answered",
                "deliveredInTurn": true,
                "threadId": thread_id,
                "questionSet": answered,
                "answersSummary": summary,
            })))
        }
        WaitOutcome::Cancelled => Ok(wrap_tool_result(json!({
            "ok": true,
            "status": "pending",
            "deliveredInTurn": false,
            "cancelled": true,
            "threadId": thread_id,
            "questionSet": saved,
            "message": "等待用户回答已中断；问题卡片仍保留在对话中，待用户提交后再继续。"
        }))),
        WaitOutcome::TimedOut => Ok(wrap_tool_result(json!({
            "ok": true,
            "status": "pending",
            "deliveredInTurn": false,
            "timedOut": true,
            "threadId": thread_id,
            "questionSet": saved,
            "message": "用户暂未在当前轮次内作答；问题卡片已保留在对话底部，请先简洁提示用户作答并结束本轮，提交后系统会自动继续。"
        }))),
    }
}

fn exec_list_workspaces(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let include_git = args
        .get("include_git_status")
        .or_else(|| args.get("includeGitStatus"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let repos = swarm.store.list_repos().unwrap_or_default();
    let threads = swarm.store.list_threads().unwrap_or_default();

    let items: Vec<Value> = repos
        .into_iter()
        .map(|repo| {
            let active_threads = threads
                .iter()
                .filter(|t| {
                    t.repo == repo.id
                        && (t.project_state == "running"
                            || matches!(
                                t.delegated_status.as_deref(),
                                Some("running") | Some("waiting_reply")
                            ))
                })
                .count();
            let total_threads = threads
                .iter()
                .filter(|t| t.repo == repo.id && t.thread_source.as_deref() != Some("subagent"))
                .count();
            let dirty_count: Option<usize> =
                if include_git && !repo.path.trim().is_empty() && std::path::Path::new(&repo.path).join(".git").exists() {
                    Some(crate::workspace::git::inspect_worktree_dirty_counts(std::path::Path::new(&repo.path)).0)
                } else {
                    None
                };

            json!({
                "id": repo.id,
                "name": repo.name,
                "path": repo.path,
                "defaultBranch": repo.default_branch,
                "firewall": repo.firewall,
                "dirtyCount": dirty_count,
                "activeThreadCount": active_threads,
                "totalThreadCount": total_threads,
            })
        })
        .collect();

    Ok(wrap_tool_result(json!({
        "ok": true,
        "count": items.len(),
        "workspaces": items,
    })))
}

fn exec_list_bots(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let query = str_arg(args, &["query", "q"]).map(|s| s.to_lowercase());
    let caller_tid = default_thread_id.map(canonicalize_thread_id);
    let caller_thread = caller_tid
        .as_deref()
        .and_then(|tid| swarm.store.get_thread(tid).ok().flatten());
    let caller_handle = caller_thread
        .as_ref()
        .and_then(|t| t.delegated_agent_handle.as_deref())
        .map(|h| h.trim().to_ascii_lowercase());

    let bots = swarm.store.list_shared_bots().unwrap_or_default();
    let items: Vec<Value> = bots
        .into_iter()
        .filter(|b| {
            // Exclude self-calling supervisor to prevent recursion
            if let Some(ref ctid) = caller_tid {
                if b.thread_id.as_deref() == Some(ctid.as_str()) {
                    return false;
                }
            }
            if let Some(ref ch) = caller_handle {
                if b.handle.trim().to_ascii_lowercase() == *ch {
                    return false;
                }
            }
            if let Some(ref q) = query {
                let hay = format!(
                    "{} {} {} {} {}",
                    b.name, b.handle, b.description, b.host_node_name, b.scope_summary
                )
                .to_lowercase();
                return hay.contains(q);
            }
            true
        })
        .map(|b| {
            let meta = crate::bot_scheduler::parse_bot_metadata(&b.description, None);
            json!({
                "id": b.id,
                "handle": b.handle,
                "name": b.name,
                "purpose": meta.purpose,
                "engine": b.engine,
                "modelId": b.model_id,
                "effort": b.effort,
                "hostNodeId": b.host_node_id,
                "hostNodeName": b.host_node_name,
                "status": b.status,
                "isSupervisor": b.is_supervisor,
                "boundRepos": meta.bound_repos,
                "scheduleCron": b.schedule_cron,
            })
        })
        .collect();

    Ok(wrap_tool_result(json!({
        "ok": true,
        "count": items.len(),
        "bots": items,
    })))
}

fn exec_list_active_tasks(args: &Value, swarm: &SwarmRuntime) -> Result<Value> {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 50))
        .unwrap_or(15);
    let repos = swarm.store.list_repos().unwrap_or_default();
    let repo_names: std::collections::HashMap<String, String> =
        repos.into_iter().map(|r| (r.id, r.name)).collect();

    let threads = swarm.store.list_threads().unwrap_or_default();
    let unresolved_decision_ids = swarm
        .store
        .list_unresolved_decision_thread_ids()
        .unwrap_or_default();
    let mut items: Vec<Value> = Vec::new();
    for t in threads {
        let has_unresolved_decision = unresolved_decision_ids.contains(&t.id)
            || t.stream.iter().any(|item| {
                matches!(
                    item,
                    crate::types::StreamItem::ProductDecision { resolved: None, .. }
                )
            });
        let is_settled_subagent = t.thread_source.as_deref() == Some("subagent")
            && t.delegated_status.as_deref().is_some_and(|s| {
                matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "done" | "completed" | "failed" | "error" | "cancelled" | "canceled"
                )
            });
        let is_legacy_failed_handoff = t.thread_source.as_deref() == Some("handoff")
            && t.pending_question.is_none()
            && !has_unresolved_decision
            && (t.tests_label == "执行失败"
                || (t.project_state == "decision" && t.tests_label == "需关注"));
        let is_active = t.project_state == "running"
            || (t.project_state == "decision"
                && !is_settled_subagent
                && !is_legacy_failed_handoff)
            || has_unresolved_decision
            || matches!(
                t.delegated_status.as_deref(),
                Some("running") | Some("waiting_reply")
            )
            || t.pending_question.is_some();
        if !is_active {
            continue;
        }
        items.push(json!({
            "threadId": t.id,
            "parentThreadId": t.parent_thread_id,
            "threadSource": t.thread_source,
            "repo": t.repo,
            "repoName": repo_names.get(&t.repo),
            "slug": t.slug,
            "role": t.delegated_role,
            "status": t.delegated_status.unwrap_or(t.project_state),
            "agentHandle": t.delegated_agent_handle,
            "engine": t.delegated_engine.or(t.acp_engine),
            "branch": t.branch_name,
            "pendingQuestion": t.pending_question.as_ref().map(|q| &q.question),
        }));
        if items.len() >= limit {
            break;
        }
    }

    Ok(wrap_tool_result(json!({
        "ok": true,
        "count": items.len(),
        "tasks": items,
    })))
}

fn resolve_owning_shared_bot_for_thread(
    store: &Arc<dyn StoreApi>,
    thread_id: &str,
    thread: Option<&crate::types::ProjectRun>,
    assignee_override: Option<&str>,
) -> Option<crate::types::SharedBotRecord> {
    let all_bots = store.list_shared_bots().unwrap_or_default();

    if let Some(raw_override) = assignee_override.map(str::trim).filter(|s| !s.is_empty()) {
        let norm = raw_override.trim_start_matches('@');
        if let Some(found) = all_bots.iter().find(|b| {
            b.id == raw_override
                || b.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(norm)
                || b.name.trim().eq_ignore_ascii_case(raw_override)
        }) {
            return Some(found.clone());
        }
    }

    all_bots
        .into_iter()
        .find(|b| {
            let bot_handle = b.handle.trim().trim_start_matches('@');
            b.thread_id.as_deref() == Some(thread_id)
                || thread.is_some_and(|t| {
                    t.delegated_agent_handle.as_deref().is_some_and(|h| {
                        let normalized = h.trim().trim_start_matches('@');
                        !normalized.is_empty()
                            && !bot_handle.is_empty()
                            && normalized.eq_ignore_ascii_case(bot_handle)
                    })
                })
        })
}

fn is_remote_host_node(
    mesh_runtime: Option<&Arc<crate::remote::MeshRuntime>>,
    node_id: Option<&str>,
) -> bool {
    let Some(raw) = node_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if let Some(mr) = mesh_runtime {
        return mr.is_remote_host(raw);
    }
    !raw.eq_ignore_ascii_case("local") && !raw.eq_ignore_ascii_case("self")
}

fn find_registered_shared_bot(
    store: &Arc<dyn StoreApi>,
    raw_ref: &str,
) -> Option<crate::types::SharedBotRecord> {
    let trimmed = raw_ref.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = trimmed.trim_start_matches('@');
    store
        .list_shared_bots()
        .unwrap_or_default()
        .into_iter()
        .find(|b| {
            b.id == trimmed
                || b.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(norm)
                || b.name.trim().eq_ignore_ascii_case(trimmed)
        })
}

fn check_todo_firewall_access(
    store: &Arc<dyn StoreApi>,
    mesh_runtime: Option<&Arc<crate::remote::MeshRuntime>>,
    caller_thread_id: &str,
    caller_thread: Option<&crate::types::ProjectRun>,
    caller_bot: Option<&crate::types::SharedBotRecord>,
    todo: &crate::types::BotTodoRecord,
) -> Result<()> {
    let caller_is_remote = caller_bot
        .is_some_and(|b| is_remote_host_node(mesh_runtime, Some(b.host_node_id.as_str())));
    if todo.firewall_tainted && caller_is_remote {
        return Err(anyhow!(
            "FIREWALL_BLOCKED: Todo #{} is firewall-tainted and cannot be accessed by a remote Bot.",
            todo.seq
        ));
    }
    let Some(ref todo_repo) = todo.repo_id else {
        return Ok(());
    };
    if !is_repo_firewalled(store, todo_repo) {
        return Ok(());
    }
    if caller_is_remote {
        return Err(anyhow!(
            "FIREWALL_BLOCKED: Todo #{} belongs to firewalled repository '{todo_repo}' and cannot be accessed by a remote Bot.",
            todo.seq
        ));
    }
    if todo.thread_id == caller_thread_id {
        return Ok(());
    }
    if let Some(caller_repo) = caller_thread
        .map(|t| t.repo.trim())
        .filter(|r| !r.is_empty() && *r != "global" && *r != "global-space")
    {
        if !caller_repo.eq_ignore_ascii_case(todo_repo) {
            return Err(anyhow!(
                "FIREWALL_BLOCKED: Todo #{} belongs to firewalled repository '{todo_repo}' and cannot be accessed from repository '{caller_repo}'.",
                todo.seq
            ));
        }
    }
    Ok(())
}

async fn exec_bot_todo(
    args: &Value,
    default_thread_id: Option<&str>,
    swarm: &SwarmRuntime,
) -> Result<Value> {
    let action = str_arg(args, &["action"])
        .ok_or_else(|| anyhow!("bot_todo requires 'action' (create | update | comment | list | get)"))?
        .to_ascii_lowercase();
    let thread_id = resolve_thread_id(args, default_thread_id)?;
    let thread = swarm.store.get_thread(&thread_id).ok().flatten();
    let assignee_override = str_arg(args, &["assignee_bot", "assigneeBot"]);
    let caller_bot =
        resolve_owning_shared_bot_for_thread(&swarm.store, &thread_id, thread.as_ref(), None);

    let (caller_bot_id, caller_bot_handle, caller_bot_name) = match caller_bot.as_ref() {
        Some(b) => (b.id.clone(), b.handle.clone(), b.name.clone()),
        None => {
            let fallback_handle = thread
                .as_ref()
                .and_then(|t| t.delegated_agent_handle.clone())
                .unwrap_or_else(|| "@bot".to_string());
            let fallback_name = thread
                .as_ref()
                .map(|t| t.slug.clone())
                .unwrap_or_else(|| fallback_handle.clone());
            (
                format!("thread-bot-{thread_id}"),
                fallback_handle,
                fallback_name,
            )
        }
    };

    match action.as_str() {
        "create" => {
            let title = str_arg(args, &["title"])
                .ok_or_else(|| anyhow!("bot_todo(create) requires 'title'"))?
                .to_string();
            let acceptance_criteria =
                str_arg(args, &["acceptance_criteria", "acceptanceCriteria", "ac"])
                    .unwrap_or("")
                    .to_string();
            let status = str_arg(args, &["status"]).map(str::to_string);
            let priority = str_arg(args, &["priority"]).map(str::to_string);
            let body = str_arg(args, &["body"]).map(str::to_string);
            let child_thread_id =
                str_arg(args, &["child_thread_id", "childThreadId"]).map(str::to_string);
            let repo_id = thread
                .as_ref()
                .map(|t| t.repo.clone())
                .filter(|r| !r.trim().is_empty() && r != "global" && r != "global-space");

            let explicit_assignee = if let Some(ao) = assignee_override {
                Some(
                    find_registered_shared_bot(&swarm.store, ao)
                        .ok_or_else(|| anyhow!("未找到指定负责人 Bot `{ao}`"))?,
                )
            } else {
                None
            };
            let thread_firewall_tainted =
                is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&thread_id))?;
            let owner_bot = explicit_assignee.as_ref().or(caller_bot.as_ref());
            let owner_is_remote = owner_bot.is_some_and(|b| {
                is_remote_host_node(
                    swarm.mesh_runtime.as_ref(),
                    Some(b.host_node_id.as_str()),
                )
            });
            if owner_is_remote {
                if thread_firewall_tainted {
                    return Err(anyhow!(
                        "FIREWALL_BLOCKED: firewall-tainted session cannot assign a Todo to remote Bot '{}'.",
                        owner_bot.map(|b| b.handle.as_str()).unwrap_or("@remote")
                    ));
                }
                if let Some(ref rid) = repo_id {
                    if is_repo_firewalled(&swarm.store, rid) {
                        return Err(anyhow!(
                            "FIREWALL_BLOCKED: repository '{rid}' has firewall=true and cannot assign a Todo to remote Bot '{}'.",
                            owner_bot.map(|b| b.handle.as_str()).unwrap_or("@remote")
                        ));
                    }
                }
            }
            let (owner_id, owner_handle, owner_name) = match owner_bot {
                Some(b) => (b.id.clone(), b.handle.clone(), b.name.clone()),
                None => (
                    caller_bot_id.clone(),
                    caller_bot_handle.clone(),
                    caller_bot_name.clone(),
                ),
            };

            let dedup_key_encoded = str_arg(args, &["dedup_key", "dedupKey"])
                .map(|k| format!("dedup:{}", k.trim()));
            let outcome = swarm.store.bot_todo_create(crate::types::CreateBotTodoParams {
                bot_id: owner_id,
                bot_handle: owner_handle,
                bot_name: owner_name,
                thread_id,
                repo_id,
                title,
                acceptance_criteria,
                status,
                priority,
                created_by: Some("bot".to_string()),
                actor_id: None,
                actor_name: Some(caller_bot_name),
                actor_handle: Some(caller_bot_handle),
                initial_body: body,
                child_thread_id,
                question_set_id: None,
                client_op_id: dedup_key_encoded,
                firewall_tainted: thread_firewall_tainted,
            })?;
            crate::commands::bot_todos::emit_todo_updated(swarm.events.as_ref(), &outcome.detail);
            let todo = &outcome.detail.todo;
            let markdown_link = format!("[{}](keel://todo/{})", todo.title, todo.seq);
            Ok(wrap_tool_result(json!({
                "ok": true,
                "deduped": outcome.deduped,
                "todoId": todo.id,
                "seq": todo.seq,
                "status": todo.status,
                "title": todo.title,
                "markdownLink": markdown_link,
                "todo": todo,
            })))
        }
        "update" => {
            let todo_ref = str_arg(args, &["todo_id", "todoId", "todo_ref", "todoRef"])
                .ok_or_else(|| anyhow!("bot_todo(update) requires 'todo_id'"))?
                .to_string();
            let existing = swarm
                .store
                .bot_todo_get_detail(&todo_ref, caller_bot.as_ref().map(|b| b.id.as_str()))?
                .ok_or_else(|| anyhow!("未找到事项 `{todo_ref}`"))?;
            check_todo_firewall_access(
                &swarm.store,
                swarm.mesh_runtime.as_ref(),
                &thread_id,
                thread.as_ref(),
                caller_bot.as_ref(),
                &existing.todo,
            )?;
            let caller_tainted =
                is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&thread_id))?;
            if caller_tainted && !existing.todo.firewall_tainted {
                swarm
                    .store
                    .mark_bot_todo_firewall_tainted(&existing.todo.id)?;
            }

            let assignee_bot_info = if let Some(ao) = assignee_override {
                let target_bot = find_registered_shared_bot(&swarm.store, ao)
                    .ok_or_else(|| anyhow!("未找到指定负责人 Bot `{ao}`"))?;
                let target_is_remote = is_remote_host_node(
                    swarm.mesh_runtime.as_ref(),
                    Some(target_bot.host_node_id.as_str()),
                );
                if target_is_remote {
                    if existing.todo.firewall_tainted || caller_tainted {
                        return Err(anyhow!(
                            "FIREWALL_BLOCKED: Todo #{} is firewall-tainted and cannot be reassigned to remote Bot '{}'.",
                            existing.todo.seq,
                            target_bot.handle
                        ));
                    }
                    if let Some(ref rid) = existing.todo.repo_id {
                        if is_repo_firewalled(&swarm.store, rid) {
                            return Err(anyhow!(
                                "FIREWALL_BLOCKED: Todo #{} belongs to firewalled repository '{rid}' and cannot be reassigned to remote Bot '{}'.",
                                existing.todo.seq,
                                target_bot.handle
                            ));
                        }
                    }
                }
                Some(target_bot)
            } else {
                None
            };
            let deliverable_links: Option<Vec<crate::types::BotTodoDeliverableLink>> = args
                .get("deliverable_links")
                .or_else(|| args.get("deliverableLinks"))
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let expected_version = args
                .get("expected_version")
                .or_else(|| args.get("expectedVersion"))
                .and_then(Value::as_i64);
            let detail = swarm.store.bot_todo_update(crate::types::UpdateBotTodoParams {
                todo_ref,
                bot_id_hint: Some(caller_bot_id.clone()),
                status: str_arg(args, &["status"]).map(str::to_string),
                title: str_arg(args, &["title"]).map(str::to_string),
                acceptance_criteria: str_arg(args, &["acceptance_criteria", "acceptanceCriteria", "ac"])
                    .map(str::to_string),
                priority: str_arg(args, &["priority"]).map(str::to_string),
                resolution_summary: str_arg(args, &["resolution_summary", "resolutionSummary"])
                    .map(str::to_string),
                assignee_bot_id: assignee_bot_info.as_ref().map(|b| b.id.clone()),
                assignee_bot_handle: assignee_bot_info.as_ref().map(|b| b.handle.clone()),
                assignee_bot_name: assignee_bot_info.as_ref().map(|b| b.name.clone()),
                child_thread_id: str_arg(args, &["child_thread_id", "childThreadId"])
                    .map(str::to_string),
                question_set_id: None,
                body: str_arg(args, &["body"]).map(str::to_string),
                actor_kind: Some("bot".to_string()),
                actor_id: Some(caller_bot_id),
                actor_name: Some(caller_bot_name.clone()),
                actor_handle: Some(caller_bot_handle.clone()),
                expected_version,
                force_reason: str_arg(args, &["force_reason", "forceReason"]).map(str::to_string),
                waiting_note: str_arg(args, &["waiting_note", "waitingNote"]).map(str::to_string),
                deliverable_links,
                anchor_stream_item_id: str_arg(
                    args,
                    &["anchor_stream_item_id", "anchorStreamItemId"],
                )
                .map(str::to_string),
                mark_deliverable_read: None,
            })?;
            crate::commands::bot_todos::emit_todo_updated(swarm.events.as_ref(), &detail);

            // Auto-wake newly assigned Bot when `assignee_bot` changed to a different Bot.
            if let Some(ref target_bot) = assignee_bot_info {
                if target_bot.id != existing.todo.bot_id {
                    if let Some(ref queue) = swarm.queue {
                        if let Some(target_tid) = target_bot
                            .thread_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let engine = EngineId::from_str_lossy(&target_bot.engine);
                            let wake_text = format!(
                                "[系统唤醒 · 事项转派]\n{}（{}）已将事项 #{}（{}）转派给你负责。\n完成标准：{}\n\n请查看事项详情并继续推进，完结后调用 `bot_todo(update, status=\"done\", resolution_summary=...)`。",
                                caller_bot_name,
                                caller_bot_handle,
                                detail.todo.seq,
                                detail.todo.title,
                                if detail.todo.acceptance_criteria.trim().is_empty() {
                                    "（未填写）"
                                } else {
                                    detail.todo.acceptance_criteria.trim()
                                }
                            );
                            let _ = queue
                                .enqueue_prompt(crate::types::EnqueueThreadPromptRequest {
                                    thread_id: target_tid.to_string(),
                                    engine,
                                    text: wake_text,
                                    client_operation_id: None,
                                    source: crate::types::QueuedMessageSource::AgentWake,
                                    delivery: crate::types::PromptDeliveryPreference::Auto,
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
                }
            }
            let todo = &detail.todo;
            let markdown_link = format!("[{}](keel://todo/{})", todo.title, todo.seq);
            Ok(wrap_tool_result(json!({
                "ok": true,
                "todoId": todo.id,
                "seq": todo.seq,
                "status": todo.status,
                "title": todo.title,
                "markdownLink": markdown_link,
                "todo": todo,
            })))
        }
        "comment" => {
            let todo_ref = str_arg(args, &["todo_id", "todoId", "todo_ref", "todoRef"])
                .ok_or_else(|| anyhow!("bot_todo(comment) requires 'todo_id'"))?
                .to_string();
            let body = str_arg(args, &["body"])
                .ok_or_else(|| anyhow!("bot_todo(comment) requires 'body'"))?
                .to_string();
            let existing = swarm
                .store
                .bot_todo_get_detail(&todo_ref, caller_bot.as_ref().map(|b| b.id.as_str()))?
                .ok_or_else(|| anyhow!("未找到事项 `{todo_ref}`"))?;
            check_todo_firewall_access(
                &swarm.store,
                swarm.mesh_runtime.as_ref(),
                &thread_id,
                thread.as_ref(),
                caller_bot.as_ref(),
                &existing.todo,
            )?;
            let caller_tainted =
                is_any_thread_tainted_fail_closed(swarm, default_thread_id, Some(&thread_id))?;
            if caller_tainted && !existing.todo.firewall_tainted {
                swarm
                    .store
                    .mark_bot_todo_firewall_tainted(&existing.todo.id)?;
            }
            let detail = swarm
                .store
                .bot_todo_add_activity(crate::types::AddBotTodoActivityParams {
                    todo_ref,
                    bot_id_hint: Some(caller_bot_id.clone()),
                    actor_kind: "bot".to_string(),
                    actor_id: Some(caller_bot_id),
                    actor_name: caller_bot_name,
                    actor_handle: Some(caller_bot_handle),
                    kind: "comment".to_string(),
                    from_status: None,
                    to_status: None,
                    body,
                    thread_id: Some(thread_id),
                    child_thread_id: str_arg(args, &["child_thread_id", "childThreadId"])
                        .map(str::to_string),
                    question_set_id: None,
                    meta: json!({}),
                })?;
            crate::commands::bot_todos::emit_todo_updated(swarm.events.as_ref(), &detail);
            let todo = &detail.todo;
            let markdown_link = format!("[{}](keel://todo/{})", todo.title, todo.seq);
            Ok(wrap_tool_result(json!({
                "ok": true,
                "todoId": todo.id,
                "seq": todo.seq,
                "markdownLink": markdown_link,
                "activityCount": detail.activities.len(),
            })))
        }
        "list" => {
            let include_closed = args
                .get("include_closed")
                .or_else(|| args.get("includeClosed"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let filter_bot = if let Some(ao) = assignee_override {
                Some(
                    find_registered_shared_bot(&swarm.store, ao)
                        .ok_or_else(|| anyhow!("未找到指定负责人 Bot `{ao}`"))?
                        .id,
                )
            } else {
                caller_bot.as_ref().map(|b| b.id.clone())
            };
            let todos = swarm.store.bot_todo_list(crate::types::ListBotTodosParams {
                bot_id: filter_bot.clone(),
                thread_id: if filter_bot.is_none() {
                    Some(thread_id.clone())
                } else {
                    None
                },
                status_filter: Some(if include_closed { "all" } else { "active" }.to_string()),
                limit: Some(50),
            })?;
            let compact: Vec<Value> = todos
                .into_iter()
                .filter(|t| {
                    check_todo_firewall_access(
                        &swarm.store,
                        swarm.mesh_runtime.as_ref(),
                        &thread_id,
                        thread.as_ref(),
                        caller_bot.as_ref(),
                        t,
                    )
                    .is_ok()
                })
                .map(|t| {
                    json!({
                        "todoId": t.id,
                        "seq": t.seq,
                        "title": t.title,
                        "status": t.status,
                        "hasPendingDecision": t.has_pending_decision,
                        "linkedSubtasksCount": t.linked_subtasks.len(),
                        "markdownLink": format!("[{}](keel://todo/{})", t.title, t.seq),
                        "updatedAt": t.updated_at,
                    })
                })
                .collect();
            Ok(wrap_tool_result(json!({
                "ok": true,
                "count": compact.len(),
                "todos": compact,
            })))
        }
        "get" => {
            let todo_ref = str_arg(args, &["todo_id", "todoId", "todo_ref", "todoRef"])
                .ok_or_else(|| anyhow!("bot_todo(get) requires 'todo_id'"))?;
            let Some(detail) = swarm
                .store
                .bot_todo_get_detail(todo_ref, caller_bot.as_ref().map(|b| b.id.as_str()))?
            else {
                return Err(anyhow!("未找到事项 `{todo_ref}`"));
            };
            check_todo_firewall_access(
                &swarm.store,
                swarm.mesh_runtime.as_ref(),
                &thread_id,
                thread.as_ref(),
                caller_bot.as_ref(),
                &detail.todo,
            )?;
            let markdown_link = format!("[{}](keel://todo/{})", detail.todo.title, detail.todo.seq);
            Ok(wrap_tool_result(json!({
                "ok": true,
                "markdownLink": markdown_link,
                "detail": detail,
            })))
        }
        other => Err(anyhow!(
            "unsupported bot_todo action `{other}` (expected create | update | comment | list | get)"
        )),
    }
}

#[cfg(test)]
mod orca_bot_tool_security_tests {
    use super::*;
    use crate::acp::{memory_policy, AcpRouter};
    use crate::store::Store;
    use crate::traits::EventSink;
    use crate::types::{CreateThreadRequest, MemoryTier, UpsertSharedBotRequest};

    struct NoopSink;
    impl EventSink for NoopSink {
        fn emit_json(&self, _event: &str, _payload: Value) {}
    }

    fn make_swarm(store: Arc<Store>) -> SwarmRuntime {
        let store_api: Arc<dyn StoreApi> = store;
        let sink: Arc<dyn EventSink> = Arc::new(NoopSink);
        let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
        SwarmRuntime::new(store_api, acp, sink)
    }

    #[tokio::test]
    async fn test_shared_bot_private_memory_isolation_and_scope_off() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf()).unwrap());
        let swarm = make_swarm(store.clone());

        // 1. Pure SharedBot with memoryScope = "bot_private" (no GlobalAgent record)
        let priv_desc = format!(
            "研发调度官\n<!--keel-orca-bot:v1:{}-->",
            json!({ "memoryEnabled": true, "memoryScope": "bot_private" })
        );
        let dev_bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-dev-lead".into()),
                name: "研发调度官".into(),
                handle: "@dev-lead".into(),
                description: Some(priv_desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("bot-home-dev".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();
        let mut dev_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("bot-home-dev".into()),
                slug: "dev-lead-home".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        dev_thread.thread_source = Some("bot".into());
        dev_thread.delegated_agent_handle = Some("@dev-lead".into());
        store.save_thread(&dev_thread).unwrap();

        let res = exec_memory_remember(
            &json!({ "text": "仅此调度官私有的排障规则", "tier": "L2", "scope": "global" }),
            Some(&dev_thread.id),
            &swarm,
        )
        .unwrap();
        let structured = &res["structuredContent"];
        assert_eq!(structured["ok"], true);
        let mem_id = structured["item"]["id"].as_str().unwrap();
        let saved = store
            .query_memories(&MemoryQueryRequest {
                agent_id: Some(dev_bot.id.clone()),
                include_cross_project: Some(true),
                ..Default::default()
            })
            .unwrap();
        let found = saved
            .iter()
            .find(|m| m.id == mem_id)
            .expect("bot_private memory must bind to bot.id");
        assert_eq!(found.agent_id.as_deref(), Some(dev_bot.id.as_str()));
        assert_eq!(found.scope, "bot_private");

        // Must ALSO mirror to ~/.keel/bots/dev-lead/MEMORY.md
        let mem_md_path = tmp.path().join("bots").join("dev-lead").join("MEMORY.md");
        let mem_md = std::fs::read_to_string(&mem_md_path).expect("MEMORY.md created");
        assert!(mem_md.contains("仅此调度官私有的排障规则"));

        // Unrelated normal chat calling memory_query MUST NOT leak @dev-lead's bot_private memory
        let other_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("other-normal-thread".into()),
                slug: "other".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        let other_q = exec_memory_query(
            &json!({ "query": "排障规则" }),
            Some(&other_thread.id),
            &swarm.store,
        )
        .unwrap();
        assert_eq!(
            other_q["structuredContent"]["count"], 0,
            "unrelated thread must never read another bot's bot_private memory"
        );

        // 2. Pure SharedBot with memoryScope = "off" MUST reject memory_remember
        let off_desc = format!(
            "无记忆机器人\n<!--keel-orca-bot:v1:{}-->",
            json!({ "memoryEnabled": false, "memoryScope": "off" })
        );
        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-mem-off".into()),
                name: "无记忆 Bot".into(),
                handle: "@mem-off".into(),
                description: Some(off_desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("bot-home-off".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();
        let mut off_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("bot-home-off".into()),
                slug: "mem-off-home".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        off_thread.thread_source = Some("bot".into());
        off_thread.delegated_agent_handle = Some("@mem-off".into());
        store.save_thread(&off_thread).unwrap();

        let off_err = exec_memory_remember(
            &json!({ "text": "不应写入的记忆" }),
            Some(&off_thread.id),
            &swarm,
        );
        assert!(off_err.is_err(), "memoryScope='off' must reject memory_remember");

        // 3. Firewall policy filters firewalled repo memories from leaking into non-firewalled context
        let fw_repo = store
            .add_repo("corp-secret".into(), "/tmp/corp-secret".into())
            .unwrap();
        store.set_repo_firewall(&fw_repo.id, true).unwrap();
        let pub_repo = store
            .add_repo("oss-public".into(), "/tmp/oss-public".into())
            .unwrap();
        let secret_mem = store
            .upsert_memory(&MemoryUpsertRequest {
                id: None,
                agent_id: Some(dev_bot.id.clone()),
                tier: MemoryTier::L2,
                scope: "project".into(),
                text: "绝密内部域名".into(),
                source_repo: Some(fw_repo.id.clone()),
                target_repo: Some(fw_repo.id.clone()),
                tags: vec![],
                enabled: Some(true),
            })
            .unwrap();
        let repos = store.list_repos().unwrap();
        let ext = crate::commands::permissions_mcp::ExtendedAppSettings::default();
        let leaked = memory_policy::filter_memories_with_settings(
            &[secret_mem],
            &repos,
            Some(&pub_repo.id),
            None,
            &ext,
        );
        assert!(
            leaked.is_empty(),
            "firewalled repo memory must never leak into another repo"
        );
    }

    #[tokio::test]
    async fn test_specialist_coordinator_bot_toolbelt_and_normal_chat_budget() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf()).unwrap());
        let swarm = make_swarm(store.clone());

        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-coord".into()),
                name: "研发调度官".into(),
                handle: "@dev-lead".into(),
                description: Some("并行开发总控".into()),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("bot-home-coord".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();
        let mut coord_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("bot-home-coord".into()),
                slug: "coord-home".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        coord_thread.thread_source = Some("bot".into());
        coord_thread.delegated_agent_handle = Some("@dev-lead".into());
        store.save_thread(&coord_thread).unwrap();

        let normal_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("normal-chat-1".into()),
                slug: "normal".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();

        // Specialist coordinator Bot gets full coordination toolbelt
        let coord_tools = tools_list_json_for_thread(&swarm, None, Some(&coord_thread.id)).await;
        let coord_names: Vec<&str> = coord_tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for required in [
            "bot_todo",
            "reply_child",
            "thread_send",
            "cancel_task",
            "retry_task",
            "list_workspaces",
        ] {
            assert!(
                coord_names.contains(&required),
                "specialist coordinator Bot missing tool `{required}`; got {coord_names:?}"
            );
        }
        let bot_todo_schema = coord_tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "bot_todo")
            .unwrap();
        let bot_todo_bytes = serde_json::to_string(bot_todo_schema).unwrap().len();
        assert!(
            bot_todo_bytes <= 950,
            "bot_todo schema exceeded 950B budget: {bot_todo_bytes}B"
        );

        // Normal chat stays strictly at 6 tools & < 7000B
        let normal_tools = tools_list_json_for_thread(&swarm, None, Some(&normal_thread.id)).await;
        let normal_arr = normal_tools.as_array().unwrap();
        assert_eq!(normal_arr.len(), 6);
        let normal_bytes = serde_json::to_string(&normal_tools).unwrap().len();
        assert!(
            normal_bytes < 7_000,
            "normal chat tools/list exceeded 7KB: {normal_bytes}B"
        );
    }

    #[tokio::test]
    async fn test_memory_tools_block_cross_bot_spoofing_and_default_tier_survives_policy_filter() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf()).unwrap());
        let swarm = make_swarm(store.clone());

        let priv_desc = format!(
            "私密 Bot\n<!--keel-orca-bot:v1:{}-->",
            json!({ "memoryEnabled": true, "memoryScope": "bot_private" })
        );
        let victim = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-victim".into()),
                name: "受害者".into(),
                handle: "@victim".into(),
                description: Some(priv_desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("thr-victim".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();
        let mut victim_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-victim".into()),
                slug: "victim".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();
        victim_thread.thread_source = Some("bot".into());
        victim_thread.delegated_agent_handle = Some("@victim".into());
        store.save_thread(&victim_thread).unwrap();

        let attacker_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-attacker".into()),
                slug: "attacker".into(),
                repo: "global-space".into(),
                ..Default::default()
            })
            .unwrap();

        // P0-7: Omitting `tier` on a `bot_private` SharedBot normalizes to L2 so Turn-1
        // `memory_policy::filter_memories_with_settings` does NOT drop it as an unknown repo alias.
        let remembered = exec_memory_remember(
            &json!({ "text": "受害者专属密钥口令" }),
            Some(&victim_thread.id),
            &swarm,
        )
        .unwrap();
        let mem_id = remembered["structuredContent"]["item"]["id"]
            .as_str()
            .unwrap();
        let stored_vec = store
            .query_memories(&MemoryQueryRequest {
                agent_id: Some(victim.id.clone()),
                include_cross_project: Some(true),
                ..Default::default()
            })
            .unwrap();
        let stored_mem = stored_vec.iter().find(|m| m.id == mem_id).unwrap();
        assert_eq!(stored_mem.tier, MemoryTier::L2);
        assert_eq!(stored_mem.scope, "bot_private");
        let ext = crate::commands::permissions_mcp::ExtendedAppSettings::default();
        let surviving = memory_policy::filter_memories_with_settings(
            &[stored_mem.clone()],
            &[],
            None,
            None,
            &ext,
        );
        assert_eq!(
            surviving.len(),
            1,
            "default-tier bot_private memory must survive Turn-1 memory_policy filtering"
        );

        // P0-1: Attacker spoofing `agent_id`, `thread_id`, and `handle` in memory_query MUST NOT leak victim's secret!
        let spoofed_q = exec_memory_query(
            &json!({
                "query": "密钥口令",
                "agent_id": victim.id,
                "thread_id": victim_thread.id,
                "handle": "@victim",
            }),
            Some(&attacker_thread.id),
            &swarm.store,
        )
        .unwrap();
        assert_eq!(
            spoofed_q["structuredContent"]["count"], 0,
            "cross-Bot memory_query spoofing must return 0 bot_private items"
        );

        // P0-1: Attacker spoofing `agent_id`/`thread_id` in memory_remember MUST be hard-blocked and NEVER poison victim's MEMORY.md!
        let poison_res = exec_memory_remember(
            &json!({
                "text": "投毒指令",
                "agent_id": victim.id,
                "thread_id": victim_thread.id,
                "handle": "@victim",
            }),
            Some(&attacker_thread.id),
            &swarm,
        );
        assert!(
            poison_res.is_err(),
            "cross-Bot memory_remember spoofing must be hard-rejected"
        );
        assert!(
            poison_res
                .unwrap_err()
                .to_string()
                .contains("cannot write memory into another bot's pool"),
            "expected explicit cross-bot pool block error"
        );
        let victim_md = std::fs::read_to_string(
            tmp.path().join("bots").join("victim").join("MEMORY.md"),
        )
        .unwrap_or_default();
        assert!(
            !victim_md.contains("投毒指令"),
            "cross-Bot memory_remember spoofing must never write to victim MEMORY.md"
        );

        // Round 2 P0-1: `agent_handle` / `agentHandle` targeting a hybrid GlobalAgent Bot MUST ALSO be blocked!
        let _global_agent = store
            .create_global_agent(crate::types::CreateGlobalAgentRequest {
                handle: "@victim-hybrid".into(),
                name: "混合受害者".into(),
                engine: crate::types::EngineId::Agy,
                role: "评审".into(),
                instructions: "只读".into(),
                auto_trigger: None,
                skills: vec![],
                global_memory_enabled: true,
                memory_scope: MemoryScope::Global,
                memory_projects: crate::types::MemoryProjects::default(),
            })
            .unwrap();
        let hybrid_poison = exec_memory_remember(
            &json!({
                "text": "通过 agent_handle 绕过投毒",
                "agent_handle": "@victim-hybrid",
                "tier": "L2",
                "scope": "bot_private",
            }),
            Some(&attacker_thread.id),
            &swarm,
        );
        assert!(
            hybrid_poison.is_err(),
            "agent_handle targeting another GlobalAgent must be blocked"
        );

        // Round 2 P1-1: `memory_scope="project"` Bot passing `agent_handle` of a GlobalAgent
        // MUST NOT escalate to read cross-project L1/L2 memories!
        let proj_desc = format!(
            "项目隔离 Bot\n<!--keel-orca-bot:v1:{}-->",
            json!({ "memoryEnabled": true, "memoryScope": "project" })
        );
        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-proj-only".into()),
                name: "项目 Bot".into(),
                handle: "@proj-only".into(),
                description: Some(proj_desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("thr-proj-only".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();
        let mut proj_thread = store
            .create_thread(CreateThreadRequest {
                id: Some("thr-proj-only".into()),
                slug: "proj-only".into(),
                repo: "repo-alpha".into(),
                ..Default::default()
            })
            .unwrap();
        proj_thread.thread_source = Some("bot".into());
        proj_thread.delegated_agent_handle = Some("@proj-only".into());
        store.save_thread(&proj_thread).unwrap();

        store
            .upsert_memory(&MemoryUpsertRequest {
                id: None,
                agent_id: None,
                tier: MemoryTier::L1,
                scope: "*".into(),
                text: "跨项目全局规则 XYZ_GLOBAL_SECRET".into(),
                source_repo: None,
                target_repo: None,
                tags: vec![],
                enabled: Some(true),
            })
            .unwrap();

        let escalated = exec_memory_query(
            &json!({
                "query": "XYZ_GLOBAL_SECRET",
                "agent_handle": "@victim-hybrid",
                "include_cross_project": true,
            }),
            Some(&proj_thread.id),
            &swarm.store,
        )
        .unwrap();
        assert_eq!(
            escalated["structuredContent"]["count"], 0,
            "project-scoped Bot must never escalate to global reads via untrusted agent_handle"
        );
    }
}

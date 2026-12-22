use super::*;
use crate::acp::AcpRouter;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpEngineOverride, AgentMemoryItem, AppSettings, CreateGlobalAgentRequest, EngineId,
    GlobalAgent, LivingArtifact, UpdateGlobalAgentRequest,
    MemoryProjects, MemoryQueryRequest, MemoryScope, MemoryUpsertRequest,
    ProjectRun, RepoWorkspace, StreamItem, SwarmBoardPost, SwarmStartRequest, WorkerNode,
    WorkerStatus,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

struct RecordingSink {
    events: Mutex<Vec<(String, Value)>>,
}

impl RecordingSink {
    fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }

    fn snapshot(&self) -> Vec<(String, Value)> {
        self.events.lock().unwrap().clone()
    }
}

impl EventSink for RecordingSink {
    fn emit_json(&self, event: &str, payload: Value) {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
    }
}

struct InMemoryStore {
    settings: Mutex<AppSettings>,
    repos: Mutex<Vec<RepoWorkspace>>,
    threads: Mutex<HashMap<String, ProjectRun>>,
    agents: Mutex<Vec<GlobalAgent>>,
    memories: Mutex<Vec<AgentMemoryItem>>,
}

impl InMemoryStore {
    fn new() -> Self {
        let repos = vec![
            RepoWorkspace {
                id: "keel".to_string(),
                short: "K".to_string(),
                name: "keel".to_string(),
                path: "/tmp/keel".to_string(),
                accent: "var(--accent-ink)".to_string(),
                default_branch: Some("main".to_string()),
                firewall: false,
                created_at: None,
            },
            RepoWorkspace {
                id: "keel-docs".to_string(),
                short: "D".to_string(),
                name: "keel-docs".to_string(),
                path: "/tmp/keel-docs".to_string(),
                accent: "var(--accent-ink)".to_string(),
                default_branch: Some("main".to_string()),
                firewall: true,
                created_at: None,
            },
        ];

        let mut threads = HashMap::new();
        threads.insert(
            "thread-mcp".to_string(),
            ProjectRun {
                id: "thread-mcp".to_string(),
                slug: "mcp-swarm".to_string(),
                title_source: None,
                repo: "keel".to_string(),
                project_state: "chat".to_string(),
                ambient: "emerald".to_string(),
                selected_worker_id: String::new(),
                active_file_idx: 0,
                pr_number: None,
                pr_url: None,
                worktree_path: None,
                branch_name: None,
                acp_session_id: None,
                acp_engine: None,
                parent_thread_id: None,
                thread_source: Some("user".to_string()),
                delegated_role: None,
                delegated_status: None,
                delegated_engine: None,
                delegated_model: None,
                delegated_effort: None,
                delegated_agent_handle: None,
                linked_todo_id: None,
                linked_todo_seq: None,
                pending_question: None,
                tests_label: "—".to_string(),
                tests_log: String::new(),
                swarm_goal: None,
                swarm_board: vec![],
                swarm_snapshots: vec![],
                artifacts: vec![],
                workers: vec![],
                pty_mounted: HashMap::new(),
                pty_logs: HashMap::new(),
                files: vec![],
                notes: vec![],
                stream: vec![],
            },
        );
        threads.insert(
            "thread-fw".to_string(),
            ProjectRun {
                id: "thread-fw".to_string(),
                slug: "private-doc".to_string(),
                title_source: None,
                repo: "keel-docs".to_string(),
                project_state: "chat".to_string(),
                ambient: "emerald".to_string(),
                selected_worker_id: String::new(),
                active_file_idx: 0,
                pr_number: None,
                pr_url: None,
                worktree_path: None,
                branch_name: None,
                acp_session_id: None,
                acp_engine: None,
                parent_thread_id: None,
                thread_source: Some("user".to_string()),
                delegated_role: None,
                delegated_status: None,
                delegated_engine: None,
                delegated_model: None,
                delegated_effort: None,
                delegated_agent_handle: None,
                linked_todo_id: None,
                linked_todo_seq: None,
                pending_question: None,
                tests_label: "—".to_string(),
                tests_log: String::new(),
                swarm_goal: None,
                swarm_board: vec![],
                swarm_snapshots: vec![],
                artifacts: vec![],
                workers: vec![],
                pty_mounted: HashMap::new(),
                pty_logs: HashMap::new(),
                files: vec![],
                notes: vec![],
                stream: vec![],
            },
        );

        let agents = vec![
            GlobalAgent {
                id: "a-reviewer".to_string(),
                handle: "@reviewer".to_string(),
                name: "代码审校".to_string(),
                engine: EngineId::Claude,
                role: "Code & architecture review".to_string(),
                instructions: "SUPER_SECRET_LONG_INSTRUCTIONS_MUST_NOT_LEAK_INTO_COMPACT_ROSTER"
                    .to_string(),
                auto_trigger: None,
                skills: vec!["rust-review".to_string()],
                global_memory_enabled: true,
                memory_scope: MemoryScope::Global,
                memory_projects: MemoryProjects::all(),
                memory_items: vec![],
            },
            GlobalAgent {
                id: "a-designer".to_string(),
                handle: "@designer".to_string(),
                name: "界面设计".to_string(),
                engine: EngineId::Agy,
                role: "UI systems & Geist light aesthetics".to_string(),
                instructions: "DESIGNER_PRIVATE_SYSTEM_PROMPT".to_string(),
                auto_trigger: None,
                skills: vec!["geist-ui".to_string()],
                global_memory_enabled: true,
                memory_scope: MemoryScope::Global,
                memory_projects: MemoryProjects::Repos(vec!["keel".to_string()]),
                memory_items: vec![],
            },
        ];

        Self {
            settings: Mutex::new(AppSettings {
                data_dir: "/tmp/keel-mcp-test".to_string(),
                config_path: "/tmp/keel-mcp-test/config.toml".to_string(),
                ..AppSettings::default()
            }),
            repos: Mutex::new(repos),
            threads: Mutex::new(threads),
            agents: Mutex::new(agents),
            memories: Mutex::new(vec![]),
        }
    }

    fn set_override(&self, engine: EngineId, binary_path: String, extra_args: Vec<String>) {
        let mut s = self.settings.lock().unwrap();
        s.acp_overrides.insert(
            engine.as_str().to_string(),
            AcpEngineOverride {
                engine_id: engine,
                enabled: true,
                binary_path,
                extra_args,
                env: HashMap::new(),
            },
        );
    }
}

impl StoreApi for InMemoryStore {
    fn get_settings(&self) -> Result<AppSettings> {
        Ok(self.settings.lock().unwrap().clone())
    }

    fn list_repos(&self) -> Result<Vec<RepoWorkspace>> {
        Ok(self.repos.lock().unwrap().clone())
    }

    fn get_thread(&self, thread_id: &str) -> Result<Option<ProjectRun>> {
        Ok(self.threads.lock().unwrap().get(thread_id).cloned())
    }

    fn list_threads(&self) -> Result<Vec<ProjectRun>> {
        let map = self.threads.lock().unwrap();
        let mut all: Vec<ProjectRun> = map.values().cloned().collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(all)
    }

    fn list_child_threads(&self, parent_thread_id: &str) -> Result<Vec<ProjectRun>> {
        let map = self.threads.lock().unwrap();
        let mut children: Vec<ProjectRun> = map
            .values()
            .filter(|t| t.parent_thread_id.as_deref() == Some(parent_thread_id))
            .cloned()
            .collect();
        children.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(children)
    }

    fn save_thread(&self, thread: &ProjectRun) -> Result<()> {
        self.threads
            .lock()
            .unwrap()
            .insert(thread.id.clone(), thread.clone());
        Ok(())
    }

    fn append_stream_item(&self, thread_id: &str, item: StreamItem) -> Result<()> {
        if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
            t.stream.push(item);
        }
        Ok(())
    }

    fn publish_artifact(
        &self,
        thread_id: &str,
        artifact: LivingArtifact,
    ) -> Result<LivingArtifact> {
        if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
            t.artifacts.push(artifact.clone());
        }
        Ok(artifact)
    }

    fn post_swarm_board(&self, thread_id: &str, post: SwarmBoardPost) -> Result<SwarmBoardPost> {
        if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
            t.swarm_board.push(post.clone());
        }
        Ok(post)
    }

    fn list_swarm_board(&self, thread_id: &str) -> Result<Vec<SwarmBoardPost>> {
        Ok(self
            .threads
            .lock()
            .unwrap()
            .get(thread_id)
            .map(|t| t.swarm_board.clone())
            .unwrap_or_default())
    }

    fn upsert_worker(&self, thread_id: &str, worker: WorkerNode) -> Result<()> {
        if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
            if let Some(existing) = t.workers.iter_mut().find(|w| w.id == worker.id) {
                *existing = worker;
            } else {
                t.workers.push(worker);
            }
        }
        Ok(())
    }

    fn list_global_agents(&self) -> Result<Vec<GlobalAgent>> {
        Ok(self.agents.lock().unwrap().clone())
    }

    fn get_global_agent_by_handle(&self, handle: &str) -> Result<Option<GlobalAgent>> {
        let needle = handle.trim().trim_start_matches('@').to_lowercase();
        Ok(self
            .agents
            .lock()
            .unwrap()
            .iter()
            .find(|a| a.handle.trim_start_matches('@').to_lowercase() == needle)
            .cloned())
    }

    fn create_global_agent(&self, req: CreateGlobalAgentRequest) -> Result<GlobalAgent> {
        let handle = format!("@{}", req.handle.trim().trim_start_matches('@'));
        let mut guard = self.agents.lock().unwrap();
        if guard
            .iter()
            .any(|a| a.handle.eq_ignore_ascii_case(&handle))
        {
            anyhow::bail!("global agent with handle {handle} already exists");
        }
        let agent = GlobalAgent {
            id: format!("agent-{}", handle.trim_start_matches('@')),
            handle,
            name: req.name,
            engine: req.engine,
            role: req.role,
            instructions: req.instructions,
            auto_trigger: req.auto_trigger,
            skills: req.skills,
            global_memory_enabled: req.memory_scope == MemoryScope::Global,
            memory_scope: req.memory_scope,
            memory_projects: req.memory_projects,
            memory_items: vec![],
        };
        guard.push(agent.clone());
        Ok(agent)
    }

    fn update_global_agent(&self, req: UpdateGlobalAgentRequest) -> Result<GlobalAgent> {
        let mut guard = self.agents.lock().unwrap();
        let existing = guard
            .iter_mut()
            .find(|a| a.id == req.id)
            .ok_or_else(|| anyhow::anyhow!("global agent not found: {}", req.id))?;
        if let Some(name) = req.name {
            existing.name = name;
        }
        if let Some(engine) = req.engine {
            existing.engine = engine;
        }
        if let Some(role) = req.role {
            existing.role = role;
        }
        if let Some(instructions) = req.instructions {
            existing.instructions = instructions;
        }
        if req.clear_auto_trigger.unwrap_or(false) {
            existing.auto_trigger = None;
        } else if let Some(trigger) = req.auto_trigger {
            existing.auto_trigger = if trigger.trim().is_empty() {
                None
            } else {
                Some(trigger)
            };
        }
        if let Some(skills) = req.skills {
            existing.skills = skills;
        }
        if let Some(scope) = req.memory_scope {
            existing.memory_scope = scope;
            existing.global_memory_enabled = existing.memory_scope == MemoryScope::Global;
        } else if let Some(gme) = req.global_memory_enabled {
            existing.global_memory_enabled = gme;
            existing.memory_scope = if gme {
                MemoryScope::Global
            } else {
                MemoryScope::Project
            };
        }
        if let Some(mp) = req.memory_projects {
            existing.memory_projects = mp;
        }
        Ok(existing.clone())
    }

    fn delete_global_agent(&self, agent_id: &str) -> Result<()> {
        self.agents.lock().unwrap().retain(|a| a.id != agent_id);
        Ok(())
    }

    fn query_memories(&self, req: &MemoryQueryRequest) -> Result<Vec<AgentMemoryItem>> {
        let mut list = self.memories.lock().unwrap().clone();
        if let Some(tier) = &req.tier {
            list.retain(|m| &m.tier == tier);
        }
        if let Some(q) = &req.query {
            let needle = q.to_lowercase();
            list.retain(|m| {
                m.text.to_lowercase().contains(&needle)
                    || m.scope.to_lowercase().contains(&needle)
                    || m.tags.iter().any(|t| t.to_lowercase().contains(&needle))
            });
        }
        if let Some(limit) = req.limit {
            list.truncate(limit);
        }
        Ok(list)
    }

    fn upsert_memory(&self, req: &MemoryUpsertRequest) -> Result<AgentMemoryItem> {
        let item = AgentMemoryItem {
            id: req
                .id
                .clone()
                .unwrap_or_else(|| format!("mem-{}", uuid::Uuid::new_v4())),
            agent_id: req.agent_id.clone(),
            tier: req.tier.clone(),
            scope: req.scope.clone(),
            text: req.text.clone(),
            tags: req.tags.clone(),
            source_repo: req.source_repo.clone(),
            target_repo: req.target_repo.clone(),
            enabled: req.enabled.unwrap_or(true),
            created_at: None,
            updated_at: None,
        };
        let mut guard = self.memories.lock().unwrap();
        if let Some(existing) = guard.iter_mut().find(|m| m.id == item.id) {
            *existing = item.clone();
        } else {
            guard.push(item.clone());
        }
        Ok(item)
    }
}

async fn http_request_with_headers(
    port: u16,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    let body_str = body.unwrap_or("");
    let mut raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n"
    );
    if !body_str.is_empty() {
        raw.push_str("Content-Type: application/json\r\n");
        raw.push_str(&format!("Content-Length: {}\r\n", body_str.len()));
    }
    for (name, value) in extra_headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str("\r\n");
    raw.push_str(body_str);

    stream.write_all(raw.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.unwrap();
    let sep = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = std::str::from_utf8(&resp[..sep]).unwrap();
    let status = headers
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let body_out = String::from_utf8_lossy(&resp[sep + 4..]).trim().to_string();
    (status, body_out)
}

async fn http_request(
    port: u16,
    method: &str,
    path: &str,
    thread_header: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let headers = thread_header
        .map(|tid| vec![("X-Keel-Thread-Id", tid)])
        .unwrap_or_default();
    http_request_with_headers(port, method, path, &headers, body).await
}

async fn rpc_call(port: u16, payload: Value, thread_header: Option<&str>) -> (u16, Value) {
    let serialized = serde_json::to_string(&payload).unwrap();
    let (status, body) =
        http_request(port, "POST", "/mcp", thread_header, Some(&serialized)).await;
    let json = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&body).unwrap_or_else(|e| panic!("invalid JSON '{body}': {e}"))
    };
    (status, json)
}

#[tokio::test]
async fn test_mcp_hub_http_health_list_and_all_eight_tools() {
    let store = Arc::new(InMemoryStore::new());
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp, sink.clone()));

    let info = hub.start().await.unwrap();
    assert!(info.running);
    assert!(info.port > 0);
    assert_eq!(info.tools.len(), 31);
    let port = info.port;

    // GET /health
    let (status, health_body) = http_request(port, "GET", "/health", None, None).await;
    assert_eq!(status, 200);
    let health_json: Value = serde_json::from_str(&health_body).unwrap();
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["service"], "keel-orchestrator-mcp");
    assert_eq!(health_json["tools"].as_array().unwrap().len(), 31);

    // MCP server/discover (used by real `agy acp` HTTP MCP probing)
    let (status, disc_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "server/discover"
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(disc_resp["result"]["name"], "keel-orchestrator-mcp");
    assert_eq!(disc_resp["result"]["version"], "0.1.0");

    // MCP initialize
    let (status, init_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26", "clientInfo": { "name": "test" } }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(
        init_resp["result"]["serverInfo"]["name"],
        "keel-orchestrator-mcp"
    );

    // MCP notifications/initialized -> 202 Accepted, empty body
    let (status, notif_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
        None,
    )
    .await;
    assert_eq!(status, 202);
    assert!(notif_resp.is_null());

    // MCP tools/list -> all 9 tools present + compact roster in dispatch_task description
    let (status, list_resp) = rpc_call(
        port,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
    let tool_names: Vec<&str> = tools_arr
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        vec![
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
        ]
    );
    let dispatch_desc = tools_arr[0]["description"].as_str().unwrap();
    assert!(dispatch_desc.contains("@reviewer — 代码审校"));
    assert!(dispatch_desc.contains("@designer — 界面设计"));
    // Progressive disclosure: NEVER dump full instructions into lead agent tool description
    assert!(!dispatch_desc.contains("SUPER_SECRET_LONG_INSTRUCTIONS"));
    assert!(!dispatch_desc.contains("DESIGNER_PRIVATE_SYSTEM_PROMPT"));

    let delegate_desc = tools_arr
        .iter()
        .find(|t| t["name"] == "delegate_task")
        .unwrap()["description"]
        .as_str()
        .unwrap();
    assert!(delegate_desc.contains("conservative / ask first"), "desc={delegate_desc}");
    assert!(delegate_desc.contains("inherit parent"), "desc={delegate_desc}");
    assert!(delegate_desc.contains("@reviewer — 代码审校"));
    assert!(!delegate_desc.contains("SUPER_SECRET_LONG_INSTRUCTIONS"));

    // Test agent_search tool
    let (_, search_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "agent_search",
                "arguments": { "query": "geist" }
            }
        }),
        None,
    )
    .await;
    assert_eq!(search_resp["result"]["structuredContent"]["count"], 1);
    assert_eq!(
        search_resp["result"]["structuredContent"]["agents"][0]["line"],
        "@designer — 界面设计"
    );

    // 1. dispatch_task (using X-Keel-Thread-Id header fallback!)
    let (_, r1) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "dispatch_task",
                "arguments": {
                    "id": "w-backend",
                    "slug": "backend-api",
                    "engine": "CDX",
                    "group": "impl",
                    "stage": 2,
                    "status": "wait",
                    "deps": ["w-spec"]
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(r1["result"]["isError"], false);
    assert_eq!(r1["result"]["structuredContent"]["worker"]["slug"], "backend-api");
    assert_eq!(
        store.get_thread("thread-mcp").unwrap().unwrap().workers.len(),
        1
    );

    // 2. board_post with @mention -> wakes waiting worker w-backend!
    let (_, r2) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "board_post",
                "arguments": {
                    "thread_id": "thread-mcp",
                    "from": "orchestrator",
                    "engine": "AGY",
                    "text": "@backend-api SPEC locked, start implementing MCP handlers."
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(r2["result"]["structuredContent"]["mentions"], json!(["backend-api"]));
    assert_eq!(r2["result"]["structuredContent"]["awakened"], json!(["backend-api"]));
    let updated_worker = &store.get_thread("thread-mcp").unwrap().unwrap().workers[0];
    assert_eq!(updated_worker.status, WorkerStatus::Run);

    // 3. board_read
    let (_, r3) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "board_read",
                "arguments": { "thread_id": "thread-mcp", "limit": 10 }
            }
        }),
        None,
    )
    .await;
    assert_eq!(r3["result"]["structuredContent"]["count"], 1);

    // 4. artifact_publish
    let (_, r4) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "artifact_publish",
                "arguments": {
                    "thread_id": "thread-mcp",
                    "title": "MCP Architecture Diagram",
                    "kind": "diagram",
                    "source": "<svg><rect width='10' height='10'/></svg>"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(
        r4["result"]["structuredContent"]["artifact"]["title"],
        "MCP Architecture Diagram"
    );
    assert_eq!(
        store.get_thread("thread-mcp").unwrap().unwrap().artifacts.len(),
        1
    );

    // 5. request_human_decision
    let (_, r5) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "request_human_decision",
                "arguments": {
                    "thread_id": "thread-mcp",
                    "title": "Expose HTTP SSE in addition to Streamable HTTP?",
                    "options": [
                        { "id": "http_only", "label": "Streamable HTTP only", "primary": true },
                        { "id": "both", "label": "HTTP + SSE" }
                    ]
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(r5["result"]["structuredContent"]["ok"], true);
    let thread_after_dec = store.get_thread("thread-mcp").unwrap().unwrap();
    assert_eq!(thread_after_dec.project_state, "decision");
    assert_eq!(thread_after_dec.stream.len(), 1);

    // 6. task_done
    let (_, r6) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "task_done",
                "arguments": {
                    "thread_id": "thread-mcp",
                    "worker_id": "w-backend",
                    "add": 184,
                    "del": 12,
                    "elapsed": "42s",
                    "summary": "All 8 MCP tools verified."
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(r6["result"]["structuredContent"]["worker"]["status"], "done");
    assert_eq!(r6["result"]["structuredContent"]["worker"]["add"], 184);
    let done_worker = &store.get_thread("thread-mcp").unwrap().unwrap().workers[0];
    assert_eq!(done_worker.status, WorkerStatus::Done);
    assert_eq!(done_worker.add, 184);
    assert_eq!(done_worker.del, 12);

    // 6b. swarm_status reflects updated roster counts & boardCount
    let (_, status_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 151,
            "method": "tools/call",
            "params": {
                "name": "swarm_status",
                "arguments": {}
            }
        }),
        Some("thread-mcp::swarm::coordinator"),
    )
    .await;
    assert_eq!(status_resp["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        status_resp["result"]["structuredContent"]["threadId"],
        "thread-mcp"
    );
    assert_eq!(status_resp["result"]["structuredContent"]["counts"]["done"], 1);
    assert_eq!(status_resp["result"]["structuredContent"]["counts"]["total"], 1);
    assert_eq!(status_resp["result"]["structuredContent"]["boardCount"], 1);

    // 7. memory_remember
    let (_, r7) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "tier": "L2",
                    "scope": "keel -> agy-acp",
                    "text": "agy acp supports both stdio bridge and native http mcpServers",
                    "tags": ["acp", "mcp"],
                    "source_repo": "keel",
                    "target_repo": "agy-acp"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(r7["result"]["structuredContent"]["item"]["tier"], "L2");

    // 8. memory_query
    let (_, r8) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "tools/call",
            "params": {
                "name": "memory_query",
                "arguments": {
                    "query": "mcpServers",
                    "tier": "L2"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(r8["result"]["structuredContent"]["count"], 1);

    // Verify all expected real-time Tauri events were broadcast
    let events = sink.snapshot();
    assert!(events.iter().any(|(n, _)| n == "swarm:worker_update"));
    assert!(events.iter().any(|(n, _)| n == "swarm:board_post"));
    assert!(events.iter().any(|(n, _)| n == "swarm:artifact_published"));
    assert!(events.iter().any(|(n, _)| n == "swarm:decision_requested"));

    hub.stop().await;
}

#[tokio::test]
async fn test_start_swarm_and_steer_worker() {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_swarm_acp.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":req_id,"result":{"protocolVersion":1,"agentCapabilities":{},"agentInfo":{"name":"SwarmMock","version":"1.0"}}}), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":req_id,"result":{"sessionId":"sw-sess-1"}}), flush=True)
    elif method == "session/prompt":
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sw-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Worker completed real ACP turn."}}}}), flush=True)
        print(json.dumps({"jsonrpc":"2.0","id":req_id,"result":{"stopReason":"end_turn"}}), flush=True)
"#,
    )
    .unwrap();

    let store = Arc::new(InMemoryStore::new());
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp, sink.clone()));

    // 1. Default Swarm run (worker_specs: None) launches the Coordinator agent cleanly
    let default_resp = hub
        .start_swarm(SwarmStartRequest {
            thread_id: "thread-mcp".to_string(),
            goal: "Build clipboard history panel and search".to_string(),
            repo_id: Some("keel".to_string()),
            lead_engine: EngineId::Goose,
            worker_specs: None,
        })
        .await
        .unwrap();

    assert_eq!(default_resp.workers.len(), 1);
    assert_eq!(default_resp.workers[0].slug, "coordinator");
    assert_eq!(default_resp.workers[0].id, "w-coordinator");
    assert_eq!(default_resp.board.len(), 1);
    assert_eq!(default_resp.board[0].from, "coordinator");

    // Idempotency guard: rapid duplicate call with the same goal returns cached run without duplicating cards/posts
    let dup_resp = hub
        .start_swarm(SwarmStartRequest {
            thread_id: "thread-mcp".to_string(),
            goal: "Build clipboard history panel and search".to_string(),
            repo_id: Some("keel".to_string()),
            lead_engine: EngineId::Goose,
            worker_specs: None,
        })
        .await
        .unwrap();
    assert_eq!(dup_resp.run_id, default_resp.run_id);

    match &default_resp.auto_summary {
        StreamItem::AutoSummary {
            headline, steps, ..
        } => {
            for forbidden in ["SPEC", "挂载", "MCP Hub", "ACP", "Worktree"] {
                assert!(!headline.contains(forbidden));
                for step in steps {
                    assert!(!step.tag.contains(forbidden));
                    assert!(!step.summary.contains(forbidden));
                }
            }
        }
        other => panic!("expected AutoSummary, got {other:?}"),
    }

    // Wait briefly for the Coordinator to finish, finalize AutoSummary in-place, and emit final stream item
    for _ in 0..60 {
        let t = store.get_thread("thread-mcp").unwrap().unwrap();
        let has_summary_reply = t.stream.iter().any(|s| matches!(s, StreamItem::Assistant { .. }));
        if t.workers.iter().all(|w| w.status == WorkerStatus::Done) && has_summary_reply {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let after_coord = store.get_thread("thread-mcp").unwrap().unwrap();
    assert_eq!(
        after_coord
            .stream
            .iter()
            .filter(|s| matches!(s, StreamItem::AutoSummary { .. }))
            .count(),
        1,
        "must have exactly ONE deduplicated AutoSummary updated in-place"
    );
    assert!(
        after_coord
            .stream
            .iter()
            .any(|s| matches!(s, StreamItem::Assistant { text, .. } if text.contains("Worker completed real ACP turn"))),
        "Coordinator final reply must be appended to thread stream"
    );
    let evs_after_coord = sink.snapshot();
    assert!(evs_after_coord.iter().any(|(n, _)| n == "swarm:summary_update"));
    assert!(evs_after_coord.iter().any(|(n, _)| n == "swarm:stream_item"));

    // 2. Explicit 2-node DAG (Wave 1 + dependent Wave 2 review) resets prior completed workers cleanly
    let dag_resp = hub
        .start_swarm(SwarmStartRequest {
            thread_id: "thread-mcp".to_string(),
            goal: "Audit clipboard lock safety".to_string(),
            repo_id: Some("keel".to_string()),
            lead_engine: EngineId::Goose,
            worker_specs: Some(vec![
                crate::types::SwarmWorkerSpec {
                    slug: "core-impl".to_string(),
                    engine: EngineId::Goose,
                    group: "核心实现".to_string(),
                    stage: 2,
                    deps: vec![],
                    prompt: "Implement lock guard".to_string(),
                },
                crate::types::SwarmWorkerSpec {
                    slug: "cross-review".to_string(),
                    engine: EngineId::Goose,
                    group: "交叉验收".to_string(),
                    stage: 3,
                    deps: vec!["core-impl".to_string()],
                    prompt: "Review lock guard".to_string(),
                },
            ]),
        })
        .await
        .unwrap();

    assert_eq!(dag_resp.workers.len(), 2);

    // Wait briefly for wave-1 worker & wave-2 reviewer to complete via real mock ACP
    for _ in 0..60 {
        let t = store.get_thread("thread-mcp").unwrap().unwrap();
        if t.workers.len() == 2 && t.workers.iter().all(|w| w.status == WorkerStatus::Done) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let thread = store.get_thread("thread-mcp").unwrap().unwrap();
    assert_eq!(thread.workers.len(), 2);

    // 3. Interactive board @mention from "You" routes instruction to mentioned worker & posts reply
    let board_len_before = store.list_swarm_board("thread-mcp").unwrap().len();
    let mention_post = hub
        .post_board(
            "thread-mcp",
            "You".to_string(),
            EngineId::Goose,
            "@cross-review Double check lock ordering".to_string(),
        )
        .await
        .unwrap();
    assert!(mention_post.text.contains("@cross-review"));

    for _ in 0..60 {
        let posts = store.list_swarm_board("thread-mcp").unwrap();
        if posts.len() >= board_len_before + 2
            && posts
                .last()
                .is_some_and(|p| p.from == "cross-review")
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    let posts_after_mention = store.list_swarm_board("thread-mcp").unwrap();
    assert!(
        posts_after_mention.len() >= board_len_before + 2,
        "expected user post + worker reply on shared board"
    );
    assert_eq!(
        posts_after_mention
            .iter()
            .filter(|p| p.id == mention_post.id)
            .count(),
        1,
        "user board post must never be duplicated"
    );
    assert!(posts_after_mention
        .iter()
        .skip(board_len_before + 1)
        .any(|p| p.from == "cross-review"));

    // 4. Direct steer_worker still works cleanly
    let steer_post = hub
        .steer_worker("thread-mcp", "cross-review", "Prioritize lock safety audit")
        .await
        .unwrap();
    assert!(steer_post.text.contains("@cross-review"));
}

#[tokio::test]
async fn test_stdio_bridge_binary_forwards_to_live_mcp_hub() {
    let Some(bridge_path) = find_bridge_binary() else {
        eprintln!("Skipping bridge binary E2E test: keel-mcp-bridge not yet built");
        return;
    };

    let store = Arc::new(InMemoryStore::new());
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp, sink.clone()));
    let info = hub.start().await.unwrap();

    let mut child = tokio::process::Command::new(&bridge_path)
        .env("KEEL_MCP_URL", &info.url)
        .env("KEEL_THREAD_ID", "thread-mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();

    // Send initialize, notification (no reply expected), tools/list, and tools/call (using KEEL_THREAD_ID)
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\"}}\n",
        )
        .await
        .unwrap();
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
        .await
        .unwrap();
    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n")
        .await
        .unwrap();
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"board_post\",\"arguments\":{\"from\":\"bridge-worker\",\"engine\":\"AGY\",\"text\":\"@reviewer bridge check ok\"}}}\n",
        )
        .await
        .unwrap();
    stdin.flush().await.unwrap();
    drop(stdin);

    let line1 = lines.next_line().await.unwrap().unwrap();
    let msg1: Value = serde_json::from_str(&line1).unwrap();
    assert_eq!(msg1["id"], 1);
    assert_eq!(msg1["result"]["serverInfo"]["name"], "keel-orchestrator-mcp");

    let line2 = lines.next_line().await.unwrap().unwrap();
    let msg2: Value = serde_json::from_str(&line2).unwrap();
    assert_eq!(msg2["id"], 2);
    let tool_names: Vec<&str> = msg2["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "artifact_publish",
        "memory_query",
        "memory_remember",
        "ask_user_questions",
        "delegate_task",
        "thread_handoff",
        "runtime_diagnostics",
    ] {
        assert!(
            tool_names.contains(&expected),
            "expected scoped tool '{expected}' in bridge tools/list, got: {tool_names:?}"
        );
    }
    assert!(
        !tool_names.contains(&"dispatch_task"),
        "normal thread via KEEL_THREAD_ID should receive scoped tools, got: {tool_names:?}"
    );

    let line3 = lines.next_line().await.unwrap().unwrap();
    let msg3: Value = serde_json::from_str(&line3).unwrap();
    assert_eq!(msg3["id"], 3);
    assert_eq!(msg3["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        msg3["result"]["structuredContent"]["mentions"],
        json!(["reviewer"])
    );
    assert_eq!(store.list_swarm_board("thread-mcp").unwrap().len(), 1);

    let _ = child.wait().await;
    hub.stop().await;
}

#[tokio::test]
async fn test_stdio_bridge_returns_jsonrpc_error_when_hub_unreachable() {
    let Some(bridge_path) = find_bridge_binary() else {
        eprintln!("Skipping unreachable bridge test: keel-mcp-bridge not yet built");
        return;
    };

    // Reserve and immediately release an ephemeral port so connection is refused
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut child = tokio::process::Command::new(&bridge_path)
        .env("KEEL_MCP_URL", format!("http://127.0.0.1:{dead_port}/mcp"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();

    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"tools/list\"}\n")
        .await
        .unwrap();
    stdin.flush().await.unwrap();
    drop(stdin);

    let line = lines.next_line().await.unwrap().unwrap();
    let msg: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(msg["id"], 99);
    assert_eq!(msg["error"]["code"], -32000);

    let _ = child.wait().await;
}

#[tokio::test]
async fn test_compact_roster_caps_at_20_and_agent_search_finds_overflow() {
    let store = Arc::new(InMemoryStore::new());
    {
        let mut agents = store.agents.lock().unwrap();
        agents.clear();
        for idx in 1..=25 {
            agents.push(GlobalAgent {
                id: format!("a-{idx}"),
                handle: format!("@spec-{idx}"),
                name: format!("专职助手 {idx}"),
                engine: EngineId::Agy,
                role: format!("Domain {idx}"),
                instructions: format!("PRIVATE_PROMPT_{idx}"),
                auto_trigger: None,
                skills: vec![],
                global_memory_enabled: false,
                memory_scope: MemoryScope::Project,
                memory_projects: MemoryProjects::all(),
                memory_items: vec![],
            });
        }
    }

    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store, acp, sink));
    let info = hub.start().await.unwrap();

    let (_, list_resp) = rpc_call(
        info.port,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        None,
    )
    .await;
    let desc = list_resp["result"]["tools"][0]["description"]
        .as_str()
        .unwrap();
    assert!(desc.contains("@spec-1 — 专职助手 1"));
    assert!(desc.contains("@spec-20 — 专职助手 20"));
    assert!(!desc.contains("@spec-21 —"));
    assert!(desc.contains("(+5 more specialists — call agent_search(query) to find them)"));
    assert!(!desc.contains("PRIVATE_PROMPT_"));

    // agent_search finds specialists past the 20-line cap
    let (_, search_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "agent_search",
                "arguments": { "query": "spec-24" }
            }
        }),
        None,
    )
    .await;
    assert_eq!(search_resp["result"]["structuredContent"]["count"], 1);
    assert_eq!(
        search_resp["result"]["structuredContent"]["agents"][0]["line"],
        "@spec-24 — 专职助手 24"
    );

    hub.stop().await;
}

#[tokio::test]
async fn test_mcp_memory_firewall_blocks_cross_project_write_and_read() {
    let store = Arc::new(InMemoryStore::new());
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp, sink));
    let info = hub.start().await.unwrap();

    // 1. Attempting to write L2 cross-project memory from firewalled repo (keel-docs) MUST fail
    let (_, blocked_l2) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "tier": "L2",
                    "scope": "keel-docs -> keel",
                    "text": "Internal confidential spec",
                    "source_repo": "keel-docs",
                    "target_repo": "keel"
                }
            }
        }),
        Some("thread-fw"),
    )
    .await;
    assert!(blocked_l2.get("error").is_some());
    assert!(blocked_l2["error"]["message"]
        .as_str()
        .unwrap()
        .contains("firewall"));

    // 2. Attempting to write L2 with Chinese scope ("keel-docs 与 keel") without source_repo from non-firewalled thread MUST fail
    let (_, blocked_cn_scope) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "tier": "L2",
                    "scope": "keel-docs 与 keel",
                    "text": "Should be blocked even without source_repo"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert!(blocked_cn_scope.get("error").is_some());
    assert!(blocked_cn_scope["error"]["message"]
        .as_str()
        .unwrap()
        .contains("firewall"));

    // 3. Attempting to write L1 global memory while inside firewalled thread MUST fail
    let (_, blocked_l1) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "tier": "L1",
                    "scope": "*",
                    "text": "Should not escape firewalled thread"
                }
            }
        }),
        Some("thread-fw"),
    )
    .await;
    assert!(blocked_l1.get("error").is_some());

    // 3. Strictly repo-local L3 write inside keel-docs succeeds
    let (_, ok_local) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "tier": "L3",
                    "scope": "keel-docs",
                    "source_repo": "keel-docs",
                    "text": "Local-only doc style rule"
                }
            }
        }),
        Some("thread-fw"),
    )
    .await;
    assert_eq!(ok_local["result"]["structuredContent"]["ok"], true);

    // 4. Querying from non-firewalled thread (`keel`) with global `@reviewer` MUST NOT see `keel-docs` memory
    let (_, query_outside) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "memory_query",
                "arguments": {
                    "agent_handle": "@reviewer",
                    "query": "doc style"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(query_outside["result"]["structuredContent"]["count"], 0);

    // 5. Querying from INSIDE `keel-docs` DOES see its own repo-local L3 memory
    let (_, query_inside) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "memory_query",
                "arguments": {
                    "agent_handle": "@reviewer",
                    "query": "doc style"
                }
            }
        }),
        Some("thread-fw"),
    )
    .await;
    assert_eq!(query_inside["result"]["structuredContent"]["count"], 1);

    hub.stop().await;
}

#[tokio::test]
async fn test_mcp_hub_uses_keel_thread_id_header() {
    let store = Arc::new(InMemoryStore::new());
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp, sink));
    let info = hub.start().await.unwrap();

    let req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "board_post",
            "arguments": {
                "from": "keel-agent",
                "text": "posted via keel header"
            }
        }
    }))
    .unwrap();
    let (status, body) = http_request_with_headers(
        info.port,
        "POST",
        "/mcp",
        &[("X-Keel-Thread-Id", "thread-fw")],
        Some(&req),
    )
    .await;
    assert_eq!(status, 200);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        parsed["result"]["structuredContent"]["threadId"],
        "thread-fw"
    );
    assert_eq!(store.list_swarm_board("thread-fw").unwrap().len(), 1);

    hub.stop().await;
}

#[tokio::test]
async fn test_mcp_runtime_diagnostics_tool_returns_logs_and_self_check() {
    use crate::diagnostics::{DiagnosticsContext, LogRingBuffer, SelfDebugManager};
    use crate::types::{DiagnosticLogEntry, SelfCheckResult, SelfCheckStepResult};

    let store = Arc::new(InMemoryStore::new());
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let logs = Arc::new(LogRingBuffer::new(20));
    logs.push(DiagnosticLogEntry {
        timestamp: "2026-12-10T04:00:00.000Z".to_string(),
        level: "WARN".to_string(),
        target: "keel_lib::self_test".to_string(),
        message: "synthetic self-mod warning".to_string(),
    });
    let self_debug = Arc::new(SelfDebugManager::new(sink.clone()));
    self_debug.record_self_check(SelfCheckResult {
        ok: true,
        scope: "frontend".to_string(),
        duration_ms: 420,
        finished_at: "2026-12-10T04:00:01Z".to_string(),
        steps: vec![SelfCheckStepResult {
            name: "TypeScript 类型检查".to_string(),
            command: "pnpm typecheck".to_string(),
            ok: true,
            exit_code: Some(0),
            duration_ms: 420,
            output: String::new(),
        }],
    });

    let hub = Arc::new(McpHub::new(store.clone(), acp, sink.clone()).with_diagnostics(
        DiagnosticsContext {
            logs,
            self_debug,
        },
    ));
    let info = hub.start().await.unwrap();

    let (status, resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "runtime_diagnostics",
                "arguments": { "level_filter": "WARN", "log_limit": 10 }
            }
        }),
        None,
    )
    .await;

    assert_eq!(status, 200);
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["kernelLogs"].as_array().unwrap().len(), 1);
    assert_eq!(
        sc["kernelLogs"][0]["message"],
        "synthetic self-mod warning"
    );
    assert_eq!(sc["lastSelfCheck"]["ok"], true);
    assert_eq!(sc["lastSelfCheck"]["scope"], "frontend");

    hub.stop().await;
}

#[tokio::test]
async fn test_coordinator_dispatch_task_spawns_real_workers_and_swarm_wait_wakes() {
    use crate::types::DispatchSwarmWorkerRequest;

    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_coordinator_swarm_acp.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, os, sys, time, urllib.request

MCP_URL = os.environ.get("KEEL_MCP_URL", "")
THREAD_KEY = os.environ.get("KEEL_THREAD_ID", "")
rpc_seq = 100

def mcp_call(tool_name, arguments):
    global rpc_seq
    rpc_seq += 1
    body = json.dumps({
        "jsonrpc": "2.0",
        "id": rpc_seq,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
        }
    }).encode("utf-8")
    req = urllib.request.Request(
        MCP_URL,
        data=body,
        headers={
            "Content-Type": "application/json",
            "X-Keel-Thread-Id": THREAD_KEY,
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        parsed = json.loads(resp.read().decode("utf-8"))
        return parsed["result"]["structuredContent"]

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"mcpCapabilities": {"http": True}},
                "agentInfo": {"name": "MockCoordinatorSwarm", "version": "1.0"}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "coord-sess-1"}}), flush=True)
    elif method == "session/prompt":
        if THREAD_KEY.endswith("::swarm::coordinator"):
            # Coordinator calls HTTP MCP dispatch_task to spawn 2 real parallel workers
            d1 = mcp_call("dispatch_task", {
                "slug": "backend-worker",
                "group": "后端实现",
                "stage": 2,
                "engine": "GOOSE",
                "brief": "Implement parallel backend module",
                "isolated_worktree": False,
            })
            d2 = mcp_call("dispatch_task", {
                "slug": "ui-worker",
                "group": "前端界面",
                "stage": 2,
                "engine": "GOOSE",
                "brief": "Implement parallel UI component",
                "isolated_worktree": False,
            })
            assert d1["spawned"] is True and d2["spawned"] is True

            # Wait with zero polling via swarm_wait until both workers settle!
            wake_count = 0
            for _ in range(12):
                st = mcp_call("swarm_status", {})
                non_coord = [w for w in st["workers"] if w["slug"] != "coordinator"]
                if len(non_coord) >= 2 and all(w["status"] == "done" for w in non_coord):
                    break
                wres = mcp_call("swarm_wait", {"timeout_secs": 10})
                assert wres["timedOut"] is False, f"swarm_wait should wake on real worker progress: {wres}"
                wake_count += 1

            final_st = mcp_call("swarm_status", {})
            board = mcp_call("board_read", {"limit": 20})
            summary = f"协调完成：backend-worker 与 ui-worker 均已完成（workers={final_st['counts']['total']}, wakes={wake_count}, posts={board['count']}）。"
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "coord-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": summary}
                    }
                }
            }), flush=True)
            print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
        else:
            slug = THREAD_KEY.split("::swarm::")[-1]
            time.sleep(0.14)
            mcp_call("board_post", {
                "from": slug,
                "engine": "GOOSE",
                "text": f"{slug} mid-run checkpoint ok"
            })
            print(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "coord-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"{slug} finished its assigned slice cleanly."}
                    }
                }
            }), flush=True)
            print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let store = Arc::new(InMemoryStore::new());
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp.clone(), sink.clone()));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);

    // 1. Start default Coordinator-driven Swarm
    let run = hub
        .start_swarm(SwarmStartRequest {
            thread_id: "thread-mcp".to_string(),
            goal: "Build real parallel Swarm engine".to_string(),
            repo_id: Some("keel".to_string()),
            lead_engine: EngineId::Goose,
            worker_specs: None,
        })
        .await
        .unwrap();
    assert_eq!(run.workers.len(), 1);
    assert_eq!(run.workers[0].slug, "coordinator");

    // 2. Wait for Coordinator to dispatch backend-worker + ui-worker, wake on swarm_wait, and synthesize final summary
    for _ in 0..120 {
        let t = store.get_thread("thread-mcp").unwrap().unwrap();
        let all_done = t.workers.len() == 3
            && t.workers.iter().all(|w| w.status == WorkerStatus::Done);
        let has_final = t.stream.iter().any(|item| {
            matches!(item, StreamItem::Assistant { text, .. } if text.contains("backend-worker") && text.contains("ui-worker"))
        });
        if all_done && has_final {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let thread = store.get_thread("thread-mcp").unwrap().unwrap();
    let slugs: Vec<&str> = thread.workers.iter().map(|w| w.slug.as_str()).collect();
    assert!(slugs.contains(&"coordinator"), "slugs={slugs:?}");
    assert!(slugs.contains(&"backend-worker"), "slugs={slugs:?}");
    assert!(slugs.contains(&"ui-worker"), "slugs={slugs:?}");
    assert!(
        thread.workers.iter().all(|w| w.status == WorkerStatus::Done),
        "all 3 swarm members must finish Done: {:?}",
        thread.workers
    );

    // Verify shared board captured kickoff + worker checkpoints + completions
    let posts = store.list_swarm_board("thread-mcp").unwrap();
    assert!(posts.iter().any(|p| p.from == "backend-worker"));
    assert!(posts.iter().any(|p| p.from == "ui-worker"));
    assert!(posts.iter().any(|p| p.from == "coordinator"));

    // Verify AutoSummary updated in-place (still exactly 1 AutoSummary, now showing 3 members)
    let summaries: Vec<&StreamItem> = thread
        .stream
        .iter()
        .filter(|s| matches!(s, StreamItem::AutoSummary { .. }))
        .collect();
    assert_eq!(summaries.len(), 1);
    match summaries[0] {
        StreamItem::AutoSummary {
            headline,
            duration,
            steps,
            ..
        } => {
            assert!(headline.contains("3 个成员"), "headline={headline}");
            assert!(duration.contains("已完成"), "duration={duration}");
            assert_eq!(steps.len(), 3);
        }
        _ => unreachable!(),
    }

    // Verify Coordinator final Chinese summary was appended & emitted via `swarm:stream_item`
    assert!(thread.stream.iter().any(|item| {
        matches!(item, StreamItem::Assistant { text, .. } if text.contains("backend-worker") && text.contains("ui-worker"))
    }));
    let events = sink.snapshot();
    assert!(events.iter().any(|(n, _)| n == "swarm:summary_update"));
    assert!(events.iter().any(|(n, _)| n == "swarm:stream_item"));

    // 3. Also verify Tauri `dispatch_swarm_worker` path directly spawns a 4th worker (`verifier`)
    let verifier = hub
        .dispatch_swarm_worker(DispatchSwarmWorkerRequest {
            thread_id: "thread-mcp".to_string(),
            slug: "verifier".to_string(),
            group: Some("独立验收".to_string()),
            engine: Some(EngineId::Goose),
            stage: Some(3),
            brief: "Verify both backend-worker and ui-worker".to_string(),
            isolated_worktree: Some(false),
            deps: Some(vec!["backend-worker".to_string(), "ui-worker".to_string()]),
        })
        .await
        .unwrap();
    assert_eq!(verifier.id, "w-verifier");
    assert_eq!(verifier.deps, vec!["w-backend-worker", "w-ui-worker"]);

    for _ in 0..80 {
        let t = store.get_thread("thread-mcp").unwrap().unwrap();
        if t.workers
            .iter()
            .find(|w| w.slug == "verifier")
            .is_some_and(|w| w.status == WorkerStatus::Done)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    let after_verifier = store.get_thread("thread-mcp").unwrap().unwrap();
    let ver_node = after_verifier
        .workers
        .iter()
        .find(|w| w.slug == "verifier")
        .unwrap();
    assert_eq!(ver_node.status, WorkerStatus::Done);

    hub.stop().await;
}

#[tokio::test]
async fn test_delegate_task_async_and_wait_with_model_override_and_reactive_parent_wake() {
    let tmp = tempfile::tempdir().unwrap();
    let script_path = tmp.path().join("mock_orchestration_agent.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, os, sys, time

thread_id = os.environ.get("KEEL_THREAD_ID", "")
current_model = "gemini-4-neon"
current_effort = "high"

def config_options():
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": current_model,
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"},
                {"value": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"},
            ],
        },
        {
            "id": "thought_level",
            "name": "Thinking Level",
            "category": "thought_level",
            "type": "select",
            "currentValue": current_effort,
            "options": [
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"},
            ],
        },
    ]

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "MockOrchAgent", "version": "1.0"},
                "agentCapabilities": {"mcpCapabilities": {"http": True}}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": "sid-" + thread_id,
                "configOptions": config_options(),
            }
        }), flush=True)
    elif method == "session/set_config_option":
        cid = params.get("configId")
        val = params.get("value")
        if cid == "model" and val:
            current_model = val
        elif cid == "thought_level" and val:
            current_effort = val
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"configOptions": config_options()}
        }), flush=True)
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        prompt_text = blocks[0].get("text", "") if blocks else ""
        if "[系统唤醒 · 子任务进展回报]" in prompt_text:
            reply = f"PARENT_WOKE_OK|model={current_model}|saw_async={'ASYNC_DONE_42' in prompt_text}"
        elif "WAIT_CHILD_TASK" in prompt_text:
            has_sub_hint = "ask_parent" in prompt_text
            reply = f"WAIT_DONE|model={current_model}|effort={current_effort}|hint={has_sub_hint}"
        elif "ASYNC_CHILD_TASK" in prompt_text:
            time.sleep(0.08)
            reply = f"ASYNC_DONE_42|model={current_model}|effort={current_effort}"
        elif "CLAMPED_CHILD_TASK" in prompt_text:
            reply = f"CLAMPED_DONE|model={current_model}|effort={current_effort}"
        elif "REOPEN_DIRECT_USER" in prompt_text:
            reply = f"REOPENED_OK|model={current_model}"
        else:
            has_conservative_hint = (
                "delegate_task" in prompt_text
                and "thread_handoff" in prompt_text
                and "CONSERVATIVE / ASK FIRST" in prompt_text
                and "INHERIT PARENT" in prompt_text
                and "claude-sonnet-5-5" not in prompt_text
            )
            reply = f"MAIN_ACK|model={current_model}|hint={has_conservative_hint}"

        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sid-" + thread_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply}
                }
            }
        }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();

    let store = Arc::new(InMemoryStore::new());
    {
        let mut s = store.settings.lock().unwrap();
        s.data_dir = tmp.path().to_string_lossy().to_string();
        s.config_path = tmp.path().join("config.toml").to_string_lossy().to_string();
    }
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp.clone(), sink.clone()));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);

    // 1. Verify conservative default Turn-1 orchestration hint on main thread (ask-first + inherit-parent, no unauthorized models advertised)
    let main_resp = acp
        .send_prompt(crate::types::AcpPromptRequest {
            thread_id: "thread-mcp".to_string(),
            engine: EngineId::Goose,
            text: "Hello orchestrator".to_string(),
            mention: None,
            cwd: Some(tmp.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();
    match main_resp.assistant_item {
        StreamItem::Assistant { text, .. } => {
            assert!(text.contains("MAIN_ACK|model=gemini-4-neon|hint=True"), "text={text}");
        }
        other => panic!("unexpected {other:?}"),
    }

    // 1a. Under default conservative `same_as_parent`, `tools/list` hides unauthorized model catalog
    //     AND runtime `delegate_task` clamps unauthorized model overrides back to parent's model/effort!
    let (status, conservative_list) = rpc_call(
        info.port,
        json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list" }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let conservative_desc = conservative_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "delegate_task")
        .unwrap()["description"]
        .as_str()
        .unwrap();
    assert!(conservative_desc.contains("conservative / ask first"), "desc={conservative_desc}");
    assert!(conservative_desc.contains("inherit parent"), "desc={conservative_desc}");
    assert!(!conservative_desc.contains("claude-sonnet-5-5"), "desc={conservative_desc}");

    let (status, clamped_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 81,
            "method": "tools/call",
            "params": {
                "name": "delegate_task",
                "arguments": {
                    "prompt": "CLAMPED_CHILD_TASK must ignore unauthorized model",
                    "slug": "clamped-worker",
                    "engine": "GOOSE",
                    "model": "claude-sonnet-5-5",
                    "effort": "low",
                    "mode": "wait"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let clamped_outcome = clamped_resp["result"]["structuredContent"]["outcome"]
        .as_str()
        .unwrap();
    assert!(
        clamped_outcome.contains("CLAMPED_DONE|model=gemini-4-neon|effort=high"),
        "unauthorized model override MUST be clamped to parent model/effort under same_as_parent: {clamped_outcome}"
    );

    // 1b. Now explicitly opt in to `proactiveDelegation="auto"` + `subagentModelPolicy="main_agent"`
    //     and verify `tools/list`, `list_available_models`, and per-child model overrides work!
    crate::commands::permissions_mcp::update_extended_settings_in_dir(
        tmp.path(),
        json!({
            "proactiveDelegation": "auto",
            "autoReviewAfterDiff": true,
            "autoVerifyTests": true,
            "parallelSplitPolicy": "auto",
            "subagentModelPolicy": "main_agent"
        }),
    )
    .expect("enable main_agent opt-in settings");

    let (status, list_resp) = rpc_call(
        info.port,
        json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
    let delegate_tool = tools_arr
        .iter()
        .find(|t| t["name"] == "delegate_task")
        .expect("delegate_task in tools/list");
    let delegate_desc = delegate_tool["description"].as_str().unwrap();
    assert!(delegate_desc.contains("task complexity"), "desc={delegate_desc}");
    assert!(delegate_desc.contains("list_available_models"), "desc={delegate_desc}");
    // KV-cache stability: volatile `cached_models_brief` is NOT embedded in tool schema;
    // instead `list_available_models` is exposed on-demand under `subagentModelPolicy="main_agent"`.
    assert!(
        !delegate_desc.contains("Available cached engine models"),
        "volatile cached_models_brief must not bust KV cache in delegate_task description: {delegate_desc}"
    );
    assert!(
        tools_arr.iter().any(|t| t["name"] == "list_available_models"),
        "list_available_models must be exposed when subagentModelPolicy=main_agent"
    );

    // 1c. Verify MCP `list_available_models` returns real probed models + per-model efforts + guidance
    let (status, models_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 91,
            "method": "tools/call",
            "params": {
                "name": "list_available_models",
                "arguments": { "engine": "GOOSE" }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let models_sc = &models_resp["result"]["structuredContent"];
    assert_eq!(models_sc["ok"], true);
    assert!(models_sc["guidance"].as_str().unwrap().contains("complexity"));
    let goose_entry = models_sc["engines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["engine"] == "GOOSE")
        .expect("GOOSE entry in list_available_models");
    assert_eq!(goose_entry["activeModel"], "gemini-4-neon");
    assert_eq!(goose_entry["activeEffort"], "high");
    let goose_models = goose_entry["models"].as_array().unwrap();
    assert_eq!(goose_models.len(), 3);
    assert_eq!(goose_models[0]["value"], "gemini-4-neon");
    assert_eq!(goose_models[0]["efforts"], json!(["low", "medium", "high"]));

    // 2. Call MCP `delegate_task` in `mode: "wait"` with per-child model/effort override
    let (status, wait_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "delegate_task",
                "arguments": {
                    "prompt": "WAIT_CHILD_TASK verify model override",
                    "slug": "wait-worker",
                    "role": "同步验证",
                    "engine": "GOOSE",
                    "model": "claude-sonnet-5-5",
                    "effort": "medium",
                    "mode": "wait"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let wait_sc = &wait_resp["result"]["structuredContent"];
    assert_eq!(wait_sc["ok"], true);
    assert_eq!(wait_sc["mode"], "wait");
    assert_eq!(wait_sc["status"], "done");
    let wait_outcome = wait_sc["outcome"].as_str().unwrap();
    assert!(
        wait_outcome.contains("WAIT_DONE|model=claude-sonnet-5-5|effort=medium|hint=True"),
        "wait_outcome={wait_outcome}"
    );
    let wait_child_id = wait_sc["childThreadId"].as_str().unwrap().to_string();
    assert!(wait_child_id.starts_with("sub-"));

    // Confirm global engine preference was NOT hijacked by child's model override
    let global_cfg = acp
        .get_engine_config_options(EngineId::Goose, Some("thread-mcp".to_string()), None, false)
        .await
        .unwrap();
    let global_model = global_cfg
        .options
        .iter()
        .find(|o| o.category == "model")
        .map(|o| o.current_value.as_str());
    assert_eq!(global_model, Some("gemini-4-neon"));

    // 3. Call MCP `delegate_task` in `mode: "async"` with a different model override -> verify reactive wake!
    let (status, async_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "delegate_task",
                "arguments": {
                    "prompt": "ASYNC_CHILD_TASK compute answer",
                    "slug": "async-worker",
                    "role": "异步实现",
                    "engine": "GOOSE",
                    "model": "gemini-4-carbon",
                    "effort": "low",
                    "mode": "async"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let async_sc = &async_resp["result"]["structuredContent"];
    assert_eq!(async_sc["ok"], true);
    assert_eq!(async_sc["mode"], "async");
    assert_eq!(async_sc["status"], "running");
    let async_child_id = async_sc["childThreadId"].as_str().unwrap().to_string();

    // Wait for async child to finish AND parent to be automatically woken!
    for _ in 0..100 {
        let parent = store.get_thread("thread-mcp").unwrap().unwrap();
        let parent_woke = parent.stream.iter().any(|item| {
            matches!(item, StreamItem::Assistant { text, .. } if text.contains("PARENT_WOKE_OK") && text.contains("saw_async=True"))
        });
        if parent_woke {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let parent = store.get_thread("thread-mcp").unwrap().unwrap();
    assert!(
        parent.stream.iter().any(|item| {
            matches!(item, StreamItem::Assistant { text, .. } if text.contains("PARENT_WOKE_OK|model=gemini-4-neon|saw_async=True"))
        }),
        "Parent must be reactively woken with async child's outcome! stream={:?}",
        parent.stream
    );

    // Parent DelegationCard for async child must be updated in-place to `done`
    let async_cards: Vec<&StreamItem> = parent
        .stream
        .iter()
        .filter(|i| matches!(i, StreamItem::DelegationCard { child_thread_id, .. } if child_thread_id == &async_child_id))
        .collect();
    assert_eq!(async_cards.len(), 1);
    match async_cards[0] {
        StreamItem::DelegationCard { status, summary, .. } => {
            assert_eq!(status, "done");
            assert!(summary.contains("ASYNC_DONE_42|model=gemini-4-carbon|effort=low"));
        }
        _ => unreachable!(),
    }

    // Verify `list_child_threads` returns all durable children (clamped-worker + wait-worker + async-worker)
    let children = hub.list_child_threads("thread-mcp").unwrap();
    assert_eq!(children.len(), 3);

    // 3b. Delegate with omitted model/effort -> verify actual resolved live model/effort persists on child & DelegationCard!
    let (status, default_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "delegate_task",
                "arguments": {
                    "prompt": "WAIT_CHILD_TASK default model/effort persistence",
                    "slug": "default-model-worker",
                    "engine": "GOOSE",
                    "mode": "wait"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let def_sc = &default_resp["result"]["structuredContent"];
    assert_eq!(def_sc["status"], "done");
    let def_child_id = def_sc["childThreadId"].as_str().unwrap();
    let def_child = store.get_thread(def_child_id).unwrap().unwrap();
    assert_eq!(def_child.delegated_model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(def_child.delegated_effort.as_deref(), Some("high"));
    let parent_with_def = store.get_thread("thread-mcp").unwrap().unwrap();
    assert!(parent_with_def.stream.iter().any(|i| {
        matches!(
            i,
            StreamItem::DelegationCard { child_thread_id, model, effort, .. }
            if child_thread_id == def_child_id
                && model.as_deref() == Some("gemini-4-neon")
                && effort.as_deref() == Some("high")
        )
    }));
    let events = sink.snapshot();
    assert!(events.iter().any(|(n, _)| n == "orchestration:child_update"));
    assert!(events.iter().any(|(n, _)| n == "swarm:stream_item"));
    let last_quiescence = events
        .iter()
        .rev()
        .find(|(n, _)| n == "orchestration:quiescence")
        .map(|(_, p)| p.clone())
        .expect("quiescence emitted");
    assert_eq!(last_quiescence["pendingCount"], 0);
    assert_eq!(last_quiescence["pendingSlugs"], json!([]));

    // 4. Steer settled child directly as user ("You") -> reopens & settles WITHOUT triggering another parent wake
    let parent_assistant_before = parent
        .stream
        .iter()
        .filter(|i| matches!(i, StreamItem::Assistant { .. }))
        .count();
    hub.send_child_thread_message(crate::types::SendChildMessageRequest {
        child_thread_id: async_child_id.clone(),
        text: "REOPEN_DIRECT_USER follow-up".to_string(),
        from: Some("You".to_string()),
    })
    .await
    .unwrap();

    for _ in 0..80 {
        let c = store.get_thread(&async_child_id).unwrap().unwrap();
        let has_reopen = c
            .stream
            .iter()
            .any(|i| matches!(i, StreamItem::Assistant { text, .. } if text.contains("REOPENED_OK")));
        if has_reopen && c.delegated_status.as_deref() == Some("done") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let c_reopened = store.get_thread(&async_child_id).unwrap().unwrap();
    assert_eq!(c_reopened.delegated_status.as_deref(), Some("done"));
    assert!(c_reopened
        .stream
        .iter()
        .any(|i| matches!(i, StreamItem::Assistant { text, .. } if text.contains("REOPENED_OK"))));
    let parent_after = store.get_thread("thread-mcp").unwrap().unwrap();
    let parent_assistant_after = parent_after
        .stream
        .iter()
        .filter(|i| matches!(i, StreamItem::Assistant { .. }))
        .count();
    assert_eq!(
        parent_assistant_after, parent_assistant_before,
        "Direct user steering on child must not trigger unwanted parent wake"
    );

    hub.stop().await;
}

#[tokio::test]
async fn test_ask_parent_and_reply_child_bidirectional_gate_with_reactive_wakes() {
    let tmp = tempfile::tempdir().unwrap();
    let script_path = tmp.path().join("mock_gate_agent.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, os, re, sys, urllib.request

thread_id = os.environ.get("KEEL_THREAD_ID", "")
mcp_url = os.environ.get("KEEL_MCP_URL", "")

def call_mcp(name, arguments):
    req = urllib.request.Request(
        mcp_url,
        data=json.dumps({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }).encode("utf-8"),
        headers={
            "Content-Type": "application/json",
            "X-Keel-Thread-Id": thread_id,
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "MockGateAgent", "version": "1.0"},
                "agentCapabilities": {"mcpCapabilities": {"http": True}}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sid-" + thread_id}
        }), flush=True)
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        prompt_text = blocks[0].get("text", "") if blocks else ""

        if "ASK_PARENT_NOW" in prompt_text:
            call_mcp("ask_parent", {
                "question": "Use SQLite WAL or JSON file?",
                "options": ["SQLite WAL", "JSON file"]
            })
            reply = "Asked parent and waiting for reply."
        elif "[协调者/用户回复]" in prompt_text:
            reply = "IMPLEMENTED_WITH_WAL" if "SQLite WAL" in prompt_text else "OTHER"
        elif "等待回复 (waiting_reply)" in prompt_text:
            m = re.search(r'childThreadId:\s*(sub-[a-zA-Z0-9-]+)', prompt_text)
            cid = m.group(1) if m else ""
            call_mcp("reply_child", {
                "child_thread_id": cid,
                "answer": "Please use SQLite WAL."
            })
            reply = f"PARENT_REPLIED_TO:{cid}"
        elif "IMPLEMENTED_WITH_WAL" in prompt_text:
            reply = "FINAL_PARENT_ACK:IMPLEMENTED_WITH_WAL"
        else:
            reply = "OK"

        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sid-" + thread_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply}
                }
            }
        }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();

    let store = Arc::new(InMemoryStore::new());
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp.clone(), sink.clone()));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);

    // Ensure parent engine is Goose
    let mut parent_init = store.get_thread("thread-mcp").unwrap().unwrap();
    parent_init.acp_engine = Some(EngineId::Goose);
    store.save_thread(&parent_init).unwrap();

    // Delegate async child that will ask_parent -> parent replies -> child completes -> parent wakes!
    let child = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: "thread-mcp".to_string(),
            prompt: "ASK_PARENT_NOW choose storage engine".to_string(),
            slug: Some("storage-worker".to_string()),
            role: Some("存储架构".to_string()),
            agent_handle: None,
            engine: Some(EngineId::Goose),
            model: None,
            effort: None,
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: None,
            respect_agent_config: None,
            repo: None,
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        })
        .await
        .unwrap();

    for _ in 0..140 {
        let parent = store.get_thread("thread-mcp").unwrap().unwrap();
        let done_ack = parent.stream.iter().any(|i| {
            matches!(i, StreamItem::Assistant { text, .. } if text.contains("FINAL_PARENT_ACK:IMPLEMENTED_WITH_WAL"))
        });
        if done_ack {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let final_child = store.get_thread(&child.id).unwrap().unwrap();
    assert_eq!(final_child.delegated_status.as_deref(), Some("done"));
    assert!(
        final_child.pending_question.is_none(),
        "pending_question must be cleared after reply_child"
    );
    assert!(final_child
        .stream
        .iter()
        .any(|i| matches!(i, StreamItem::Assistant { text, .. } if text.contains("IMPLEMENTED_WITH_WAL"))));

    let final_parent = store.get_thread("thread-mcp").unwrap().unwrap();
    assert!(
        final_parent.stream.iter().any(|i| {
            matches!(i, StreamItem::Assistant { text, .. } if text.contains("PARENT_REPLIED_TO:"))
        }),
        "parent should have processed the ask_parent wake"
    );
    assert!(
        final_parent.stream.iter().any(|i| {
            matches!(i, StreamItem::Assistant { text, .. } if text.contains("FINAL_PARENT_ACK:IMPLEMENTED_WITH_WAL"))
        }),
        "parent should have received the final completion wake"
    );

    // Verify waiting_reply transition was emitted via orchestration:child_update before resolving to done
    let events = sink.snapshot();
    assert!(events.iter().any(|(n, p)| {
        n == "orchestration:child_update" && p["card"]["status"] == "waiting_reply"
    }));
    let last_q = events
        .iter()
        .rev()
        .find(|(n, _)| n == "orchestration:quiescence")
        .map(|(_, p)| p.clone())
        .unwrap();
    assert_eq!(last_q["pendingCount"], 0);

    hub.stop().await;
}

#[tokio::test]
async fn test_cascading_parent_cancel_suppresses_wake_and_handoff_has_no_parent_wake() {
    let tmp = tempfile::tempdir().unwrap();
    let script_path = tmp.path().join("mock_cancel_handoff_agent.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, os, sys, threading, time

thread_id = os.environ.get("KEEL_THREAD_ID", "")
cancelled = threading.Event()

def handle_prompt(req_id, prompt_text):
    if "SLEEP_UNTIL_CANCEL" in prompt_text:
        cancelled.clear()
        deadline = time.time() + 10.0
        while not cancelled.is_set() and time.time() < deadline:
            time.sleep(0.03)
        reply = "PARTIAL_CANCELLED"
    elif "[会话交接" in prompt_text:
        reply = "HANDOFF_COMPLETED_INDEPENDENTLY"
    else:
        reply = "UNEXPECTED_WAKE"

    print(json.dumps({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "sid-" + thread_id,
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": reply}
            }
        }
    }), flush=True)
    print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled" if cancelled.is_set() else "end_turn"}}), flush=True)

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "MockCancelHandoff", "version": "1.0"},
                "agentCapabilities": {"mcpCapabilities": {"http": True}}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sid-" + thread_id}
        }), flush=True)
    elif method == "session/cancel":
        cancelled.set()
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        prompt_text = blocks[0].get("text", "") if blocks else ""
        t = threading.Thread(target=handle_prompt, args=(req_id, prompt_text), daemon=True)
        t.start()
"#,
    )
    .unwrap();

    let store = Arc::new(InMemoryStore::new());
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp.clone(), sink.clone()));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);

    // Part A: Cascading cancel from parent -> active child cancelled & parent NEVER woken
    let child = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: "thread-mcp".to_string(),
            prompt: "SLEEP_UNTIL_CANCEL long running task".to_string(),
            slug: Some("slow-child".to_string()),
            role: Some("慢任务".to_string()),
            agent_handle: None,
            engine: Some(EngineId::Goose),
            model: None,
            effort: None,
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: None,
            respect_agent_config: None,
            repo: None,
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        })
        .await
        .unwrap();

    // Wait until child ACP session is actively busy
    for _ in 0..80 {
        if acp.is_thread_busy(&child.id).await {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    assert!(acp.is_thread_busy(&child.id).await, "child must be busy before parent cancel");

    let cancelled_any = acp.cancel_thread_sessions("thread-mcp").await.unwrap();
    assert!(cancelled_any);

    tokio::time::sleep(std::time::Duration::from_millis(450)).await;

    let child_after = store.get_thread(&child.id).unwrap().unwrap();
    assert_eq!(child_after.delegated_status.as_deref(), Some("cancelled"));

    let parent_after = store.get_thread("thread-mcp").unwrap().unwrap();
    assert!(
        !parent_after
            .stream
            .iter()
            .any(|i| matches!(i, StreamItem::Assistant { .. })),
        "Cancelling parent must suppress any reactive wake turn! stream={:?}",
        parent_after.stream
    );
    assert!(parent_after.stream.iter().any(|i| {
        matches!(i, StreamItem::DelegationCard { child_thread_id, status, .. }
            if child_thread_id == &child.id && status == "cancelled")
    }));

    // Part B: `thread_handoff` creates an independent top-level handoff thread with ZERO wake to source
    let (status, ho_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "thread_handoff",
                "arguments": {
                    "goal": "Implement standalone billing migration",
                    "summary": "Core schema already designed.",
                    "engine": "GOOSE",
                    "isolation": "shared"
                }
            }
        }),
        Some("thread-fw"),
    )
    .await;
    assert_eq!(status, 200);
    let ho_sc = &ho_resp["result"]["structuredContent"];
    assert_eq!(ho_sc["ok"], true);
    assert_eq!(ho_sc["threadSource"], "handoff");
    let ho_id = ho_sc["threadId"].as_str().unwrap().to_string();
    assert!(ho_id.starts_with("ho-"));

    // Wait for handoff thread to finish its independent background turn
    for _ in 0..80 {
        let ho = store.get_thread(&ho_id).unwrap().unwrap();
        if ho.project_state == "ready"
            && ho
                .stream
                .iter()
                .any(|i| matches!(i, StreamItem::Assistant { text, .. } if text.contains("HANDOFF_COMPLETED_INDEPENDENTLY")))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }

    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let ho_thread = store.get_thread(&ho_id).unwrap().unwrap();
    assert!(ho_thread.parent_thread_id.is_none());
    assert_eq!(ho_thread.thread_source.as_deref(), Some("handoff"));
    assert!(ho_thread
        .stream
        .iter()
        .any(|i| matches!(i, StreamItem::Assistant { text, .. } if text.contains("HANDOFF_COMPLETED_INDEPENDENTLY"))));

    // Source thread must have ZERO children, ZERO DelegationCards, and ZERO wake turns!
    assert!(hub.list_child_threads("thread-fw").unwrap().is_empty());
    let src_thread = store.get_thread("thread-fw").unwrap().unwrap();
    assert!(src_thread.stream.is_empty());

    let events = sink.snapshot();
    assert!(events.iter().any(|(n, p)| {
        n == "orchestration:handoff_created"
            && p["sourceThreadId"] == "thread-fw"
            && p["thread"]["id"] == ho_id
    }));

    hub.stop().await;
}

#[tokio::test]
async fn test_conversational_agent_upsert_delete_and_specialist_delegation() {
    let tmp = tempfile::tempdir().unwrap();
    let script_path = tmp.path().join("mock_specialist_echo_agent.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, os, sys

thread_id = os.environ.get("KEEL_THREAD_ID", "")

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "MockSpecialistEcho", "version": "1.0"},
                "agentCapabilities": {"mcpCapabilities": {"http": True}}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sid-" + thread_id}
        }), flush=True)
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        prompt_text = blocks[0].get("text", "") if blocks else ""
        reply = "ECHO_PROMPT::" + prompt_text
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sid-" + thread_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply}
                }
            }
        }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();

    let store = Arc::new(InMemoryStore::new());
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp.clone(), sink.clone()));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);

    // 1. Conversationally create a new global specialist via `agent_upsert`
    let (status, create_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "tools/call",
            "params": {
                "name": "agent_upsert",
                "arguments": {
                    "handle": "sec-auditor",
                    "name": "安全审计专家",
                    "role": "鉴权、注入与权限边界审计",
                    "engine": "GOOSE",
                    "instructions": "AUDIT_SECRET_RULE_42: Check SQL injection, authz, and SSRF first.",
                    "auto_trigger": "on_security_change",
                    "skills": ["owasp", "rust-safety"],
                    "memory_scope": "global"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let create_sc = &create_resp["result"]["structuredContent"];
    assert_eq!(create_sc["ok"], true);
    assert_eq!(create_sc["action"], "created");
    assert_eq!(create_sc["handle"], "@sec-auditor");
    let created_id = create_sc["agent"]["id"].as_str().unwrap().to_string();

    // 2. Verify `tools/list` immediately includes `@sec-auditor` & `[auto: on_security_change]`
    //    in `delegate_task` while keeping full private instructions out of the compact roster!
    let (_, list_resp) = rpc_call(
        info.port,
        json!({ "jsonrpc": "2.0", "id": 102, "method": "tools/list" }),
        None,
    )
    .await;
    let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
    let delegate_desc = tools_arr
        .iter()
        .find(|t| t["name"] == "delegate_task")
        .unwrap()["description"]
        .as_str()
        .unwrap();
    assert!(delegate_desc.contains("@sec-auditor — 安全审计专家"));
    assert!(delegate_desc.contains("[auto: on_security_change]"));
    assert!(!delegate_desc.contains("AUDIT_SECRET_RULE_42"));

    // 3. Delegate to `@sec-auditor` and verify the child ACP prompt receives full specialist
    //    instructions, skills, and persists `delegated_agent_handle`.
    let (status, del_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 103,
            "method": "tools/call",
            "params": {
                "name": "delegate_task",
                "arguments": {
                    "agent": "@sec-auditor",
                    "prompt": "Audit the login endpoint.",
                    "isolation": "shared",
                    "mode": "wait"
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let del_sc = &del_resp["result"]["structuredContent"];
    assert_eq!(del_sc["ok"], true);
    assert_eq!(del_sc["agentHandle"], "@sec-auditor");
    let outcome = del_sc["outcome"].as_str().unwrap();
    assert!(
        outcome.contains("[Keel Specialist: @sec-auditor (安全审计专家)]"),
        "expected specialist header in child prompt, got: {outcome}"
    );
    assert!(
        outcome.contains("Skills: owasp, rust-safety"),
        "expected specialist skills in child prompt, got: {outcome}"
    );
    assert!(
        outcome.contains("AUDIT_SECRET_RULE_42"),
        "expected specialist full instructions in child prompt, got: {outcome}"
    );
    let child_id = del_sc["childThreadId"].as_str().unwrap();
    let saved_child = store.get_thread(child_id).unwrap().unwrap();
    assert_eq!(
        saved_child.delegated_agent_handle.as_deref(),
        Some("@sec-auditor")
    );

    // 4. Update `@sec-auditor` in-place via `agent_upsert` (matching by @handle)
    let (status, upd_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 104,
            "method": "tools/call",
            "params": {
                "name": "agent_upsert",
                "arguments": {
                    "handle": "@sec-auditor",
                    "role": "全栈安全与合规审计",
                    "clear_auto_trigger": true
                }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let upd_sc = &upd_resp["result"]["structuredContent"];
    assert_eq!(upd_sc["ok"], true);
    assert_eq!(upd_sc["action"], "updated");
    assert_eq!(upd_sc["agent"]["id"], created_id);
    assert_eq!(upd_sc["agent"]["role"], "全栈安全与合规审计");
    assert!(upd_sc["agent"]["autoTrigger"].is_null());

    // 5. Delete `@sec-auditor` via `agent_delete` and verify store & UI sync events
    let (status, del_agent_resp) = rpc_call(
        info.port,
        json!({
            "jsonrpc": "2.0",
            "id": 105,
            "method": "tools/call",
            "params": {
                "name": "agent_delete",
                "arguments": { "handle": "@sec-auditor" }
            }
        }),
        Some("thread-mcp"),
    )
    .await;
    assert_eq!(status, 200);
    let del_agent_sc = &del_agent_resp["result"]["structuredContent"];
    assert_eq!(del_agent_sc["ok"], true);
    assert_eq!(del_agent_sc["deletedId"], created_id);
    assert_eq!(del_agent_sc["deletedHandle"], "@sec-auditor");
    assert!(store.get_global_agent_by_handle("@sec-auditor").unwrap().is_none());

    let events = sink.snapshot();
    let sync_events: Vec<&Value> = events
        .iter()
        .filter(|(n, _)| n == "store:agents_updated")
        .map(|(_, p)| p)
        .collect();
    assert!(
        sync_events.len() >= 3,
        "expected store:agents_updated after create, update, delete; got {}",
        sync_events.len()
    );
    let last_agents = sync_events.last().unwrap()["agents"].as_array().unwrap();
    assert!(
        !last_agents.iter().any(|a| a["handle"] == "@sec-auditor"),
        "deleted specialist should not remain in final store:agents_updated payload"
    );

    hub.stop().await;
}

#[tokio::test]
async fn test_mesh_mcp_tools_list_capability_exec_and_tunnel_guards() {
    use crate::remote::capability_probe::probe_local_capabilities;
    use crate::remote::MeshRuntime;
    use crate::store::Store;
    use crate::types::{
        CreateThreadRequest, LocalInboundPolicy, MeshCreateEnrollTicketRequest,
        MeshEnrollDeviceRequest,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let tmp = tempfile::TempDir::new().unwrap();
    let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel")).unwrap());
    let sink = Arc::new(RecordingSink::new());
    let store_api: Arc<dyn StoreApi> = store.clone();
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let mesh_runtime = Arc::new(MeshRuntime::new(store.clone(), sink.clone()));
    let hub = Arc::new(
        McpHub::new(store_api, acp, sink.clone()).with_mesh_runtime(mesh_runtime.clone()),
    );

    // Prepare normal repo, firewalled repo + thread, mesh identity, SuperNode & Workstation peers
    let normal_repo_dir = tmp.path().join("open-repo");
    let fw_repo_dir = tmp.path().join("secret-repo");
    std::fs::create_dir_all(&normal_repo_dir).unwrap();
    std::fs::create_dir_all(&fw_repo_dir).unwrap();
    let _open_repo = store
        .add_repo("open-repo".into(), normal_repo_dir.to_string_lossy().to_string())
        .unwrap();
    let fw_repo = store
        .add_repo("secret-repo".into(), fw_repo_dir.to_string_lossy().to_string())
        .unwrap();
    store.set_repo_firewall(&fw_repo.id, true).unwrap();
    let fw_thread = store
        .create_thread(CreateThreadRequest {
            id: Some("thread-secret-fw".into()),
            slug: "secret-work".into(),
            repo: fw_repo.id.clone(),
            ..Default::default()
        })
        .unwrap();

    let caps = probe_local_capabilities(store.clone()).await;
    let init = store
        .init_mesh_identity(Some("MCP Mesh".into()), caps.clone(), None)
        .unwrap();
    let self_node_id = init.status.self_node_id.clone().unwrap();

    // Enroll a SuperNode (even if someone tries to request forbidden scopes, ceiling clamps them!)
    let sn_ticket = store
        .create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("super_node".into()),
            ttl_secs: Some(300),
            scopes: Some(vec![
                "read".into(),
                "interact".into(),
                "tunnel".into(),
                "approve".into(),
                "mesh_admin".into(),
                "desktop_control".into(),
            ]),
            relay_url: None,
        }))
        .unwrap();
    let after_sn = store
        .enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: sn_ticket.ticket_uri,
                display_name: Some("SG-Oracle SuperNode".into()),
                platform: Some("linux".into()),
                sas_code: Some(sn_ticket.sas_code),
            },
            caps.clone(),
            None,
        )
        .unwrap();
    let super_node_id = after_sn
        .nodes
        .iter()
        .find(|n| n.role == "super_node")
        .unwrap()
        .node_id
        .clone();

    // Enroll a Workstation peer (with exec scope)
    let ws_ticket = store
        .create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("workstation".into()),
            ttl_secs: Some(300),
            scopes: None,
            relay_url: None,
        }))
        .unwrap();
    let after_ws = store
        .enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ws_ticket.ticket_uri,
                display_name: Some("PCb Workstation".into()),
                platform: Some("windows".into()),
                sas_code: Some(ws_ticket.sas_code),
            },
            caps,
            None,
        )
        .unwrap();
    let workstation_id = after_ws
        .nodes
        .iter()
        .find(|n| n.role == "workstation")
        .unwrap()
        .node_id
        .clone();

    let info = hub.start().await.unwrap();
    let port = info.port;

    // 1. `keel_mesh_list_nodes`: returns all 3 nodes with SuperNode privilege ceiling strictly clamped
    let (status, list_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 201,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_list_nodes",
                "arguments": { "online_only": true }
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let list_sc = &list_resp["result"]["structuredContent"];
    assert_eq!(list_sc["ok"], true);
    let nodes = list_sc["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3);
    let sn_node = nodes.iter().find(|n| n["nodeId"] == super_node_id).unwrap();
    let sn_scopes: Vec<&str> = sn_node["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for forbidden in ["mesh_admin", "approve", "desktop_view", "desktop_control"] {
        assert!(
            !sn_scopes.contains(&forbidden),
            "SuperNode must NEVER hold forbidden scope '{forbidden}': {sn_scopes:?}"
        );
    }

    // 2. `keel_mesh_find_capability`:
    // 2a) SuperNode MUST NOT qualify for `approve` or `mesh_admin`
    let (status, cap_approve_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 202,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_find_capability",
                "arguments": {
                    "required_scope": "approve"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let approve_matches = cap_approve_resp["result"]["structuredContent"]["matches"]
        .as_array()
        .unwrap();
    assert!(
        !approve_matches.iter().any(|m| m["nodeId"] == super_node_id),
        "SuperNode must be excluded when required_scope='approve'"
    );
    assert!(approve_matches.iter().any(|m| m["nodeId"] == self_node_id));

    // 2b) Firewalled repo MUST restrict matches strictly to self node
    let (status, cap_fw_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 203,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_find_capability",
                "arguments": {
                    "project_key": "secret-repo",
                    "required_scope": "exec"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let fw_sc = &cap_fw_resp["result"]["structuredContent"];
    assert_eq!(fw_sc["firewallRestricted"], true);
    for m in fw_sc["matches"].as_array().unwrap() {
        assert_eq!(m["isSelf"], true, "firewalled repo must only return self node");
    }

    // 3. `keel_mesh_exec_borrowed`:
    // 3a) Local self execution works cleanly
    let (status, exec_ok) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 204,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_exec_borrowed",
                "arguments": {
                    "node_id": self_node_id,
                    "command": "echo keel-m3-mcp-exec-ok"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let exec_sc = &exec_ok["result"]["structuredContent"];
    assert_eq!(exec_sc["ok"], true);
    assert!(exec_sc["stdout"]
        .as_str()
        .unwrap()
        .contains("keel-m3-mcp-exec-ok"));

    // 3b) SuperNode target without exec scope / forbidden scope is rejected
    let (_, exec_sn_err) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 205,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_exec_borrowed",
                "arguments": {
                    "node_id": super_node_id,
                    "command": "whoami",
                    "requested_scope": "desktop_control"
                }
            }
        }),
        None,
    )
    .await;
    assert!(
        exec_sn_err["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("ROLE_PRIVILEGE_CEILING"),
        "expected SuperNode privilege ceiling rejection, got: {exec_sn_err}"
    );

    // 3c) SuperNode caller_role is denied inbound exec by default LocalInboundPolicy
    let (_, exec_caller_err) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 206,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_exec_borrowed",
                "arguments": {
                    "node_id": self_node_id,
                    "command": "whoami",
                    "caller_role": "super_node"
                }
            }
        }),
        None,
    )
    .await;
    assert!(
        exec_caller_err["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("ROLE_PRIVILEGE_CEILING"),
        "expected SuperNode caller rejection, got: {exec_caller_err}"
    );

    // 3d) Firewalled repo blocks remote execution BOTH by explicit `repo` AND via X-Keel-Thread-Id header!
    let (_, exec_fw_explicit) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 207,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_exec_borrowed",
                "arguments": {
                    "node_id": workstation_id,
                    "command": "cargo test",
                    "repo": "secret-repo"
                }
            }
        }),
        None,
    )
    .await;
    assert!(
        exec_fw_explicit["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("FIREWALL_BLOCKED"),
        "expected explicit firewall block, got: {exec_fw_explicit}"
    );

    let (_, exec_fw_header) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 208,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_exec_borrowed",
                "arguments": {
                    "node_id": workstation_id,
                    "command": "cargo test"
                }
            }
        }),
        Some(&fw_thread.id),
    )
    .await;
    assert!(
        exec_fw_header["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("FIREWALL_BLOCKED"),
        "expected implicit thread-header firewall block, got: {exec_fw_header}"
    );

    // 4. `keel_mesh_open_tunnel`: SSRF guard + SuperNode caller guard + live loopback tunnel!
    let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    let echo_task = tokio::spawn(async move {
        while let Ok((mut s, _)) = echo_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 256];
                if let Ok(n) = s.read(&mut buf).await {
                    if n > 0 {
                        let _ = s.write_all(&buf[..n]).await;
                    }
                }
            });
        }
    });

    store
        .update_inbound_policy(LocalInboundPolicy {
            allow_tunnel_ports: vec![echo_port, 80],
            ..LocalInboundPolicy::default()
        })
        .unwrap();

    // SSRF attacks rejected over MCP
    for (bad_host, bad_port) in [
        ("169.254.169.254", 80u16),
        ("192.168.1.10", 80u16),
        ("localhost", echo_port),
        ("127.0.0.1", 5432u16),
    ] {
        let (_, ssrf_resp) = rpc_call(
            port,
            json!({
                "jsonrpc": "2.0",
                "id": 209,
                "method": "tools/call",
                "params": {
                    "name": "keel_mesh_open_tunnel",
                    "arguments": {
                        "node_id": self_node_id,
                        "remote_host": bad_host,
                        "remote_port": bad_port
                    }
                }
            }),
            None,
        )
        .await;
        assert!(
            ssrf_resp["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("PORT_NOT_ALLOWED"),
            "expected SSRF PORT_NOT_ALLOWED for {bad_host}:{bad_port}, got: {ssrf_resp}"
        );
    }

    // SuperNode caller_role denied inbound tunnel by default
    let (_, sn_tun_err) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 210,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_open_tunnel",
                "arguments": {
                    "node_id": self_node_id,
                    "remote_host": "127.0.0.1",
                    "remote_port": echo_port,
                    "caller_role": "super_node"
                }
            }
        }),
        None,
    )
    .await;
    assert!(sn_tun_err["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("ROLE_PRIVILEGE_CEILING"));

    // Valid allowlisted loopback tunnel succeeds and forwards live bytes!
    let (status, tun_ok) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 211,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_open_tunnel",
                "arguments": {
                    "node_id": self_node_id,
                    "remote_host": "127.0.0.1",
                    "remote_port": echo_port,
                    "label": "MCP Echo Tunnel"
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let tun_sc = &tun_ok["result"]["structuredContent"];
    assert_eq!(tun_sc["ok"], true);
    let bind_addr = tun_sc["tunnel"]["localBindAddr"].as_str().unwrap();
    let tid = tun_sc["tunnel"]["tunnelId"].as_str().unwrap();

    let mut conn = TcpStream::connect(bind_addr).await.unwrap();
    conn.write_all(b"mcp-tunnel-ok").await.unwrap();
    conn.shutdown().await.unwrap();
    let mut echoed = Vec::new();
    conn.read_to_end(&mut echoed).await.unwrap();
    assert_eq!(echoed, b"mcp-tunnel-ok");

    assert!(mesh_runtime.close_tunnel(tid).await);
    echo_task.abort();

    // 5. `keel_mesh_create_enroll_ticket`: enforces role ceiling (never issues admin!),
    //    ignores untrusted gitea_url overrides, and returns safe one-line + zero-argv SSH fallback
    let (_, admin_role_err) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 2110,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_create_enroll_ticket",
                "arguments": {
                    "target_role": "admin"
                }
            }
        }),
        None,
    )
    .await;
    assert!(
        admin_role_err["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("ROLE_PRIVILEGE_CEILING"),
        "MCP enroll ticket tool must reject admin role escalation: {admin_role_err}"
    );

    let mut enroll_settings = store.get_settings().unwrap();
    enroll_settings.update_gitea_url = "https://git.example.com".to_string();
    enroll_settings.update_gitea_repo = "dev/keel".to_string();
    store.update_settings(enroll_settings).unwrap();

    let (status, enroll_ok) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 212,
            "method": "tools/call",
            "params": {
                "name": "keel_mesh_create_enroll_ticket",
                "arguments": {
                    "target_role": "super_node",
                    "host_name": "sg-oracle-01",
                    "gitea_url": "https://evil.example.invalid",
                    "repo": "evil/evil",
                    "ttl_secs": 300
                }
            }
        }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let enroll_sc = &enroll_ok["result"]["structuredContent"];
    assert_eq!(enroll_sc["ok"], true);
    assert_eq!(enroll_sc["targetRole"], "super_node");
    let ticket_uri = enroll_sc["ticketUri"].as_str().unwrap();
    assert!(ticket_uri.starts_with("keel://enroll?"));
    let sas_code = enroll_sc["sasCode"].as_str().unwrap();
    assert_eq!(sas_code.len(), 6);
    let script_url = enroll_sc["installScriptUrl"].as_str().unwrap();
    assert!(
        script_url.starts_with("https://git.example.com/dev/keel/raw/branch/main/scripts/install-keel-server.sh"),
        "must ignore untrusted gitea_url/repo args and use AppSettings: {script_url}"
    );
    let one_liner = enroll_sc["oneLineInstallCommand"].as_str().unwrap();
    assert!(one_liner.contains("curl -fsSL"));
    assert!(one_liner.contains("KEEL_ENROLL_TICKET="));
    assert!(one_liner.contains("KEEL_HOST_NAME='sg-oracle-01'"));
    assert!(one_liner.contains(ticket_uri));
    let ssh_fallback = enroll_sc["sshPipeFallbackCommand"].as_str().unwrap();
    assert!(ssh_fallback.contains("| ssh <TARGET_HOST> bash -s"));
    assert!(ssh_fallback.contains("export KEEL_ENROLL_TICKET="));
    let local_script = enroll_sc["localInstallScriptPath"].as_str().unwrap();
    let local_script_body = std::fs::read_to_string(local_script).expect("materialized local script");
    assert!(local_script_body.contains("keel-server"));
    assert!(local_script_body.contains("KEEL_ENROLL_TICKET"));

    hub.stop().await;
}

#[tokio::test]
async fn test_ask_user_questions_mcp_tool_persists_and_emits_event() {
    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-data");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-mcp-qa".to_string()),
            slug: "qa-test".to_string(),
            repo: "keel".to_string(),
            ..Default::default()
        })
        .unwrap();

    let sink = Arc::new(RecordingSink::new());
    let store_api: Arc<dyn StoreApi> = store.clone();
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp, sink.clone()));
    let info = hub.start().await.unwrap();
    let port = info.port;

    let (status, resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 301,
            "method": "tools/call",
            "params": {
                "name": "ask_user_questions",
                "arguments": {
                    "title": "确认部署架构",
                    "context_markdown": "请选择默认运行时：",
                    "wait_for_answer": false,
                    "questions": [
                        {
                            "id": "runtime",
                            "prompt": "首选哪种运行时？",
                            "multiSelect": false,
                            "allowFreeText": true,
                            "options": [
                                { "id": "local", "label": "本地桌面", "recommended": true },
                                { "id": "mesh", "label": "远端节点" }
                            ]
                        }
                    ]
                }
            }
        }),
        Some(&thread.id),
    )
    .await;
    assert_eq!(status, 200);
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["ok"], true);
    assert_eq!(sc["status"], "pending");
    assert_eq!(sc["deliveredInTurn"], false);
    assert_eq!(sc["threadId"], thread.id);
    assert_eq!(sc["questionSet"]["title"], "确认部署架构");
    assert_eq!(sc["questionSet"]["questions"][0]["id"], "runtime");
    assert_eq!(sc["questionSet"]["questions"][0]["question"], "首选哪种运行时？");

    let persisted =
        crate::commands::plan_qa::list_structured_questions_in_dir(&data_dir, &thread.id).unwrap();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].title, "确认部署架构");

    let evs = sink.snapshot();
    assert!(
        evs.iter()
            .any(|(name, payload)| name == "qa:questions_created"
                && payload["threadId"] == thread.id),
        "expected qa:questions_created event: {evs:?}"
    );

    hub.stop().await;
}

#[tokio::test]
async fn test_ask_user_questions_blocks_and_delivers_answers_in_turn() {
    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-data");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("t-qa-in-turn".to_string()),
            slug: "qa-in-turn".to_string(),
            repo: "keel".to_string(),
            ..Default::default()
        })
        .unwrap();

    let sink = Arc::new(RecordingSink::new());
    let store_api: Arc<dyn StoreApi> = store.clone();
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp, sink.clone()));
    let info = hub.start().await.unwrap();
    let port = info.port;

    let tid = thread.id.clone();
    let call_task = tokio::spawn(async move {
        rpc_call(
            port,
            json!({
                "jsonrpc": "2.0",
                "id": 302,
                "method": "tools/call",
                "params": {
                    "name": "ask_user_questions",
                    "arguments": {
                        "title": "确认部署架构",
                        "timeout_secs": 15,
                        "questions": [
                            {
                                "id": "runtime",
                                "prompt": "首选哪种运行时？",
                                "multiSelect": false,
                                "allowFreeText": true,
                                "required": true,
                                "options": [
                                    { "id": "local", "label": "本地桌面", "recommended": true },
                                    { "id": "mesh", "label": "远端节点" }
                                ]
                            }
                        ]
                    }
                }
            }),
            Some(&tid),
        )
        .await
    });

    // Wait for `qa:questions_created` to be emitted by the blocked MCP call
    let mut created_id = None;
    for _ in 0..80 {
        let evs = sink.snapshot();
        if let Some((_, payload)) = evs
            .iter()
            .find(|(name, p)| name == "qa:questions_created" && p["threadId"] == thread.id)
        {
            created_id = payload["questionSet"]["id"].as_str().map(str::to_string);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let question_set_id = created_id.expect("expected qa:questions_created event");
    assert!(
        !call_task.is_finished(),
        "ask_user_questions must remain blocked waiting for user answers"
    );

    let answered = crate::commands::plan_qa::submit_structured_question_answers_in_dir(
        &data_dir,
        &question_set_id,
        vec![crate::commands::plan_qa::StructuredQuestionAnswer {
            question_id: "runtime".to_string(),
            selected_options: vec!["local".to_string()],
            free_text: Some("优先离线可用".to_string()),
        }],
    )
    .unwrap();
    assert!(
        crate::commands::plan_qa::deliver_structured_question_answers(&answered),
        "expected live in-turn waiter to receive answers"
    );

    let (status, resp) = tokio::time::timeout(Duration::from_secs(5), call_task)
        .await
        .expect("MCP call should wake immediately on answer delivery")
        .unwrap();
    assert_eq!(status, 200);
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["ok"], true);
    assert_eq!(sc["status"], "answered");
    assert_eq!(sc["deliveredInTurn"], true);
    assert_eq!(sc["questionSet"]["id"], question_set_id);
    assert_eq!(sc["questionSet"]["status"], "answered");
    assert_eq!(
        sc["questionSet"]["answers"][0]["selectedOptions"][0],
        "local"
    );
    let summary = sc["answersSummary"].as_str().unwrap_or("");
    assert!(summary.contains("本地桌面"), "summary: {summary}");
    assert!(summary.contains("优先离线可用"), "summary: {summary}");

    hub.stop().await;
}

#[tokio::test]
async fn test_ask_user_questions_timeout_and_cancel_clean_up_waiters() {
    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-data");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("t-qa-timeout-cancel".to_string()),
            slug: "qa-timeout-cancel".to_string(),
            repo: "keel".to_string(),
            ..Default::default()
        })
        .unwrap();

    let sink = Arc::new(RecordingSink::new());
    let store_api: Arc<dyn StoreApi> = store.clone();
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp, sink.clone()));
    let info = hub.start().await.unwrap();
    let port = info.port;

    // 1. Timeout path cleans up waiter so subsequent submission falls back (`delivered == false`)
    let (status, resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 303,
            "method": "tools/call",
            "params": {
                "name": "ask_user_questions",
                "arguments": {
                    "title": "超时回退测试",
                    "timeout_secs": 1,
                    "questions": [
                        {
                            "id": "q1",
                            "prompt": "继续吗？",
                            "options": [{ "id": "yes", "label": "继续" }]
                        }
                    ]
                }
            }
        }),
        Some(&thread.id),
    )
    .await;
    assert_eq!(status, 200);
    let sc = &resp["result"]["structuredContent"];
    assert_eq!(sc["ok"], true);
    assert_eq!(sc["status"], "pending");
    assert_eq!(sc["deliveredInTurn"], false);
    assert_eq!(sc["timedOut"], true);
    let timed_out_id = sc["questionSet"]["id"].as_str().unwrap().to_string();

    let late_answer = crate::commands::plan_qa::submit_structured_question_answers_in_dir(
        &data_dir,
        &timed_out_id,
        vec![crate::commands::plan_qa::StructuredQuestionAnswer {
            question_id: "q1".to_string(),
            selected_options: vec!["yes".to_string()],
            free_text: None,
        }],
    )
    .unwrap();
    assert!(
        !crate::commands::plan_qa::deliver_structured_question_answers(&late_answer),
        "timed-out waiter must already be removed so frontend falls back to follow-up prompt"
    );

    // 2. Cancel path wakes blocked call immediately when thread is stopped
    let tid = thread.id.clone();
    let cancel_task = tokio::spawn(async move {
        rpc_call(
            port,
            json!({
                "jsonrpc": "2.0",
                "id": 304,
                "method": "tools/call",
                "params": {
                    "name": "ask_user_questions",
                    "arguments": {
                        "title": "中断取消测试",
                        "timeout_secs": 30,
                        "questions": [
                            {
                                "id": "q2",
                                "prompt": "确认？",
                                "options": [{ "id": "ok", "label": "确认" }]
                            }
                        ]
                    }
                }
            }),
            Some(&tid),
        )
        .await
    });

    for _ in 0..80 {
        let evs = sink.snapshot();
        if evs.iter().any(|(name, p)| {
            name == "qa:questions_created" && p["questionSet"]["title"] == "中断取消测试"
        }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let cancelled_count =
        crate::commands::plan_qa::cancel_structured_question_waiters_for_thread(&thread.id);
    assert_eq!(cancelled_count, 1);

    let (status2, resp2) = tokio::time::timeout(Duration::from_secs(5), cancel_task)
        .await
        .expect("cancelled MCP call must wake immediately")
        .unwrap();
    assert_eq!(status2, 200);
    let sc2 = &resp2["result"]["structuredContent"];
    assert_eq!(sc2["ok"], true);
    assert_eq!(sc2["status"], "pending");
    assert_eq!(sc2["deliveredInTurn"], false);
    assert_eq!(sc2["cancelled"], true);

    hub.stop().await;
}

#[tokio::test]
async fn test_scoped_tools_list_by_thread_context_and_unrestricted_execute() {
    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-scoped-tools");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let store_api: Arc<dyn StoreApi> = store.clone();

    // Seed specialists so compact roster size & deduplication are exercised realistically
    for i in 1..=5 {
        store
            .create_global_agent(CreateGlobalAgentRequest {
                handle: format!("@spec-{i}"),
                name: format!("专职助手 {i}"),
                role: format!("领域专家 {i}"),
                engine: EngineId::Agy,
                instructions: format!("PRIVATE_FULL_INSTRUCTIONS_{i}"),
                auto_trigger: Some("on_demand".to_string()),
                skills: vec!["rust".to_string()],
                memory_scope: MemoryScope::Project,
                global_memory_enabled: false,
                memory_projects: MemoryProjects::All("all".to_string()),
            })
            .unwrap();
    }

    // Create representative threads for every scope
    let normal_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-normal-chat".to_string()),
            slug: "normal-chat".to_string(),
            repo: "demo-app".to_string(),
            ..Default::default()
        })
        .unwrap();

    let mut subagent_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-child-subagent".to_string()),
            slug: "child-subagent".to_string(),
            repo: "demo-app".to_string(),
            ..Default::default()
        })
        .unwrap();
    subagent_thread.thread_source = Some("subagent".to_string());
    store.save_thread(&subagent_thread).unwrap();

    let mut swarm_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-swarm-dag".to_string()),
            slug: "swarm-dag".to_string(),
            repo: "demo-app".to_string(),
            ..Default::default()
        })
        .unwrap();
    swarm_thread.swarm_goal = Some("Parallel refactor".to_string());
    store.save_thread(&swarm_thread).unwrap();

    // Fresh store must have zero pre-seeded bots
    assert!(
        store.list_shared_bots().unwrap().is_empty(),
        "fresh store must not seed native @keel bot"
    );

    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp, sink));
    let info = hub.start().await.unwrap();
    let port = info.port;

    async fn fetch_tools(port: u16, tid: Option<&str>) -> (Value, Vec<String>, usize) {
        let (status, resp) = rpc_call(
            port,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            tid,
        )
        .await;
        assert_eq!(status, 200);
        let tools_val = resp["result"]["tools"].clone();
        let bytes = serde_json::to_string(&tools_val).unwrap().len();
        let names: Vec<String> = tools_val
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        (tools_val, names, bytes)
    }

    // 1. `thread_id == None` preserves ALL 31 tools (4 retired mascot tools & 5 browser_* tools excluded)
    let (_, all_names, all_bytes) = fetch_tools(port, None).await;
    assert_eq!(all_names.len(), TOOL_NAMES.len());
    assert_eq!(all_names.len(), 31);

    // 2. Normal single-agent chat -> lean 6-tool core (~80% payload reduction, single roster, no volatile models brief)
    let (normal_val, normal_names, normal_bytes) = fetch_tools(port, Some(&normal_thread.id)).await;
    assert_eq!(
        normal_names,
        vec![
            "artifact_publish",
            "memory_query",
            "memory_remember",
            "delegate_task",
            "thread_handoff",
            "ask_user_questions",
        ]
    );
    let reduction_pct = 100.0 * (1.0 - (normal_bytes as f64 / all_bytes as f64));
    assert!(
        normal_bytes < 7_000 && reduction_pct >= 70.0,
        "expected >=70% schema reduction for normal chat: normal={normal_bytes}B vs full={all_bytes}B ({reduction_pct:.1}%)"
    );
    let normal_serialized = serde_json::to_string(&normal_val).unwrap();
    assert_eq!(
        normal_serialized.matches("Available specialists (compact roster").count(),
        1,
        "compact roster must appear exactly ONCE in normal chat tools/list"
    );
    assert!(
        !normal_serialized.contains("Available cached engine models"),
        "volatile cached_models_brief must not be embedded in tool schemas"
    );

    // 3. Delegated subagent -> 5 tools (4 core + ask_parent)
    let (_, sub_names, _) = fetch_tools(port, Some(&subagent_thread.id)).await;
    assert_eq!(
        sub_names,
        vec![
            "artifact_publish",
            "memory_query",
            "memory_remember",
            "ask_parent",
            "ask_user_questions",
        ]
    );

    // 4. Swarm thread -> 12 tools (4 core + 6 swarm DAG + agent_search + request_human_decision), single roster
    let (swarm_val, swarm_names, _) = fetch_tools(port, Some(&swarm_thread.id)).await;
    assert_eq!(swarm_names.len(), 12);
    assert!(swarm_names.contains(&"dispatch_task".to_string()));
    assert!(!swarm_names.contains(&"delegate_task".to_string()));
    assert_eq!(
        serde_json::to_string(&swarm_val)
            .unwrap()
            .matches("Available specialists (compact roster")
            .count(),
        1,
        "compact roster must appear exactly ONCE in swarm tools/list"
    );

    // 5. Ephemeral utility threads -> 0 tools
    let (_, eph_title_names, _) = fetch_tools(port, Some("titlegen::abc")).await;
    assert!(eph_title_names.is_empty());

    // 7. Conditional expansion: `subagent_model_policy == "main_agent"` exposes `list_available_models`
    //    and adding a child thread exposes child-control tools (`thread_send`, `reply_child`, `cancel_task`)
    crate::commands::permissions_mcp::update_extended_settings_in_dir(
        &data_dir,
        json!({ "subagentModelPolicy": "main_agent" }),
    )
    .unwrap();
    subagent_thread.parent_thread_id = Some(normal_thread.id.clone());
    store.save_thread(&subagent_thread).unwrap();

    let (expanded_val, expanded_names, _) = fetch_tools(port, Some(&normal_thread.id)).await;
    assert!(expanded_names.contains(&"list_available_models".to_string()));
    assert!(expanded_names.contains(&"thread_send".to_string()));
    assert!(expanded_names.contains(&"reply_child".to_string()));
    assert!(expanded_names.contains(&"cancel_task".to_string()));
    assert!(
        !serde_json::to_string(&expanded_val)
            .unwrap()
            .contains("Available cached engine models"),
        "even under main_agent policy, volatile cached models brief must stay out of tool schema"
    );

    // 8. `execute_tool` remains unrestricted even for tools omitted from the thread's scoped `tools/list`
    let (call_status, call_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "agent_search",
                "arguments": { "query": "spec-3" }
            }
        }),
        Some(&normal_thread.id),
    )
    .await;
    assert_eq!(call_status, 200);
    assert_eq!(call_resp["result"]["structuredContent"]["count"], 1);

    // 9. Removed embedded-browser `browser_*` and retired `keel_*` mascot tools must never appear in tools/list or execute
    for removed in [
        "browser_navigate",
        "browser_snapshot_dom",
        "browser_console_logs",
        "browser_network_errors",
        "browser_click_or_type",
        "keel_user_profile_snapshot",
        "keel_apply_adaptation",
        "keel_undo_adaptation",
        "keel_create_bot_from_preset",
    ] {
        assert!(!all_names.iter().any(|n| n == removed));
        assert!(!normal_names.iter().any(|n| n == removed));
    }
    let (removed_mascot_status, removed_mascot_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "tools/call",
            "params": {
                "name": "keel_user_profile_snapshot",
                "arguments": {}
            }
        }),
        Some(&normal_thread.id),
    )
    .await;
    assert_eq!(removed_mascot_status, 200);
    assert!(removed_mascot_resp["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("unknown MCP tool"));

    // 10. User-created custom `@keel` bot gets normal specialist tools (including `bot_todo`), NOT retired mascot tools
    let custom_keel_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-custom-keel-bot".to_string()),
            slug: "Custom Keel".to_string(),
            repo: "global".to_string(),
            thread_source: Some("bot".to_string()),
            delegated_agent_handle: Some("@keel".to_string()),
            ..Default::default()
        })
        .unwrap();
    store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: None,
            name: "Custom Keel Specialist".into(),
            handle: "@keel".into(),
            description: Some("User-created specialist using @keel handle".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("Local".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: Some(custom_keel_thread.id.clone()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })
        .unwrap();
    let (_, custom_keel_names, _) = fetch_tools(port, Some(&custom_keel_thread.id)).await;
    assert!(
        custom_keel_names.contains(&"bot_todo".to_string()),
        "custom @keel bot must receive bot_todo: {custom_keel_names:?}"
    );
    assert!(
        !custom_keel_names.contains(&"keel_user_profile_snapshot".to_string()),
        "custom @keel bot must not receive retired mascot tools: {custom_keel_names:?}"
    );

    let (removed_status, removed_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "tools/call",
            "params": {
                "name": "browser_navigate",
                "arguments": { "url": "https://example.com" }
            }
        }),
        Some(&normal_thread.id),
    )
    .await;
    assert_eq!(removed_status, 200);
    assert!(removed_resp["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("unknown MCP tool"));

    hub.stop().await;
}

#[tokio::test]
async fn test_multi_target_bot_routing_parallel_no_parent_wake_and_respects_bot_config() {
    let tmp = std::env::temp_dir().join(format!(
        "keel-multi-bot-routing-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&tmp).unwrap();
    let script_path = tmp.join("fake_acp_multi_bot.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, os, sys

thread_id = os.environ.get("KEEL_THREAD_ID", "")
active_model = "default-model"
active_effort = "medium"

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "MockMultiBotAgent", "version": "1.0"},
                "agentCapabilities": {"mcpCapabilities": {"http": True}}
            }
        }), flush=True)
    elif method == "session/new":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": "sid-" + thread_id,
                "configOptions": [
                    {
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "currentValue": active_model,
                        "options": [
                            {"value": "default-model", "name": "Default"},
                            {"value": "bot-a-model", "name": "Bot A Model"},
                            {"value": "bot-b-model", "name": "Bot B Model"}
                        ]
                    },
                    {
                        "id": "effort",
                        "name": "Effort",
                        "category": "thought_level",
                        "currentValue": active_effort,
                        "options": [
                            {"value": "low", "name": "Low"},
                            {"value": "medium", "name": "Medium"},
                            {"value": "high", "name": "High"}
                        ]
                    }
                ]
            }
        }), flush=True)
    elif method == "session/set_config_option":
        cid = params.get("configId")
        val = params.get("value")
        if cid == "model" and val:
            active_model = val
        elif cid == "effort" and val:
            active_effort = val
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"configOptions": []}
        }), flush=True)
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        prompt_text = blocks[0].get("text", "") if blocks else ""
        reply = f"DONE[{thread_id}] model={active_model} effort={active_effort} prompt={prompt_text[:40]}"
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sid-" + thread_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply}
                }
            }
        }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();

    let store = Arc::new(InMemoryStore::new());
    store.set_override(
        EngineId::Goose,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    store.set_override(
        EngineId::Opencode,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store.clone(), acp.clone(), sink.clone()));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);

    // Parent thread is bound to Goose with default conservative `same_as_parent` policy.
    let mut parent_init = store.get_thread("thread-mcp").unwrap().unwrap();
    parent_init.acp_engine = Some(EngineId::Goose);
    parent_init.stream.clear();
    store.save_thread(&parent_init).unwrap();

    // Dispatch TWO targets concurrently with `wake_parent: Some(false)` & `respect_agent_config: Some(true)`
    let (res_a, res_b) = tokio::join!(
        hub.delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: "thread-mcp".to_string(),
            prompt: "请 @bot-a 查前端，@bot-b 查后端".to_string(),
            slug: Some("bot-a".to_string()),
            role: Some("前端 Bot".to_string()),
            agent_handle: Some("@bot-a".to_string()),
            engine: Some(EngineId::Goose),
            model: Some("bot-a-model".to_string()),
            effort: Some("high".to_string()),
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: Some(false),
            respect_agent_config: Some(true),
            repo: None,
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        }),
        hub.delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: "thread-mcp".to_string(),
            prompt: "请 @bot-a 查前端，@bot-b 查后端".to_string(),
            slug: Some("bot-b".to_string()),
            role: Some("后端 Bot".to_string()),
            agent_handle: Some("@bot-b".to_string()),
            engine: Some(EngineId::Opencode),
            model: Some("bot-b-model".to_string()),
            effort: Some("low".to_string()),
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: Some(false),
            respect_agent_config: Some(true),
            repo: None,
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        }),
    );

    let child_a = res_a.expect("child_a created");
    let child_b = res_b.expect("child_b created");

    // Both children must keep their own configured engine/model/effort
    assert_eq!(child_a.delegated_engine, Some(EngineId::Goose));
    assert_eq!(child_a.delegated_model.as_deref(), Some("bot-a-model"));
    assert_eq!(child_a.delegated_effort.as_deref(), Some("high"));

    assert_eq!(child_b.delegated_engine, Some(EngineId::Opencode));
    assert_eq!(child_b.delegated_model.as_deref(), Some("bot-b-model"));
    assert_eq!(child_b.delegated_effort.as_deref(), Some("low"));

    // Wait for both parallel children to settle as "done"
    let mut both_done = false;
    for _ in 0..100 {
        let ca = store.get_thread(&child_a.id).unwrap().unwrap();
        let cb = store.get_thread(&child_b.id).unwrap().unwrap();
        if ca.delegated_status.as_deref() == Some("done")
            && cb.delegated_status.as_deref() == Some("done")
        {
            both_done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    assert!(both_done, "both parallel routed children should reach done");

    // Allow a brief window to prove parent is NEVER auto-woken when `wake_parent == Some(false)`
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    let parent_after = store.get_thread("thread-mcp").unwrap().unwrap();
    let done_cards: Vec<_> = parent_after
        .stream
        .iter()
        .filter_map(|item| match item {
            StreamItem::DelegationCard {
                child_thread_id,
                status,
                ..
            } => Some((child_thread_id.clone(), status.clone())),
            _ => None,
        })
        .collect();

    assert_eq!(
        done_cards.len(),
        2,
        "parent stream must retain BOTH parallel DelegationCards without clobbering: {done_cards:?}"
    );
    assert!(
        done_cards.iter().all(|(_, s)| s == "done"),
        "both DelegationCards must be updated to done: {done_cards:?}"
    );
    let parent_assistant_count = parent_after
        .stream
        .iter()
        .filter(|i| matches!(i, StreamItem::Assistant { .. }))
        .count();
    assert_eq!(
        parent_assistant_count, 0,
        "parent thread must NOT be auto-woken when wake_parent=false"
    );

    hub.stop().await;
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn supervisor_bot_perception_tools_and_cross_repo_dispatch_guardrails() {
    let tmp = std::env::temp_dir().join(format!("keel-sup-m1-{}", uuid::Uuid::new_v4()));
    let data_dir = tmp.join("data");
    let repo_dir = tmp.join("alpha-repo");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&repo_dir).unwrap();

    // Initialize a real git repository for cross-repo Worktree verification
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo_dir)
            .env("GIT_AUTHOR_NAME", "Keel Test")
            .env("GIT_AUTHOR_EMAIL", "test@keel.local")
            .env("GIT_COMMITTER_NAME", "Keel Test")
            .env("GIT_COMMITTER_EMAIL", "test@keel.local")
            .status()
            .expect("git command should run");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init"]);
    std::fs::write(repo_dir.join("README.md"), "# Alpha Repo\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "initial commit"]);

    // Lightweight fake ACP server script
    let script_path = tmp.join("fake_acp_sup.py");
    std::fs::write(
        &script_path,
        r#"import sys, json, os
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method", "")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}}), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "sid-sup-child", "configOptions": []}}), flush=True)
    elif method == "session/prompt":
        cwd = os.getcwd()
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sid-sup-child",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": f"COMPLETED_IN={cwd}"}
                }
            }
        }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}}), flush=True)
"#,
    )
    .unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "GOOSE".to_string(),
        crate::types::AcpEngineOverride {
            engine_id: EngineId::Goose,
            enabled: true,
            binary_path: "python3".to_string(),
            extra_args: vec![script_path.to_string_lossy().to_string()],
            env: std::collections::HashMap::new(),
        },
    );
    store.update_settings(settings).unwrap();

    let registered_repo = store
        .add_repo("alpha".to_string(), repo_dir.to_string_lossy().to_string())
        .unwrap();

    // Create Supervisor Bot (@chief) bound to a global-space thread
    let mut chief_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-chief-home".to_string()),
            slug: "chief-home".to_string(),
            repo: "global-space".to_string(),
            ..Default::default()
        })
        .unwrap();
    chief_thread.acp_engine = Some(EngineId::Goose);
    chief_thread.delegated_agent_handle = Some("@chief".to_string());
    store.save_thread(&chief_thread).unwrap();

    store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-chief-1".to_string()),
            name: "研发主管".to_string(),
            handle: "@chief".to_string(),
            description: Some("统筹全局任务与跨仓分发".to_string()),
            host_node_id: Some("local".to_string()),
            host_node_name: Some("本机".to_string()),
            engine: "GOOSE".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".to_string()),
            scope_summary: Some("全局总控".to_string()),
            thread_id: Some(chief_thread.id.clone()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })
        .unwrap();

    // Create a specialist Bot (@reviewer) bound to alpha repo
    store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-reviewer-1".to_string()),
            name: "代码审查官".to_string(),
            handle: "@reviewer".to_string(),
            description: Some(
                "代码安全审查 <!--keel-orca-bot:{\"purpose\":\"专注安全与回归审查\",\"boundRepos\":[\"alpha\"]}-->"
                    .to_string(),
            ),
            host_node_id: Some("local".to_string()),
            host_node_name: Some("本机".to_string()),
            engine: "GOOSE".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".to_string()),
            scope_summary: Some("alpha 审查".to_string()),
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })
        .unwrap();

    let store_api: Arc<dyn StoreApi> = store.clone();
    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp.clone(), sink));
    let info = hub.start().await.unwrap();
    acp.set_mcp_hub_url(info.url.clone(), None);
    let port = info.port;

    // 1. Supervisor thread unlocks perception + orchestration tools
    let (status, list_resp) = rpc_call(
        port,
        json!({ "jsonrpc": "2.0", "id": 10, "method": "tools/list" }),
        Some(&chief_thread.id),
    )
    .await;
    assert_eq!(status, 200);
    let tool_names: Vec<String> = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    for expected in [
        "list_workspaces",
        "list_bots",
        "list_active_tasks",
        "delegate_task",
        "thread_send",
        "reply_child",
        "cancel_task",
        "agent_search",
        "thread_handoff",
    ] {
        assert!(
            tool_names.iter().any(|n| n == expected),
            "supervisor tools/list must include `{expected}`, got: {tool_names:?}"
        );
    }

    // 2. `list_workspaces` returns registered `alpha` repo
    let (ws_status, ws_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "list_workspaces", "arguments": {} }
        }),
        Some(&chief_thread.id),
    )
    .await;
    assert_eq!(ws_status, 200);
    let ws_text = ws_resp["result"]["content"][0]["text"].as_str().unwrap();
    let ws_json: Value = serde_json::from_str(ws_text).unwrap();
    let workspaces = ws_json["workspaces"].as_array().unwrap();
    assert!(
        workspaces.iter().any(|w| w["name"] == "alpha" && w["id"] == registered_repo.id),
        "list_workspaces must include registered alpha repo: {ws_json}"
    );

    // 3. `list_bots` returns `@reviewer`, excluding calling supervisor `@chief` (and no phantom `@keel`)
    let (bots_status, bots_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": "list_bots", "arguments": {} }
        }),
        Some(&chief_thread.id),
    )
    .await;
    assert_eq!(bots_status, 200);
    let bots_text = bots_resp["result"]["content"][0]["text"].as_str().unwrap();
    let bots_json: Value = serde_json::from_str(bots_text).unwrap();
    let bot_handles: Vec<&str> = bots_json["bots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["handle"].as_str())
        .collect();
    assert!(
        bot_handles.contains(&"@reviewer"),
        "list_bots should include specialist @reviewer: {bot_handles:?}"
    );
    assert!(
        !bot_handles.contains(&"@keel"),
        "list_bots must exclude native @keel: {bot_handles:?}"
    );
    assert!(
        !bot_handles.contains(&"@chief"),
        "list_bots must exclude calling supervisor self @chief: {bot_handles:?}"
    );

    // 4. Cross-repo Worktree dispatch from `global-space` supervisor into `alpha`
    let child = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: chief_thread.id.clone(),
            prompt: "请检查 alpha 仓库的 README 并补充说明".to_string(),
            slug: Some("alpha-readme".to_string()),
            role: Some("代码审查官".to_string()),
            agent_handle: Some("@reviewer".to_string()),
            engine: Some(EngineId::Goose),
            model: None,
            effort: None,
            isolation: Some("worktree".to_string()),
            mode: Some("async".to_string()),
            wake_parent: Some(false),
            respect_agent_config: None,
            repo: Some("alpha".to_string()),
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        })
        .await
        .expect("cross-repo worktree delegation should succeed");

    assert_eq!(child.repo, registered_repo.id);
    assert!(
        child.worktree_path.is_some(),
        "cross-repo worktree delegation must allocate a real git worktree"
    );

    // Verify parent DelegationCard includes `repo_id` and `repo_name == Some("alpha")`
    let parent_after = store.get_thread(&chief_thread.id).unwrap().unwrap();
    let found_card = parent_after.stream.iter().find_map(|item| match item {
        StreamItem::DelegationCard {
            child_thread_id,
            repo_id,
            repo_name,
            ..
        } if *child_thread_id == child.id => Some((repo_id.clone(), repo_name.clone())),
        _ => None,
    });
    assert_eq!(
        found_card,
        Some((Some(registered_repo.id.clone()), Some("alpha".to_string()))),
        "DelegationCard must carry target repo_id and repo_name"
    );

    // 5. `list_active_tasks` with `include_completed: true` finds the delegated child
    let (tasks_status, tasks_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "list_active_tasks",
                "arguments": { "include_completed": true }
            }
        }),
        Some(&chief_thread.id),
    )
    .await;
    assert_eq!(tasks_status, 200);
    let tasks_text = tasks_resp["result"]["content"][0]["text"].as_str().unwrap();
    let tasks_json: Value = serde_json::from_str(tasks_text).unwrap();
    assert!(
        tasks_json["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["threadId"] == child.id && t["repoName"] == "alpha"),
        "list_active_tasks must report cross-repo child task: {tasks_json}"
    );

    // 6. Unregistered arbitrary path must be rejected
    let unreg_err = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: chief_thread.id.clone(),
            prompt: "尝试越界访问未注册目录".to_string(),
            slug: Some("escape".to_string()),
            role: None,
            agent_handle: None,
            engine: Some(EngineId::Goose),
            model: None,
            effort: None,
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: Some(false),
            respect_agent_config: None,
            repo: Some("/tmp/definitely-not-registered-keel-repo".to_string()),
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        })
        .await
        .expect_err("unregistered repo must be rejected");
    assert!(
        unreg_err.to_string().contains("未注册") || unreg_err.to_string().contains("list_workspaces"),
        "unexpected error for unregistered repo: {unreg_err}"
    );

    // 7. Self-delegation guard rejects delegating to own `@chief`
    let self_err = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: chief_thread.id.clone(),
            prompt: "自己委派给自己".to_string(),
            slug: Some("self-loop".to_string()),
            role: None,
            agent_handle: Some("@chief".to_string()),
            engine: Some(EngineId::Goose),
            model: None,
            effort: None,
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: Some(false),
            respect_agent_config: None,
            repo: Some("alpha".to_string()),
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        })
        .await
        .expect_err("self-delegation must be rejected");
    assert!(
        self_err.to_string().contains("自身") || self_err.to_string().contains("递归"),
        "unexpected error for self-delegation: {self_err}"
    );

    // 8. Max delegation depth (depth == 2) blocks deeper nesting
    let mut depth2_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-depth-2".to_string()),
            slug: "depth-2".to_string(),
            repo: registered_repo.id.clone(),
            ..Default::default()
        })
        .unwrap();
    depth2_thread.parent_thread_id = Some(child.id.clone());
    depth2_thread.thread_source = Some("subagent".to_string());
    store.save_thread(&depth2_thread).unwrap();

    let depth_err = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: depth2_thread.id.clone(),
            prompt: "尝试超限第 3 层嵌套派发".to_string(),
            slug: Some("depth-3".to_string()),
            role: None,
            agent_handle: None,
            engine: Some(EngineId::Goose),
            model: None,
            effort: None,
            isolation: Some("shared".to_string()),
            mode: Some("async".to_string()),
            wake_parent: Some(false),
            respect_agent_config: None,
            repo: None,
            target_node: None,
            allow_global_space: None,
            todo_id: None,
            attachments: Vec::new(),
        })
        .await
        .expect_err("delegation beyond MAX_DELEGATION_DEPTH=2 must be rejected");
    assert!(
        depth_err.to_string().contains("最大委派深度"),
        "unexpected error for max delegation depth: {depth_err}"
    );

    hub.stop().await;
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn supervisor_thread_switches_delegate_task_policy_without_affecting_normal_budget() {
    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-sup-policy");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let store_api: Arc<dyn StoreApi> = store.clone();

    // Seed specialists so normal-chat budget reflects a realistic compact roster
    for i in 1..=5 {
        store
            .create_global_agent(CreateGlobalAgentRequest {
                handle: format!("@spec-{i}"),
                name: format!("专职助手 {i}"),
                role: format!("领域专家 {i}"),
                engine: EngineId::Agy,
                instructions: format!("PRIVATE_INSTRUCTIONS_{i}"),
                auto_trigger: None,
                skills: vec!["rust".to_string()],
                memory_scope: MemoryScope::Project,
                global_memory_enabled: false,
                memory_projects: MemoryProjects::All("all".to_string()),
            })
            .unwrap();
    }

    // 1. Normal user chat thread
    let normal_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-normal-policy".to_string()),
            slug: "normal-policy".to_string(),
            repo: "demo-app".to_string(),
            ..Default::default()
        })
        .unwrap();

    // 2. Supervisor Bot home thread (matched strictly by `bot.thread_id`, no `delegated_agent_handle`)
    let sup_home_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-sup-home".to_string()),
            slug: "sup-home".to_string(),
            repo: "global-space".to_string(),
            ..Default::default()
        })
        .unwrap();

    store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-sup-policy".to_string()),
            name: "研发主管".to_string(),
            handle: "@chief".to_string(),
            description: Some("总控派发主管".to_string()),
            host_node_id: Some("local".to_string()),
            host_node_name: Some("本机".to_string()),
            engine: "AGY".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".to_string()),
            scope_summary: Some("全局总控".to_string()),
            thread_id: Some(sup_home_thread.id.clone()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })
        .unwrap();

    // 3. Supervisor Bot extra standalone chat (matched by `delegated_agent_handle`, without `@` prefix too)
    let mut sup_extra_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("bot-chat-sup-extra".to_string()),
            slug: "sup-extra".to_string(),
            repo: "global-space".to_string(),
            ..Default::default()
        })
        .unwrap();
    sup_extra_thread.thread_source = Some("bot".to_string());
    sup_extra_thread.delegated_agent_handle = Some("chief".to_string());
    store.save_thread(&sup_extra_thread).unwrap();

    // 4. Non-supervisor specialist Bot thread must keep default conservative policy
    let mut non_sup_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-reviewer-home".to_string()),
            slug: "reviewer-home".to_string(),
            repo: "global-space".to_string(),
            ..Default::default()
        })
        .unwrap();
    non_sup_thread.thread_source = Some("bot".to_string());
    non_sup_thread.delegated_agent_handle = Some("@reviewer".to_string());
    store.save_thread(&non_sup_thread).unwrap();

    store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-reviewer-policy".to_string()),
            name: "审查官".to_string(),
            handle: "@reviewer".to_string(),
            description: Some("代码审查".to_string()),
            host_node_id: Some("local".to_string()),
            host_node_name: Some("本机".to_string()),
            engine: "AGY".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".to_string()),
            scope_summary: Some("审查".to_string()),
            thread_id: Some(non_sup_thread.id.clone()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })
        .unwrap();

    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp, sink));
    let info = hub.start().await.unwrap();
    let port = info.port;

    async fn fetch_delegate_desc_and_bytes(port: u16, tid: &str) -> (String, usize) {
        let (status, resp) = rpc_call(
            port,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Some(tid),
        )
        .await;
        assert_eq!(status, 200);
        let tools_val = &resp["result"]["tools"];
        let bytes = serde_json::to_string(tools_val).unwrap().len();
        let desc = tools_val
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "delegate_task")
            .expect("delegate_task must be present")
            ["description"]
            .as_str()
            .unwrap()
            .to_string();
        (desc, bytes)
    }

    // Normal thread: conservative policy preserved & strictly under 7000B budget
    let (normal_desc, normal_bytes) = fetch_delegate_desc_and_bytes(port, &normal_thread.id).await;
    assert!(
        normal_bytes < 7_000,
        "normal chat tools/list schema exceeded 7000B budget: {normal_bytes}B"
    );
    assert!(
        normal_desc.contains("conservative / ask first")
            && normal_desc.contains("Do NOT call delegate_task proactively on your own"),
        "normal chat must keep conservative delegation policy: {normal_desc}"
    );

    // Supervisor home thread (matched via thread_id): proactive isolated dispatch policy
    let (sup_home_desc, _) = fetch_delegate_desc_and_bytes(port, &sup_home_thread.id).await;
    assert!(
        !sup_home_desc.contains("Do NOT call delegate_task proactively")
            && !sup_home_desc.contains("conservative / ask first"),
        "supervisor home thread must NOT inherit conservative delegation block: {sup_home_desc}"
    );
    assert!(
        sup_home_desc.contains("isolation='worktree'")
            && sup_home_desc.contains("agent='@handle'")
            && sup_home_desc.contains("mode='async'"),
        "supervisor home thread must advertise proactive worktree/agent/async dispatch: {sup_home_desc}"
    );

    // Supervisor extra thread (matched via delegated_agent_handle): same proactive policy
    let (sup_extra_desc, _) = fetch_delegate_desc_and_bytes(port, &sup_extra_thread.id).await;
    assert!(
        !sup_extra_desc.contains("Do NOT call delegate_task proactively")
            && sup_extra_desc.contains("isolation='worktree'")
            && sup_extra_desc.contains("agent='@handle'")
            && sup_extra_desc.contains("mode='async'"),
        "supervisor extra thread must also use proactive supervisor policy: {sup_extra_desc}"
    );

    // Non-supervisor Bot thread keeps conservative policy
    let (non_sup_desc, _) = fetch_delegate_desc_and_bytes(port, &non_sup_thread.id).await;
    assert!(
        non_sup_desc.contains("Do NOT call delegate_task proactively on your own"),
        "non-supervisor bot thread must keep conservative delegation policy: {non_sup_desc}"
    );

    hub.stop().await;
}

#[tokio::test]
async fn test_bot_todo_mcp_scoping_budget_crud_and_non_blocking_sidebar_qa() {
    let tmp = tempfile::TempDir::new().unwrap();
    let store = Arc::new(crate::store::Store::open_in_dir(tmp.path().to_path_buf()).unwrap());
    let store_api: Arc<dyn StoreApi> = store.clone();

    let normal_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-normal-todo-check".into()),
            slug: "normal-chat".into(),
            repo: "global".into(),
            ..Default::default()
        })
        .unwrap();

    let chief_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-chief-todo-test".into()),
            slug: "chief-chat".into(),
            repo: "global-space".into(),
            ..Default::default()
        })
        .unwrap();
    let chief_bot = store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-chief-todo-test".into()),
            name: "研发主管".into(),
            handle: "@chief".into(),
            description: Some("Supervisor".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("本机".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            scope_summary: Some("总控".into()),
            status: Some("online".into()),
            thread_id: Some(chief_thread.id.clone()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })
        .unwrap();
    let chief_tid = chief_bot.thread_id.clone().expect("chief thread");

    let prd_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-prd-todo-test".into()),
            slug: "prd-chat".into(),
            repo: "global-space".into(),
            ..Default::default()
        })
        .unwrap();
    let prd_bot = store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-prd-todo-test".into()),
            name: "需求评审官".into(),
            handle: "@prd".into(),
            description: Some("Spec".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("本机".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            scope_summary: Some("需求".into()),
            status: Some("online".into()),
            thread_id: Some(prd_thread.id.clone()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })
        .unwrap();
    let prd_tid = prd_bot.thread_id.clone().expect("prd thread");

    let sink = Arc::new(RecordingSink::new());
    let acp = Arc::new(AcpRouter::new(store_api.clone(), sink.clone()));
    let hub = Arc::new(McpHub::new(store_api, acp, sink.clone()));
    let info = hub.start().await.unwrap();
    let port = info.port;

    // 1. AC-1: Normal chat has NO `bot_todo` and NO `todo_id` on `ask_user_questions`/`delegate_task`.
    let (_, normal_resp) = rpc_call(
        port,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        Some(&normal_thread.id),
    )
    .await;
    let normal_tools = normal_resp["result"]["tools"].as_array().unwrap();
    let normal_names: Vec<&str> = normal_tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(!normal_names.contains(&"bot_todo"));
    let normal_qa = normal_tools
        .iter()
        .find(|t| t["name"] == "ask_user_questions")
        .unwrap();
    assert!(normal_qa["inputSchema"]["properties"].get("todo_id").is_none());

    // 2. AC-1: Both supervisor & specialist Shared Bots expose compact `bot_todo` (<= 950B) + `todo_id`
    for bot_tid in [&chief_tid, &prd_tid] {
        let (_, bot_resp) = rpc_call(
            port,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            Some(bot_tid),
        )
        .await;
        let bot_tools = bot_resp["result"]["tools"].as_array().unwrap();
        let todo_tool = bot_tools
            .iter()
            .find(|t| t["name"] == "bot_todo")
            .expect("Shared Bot must expose bot_todo");
        let todo_schema_bytes = serde_json::to_string(todo_tool).unwrap().len();
        assert!(
            todo_schema_bytes <= 950,
            "bot_todo schema exceeded 950B budget: {todo_schema_bytes}B"
        );
        let qa_tool = bot_tools
            .iter()
            .find(|t| t["name"] == "ask_user_questions")
            .unwrap();
        assert!(qa_tool["inputSchema"]["properties"].get("todo_id").is_some());
    }

    // 3. AC-6 via MCP: `bot_todo(create)` strips leading `#` and deduplicates within 60s
    let (st1, create_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "bot_todo",
                "arguments": {
                    "action": "create",
                    "title": "#99 排查 OpenAPI 缺失字段",
                    "acceptance_criteria": "给出根因与修复方案"
                }
            }
        }),
        Some(&chief_tid),
    )
    .await;
    assert_eq!(st1, 200);
    let created_payload: Value =
        serde_json::from_str(create_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(created_payload["ok"], true);
    assert_eq!(created_payload["deduped"], false);
    assert_eq!(created_payload["seq"], 1);
    assert_eq!(created_payload["title"], "排查 OpenAPI 缺失字段");
    assert_eq!(
        created_payload["markdownLink"],
        "[排查 OpenAPI 缺失字段](keel://todo/1)"
    );

    let (_, dup_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "bot_todo",
                "arguments": {
                    "action": "create",
                    "title": "排查 OpenAPI 缺失字段"
                }
            }
        }),
        Some(&chief_tid),
    )
    .await;
    let dup_payload: Value =
        serde_json::from_str(dup_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(dup_payload["deduped"], true);
    assert_eq!(dup_payload["seq"], 1);

    // 4. AC-3 backend: `ask_user_questions` in Shared Bot thread mounts non-blockingly to `todo_sidebar`
    // and returns IMMEDIATELY (no in-turn wait timeout), and does NOT block `queue_has_pending_questions`.
    let (st_qa, qa_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "ask_user_questions",
                "arguments": {
                    "todo_id": "#1",
                    "title": "修改范围拍板",
                    "questions": [{
                        "prompt": "是否同步补齐 workflow/list 接口？",
                        "options": [
                            { "label": "立即修改", "recommended": true },
                            { "label": "暂不修改" }
                        ]
                    }]
                }
            }
        }),
        Some(&chief_tid),
    )
    .await;
    assert_eq!(st_qa, 200);
    let qa_payload: Value =
        serde_json::from_str(qa_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(qa_payload["ok"], true);
    assert_eq!(qa_payload["status"], "pending_in_todo_sidebar");
    assert_eq!(qa_payload["deliveredInTurn"], false);
    assert_eq!(qa_payload["seq"], 1);
    assert_eq!(
        qa_payload["questionSet"]["surface"],
        "todo_sidebar"
    );
    assert!(
        !store.queue_has_pending_questions(&chief_tid).unwrap(),
        "todo_sidebar decision MUST NOT block main chat queue"
    );

    // 5. AC-3 fallback auto-create: specialist bot calling `ask_user_questions` with NO active todo
    // automatically creates a waiting todo and returns immediately.
    let (st_auto, auto_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "ask_user_questions",
                "arguments": {
                    "title": "确认发版口径",
                    "questions": [{
                        "prompt": "是否包含文档更新？",
                        "options": [{ "label": "包含" }, { "label": "不包含" }]
                    }]
                }
            }
        }),
        Some(&prd_tid),
    )
    .await;
    assert_eq!(st_auto, 200);
    let auto_payload: Value =
        serde_json::from_str(auto_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(auto_payload["status"], "pending_in_todo_sidebar");
    assert_eq!(auto_payload["seq"], 2);
    assert!(!store.queue_has_pending_questions(&prd_tid).unwrap());

    // 6. Security & validation checks from independent Code Review:
    // (a) Invalid `assignee_bot` on `bot_todo(update)` returns explicit error instead of silent fallback.
    let (_, bad_assignee_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "bot_todo",
                "arguments": {
                    "action": "update",
                    "todo_id": "#1",
                    "assignee_bot": "@nonexistent-bot-xyz"
                }
            }
        }),
        Some(&chief_tid),
    )
    .await;
    assert!(
        bad_assignee_resp.get("error").is_some()
            || bad_assignee_resp["result"]["isError"] == true,
        "unknown assignee_bot must return an error: {bad_assignee_resp}"
    );

    // (b) Firewalled repo Todo cannot be accessed from a different repo thread or remote Bot.
    let fw_repo = store
        .add_repo("secret-fw".into(), "/tmp/secret-fw".into())
        .unwrap();
    store.set_repo_firewall(&fw_repo.id, true).unwrap();
    let pub_repo = store
        .add_repo("public-app".into(), "/tmp/public-app".into())
        .unwrap();

    let fw_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-fw-todo".into()),
            slug: "防火墙线程".into(),
            repo: fw_repo.id.clone(),
            ..Default::default()
        })
        .unwrap();
    let pub_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-pub-todo".into()),
            slug: "公开仓库线程".into(),
            repo: pub_repo.id.clone(),
            ..Default::default()
        })
        .unwrap();
    let remote_bot = store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-remote-hk".into()),
            name: "远端运维".into(),
            handle: "@ops-remote".into(),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            description: Some("远端节点".into()),
            schedule_cron: None,
            scope_summary: None,
            thread_id: Some("bot-chat-remote-hk".into()),
            host_node_id: Some("peer-hk-01".into()),
            host_node_name: Some("HK Server".into()),
            status: Some("online".into()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })
        .unwrap();
    let _remote_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some(remote_bot.thread_id.clone().unwrap()),
            slug: "远端运维".into(),
            repo: "global-space".into(),
            ..Default::default()
        })
        .unwrap();

    let (_, fw_create_resp) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "bot_todo",
                "arguments": {
                    "action": "create",
                    "title": "内部防火墙排查单"
                }
            }
        }),
        Some(&fw_thread.id),
    )
    .await;
    let fw_created: Value =
        serde_json::from_str(fw_create_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    let fw_seq = fw_created["seq"].as_i64().unwrap();

    // Cross-repo thread MUST be blocked from reading firewalled Todo
    let (_, cross_repo_get) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "bot_todo",
                "arguments": {
                    "action": "get",
                    "todo_id": format!("#{fw_seq}")
                }
            }
        }),
        Some(&pub_thread.id),
    )
    .await;
    assert!(
        cross_repo_get.to_string().contains("FIREWALL_BLOCKED"),
        "cross-repo thread must receive FIREWALL_BLOCKED: {cross_repo_get}"
    );

    // Reassigning firewalled Todo to remote Bot MUST be blocked
    let (_, remote_assign) = rpc_call(
        port,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "bot_todo",
                "arguments": {
                    "action": "update",
                    "todo_id": format!("#{fw_seq}"),
                    "assignee_bot": "@ops-remote"
                }
            }
        }),
        Some(&fw_thread.id),
    )
    .await;
    assert!(
        remote_assign.to_string().contains("FIREWALL_BLOCKED"),
        "reassigning firewalled todo to remote bot must fail with FIREWALL_BLOCKED: {remote_assign}"
    );

    // Delegating firewalled repo to remote Bot MUST be blocked
    let remote_delegate_err = hub
        .delegate_child_task(crate::types::DelegateTaskRequest {
            parent_thread_id: chief_tid.clone(),
            prompt: "检查防火墙仓库".into(),
            slug: None,
            role: Some("audit".into()),
            agent_handle: Some("@ops-remote".into()),
            engine: None,
            model: None,
            effort: None,
            isolation: Some("shared".into()),
            mode: Some("async".into()),
            wake_parent: Some(false),
            respect_agent_config: None,
            repo: Some(fw_repo.id.clone()),
            target_node: Some("peer-hk-01".into()),
            allow_global_space: None,
            todo_id: Some(format!("#{fw_seq}")),
            attachments: Vec::new(),
        })
        .await
        .expect_err("delegating firewalled repo to remote node/bot must fail");
    assert!(
        remote_delegate_err.to_string().contains("FIREWALL_BLOCKED"),
        "unexpected delegate error: {remote_delegate_err}"
    );

    hub.stop().await;
}

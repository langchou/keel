use super::*;
use crate::types::{
    AcpEngineOverride, AgentMemoryItem, AppSettings, CreateGlobalAgentRequest, EngineId,
    GlobalAgent, LivingArtifact, MemoryProjects, MemoryQueryRequest, MemoryScope, MemoryTier,
    MemoryUpsertRequest, PermissionMode, ProjectRun, RepoWorkspace, StreamItem, SwarmBoardPost,
    UpdateGlobalAgentRequest, WorkerNode,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

struct RecordingEventSink {
    events: Mutex<Vec<(String, Value)>>,
}

impl RecordingEventSink {
    fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }

    fn snapshot(&self) -> Vec<(String, Value)> {
        self.events.lock().unwrap().clone()
    }
}

impl EventSink for RecordingEventSink {
    fn emit_json(&self, event: &str, payload: Value) {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
    }
}

struct MockStore {
    settings: Mutex<AppSettings>,
    repos: Mutex<Vec<RepoWorkspace>>,
    threads: Mutex<HashMap<String, ProjectRun>>,
    agents: Mutex<Vec<GlobalAgent>>,
    memories: Mutex<Vec<AgentMemoryItem>>,
}

impl MockStore {
    fn new() -> Self {
        let mut threads = HashMap::new();
        threads.insert(
            "thread-1".to_string(),
            ProjectRun {
                id: "thread-1".to_string(),
                slug: "acp-test".to_string(),
                title_source: None,
                repo: "keel-core".to_string(),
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

        let agent = GlobalAgent {
            id: "agent-reviewer".to_string(),
            handle: "@reviewer".to_string(),
            name: "Principal Reviewer".to_string(),
            engine: EngineId::Agy,
            role: "Code & architecture reviewer".to_string(),
            instructions: "Always enforce zero-lock-across-await and clean error boundaries."
                .to_string(),
            auto_trigger: Some("before_pr".to_string()),
            skills: vec!["rust-audit".to_string()],
            global_memory_enabled: true,
            memory_scope: MemoryScope::Global,
            memory_projects: MemoryProjects::all(),
            memory_items: vec![AgentMemoryItem {
                id: "mem-agent-1".to_string(),
                agent_id: Some("agent-reviewer".to_string()),
                tier: MemoryTier::L2,
                scope: "keel-core -> agy-sdk".to_string(),
                text: "Shared NDJSON protocol requires camelCase JSON-RPC keys.".to_string(),
                tags: vec!["acp".to_string()],
                source_repo: Some("keel-core".to_string()),
                target_repo: Some("agy-sdk".to_string()),
                enabled: true,
                created_at: None,
                updated_at: None,
            }],
        };

        let repos = vec![
            RepoWorkspace {
                id: "keel-core".to_string(),
                short: "K".to_string(),
                name: "keel-core".to_string(),
                path: "/tmp/keel-core".to_string(),
                accent: "var(--accent-ink)".to_string(),
                default_branch: Some("main".to_string()),
                firewall: false,
                created_at: None,
            },
            RepoWorkspace {
                id: "agy-sdk".to_string(),
                short: "A".to_string(),
                name: "agy-sdk".to_string(),
                path: "/tmp/agy-sdk".to_string(),
                accent: "var(--accent-ink)".to_string(),
                default_branch: Some("main".to_string()),
                firewall: false,
                created_at: None,
            },
            RepoWorkspace {
                id: "secret-docs".to_string(),
                short: "S".to_string(),
                name: "secret-docs".to_string(),
                path: "/tmp/secret-docs".to_string(),
                accent: "var(--accent-ink)".to_string(),
                default_branch: Some("main".to_string()),
                firewall: true,
                created_at: None,
            },
        ];

        let memories = vec![
            AgentMemoryItem {
                id: "mem-l1".to_string(),
                agent_id: None,
                tier: MemoryTier::L1,
                scope: "*".to_string(),
                text: "Prefer concise Rust modules and tokio::sync::RwLock.".to_string(),
                tags: vec!["rust".to_string()],
                source_repo: None,
                target_repo: None,
                enabled: true,
                created_at: None,
                updated_at: None,
            },
            AgentMemoryItem {
                id: "mem-l3".to_string(),
                agent_id: None,
                tier: MemoryTier::L3,
                scope: "keel-core".to_string(),
                text: "Use port 0 ephemeral binding for local MCP Hub.".to_string(),
                tags: vec!["mcp".to_string()],
                source_repo: Some("keel-core".to_string()),
                target_repo: None,
                enabled: true,
                created_at: None,
                updated_at: None,
            },
        ];

        Self {
            settings: Mutex::new(AppSettings {
                data_dir: "/tmp/keel-test".to_string(),
                config_path: "/tmp/keel-test/config.toml".to_string(),
                ..AppSettings::default()
            }),
            repos: Mutex::new(repos),
            threads: Mutex::new(threads),
            agents: Mutex::new(vec![agent]),
            memories: Mutex::new(memories),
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

    fn set_auto_align(&self, enabled: bool) {
        let mut s = self.settings.lock().unwrap();
        s.auto_internal_align = enabled;
        s.permission_mode = if enabled {
            PermissionMode::AutoEdits
        } else {
            PermissionMode::Supervised
        };
    }
}

impl StoreApi for MockStore {
    fn get_settings(&self) -> Result<AppSettings> {
        Ok(self.settings.lock().unwrap().clone())
    }

    fn list_repos(&self) -> Result<Vec<RepoWorkspace>> {
        Ok(self.repos.lock().unwrap().clone())
    }

    fn get_thread(&self, thread_id: &str) -> Result<Option<ProjectRun>> {
        Ok(self.threads.lock().unwrap().get(thread_id).cloned())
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
        self.agents.lock().unwrap().push(agent.clone());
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
        let mut all = self.memories.lock().unwrap().clone();
        if let Some(tier) = &req.tier {
            all.retain(|m| &m.tier == tier);
        }
        if let Some(agent_id) = &req.agent_id {
            all.retain(|m| m.agent_id.as_deref() == Some(agent_id.as_str()) || m.agent_id.is_none());
        }
        if let Some(limit) = req.limit {
            all.truncate(limit);
        }
        Ok(all)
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
        self.memories.lock().unwrap().push(item.clone());
        Ok(item)
    }
}

fn write_mock_acp_script(dir: &Path) -> String {
    let script_path = dir.join("mock_acp_server.py");
    let script = r#"#!/usr/bin/env python3
import json, sys, os

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "mock-acp-sess-42"
reverse_id = 100
mcp_servers_seen = []
cancel_seen = False

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "mcpCapabilities": {"http": True},
                    "sessionCapabilities": {"close": {}}
                },
                "agentInfo": {"name": "Mock ACP Agent", "version": "0.1.0"}
            }
        })
    elif method == "session/new":
        mcp_servers_seen = params.get("mcpServers") or []
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": session_id
            }
        })
    elif method == "session/prompt":
        prompt_blocks = params.get("prompt") or []
        prompt_text = prompt_blocks[0].get("text", "") if prompt_blocks else ""

        # Emit thought chunk
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "Inspecting workspace..."}
                }
            }
        })

        # Exercise fs/write_text_file + fs/read_text_file if requested
        if "TEST_FS" in prompt_text:
            reverse_id += 1
            send({
                "jsonrpc": "2.0",
                "id": reverse_id,
                "method": "fs/write_text_file",
                "params": {"sessionId": session_id, "path": "note.txt", "content": "line1\nline2\nline3"}
            })
            _write_resp = recv_line()

            reverse_id += 1
            send({
                "jsonrpc": "2.0",
                "id": reverse_id,
                "method": "fs/read_text_file",
                "params": {"sessionId": session_id, "path": "note.txt", "line": 2, "limit": 1}
            })
            read_resp = recv_line()
            read_val = (read_resp.get("result") or {}).get("content", "")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"FS_OK:{read_val}"}
                    }
                }
            })
        elif "TEST_PERM_AUTO" in prompt_text:
            reverse_id += 1
            send({
                "jsonrpc": "2.0",
                "id": reverse_id,
                "method": "session/request_permission",
                "params": {
                    "sessionId": session_id,
                    "toolCall": {"title": "Read Cargo.toml", "kind": "read"},
                    "options": [
                        {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                        {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                    ]
                }
            })
            perm_resp = recv_line()
            chosen = ((perm_resp.get("result") or {}).get("outcome") or {}).get("optionId", "none")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"PERM_AUTO:{chosen}"}
                    }
                }
            })
        elif "TEST_PERM_MANUAL" in prompt_text:
            reverse_id += 1
            send({
                "jsonrpc": "2.0",
                "id": reverse_id,
                "method": "session/request_permission",
                "params": {
                    "sessionId": session_id,
                    "toolCall": {"title": "Run rm -rf build/", "kind": "delete"},
                    "options": [
                        {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                        {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                    ]
                }
            })
            perm_resp = recv_line()
            chosen = ((perm_resp.get("result") or {}).get("outcome") or {}).get("optionId", "none")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"PERM_MANUAL:{chosen}"}
                    }
                }
            })
        elif "TEST_WAIT_CANCEL" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "partial-before-cancel"}
                    }
                }
            })
            # Wait for session/cancel notification from client
            while True:
                next_msg = recv_line()
                if next_msg is None:
                    break
                if next_msg.get("method") == "session/cancel":
                    cancel_seen = True
                    break
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"stopReason": "cancelled"}
            })
            continue
        else:
            # Emit tool_call + tool_call_update + streamed message chunks
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-1",
                        "title": "memory_query",
                        "status": "running"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-1",
                        "title": "memory_query",
                        "status": "completed"
                    }
                }
            })
            has_mcp = (
                len(mcp_servers_seen) > 0
                and mcp_servers_seen[0].get("name") == "keel-orchestrator"
                and {e.get("name") for e in mcp_servers_seen[0].get("env", [])}
                >= {"KEEL_MCP_URL", "KEEL_THREAD_ID"}
            )
            has_spec = "Principal Reviewer" in prompt_text
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"Hello from Mock ACP! "}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"mcp={has_mcp} spec={has_spec}"}
                    }
                }
            })

        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        })
    elif method == "session/cancel":
        cancel_seen = True
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
        break
"#;
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }
    script_path.to_string_lossy().to_string()
}

#[tokio::test]
async fn test_probe_all_eighteen_orca_engines() {
    let store = Arc::new(MockStore::new());
    let sink = Arc::new(RecordingEventSink::new());
    let router = AcpRouter::new(store, sink);

    let engines = router.probe_engines().await;
    assert_eq!(engines.len(), 18);
    let ids: Vec<EngineId> = engines.iter().map(|e| e.id).collect();
    assert_eq!(ids.as_slice(), EngineId::ALL);

    // Ensure every vendor logo aligns 1:1 with EngineId::vendor_logo() & frontend VendorLogoId contract
    for info in &engines {
        assert_eq!(info.vendor, info.id.vendor_logo());
        assert_eq!(info.name, info.id.display_name());
        assert!(!info.binary.trim().is_empty());
        assert!(!info.install_hint.trim().is_empty());
        assert!(!info.description.trim().is_empty());
    }
}

#[tokio::test]
async fn test_mock_acp_stdio_end_to_end_prompt_fs_permissions_cancel_close() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_acp_script(dir.path());

    let store = Arc::new(MockStore::new());
    store.set_override(EngineId::Cdx, "python3".to_string(), vec![script]);
    let sink = Arc::new(RecordingEventSink::new());

    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    router.set_mcp_hub_url(
        "http://127.0.0.1:45678/mcp".to_string(),
        Some("/usr/local/bin/keel-mcp-bridge".to_string()),
    );

    // 1. Prompt with @reviewer specialist & 3-tier memory injection
    let resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "Review the ACP protocol adapter".to_string(),
            mention: Some("@reviewer".to_string()),
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();

    assert!(!resp.is_simulated);
    assert!(resp.injected_memory_count >= 2);
    match &resp.assistant_item {
        StreamItem::Assistant {
            text,
            author,
            badge,
            memory_refs,
            ..
        } => {
            assert!(text.contains("Hello from Mock ACP!"));
            assert!(text.contains("mcp=True"));
            assert!(text.contains("spec=True"));
            assert_eq!(author.as_deref(), Some("@reviewer"));
            assert_eq!(badge.as_deref(), Some("Principal Reviewer"));
            let refs = memory_refs
                .as_ref()
                .expect("expected real injected memory_refs");
            assert_eq!(refs.len(), resp.injected_memory_count);
            assert!(refs.contains(&"mem-agent-1".to_string()));
        }
        other => panic!("expected Assistant item, got {other:?}"),
    }

    // Verify persisted stream item & emitted streaming events
    let saved_thread = store.get_thread("thread-1").unwrap().unwrap();
    assert_eq!(saved_thread.stream.len(), 1);
    let events = sink.snapshot();
    assert!(events.iter().any(|(name, p)| name == "acp:session_update"
        && p.get("kind").and_then(Value::as_str) == Some("thought_delta")));
    assert!(events.iter().any(|(name, p)| name == "acp:session_update"
        && p.get("kind").and_then(Value::as_str) == Some("tool_call")));
    assert!(events.iter().any(|(name, p)| name == "acp:session_update"
        && p.get("kind").and_then(Value::as_str) == Some("tool_result")));
    assert!(events.iter().any(|(name, p)| name == "acp:session_update"
        && p.get("kind").and_then(Value::as_str) == Some("text_delta")));

    // 2. Test reverse fs/write_text_file & fs/read_text_file
    let fs_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "TEST_FS".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();
    assert!(!fs_resp.is_simulated);
    match &fs_resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "FS_OK:line2"),
        other => panic!("unexpected {other:?}"),
    }

    // 3. Test auto-approved non-destructive permission when auto_internal_align = true
    let auto_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "TEST_PERM_AUTO".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();
    match &auto_resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "PERM_AUTO:allow_once"),
        other => panic!("unexpected {other:?}"),
    }

    // 4. Test manual permission prompt escalation (destructive delete) + respond_permission wakeup
    store.set_auto_align(false);
    let router_for_prompt = router.clone();
    let dir_str = dir.path().to_string_lossy().to_string();
    let prompt_handle = tokio::spawn(async move {
        router_for_prompt
            .send_prompt(AcpPromptRequest {
                thread_id: "thread-1".to_string(),
                engine: EngineId::Cdx,
                text: "TEST_PERM_MANUAL".to_string(),
                mention: None,
                cwd: Some(dir_str),
                agent_handle: None,
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
            })
            .await
    });

    // Wait for acp:permission_request event and resolve it
    let mut found_req_id = None;
    for _ in 0..50 {
        let evs = sink.snapshot();
        if let Some((_, payload)) = evs.iter().find(|(name, _)| name == "acp:permission_request") {
            found_req_id = payload
                .get("requestId")
                .and_then(Value::as_str)
                .map(str::to_string);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let req_id = found_req_id.expect("expected acp:permission_request event");
    router
        .respond_permission(&req_id, "reject_once")
        .await
        .unwrap();

    let manual_resp = prompt_handle.await.unwrap().unwrap();
    match &manual_resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "PERM_MANUAL:reject_once"),
        other => panic!("unexpected {other:?}"),
    }

    // 5. Cancel & close session cleanly
    router.cancel_session(&resp.session_id).await.unwrap();
    router.close_session(&resp.session_id).await.unwrap();
    assert!(router.list_sessions().await.is_empty());

    let closed_events = sink.snapshot();
    assert!(closed_events
        .iter()
        .any(|(name, _)| name == "acp:session_closed"));
}

#[tokio::test]
async fn test_missing_binary_returns_explicit_error_and_probe_initialize_works() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_acp_script(dir.path());

    let store = Arc::new(MockStore::new());
    store.set_override(
        EngineId::Goose,
        "/nonexistent/path/to/goose-missing".to_string(),
        vec![],
    );
    let sink = Arc::new(RecordingEventSink::new());
    let router = AcpRouter::new(store.clone(), sink);

    // Missing binary must return an explicit error (never silently simulate)
    let err = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Goose,
            text: "Design a retry queue".to_string(),
            mention: None,
            cwd: None,
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .expect_err("missing ACP binary must return an explicit error");
    assert!(err.to_string().contains("未找到"));

    // test_engine on missing binary reports structured failure
    let bad_probe = router
        .test_engine(AcpTestRequest {
            engine_id: Some(EngineId::Goose),
            ..Default::default()
        })
        .await;
    assert!(!bad_probe.ok);
    assert!(bad_probe.error.is_some());

    // test_engine on working ACP stdio command succeeds with parsed agentInfo & capabilities
    let good_probe = router
        .test_engine(AcpTestRequest {
            command: Some("python3".to_string()),
            args: Some(vec![script.clone()]),
            ..Default::default()
        })
        .await;
    assert!(good_probe.ok, "expected probe ok, got: {:?}", good_probe.error);
    assert_eq!(good_probe.protocol_version, Some(1));
    assert_eq!(good_probe.agent_name.as_deref(), Some("Mock ACP Agent"));
    assert_eq!(good_probe.agent_version.as_deref(), Some("0.1.0"));
    assert!(good_probe.supports_http_mcp);

    // Custom ACP agent configured in settings runs end-to-end
    {
        let mut s = store.settings.lock().unwrap();
        s.custom_acp_agents.push(CustomAcpAgent {
            id: "custom-mock".to_string(),
            name: "My Custom ACP".to_string(),
            command: "python3".to_string(),
            args: vec![script],
            env: HashMap::new(),
            enabled: true,
        });
    }
    let custom_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Agy,
            text: "Hello custom agent".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: Some("custom-mock".to_string()),
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();
    assert!(!custom_resp.is_simulated);
    match &custom_resp.assistant_item {
        StreamItem::Assistant { text, author, .. } => {
            assert!(text.contains("Hello from Mock ACP!"));
            assert_eq!(author.as_deref(), Some("My Custom ACP"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn test_inflight_session_cancel_unblocks_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_acp_script(dir.path());

    let store = Arc::new(MockStore::new());
    store.set_override(EngineId::Cdx, "python3".to_string(), vec![script]);
    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store, sink.clone()));

    let session = router
        .start_session(
            "thread-cancel".to_string(),
            EngineId::Cdx,
            dir.path().to_string_lossy().to_string(),
        )
        .await
        .unwrap();
    assert!(!session.is_simulated);

    let router_bg = router.clone();
    let cwd = dir.path().to_string_lossy().to_string();
    let prompt_task = tokio::spawn(async move {
        router_bg
            .send_prompt(AcpPromptRequest {
                thread_id: "thread-cancel".to_string(),
                engine: EngineId::Cdx,
                text: "TEST_WAIT_CANCEL".to_string(),
                mention: None,
                cwd: Some(cwd),
                agent_handle: None,
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
            })
            .await
    });

    // Wait until partial text chunk arrives, then cancel mid-flight
    for _ in 0..50 {
        if sink.snapshot().iter().any(|(n, p)| {
            n == "acp:session_update"
                && p.get("text").and_then(Value::as_str) == Some("partial-before-cancel")
        }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    router.cancel_session(&session.session_id).await.unwrap();
    let resp = prompt_task.await.unwrap().unwrap();
    assert!(!resp.is_simulated);
    match resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "partial-before-cancel"),
        other => panic!("unexpected {other:?}"),
    }

    router.close_session(&session.session_id).await.unwrap();
}

#[tokio::test]
async fn test_memory_scope_ladder_and_repo_firewall_isolation() {
    let store = Arc::new(MockStore::new());
    // Seed a firewalled repo memory and a disallowed-project memory
    {
        let mut mems = store.memories.lock().unwrap();
        mems.push(AgentMemoryItem {
            id: "mem-firewalled-l3".to_string(),
            agent_id: None,
            tier: MemoryTier::L3,
            scope: "secret-docs".to_string(),
            text: "Confidential roadmap inside firewalled repo".to_string(),
            tags: vec![],
            source_repo: Some("secret-docs".to_string()),
            target_repo: None,
            enabled: true,
            created_at: None,
            updated_at: None,
        });
        mems.push(AgentMemoryItem {
            id: "mem-firewalled-l2".to_string(),
            agent_id: None,
            tier: MemoryTier::L2,
            scope: "secret-docs -> keel-core".to_string(),
            text: "Leaked L2 fact referencing firewalled repo".to_string(),
            tags: vec![],
            source_repo: Some("secret-docs".to_string()),
            target_repo: Some("keel-core".to_string()),
            enabled: true,
            created_at: None,
            updated_at: None,
        });
        mems.push(AgentMemoryItem {
            id: "mem-other-l3".to_string(),
            agent_id: None,
            tier: MemoryTier::L3,
            scope: "other-repo".to_string(),
            text: "Other repo fact".to_string(),
            tags: vec![],
            source_repo: Some("other-repo".to_string()),
            target_repo: None,
            enabled: true,
            created_at: None,
            updated_at: None,
        });
    }

    {
        let mut agents = store.agents.lock().unwrap();
        // 1. MemoryScope::Off agent
        agents.push(GlobalAgent {
            id: "agent-off".to_string(),
            handle: "@stateless".to_string(),
            name: "Stateless".to_string(),
            engine: EngineId::Goose,
            role: "Stateless helper".to_string(),
            instructions: "No memory".to_string(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: false,
            memory_scope: MemoryScope::Off,
            memory_projects: MemoryProjects::all(),
            memory_items: vec![AgentMemoryItem {
                id: "mem-off-inline".to_string(),
                agent_id: Some("agent-off".to_string()),
                tier: MemoryTier::L3,
                scope: "keel-core".to_string(),
                text: "Should never be injected".to_string(),
                tags: vec![],
                source_repo: Some("keel-core".to_string()),
                target_repo: None,
                enabled: true,
                created_at: None,
                updated_at: None,
            }],
        });

        // 2. MemoryScope::Project agent
        agents.push(GlobalAgent {
            id: "agent-local-only".to_string(),
            handle: "@localonly".to_string(),
            name: "Local Only Agent".to_string(),
            engine: EngineId::Goose,
            role: "Repo-scoped specialist".to_string(),
            instructions: "Stay strictly within the active repo.".to_string(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: false,
            memory_scope: MemoryScope::Project,
            memory_projects: MemoryProjects::all(),
            memory_items: vec![
                AgentMemoryItem {
                    id: "mem-l2-blocked".to_string(),
                    agent_id: Some("agent-local-only".to_string()),
                    tier: MemoryTier::L2,
                    scope: "keel-core -> agy-sdk".to_string(),
                    text: "Should NOT be injected when scope=project".to_string(),
                    tags: vec![],
                    source_repo: Some("keel-core".to_string()),
                    target_repo: Some("agy-sdk".to_string()),
                    enabled: true,
                    created_at: None,
                    updated_at: None,
                },
                AgentMemoryItem {
                    id: "mem-l3-other".to_string(),
                    agent_id: Some("agent-local-only".to_string()),
                    tier: MemoryTier::L3,
                    scope: "agy-sdk".to_string(),
                    text: "Foreign repo L3 should NOT be injected".to_string(),
                    tags: vec![],
                    source_repo: Some("agy-sdk".to_string()),
                    target_repo: None,
                    enabled: true,
                    created_at: None,
                    updated_at: None,
                },
                AgentMemoryItem {
                    id: "mem-l3-same".to_string(),
                    agent_id: Some("agent-local-only".to_string()),
                    tier: MemoryTier::L3,
                    scope: "keel-core".to_string(),
                    text: "Same repo L3 MUST be injected".to_string(),
                    tags: vec![],
                    source_repo: Some("keel-core".to_string()),
                    target_repo: None,
                    enabled: true,
                    created_at: None,
                    updated_at: None,
                },
            ],
        });

        // 3. MemoryScope::Global with specific allowed repos (keel-core + agy-sdk only)
        agents.push(GlobalAgent {
            id: "agent-scoped-global".to_string(),
            handle: "@designer".to_string(),
            name: "Design Lead".to_string(),
            engine: EngineId::Agy,
            role: "UI designer".to_string(),
            instructions: "Geist aesthetic".to_string(),
            auto_trigger: None,
            skills: vec![],
            global_memory_enabled: true,
            memory_scope: MemoryScope::Global,
            memory_projects: MemoryProjects::Repos(vec![
                "keel-core".to_string(),
                "agy-sdk".to_string(),
            ]),
            memory_items: vec![],
        });
    }

    let sink = Arc::new(RecordingEventSink::new());
    let router = AcpRouter::new(store.clone(), sink);

    // Off => 0 memories
    let off_agent = router.lookup_global_agent("@stateless").unwrap();
    let off_mems = router.collect_injected_memories("anything", Some("keel-core"), Some(&off_agent));
    assert!(off_mems.is_empty());

    // Project => ONLY same-repo L3 (no L1, no L2, no foreign-repo L3, no firewalled)
    let proj_agent = router.lookup_global_agent("@localonly").unwrap();
    let proj_mems = router.collect_injected_memories("anything", Some("keel-core"), Some(&proj_agent));
    let proj_ids: Vec<&str> = proj_mems.iter().map(|m| m.id.as_str()).collect();
    assert!(!proj_ids.contains(&"mem-l1"));
    assert!(!proj_ids.contains(&"mem-l2-blocked"));
    assert!(!proj_ids.contains(&"mem-l3-other"));
    assert!(!proj_ids.contains(&"mem-firewalled-l3"));
    assert!(proj_ids.contains(&"mem-l3-same"));

    // Global + All (@reviewer) => NEVER leaks firewalled repo into keel-core!
    let global_all = router.lookup_global_agent("@reviewer").unwrap();
    let global_mems = router.collect_injected_memories("anything", Some("keel-core"), Some(&global_all));
    let global_ids: Vec<&str> = global_mems.iter().map(|m| m.id.as_str()).collect();
    assert!(global_ids.contains(&"mem-l1"));
    assert!(global_ids.contains(&"mem-agent-1"));
    assert!(!global_ids.contains(&"mem-firewalled-l3"));
    assert!(!global_ids.contains(&"mem-firewalled-l2"));

    // Global + Repos(["keel-core", "agy-sdk"]) => excludes other-repo & firewalled
    let scoped_global = router.lookup_global_agent("@designer").unwrap();
    let scoped_mems = router.collect_injected_memories("anything", Some("keel-core"), Some(&scoped_global));
    let scoped_ids: Vec<&str> = scoped_mems.iter().map(|m| m.id.as_str()).collect();
    assert!(scoped_ids.contains(&"mem-l1"));
    assert!(!scoped_ids.contains(&"mem-other-l3"));
    assert!(!scoped_ids.contains(&"mem-firewalled-l3"));
}

#[test]
fn test_chinese_scope_separators_allowlist_and_firewall_write_block() {
    use crate::acp::memory_policy::{
        extract_memory_repos, firewalled_repo_set, is_memory_allowed_for_read,
        validate_memory_write,
    };

    let repos = vec![
        RepoWorkspace {
            id: "keel-core".to_string(),
            short: "K".to_string(),
            name: "keel-core".to_string(),
            path: "/tmp/keel-core".to_string(),
            accent: "var(--accent-ink)".to_string(),
            default_branch: Some("main".to_string()),
            firewall: false,
            created_at: None,
        },
        RepoWorkspace {
            id: "agy-sdk".to_string(),
            short: "A".to_string(),
            name: "agy-sdk".to_string(),
            path: "/tmp/agy-sdk".to_string(),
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
    let firewalled = firewalled_repo_set(&repos);

    let subset_agent = GlobalAgent {
        id: "agent-designer".to_string(),
        handle: "@designer".to_string(),
        name: "界面设计".to_string(),
        engine: EngineId::Agy,
        role: "Design".to_string(),
        instructions: "Geist".to_string(),
        auto_trigger: None,
        skills: vec![],
        global_memory_enabled: true,
        memory_scope: MemoryScope::Global,
        memory_projects: MemoryProjects::Repos(vec![
            "keel-core".to_string(),
            "agy-sdk".to_string(),
        ]),
        memory_items: vec![],
    };

    // 1. Chinese "与" / "和" / "、" separators split cleanly so subset allowlist permits L2 memory
    for scope in [
        "keel-core 与 agy-sdk",
        "keel-core 和 agy-sdk",
        "keel-core、agy-sdk",
    ] {
        let mem = AgentMemoryItem {
            id: "m-cn".to_string(),
            agent_id: Some("agent-designer".to_string()),
            tier: MemoryTier::L2,
            scope: scope.to_string(),
            text: "Shared design contract".to_string(),
            tags: vec![],
            source_repo: Some("keel-core".to_string()),
            target_repo: Some("agy-sdk".to_string()),
            enabled: true,
            created_at: None,
            updated_at: None,
        };
        assert_eq!(
            extract_memory_repos(&mem),
            vec!["keel-core".to_string(), "agy-sdk".to_string()]
        );
        assert!(
            is_memory_allowed_for_read(&mem, Some("keel-core"), Some(&subset_agent), &firewalled),
            "expected subset allowlist to permit scope '{scope}'"
        );
    }

    // 2. Firewalled repo inside Chinese scope is blocked on READ even without source_repo
    let leaked_mem = AgentMemoryItem {
        id: "m-fw-cn".to_string(),
        agent_id: None,
        tier: MemoryTier::L2,
        scope: "keel-docs 与 agy-sdk".to_string(),
        text: "Private docs note".to_string(),
        tags: vec![],
        source_repo: None,
        target_repo: None,
        enabled: true,
        created_at: None,
        updated_at: None,
    };
    assert!(!is_memory_allowed_for_read(
        &leaked_mem,
        Some("agy-sdk"),
        Some(&subset_agent),
        &firewalled
    ));

    // 3. Firewalled repo inside Chinese scope is strictly blocked on WRITE even when source_repo is None
    for scope in [
        "keel-docs 与 agy-sdk",
        "keel-docs 和 agy-sdk",
        "keel-docs、agy-sdk",
    ] {
        let res = validate_memory_write(
            &MemoryTier::L2,
            scope,
            None,
            None,
            Some("agy-sdk"),
            None,
            &firewalled,
        );
        assert!(
            res.is_err(),
            "expected firewall to block L2 write with scope '{scope}' even without source_repo"
        );
    }
}

#[tokio::test]
async fn test_real_local_agy_and_opencode_acp_smoke() {
    let store = Arc::new(MockStore::new());
    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    let agy_path = registry::expand_tilde("~/.local/bin/agy");
    if agy_path.exists() {
        let probe = router
            .test_engine(AcpTestRequest {
                engine_id: Some(EngineId::Agy),
                ..Default::default()
            })
            .await;
        assert!(probe.ok, "real agy acp initialize failed: {:?}", probe.error);

        let hub = Arc::new(crate::mcp_hub::McpHub::new(store.clone(), router.clone(), sink.clone()));
        let hub_info = hub.start().await.unwrap();
        router.set_mcp_hub_url(hub_info.url.clone(), hub_info.bridge_binary.clone());

        let cwd = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .to_string();

        let session = router
            .start_session("smoke-thread".to_string(), EngineId::Agy, cwd)
            .await
            .unwrap();

        assert!(!session.is_simulated);
        assert_eq!(session.status, "ready");
        assert!(session.pid.is_some());
        assert!(session.acp_session_id.as_deref().map(|s| !s.is_empty()).unwrap_or(false));
        assert_eq!(router.connected_session_count().await, 1);

        router.close_session(&session.session_id).await.unwrap();
        assert_eq!(router.connected_session_count().await, 0);
        hub.stop().await;
    }

    let opencode_path = registry::expand_tilde("~/.opencode/bin/opencode");
    if opencode_path.exists() {
        let probe = router
            .test_engine(AcpTestRequest {
                engine_id: Some(EngineId::Opencode),
                ..Default::default()
            })
            .await;
        assert!(probe.ok, "real opencode acp initialize failed: {:?}", probe.error);
        assert_eq!(probe.agent_name.as_deref(), Some("OpenCode"));
    }
}

#[test]
fn test_acp_protocol_builders_use_keel_branding_and_headers() {
    let init = crate::acp::protocol::build_initialize_params();
    assert_eq!(init["clientInfo"]["name"], "keel");

    let stdio = crate::acp::protocol::build_session_new_params(
        "/tmp/repo",
        "thread-42",
        Some("http://127.0.0.1:41234/mcp"),
        Some("/usr/local/bin/keel-mcp-bridge"),
        true,
    );
    let server = &stdio["mcpServers"][0];
    assert_eq!(server["name"], "keel-orchestrator");
    assert_eq!(server["command"], "/usr/local/bin/keel-mcp-bridge");
    assert_eq!(server["env"][0]["name"], "KEEL_MCP_URL");
    assert_eq!(server["env"][1]["name"], "KEEL_THREAD_ID");

    let http = crate::acp::protocol::build_session_new_params(
        "/tmp/repo",
        "thread-42",
        Some("http://127.0.0.1:41234/mcp"),
        None,
        true,
    );
    let http_server = &http["mcpServers"][0];
    assert_eq!(http_server["name"], "keel-orchestrator");
    assert_eq!(http_server["headers"][0]["name"], "X-Keel-Thread-Id");
    assert_eq!(http_server["headers"][0]["value"], "thread-42");

    let load = crate::acp::protocol::build_session_load_params(
        "conv-uuid-1234",
        "/tmp/repo",
        "thread-42",
        None,
        None,
        false,
    );
    assert_eq!(load["sessionId"], "conv-uuid-1234");
    assert_eq!(load["cwd"], "/tmp/repo");

    // Verify normal ACP session binding persistence (used by `session/load` resume)
    let store = Arc::new(MockStore::new());
    let sink = Arc::new(crate::traits::NoopEventSink);
    let router = AcpRouter::new(store.clone(), sink);
    router
        .persist_acp_binding("thread-1", EngineId::Agy, "conv-9999")
        .unwrap();
    let updated = store.get_thread("thread-1").unwrap().unwrap();
    assert_eq!(updated.acp_session_id.as_deref(), Some("conv-9999"));
    assert_eq!(updated.acp_engine, Some(EngineId::Agy));
}

#[test]
fn test_parse_session_config_options_agy_opencode_grouped_and_legacy() {
    use crate::acp::config::{
        build_engine_config_state, order_config_overrides, parse_session_config_options,
        LEGACY_MODEL_CONFIG_ID,
    };
    use serde_json::json;

    // 1. Real `agy acp --stdio` payload (returns BOTH configOptions and legacy models)
    let agy_payload = json!({
        "sessionId": "agy-sess-1",
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "gemini-4-neon",
                "options": [
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                    {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"},
                    {"value": "claude-opus-5-5", "name": "Claude Opus 5.5"}
                ]
            },
            {
                "id": "thought_level",
                "name": "Thinking Level",
                "category": "thought_level",
                "type": "select",
                "currentValue": "high",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "medium", "name": "Medium"},
                    {"value": "high", "name": "High"},
                    {"value": "xhigh", "name": "Extra"}
                ]
            },
            {
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Default"},
                    {"value": "plan", "name": "Plan"}
                ]
            }
        ],
        "models": {
            "currentModelId": "gemini-4-neon-high",
            "availableModels": [
                {"modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)"}
            ]
        }
    });

    let agy_opts = parse_session_config_options(&agy_payload);
    assert_eq!(agy_opts.len(), 3, "should not duplicate model via legacy fallback");
    assert_eq!(agy_opts[0].id, "model");
    assert_eq!(agy_opts[0].category, "model");
    assert_eq!(agy_opts[0].current_value, "gemini-4-neon");
    assert_eq!(agy_opts[0].options.len(), 3);

    // Preserves real agent configId `thought_level` while normalizing category to `effort`
    assert_eq!(agy_opts[1].id, "thought_level");
    assert_eq!(agy_opts[1].category, "effort");
    assert_eq!(agy_opts[1].current_value, "high");
    assert_eq!(agy_opts[1].options.len(), 4);
    assert_eq!(agy_opts[1].options[3].value, "xhigh");
    assert_eq!(agy_opts[1].options[3].name, "Extra");

    assert_eq!(agy_opts[2].id, "mode");
    assert_eq!(agy_opts[2].category, "mode");

    let agy_state = build_engine_config_state(EngineId::Agy, None, None, agy_opts);
    assert!(agy_state.supports_model);
    assert!(agy_state.supports_effort);

    // 2. Real `opencode acp` payload (`model` + `mode`, no `thought_level`)
    let opencode_payload = json!({
        "sessionId": "oc-sess-1",
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": "opencode/big-pickle",
                "options": [
                    {"value": "opencode/big-pickle", "name": "Big Pickle"},
                    {"value": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4"}
                ]
            },
            {
                "id": "mode",
                "name": "Session Mode",
                "category": "mode",
                "type": "select",
                "currentValue": "build",
                "options": [
                    {"value": "build", "name": "Build"},
                    {"value": "plan", "name": "Plan"}
                ]
            }
        ]
    });

    let oc_opts = parse_session_config_options(&opencode_payload);
    assert_eq!(oc_opts.len(), 2);
    assert_eq!(oc_opts[0].category, "model");
    assert_eq!(oc_opts[0].current_value, "opencode/big-pickle");
    assert_eq!(oc_opts[1].category, "mode");
    let oc_state = build_engine_config_state(EngineId::Opencode, None, None, oc_opts);
    assert!(oc_state.supports_model);
    assert!(!oc_state.supports_effort);

    // 3. Grouped select options schema
    let grouped_payload = json!({
        "configOptions": [
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "claude-opus-5-5",
                "options": [
                    {
                        "name": "Anthropic",
                        "options": [
                            {"value": "claude-opus-5-5", "name": "Claude Opus 5.5"},
                            {"value": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"}
                        ]
                    },
                    {
                        "name": "Google",
                        "options": [
                            {"value": "gemini-4-neon", "name": "Gemini 4 Neon", "description": "Fast flagship"}
                        ]
                    }
                ]
            }
        ]
    });
    let grouped_opts = parse_session_config_options(&grouped_payload);
    assert_eq!(grouped_opts.len(), 1);
    assert_eq!(grouped_opts[0].options.len(), 3);
    assert_eq!(grouped_opts[0].options[0].description.as_deref(), Some("Anthropic"));
    assert_eq!(grouped_opts[0].options[2].description.as_deref(), Some("Fast flagship"));

    // 4. Legacy `models.availableModels` fallback when `configOptions` has no model option
    let legacy_payload = json!({
        "sessionId": "legacy-1",
        "configOptions": [
            {
                "id": "reasoning_effort",
                "name": "Reasoning Effort",
                "category": "reasoning_effort",
                "currentValue": "medium",
                "options": [
                    {"value": "low", "name": "Low"},
                    {"value": "medium", "name": "Medium"}
                ]
            }
        ],
        "models": {
            "currentModelId": "gpt-5.3-codex",
            "availableModels": [
                {"modelId": "gpt-5.3-codex", "name": "GPT-5.3 Codex", "description": "Default coding model"},
                {"modelId": "o4-mini", "name": "o4-mini"}
            ]
        }
    });
    let legacy_opts = parse_session_config_options(&legacy_payload);
    assert_eq!(legacy_opts.len(), 2);
    assert_eq!(legacy_opts[0].id, LEGACY_MODEL_CONFIG_ID);
    assert_eq!(legacy_opts[0].category, "model");
    assert_eq!(legacy_opts[0].current_value, "gpt-5.3-codex");
    assert_eq!(legacy_opts[0].options.len(), 2);
    assert_eq!(legacy_opts[1].id, "reasoning_effort");
    assert_eq!(legacy_opts[1].category, "effort");

    // 5. Override ordering: model ALWAYS precedes effort (`thought_level` / `reasoning_effort`) and mode
    let mut prefs = HashMap::new();
    prefs.insert("mode".to_string(), "plan".to_string());
    prefs.insert("thought_level".to_string(), "xhigh".to_string());
    prefs.insert("model".to_string(), "claude-opus-5-5".to_string());
    let ordered = order_config_overrides(&prefs);
    assert_eq!(
        ordered,
        vec![
            ("model".to_string(), "claude-opus-5-5".to_string()),
            ("thought_level".to_string(), "xhigh".to_string()),
            ("mode".to_string(), "plan".to_string()),
        ]
    );

    // 6. Protocol builders + `config_option_update` session/update parsing
    let set_cfg = crate::acp::protocol::build_set_config_option_params("sid-1", "thought_level", "xhigh");
    assert_eq!(set_cfg["sessionId"], "sid-1");
    assert_eq!(set_cfg["configId"], "thought_level");
    assert_eq!(set_cfg["value"], "xhigh");

    let set_model = crate::acp::protocol::build_set_model_params("sid-1", "gpt-5.3-codex");
    assert_eq!(set_model["sessionId"], "sid-1");
    assert_eq!(set_model["modelId"], "gpt-5.3-codex");

    let parsed_update = crate::acp::protocol::parse_session_update(&json!({
        "sessionId": "sid-1",
        "update": {
            "sessionUpdate": "config_option_update"
        }
    }));
    match parsed_update {
        Some(crate::acp::protocol::ParsedSessionUpdate::Status(s)) => {
            assert_eq!(s, "config_updated");
        }
        other => panic!("expected Status(config_updated), got {other:?}"),
    }
}

fn write_mock_config_acp_script(dir: &Path) -> String {
    let script_path = dir.join("mock_config_acp_server.py");
    let script = r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "mock-cfg-sess-1"
current_model = "gemini-4-neon"
current_effort = "high"
applied_order = []

def current_config_options():
    opts = [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": current_model,
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                {"value": "claude-opus-5-5", "name": "Claude Opus 5.5"},
                {"value": "gemini-pro-orchestrator-neon", "name": "Orchestrator (Neon)"},
            ],
        },
    ]
    if current_model == "gemini-pro-orchestrator-neon":
        return opts
    if current_model == "claude-opus-5-5":
        efforts = [
            {"value": "low", "name": "Low"},
            {"value": "medium", "name": "Medium"},
            {"value": "high", "name": "High"},
        ]
        default_eff = "medium"
    else:
        efforts = [
            {"value": "low", "name": "Low"},
            {"value": "medium", "name": "Medium"},
            {"value": "high", "name": "High"},
            {"value": "xhigh", "name": "Extra"},
        ]
        default_eff = "high"
    eff_val = current_effort if any(e["value"] == current_effort for e in efforts) else default_eff
    opts.append(
        {
            "id": "thought_level",
            "name": "Thinking Level",
            "category": "thought_level",
            "type": "select",
            "currentValue": eff_val,
            "options": efforts,
        }
    )
    return opts

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "sessionCapabilities": {"close": {}}
                },
                "agentInfo": {"name": "Mock Config ACP", "version": "1.0.0"}
            }
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": session_id,
                "configOptions": current_config_options(),
            }
        })
    elif method == "session/set_config_option":
        cid = params.get("configId")
        val = params.get("value")
        applied_order.append(f"{cid}={val}")
        if cid == "model":
            current_model = val
            if current_model == "claude-opus-5-5" and current_effort == "xhigh":
                current_effort = "high"
        elif cid == "thought_level":
            current_effort = val
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "configOptions": current_config_options(),
            }
        })
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": f"ORDER:{','.join(applied_order)}|CUR:{current_model}:{current_effort}"}
                }
            }
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
        break
"#;
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }
    script_path.to_string_lossy().to_string()
}

#[tokio::test]
async fn test_acp_model_effort_probe_persistence_override_order_and_live_switch() {
    use crate::acp::config::SetAcpConfigRequest;

    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_config_acp_script(dir.path());
    let prefs_dir = dir.path().join("keel-data");
    std::fs::create_dir_all(&prefs_dir).unwrap();

    let store = Arc::new(MockStore::new());
    {
        let mut s = store.settings.lock().unwrap();
        s.data_dir = prefs_dir.to_string_lossy().to_string();
    }
    store.set_override(EngineId::Cdx, "python3".to_string(), vec![script.clone()]);

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    // 1. Probe options before any session starts
    let probed = router
        .get_engine_config_options(
            EngineId::Cdx,
            Some("thread-1".to_string()),
            Some(dir.path().to_string_lossy().to_string()),
            false,
        )
        .await
        .unwrap();
    assert!(probed.supports_model);
    assert!(probed.supports_effort);
    assert!(probed.session_id.is_none());
    assert_eq!(probed.options[0].current_value, "gemini-4-neon");
    assert_eq!(probed.options[1].current_value, "high");

    // 2. Persist preferences before session starts (`thought_level` set first, `model` set second)
    let _ = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-1".to_string()),
            cwd: None,
            config_id: "thought_level".to_string(),
            value: "medium".to_string(),
        })
        .await
        .unwrap();
    let updated = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-1".to_string()),
            cwd: None,
            config_id: "model".to_string(),
            value: "claude-opus-5-5".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(updated.options[0].current_value, "claude-opus-5-5");
    assert_eq!(updated.options[1].current_value, "medium");
    // Even BEFORE a live session starts, switching to claude-opus-5-5 immediately uses its exact 3-choice effort list!
    assert_eq!(updated.options[1].options.len(), 3);
    assert!(prefs_dir.join("engine_prefs.json").exists());
    assert!(sink
        .snapshot()
        .iter()
        .any(|(ev, _)| ev == "acp:config_updated"));

    // 3. Simulate app restart with a fresh AcpRouter reading persisted `engine_prefs.json`
    let sink2 = Arc::new(RecordingEventSink::new());
    let router2 = Arc::new(AcpRouter::new(store.clone(), sink2.clone()));
    let resp = router2
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "check order".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();

    // Must apply `model` BEFORE `thought_level`!
    match resp.assistant_item {
        StreamItem::Assistant { text, .. } => {
            assert_eq!(
                text,
                "ORDER:model=claude-opus-5-5,thought_level=medium|CUR:claude-opus-5-5:medium"
            );
        }
        other => panic!("unexpected {other:?}"),
    }

    // Live session reports claude-opus-5-5's dynamic 3-choice thought_level list
    let live_cfg = router2
        .get_engine_config_options(
            EngineId::Cdx,
            Some("thread-1".to_string()),
            None,
            false,
        )
        .await
        .unwrap();
    assert!(live_cfg.session_id.is_some());
    assert_eq!(live_cfg.options[0].current_value, "claude-opus-5-5");
    assert_eq!(live_cfg.options[1].options.len(), 3);

    // 4. Live switch back to `gemini-4-neon` dynamically restores the 4th `xhigh` effort option!
    let switched = router2
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-1".to_string()),
            cwd: None,
            config_id: "model".to_string(),
            value: "gemini-4-neon".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(switched.options[0].current_value, "gemini-4-neon");
    assert_eq!(switched.options[1].options.len(), 4);

    router2.close_session(&resp.session_id).await.unwrap();
}

#[tokio::test]
async fn test_acp_per_model_dynamic_effort_offline_and_zero_effort_models() {
    use crate::acp::config::SetAcpConfigRequest;

    let dir = tempfile::tempdir().unwrap();
    let script = write_mock_config_acp_script(dir.path());
    let prefs_dir = dir.path().join("keel-data");
    std::fs::create_dir_all(&prefs_dir).unwrap();

    let store = Arc::new(MockStore::new());
    {
        let mut s = store.settings.lock().unwrap();
        s.data_dir = prefs_dir.to_string_lossy().to_string();
    }
    store.set_override(EngineId::Cdx, "python3".to_string(), vec![script]);

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink));

    // 1. Initial probe discovers per-model effort capabilities for EVERY model in one pass
    let probed = router
        .get_engine_config_options(
            EngineId::Cdx,
            Some("thread-offline".to_string()),
            Some(dir.path().to_string_lossy().to_string()),
            false,
        )
        .await
        .unwrap();
    assert_eq!(probed.effort_by_model.len(), 3);
    assert_eq!(
        probed
            .effort_by_model
            .get("gemini-4-neon")
            .and_then(|o| o.as_ref())
            .map(|o| o.options.len()),
        Some(4)
    );
    assert_eq!(
        probed
            .effort_by_model
            .get("claude-opus-5-5")
            .and_then(|o| o.as_ref())
            .map(|o| o.options.len()),
        Some(3)
    );
    assert!(matches!(
        probed.effort_by_model.get("gemini-pro-orchestrator-neon"),
        Some(None)
    ));

    // 2. Choose `xhigh` on Gemini 4 Neon, then switch offline to Claude Opus 5.5 (which does NOT support `xhigh`)
    let neon_xhigh = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-offline".to_string()),
            cwd: None,
            config_id: "thought_level".to_string(),
            value: "xhigh".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(neon_xhigh.options[1].current_value, "xhigh");

    let opus = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-offline".to_string()),
            cwd: None,
            config_id: "model".to_string(),
            value: "claude-opus-5-5".to_string(),
        })
        .await
        .unwrap();
    assert!(opus.supports_effort);
    assert_eq!(opus.options[0].current_value, "claude-opus-5-5");
    assert_eq!(opus.options[1].options.len(), 3);
    assert!(
        !opus.options[1].options.iter().any(|c| c.value == "xhigh"),
        "Opus must NOT include unsupported xhigh tier"
    );
    assert_ne!(
        opus.options[1].current_value, "xhigh",
        "Unsupported xhigh preference must fall back to Opus's valid default"
    );

    // 3. Switch offline to zero-effort model `gemini-pro-orchestrator-neon`
    let orch = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-offline".to_string()),
            cwd: None,
            config_id: "model".to_string(),
            value: "gemini-pro-orchestrator-neon".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(orch.options[0].current_value, "gemini-pro-orchestrator-neon");
    assert!(!orch.supports_effort);
    assert!(
        !orch.options.iter().any(|o| o.category == "effort"),
        "Zero-effort model must NOT carry stale effort options"
    );

    // 4. Switch back to Gemini 4 Neon -> restores 4 tiers AND remembers `xhigh`!
    let neon_back = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-offline".to_string()),
            cwd: None,
            config_id: "model".to_string(),
            value: "gemini-4-neon".to_string(),
        })
        .await
        .unwrap();
    assert!(neon_back.supports_effort);
    assert_eq!(neon_back.options[1].options.len(), 4);
    assert_eq!(neon_back.options[1].current_value, "xhigh");
}

#[test]
fn test_path_only_attachments_multimodal_images_and_staging_roundtrip() {
    use base64::Engine as _;

    // 1. Initialize capabilities detect image prompt support
    let init = serde_json::json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "promptCapabilities": { "image": true }
        }
    });
    let caps = protocol::parse_initialize_result(&init);
    assert!(caps.supports_image_prompt);

    // 2. Stage a pasted PNG + a regular text file + a directory inside tempdir
    let tmp = tempfile::tempdir().unwrap();
    let secret_file = tmp.path().join("notes.rs");
    std::fs::write(&secret_file, "SECRET_BODY_MUST_NOT_BE_INLINE_UPLOADED").unwrap();
    let sub_dir = tmp.path().join("modules");
    std::fs::create_dir(&sub_dir).unwrap();

    // Minimal valid 1x1 PNG bytes
    let png_bytes: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
        0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
        0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    let pasted = crate::commands::store_workspace::save_pasted_image_to_dir(
        tmp.path(),
        &format!("data:image/png;base64,{png_b64}"),
        "image/png",
    )
    .unwrap();
    assert_eq!(pasted.kind, "image");
    assert_eq!(pasted.mime_type.as_deref(), Some("image/png"));
    assert!(std::path::Path::new(&pasted.path).is_file());

    // Preview read roundtrip returns data URL
    let preview = crate::commands::store_workspace::read_image_preview_from_path(&pasted.path)
        .unwrap();
    assert!(preview.starts_with("data:image/png;base64,"));

    // 3. inspect_local_paths classifies files, directories, and images via metadata only
    let inspected = crate::commands::store_workspace::inspect_local_paths_metadata(&[
        secret_file.display().to_string(),
        sub_dir.display().to_string(),
        pasted.path.clone(),
        secret_file.display().to_string(), // duplicate should be deduped
    ]);
    assert_eq!(inspected.len(), 3);
    assert_eq!(inspected[0].kind, "file");
    assert!(!inspected[0].is_directory);
    assert_eq!(inspected[1].kind, "file");
    assert!(inspected[1].is_directory);
    assert_eq!(inspected[2].kind, "image");
    assert_eq!(inspected[2].mime_type.as_deref(), Some("image/png"));

    // 4. Enriched prompt includes ONLY local paths — NEVER inline file contents!
    let prompt_text = compose_enriched_prompt("请分析这个文件", None, &[], &inspected, None);
    assert!(prompt_text.contains(&secret_file.display().to_string()));
    assert!(prompt_text.contains(&sub_dir.display().to_string()));
    assert!(prompt_text.contains(&pasted.path));
    assert!(prompt_text.contains(&format!("- [图片 #1] (Image #1): {}", pasted.path)));
    assert!(!prompt_text.contains("SECRET_BODY_MUST_NOT_BE_INLINE_UPLOADED"));

    // 5. Image blocks load ONLY image attachments, never regular text files
    let img_blocks = load_image_blocks_from_attachments(&inspected);
    assert_eq!(img_blocks.len(), 1);
    assert_eq!(img_blocks[0].mime_type, "image/png");
    assert_eq!(img_blocks[0].data_base64, png_b64);

    // 6. ACP session/prompt payload emits text + image blocks cleanly
    let payload = protocol::build_session_prompt_params_with_images("sid-1", &prompt_text, &img_blocks);
    let blocks = payload["prompt"].as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["mimeType"], "image/png");
    assert_eq!(blocks[1]["data"], png_b64);
}

#[test]
fn test_compose_enriched_prompt_preserves_sparse_and_legacy_image_indices() {
    use crate::types::PromptAttachment;

    // Sparse explicit numbers (after user deleted #2): #1 and #3 must stay aligned with text
    let sparse_attachments = vec![
        PromptAttachment {
            id: "img-1".to_string(),
            kind: "image".to_string(),
            path: "/tmp/screen-a.png".to_string(),
            name: "screen-a.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(1),
        },
        PromptAttachment {
            id: "file-1".to_string(),
            kind: "file".to_string(),
            path: "/repo/src/Composer.tsx".to_string(),
            name: "Composer.tsx".to_string(),
            mime_type: None,
            is_directory: false,
            image_index: None,
        },
        PromptAttachment {
            id: "img-3".to_string(),
            kind: "image".to_string(),
            path: "/tmp/screen-c.png".to_string(),
            name: "screen-c.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(3),
        },
    ];

    let prompt = compose_enriched_prompt(
        "[图片 #1] 顶部正常，[图片 #3] 这里弹窗被裁切了",
        None,
        &[],
        &sparse_attachments,
        None,
    );
    assert!(prompt.contains("- [图片 #1] (Image #1, attached image 1/2): /tmp/screen-a.png"));
    assert!(prompt.contains("- File: /repo/src/Composer.tsx"));
    assert!(prompt.contains("- [图片 #3] (Image #3, attached image 2/2): /tmp/screen-c.png"));
    assert!(!prompt.contains("[图片 #2]"));

    // Legacy unnumbered + defensive colliding indices resolve deterministically via 2-pass rule
    let mixed = vec![
        PromptAttachment {
            id: "legacy-a".to_string(),
            kind: "image".to_string(),
            path: "/tmp/legacy-a.png".to_string(),
            name: "legacy-a.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: None,
        },
        PromptAttachment {
            id: "explicit-2".to_string(),
            kind: "image".to_string(),
            path: "/tmp/explicit-2.png".to_string(),
            name: "explicit-2.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(2),
        },
        PromptAttachment {
            id: "dup-2".to_string(),
            kind: "image".to_string(),
            path: "/tmp/dup-2.png".to_string(),
            name: "dup-2.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(2),
        },
    ];
    let resolved = resolve_image_attachment_indices(&mixed);
    assert_eq!(resolved, vec![Some(1), Some(2), Some(3)]);

    // Backwards-compatible serde roundtrip (missing imageIndex defaults to None)
    let legacy_json = r#"{"id":"att-1","kind":"image","path":"/tmp/old.png","name":"old.png","mimeType":"image/png","isDirectory":false}"#;
    let parsed: PromptAttachment = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(parsed.image_index, None);

    let numbered_json = serde_json::to_string(&sparse_attachments[2]).unwrap();
    assert!(numbered_json.contains("\"imageIndex\":3"));
    let roundtrip: PromptAttachment = serde_json::from_str(&numbered_json).unwrap();
    assert_eq!(roundtrip.image_index, Some(3));
}

#[test]
fn test_compose_enriched_prompt_aligns_manifest_when_an_image_block_is_omitted() {
    use crate::types::PromptAttachment;

    let tmp = tempfile::tempdir().unwrap();
    let missing_path = tmp.path().join("deleted-screen.png");
    let valid_path = tmp.path().join("valid-screen.png");
    // Minimal 1x1 PNG
    let png_bytes: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
        0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
        0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    std::fs::write(&valid_path, png_bytes).unwrap();

    let attachments = vec![
        PromptAttachment {
            id: "img-missing".to_string(),
            kind: "image".to_string(),
            path: missing_path.display().to_string(),
            name: "deleted-screen.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(1),
        },
        PromptAttachment {
            id: "img-valid".to_string(),
            kind: "image".to_string(),
            path: valid_path.display().to_string(),
            name: "valid-screen.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(2),
        },
    ];

    let loaded = load_image_blocks_with_manifest(&attachments);
    assert_eq!(loaded.blocks.len(), 1);
    assert_eq!(loaded.block_ordinal_by_att, vec![None, Some(1)]);
    assert_eq!(loaded.skip_reason_by_att[0], Some("file unreadable"));
    assert_eq!(loaded.skip_reason_by_att[1], None);

    let prompt = compose_enriched_prompt_with_loaded_images(
        "[图片 #1] 和 [图片 #2] 对比",
        None,
        &[],
        &attachments,
        None,
        Some(&loaded),
    );
    assert!(prompt.contains(&format!(
        "- [图片 #1] (Image #1, inline image omitted: file unreadable; local path only): {}",
        missing_path.display()
    )));
    assert!(prompt.contains(&format!(
        "- [图片 #2] (Image #2, attached image 1/1): {}",
        valid_path.display()
    )));
}

#[tokio::test]
async fn test_acp_activity_idle_timeout_streams_succeed_and_hung_turn_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let cancel_marker = dir.path().join("cancel_seen.txt");
    let script_path = dir.path().join("mock_idle_timeout_acp.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys, time

MARKER = {marker:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "idle-test-sess"

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {{}}

    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": 1,
                "agentCapabilities": {{"sessionCapabilities": {{"close": {{}}}}}},
                "agentInfo": {{"name": "Mock Idle ACP", "version": "1.0.0"}}
            }}
        }})
    elif method == "session/new":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"sessionId": session_id}}}})
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        if "STREAM_ACTIVE" in text:
            for idx in range(5):
                time.sleep(0.11)
                send({{
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {{
                        "sessionId": session_id,
                        "update": {{
                            "sessionUpdate": "agent_message_chunk",
                            "content": {{"type": "text", "text": f"chunk{{idx}}-"}}
                        }}
                    }}
                }})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{"stopReason": "end_turn"}}}})
        elif "HANG_SILENT" in text:
            # Stay completely silent until session/cancel arrives from the idle timeout handler
            while True:
                next_msg = recv_line()
                if next_msg is None:
                    break
                if next_msg.get("method") == "session/cancel":
                    with open(MARKER, "w") as f:
                        f.write("CANCELLED")
                    break
            break
    elif method == "session/cancel":
        with open(MARKER, "w") as f:
            f.write("CANCELLED")
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{}}}})
        break
"#,
        marker = cancel_marker.to_string_lossy().to_string()
    );
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let store = Arc::new(MockStore::new());
    let sink = Arc::new(RecordingEventSink::new());
    let pending_perms = Arc::new(RwLock::new(HashMap::new()));

    let client = AcpStdioClient::spawn_and_handshake(
        AcpLaunchConfig {
            session_id: "sess-idle-test".to_string(),
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            binary: "python3".to_string(),
            args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
            cwd: dir.path().to_string_lossy().to_string(),
            mcp_url: None,
            bridge_binary: None,
            resume_acp_session_id: None,
            handshake_timeout: Duration::from_secs(10),
            initial_config_overrides: Vec::new(),
        },
        store,
        sink,
        pending_perms,
    )
    .await
    .unwrap();

    // 1. Active streaming turn (~550ms total) MUST succeed with a 280ms idle timeout
    let active_outcome = client
        .prompt_with_images("STREAM_ACTIVE", &[], None, Duration::from_millis(280))
        .await
        .expect("active streaming turn longer than idle_timeout must succeed");
    assert_eq!(active_outcome.text, "chunk0-chunk1-chunk2-chunk3-chunk4-");

    // 2. Silent hung turn MUST trigger "idle timed out" AND send `session/cancel` to mock server
    let err = client
        .prompt_with_images("HANG_SILENT", &[], None, Duration::from_millis(250))
        .await
        .expect_err("silent hung turn must fail with idle timeout");
    assert!(
        err.to_string().contains("idle timed out"),
        "expected 'idle timed out' error, got: {err}"
    );

    // Wait briefly for mock server to flush marker file upon receiving `session/cancel`
    let mut saw_cancel = false;
    for _ in 0..40 {
        if cancel_marker.exists()
            && std::fs::read_to_string(&cancel_marker).unwrap_or_default() == "CANCELLED"
        {
            saw_cancel = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        saw_cancel,
        "mock ACP server must receive session/cancel notification after idle timeout"
    );

    let _ = client.close("test_done").await;
}

#[tokio::test]
async fn test_deferred_mid_turn_model_and_effort_switching() {
    use crate::acp::config::SetAcpConfigRequest;

    let dir = tempfile::tempdir().unwrap();
    let gate_file = dir.path().join("release_turn1.txt");
    let script_path = dir.path().join("mock_deferred_switch_acp.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

GATE = {gate:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "deferred-sess-1"
current_model = "gemini-4-neon"
current_effort = "high"
applied_order = []

def current_config_options():
    opts = [
        {{
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": current_model,
            "options": [
                {{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}},
                {{"value": "claude-opus-5-5", "name": "Claude Opus 5.5"}},
                {{"value": "gemini-pro-orchestrator-neon", "name": "Orchestrator (Neon)"}},
            ],
        }}
    ]
    if current_model == "gemini-pro-orchestrator-neon":
        return opts
    if current_model == "claude-opus-5-5":
        efforts = [
            {{"value": "low", "name": "Low"}},
            {{"value": "medium", "name": "Medium"}},
            {{"value": "high", "name": "High"}},
        ]
        default_eff = "medium"
    else:
        efforts = [
            {{"value": "low", "name": "Low"}},
            {{"value": "medium", "name": "Medium"}},
            {{"value": "high", "name": "High"}},
            {{"value": "xhigh", "name": "Extra"}},
        ]
        default_eff = "high"
    eff_val = current_effort if any(e["value"] == current_effort for e in efforts) else default_eff
    opts.append({{
        "id": "thought_level",
        "name": "Thinking Level",
        "category": "thought_level",
        "type": "select",
        "currentValue": eff_val,
        "options": efforts,
    }})
    return opts

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {{}}

    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": 1,
                "agentCapabilities": {{"sessionCapabilities": {{"close": {{}}}}}},
                "agentInfo": {{"name": "Mock Deferred ACP", "version": "1.0.0"}}
            }}
        }})
    elif method == "session/new":
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "sessionId": session_id,
                "configOptions": current_config_options(),
            }}
        }})
    elif method == "session/set_config_option":
        cid = params.get("configId")
        val = params.get("value")
        applied_order.append(f"{{cid}}={{val}}")
        if cid == "model":
            current_model = val
            if current_model == "claude-opus-5-5" and current_effort == "xhigh":
                current_effort = "medium"
        elif cid == "thought_level":
            current_effort = val
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "configOptions": current_config_options(),
            }}
        }})
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        if "TURN_1_SLOW" in text:
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": "turn1-started:"}}
                    }}
                }}
            }})
            for _ in range(250):
                if os.path.exists(GATE):
                    break
                time.sleep(0.02)
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": f"{{current_model}}:{{current_effort}}"}}
                    }}
                }}
            }})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{"stopReason": "end_turn"}}}})
        else:
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": f"TURN2:{{current_model}}:{{current_effort}}|ORDER:{{','.join(applied_order)}}"}}
                    }}
                }}
            }})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{"stopReason": "end_turn"}}}})
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{}}}})
        break
"#,
        gate = gate_file.to_string_lossy().to_string()
    );
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let prefs_dir = dir.path().join("keel-data");
    std::fs::create_dir_all(&prefs_dir).unwrap();
    let store = Arc::new(MockStore::new());
    {
        let mut s = store.settings.lock().unwrap();
        s.data_dir = prefs_dir.to_string_lossy().to_string();
    }
    store.set_override(
        EngineId::Cdx,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    // 1. Pre-probe per-model dynamic options so cached options_by_model knows every model's effort tiers
    let probed = router
        .get_engine_config_options(
            EngineId::Cdx,
            Some("thread-1".to_string()),
            Some(dir.path().to_string_lossy().to_string()),
            false,
        )
        .await
        .unwrap();
    assert!(!probed.pending_for_next_turn);
    assert_eq!(probed.effort_by_model.len(), 3);

    // 2. Start Turn 1 in background (will pause on GATE after emitting "turn1-started:")
    let router_t1 = router.clone();
    let cwd_str = dir.path().to_string_lossy().to_string();
    let turn1_handle = tokio::spawn(async move {
        router_t1
            .send_prompt(AcpPromptRequest {
                thread_id: "thread-1".to_string(),
                engine: EngineId::Cdx,
                text: "TURN_1_SLOW".to_string(),
                mention: None,
                cwd: Some(cwd_str),
                agent_handle: None,
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
            })
            .await
    });

    // Wait until Turn 1 is actively executing mid-flight
    let mut turn1_started = false;
    for _ in 0..150 {
        if sink.snapshot().iter().any(|(ev, payload)| {
            ev == "acp:session_update"
                && payload.get("text").and_then(Value::as_str) == Some("turn1-started:")
        }) {
            turn1_started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(turn1_started, "Turn 1 should be running mid-turn");

    // 3. Mid-turn: queue xhigh effort, then switch model -> claude-opus-5-5 (drops unsupported xhigh!),
    //    then choose valid effort -> low. Every call MUST return immediately with pending_for_next_turn = true!
    let mid_eff_xhigh = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-1".to_string()),
            cwd: None,
            config_id: "thought_level".to_string(),
            value: "xhigh".to_string(),
        })
        .await
        .unwrap();
    assert!(mid_eff_xhigh.pending_for_next_turn);
    assert_eq!(mid_eff_xhigh.options[1].current_value, "xhigh");

    let mid_model = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-1".to_string()),
            cwd: None,
            config_id: "model".to_string(),
            value: "claude-opus-5-5".to_string(),
        })
        .await
        .unwrap();
    assert!(mid_model.pending_for_next_turn);
    assert_eq!(mid_model.options[0].current_value, "claude-opus-5-5");
    assert_eq!(
        mid_model.options[1].options.len(),
        3,
        "mid-turn switch must immediately project Opus's 3-tier dynamic effort list"
    );
    assert_ne!(mid_model.options[1].current_value, "xhigh");

    let mid_eff_low = router
        .set_session_config(SetAcpConfigRequest {
            engine: EngineId::Cdx,
            thread_id: Some("thread-1".to_string()),
            cwd: None,
            config_id: "thought_level".to_string(),
            value: "low".to_string(),
        })
        .await
        .unwrap();
    assert!(mid_eff_low.pending_for_next_turn);
    assert_eq!(mid_eff_low.options[0].current_value, "claude-opus-5-5");
    assert_eq!(mid_eff_low.options[1].current_value, "low");

    // Re-querying config mid-turn preserves the queued pending projection without flickering back
    let mid_query = router
        .get_engine_config_options(EngineId::Cdx, Some("thread-1".to_string()), None, false)
        .await
        .unwrap();
    assert!(mid_query.pending_for_next_turn);
    assert_eq!(mid_query.options[0].current_value, "claude-opus-5-5");
    assert_eq!(mid_query.options[1].current_value, "low");

    // 4. Release Turn 1 -> finishes on OLD model & effort, then auto-flushes deferred switch (model before effort)!
    std::fs::write(&gate_file, "go").unwrap();
    let turn1_resp = turn1_handle.await.unwrap().unwrap();
    match &turn1_resp.assistant_item {
        StreamItem::Assistant { text, metrics, .. } => {
            assert_eq!(text, "turn1-started:gemini-4-neon:high");
            let m = metrics.as_ref().expect("Turn 1 must carry TurnMetrics");
            assert_eq!(m.model.as_deref(), Some("Gemini 4 Neon"));
            assert_eq!(m.effort.as_deref(), Some("High"));
        }
        other => panic!("unexpected {other:?}"),
    }

    // After Turn 1 finishes, pending flag is cleared and live session is now on claude-opus-5-5 + low
    let after_t1 = router
        .get_engine_config_options(EngineId::Cdx, Some("thread-1".to_string()), None, false)
        .await
        .unwrap();
    assert!(!after_t1.pending_for_next_turn);
    assert_eq!(after_t1.options[0].current_value, "claude-opus-5-5");
    assert_eq!(after_t1.options[1].current_value, "low");

    // Verify `acp:config_updated` emitted both pending=true during Turn 1 and pending=false after flush
    let cfg_events: Vec<Value> = sink
        .snapshot()
        .into_iter()
        .filter(|(ev, _)| ev == "acp:config_updated")
        .map(|(_, p)| p)
        .collect();
    assert!(cfg_events
        .iter()
        .any(|p| p.get("pendingForNextTurn").and_then(Value::as_bool) == Some(true)));
    assert_eq!(
        cfg_events
            .last()
            .and_then(|p| p.get("pendingForNextTurn"))
            .and_then(Value::as_bool),
        Some(false)
    );

    // 5. Turn 2 runs on the NEW model & effort with `model` applied strictly BEFORE `thought_level`!
    let turn2_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "TURN_2_CHECK".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();
    match &turn2_resp.assistant_item {
        StreamItem::Assistant { text, metrics, .. } => {
            assert_eq!(
                text,
                "TURN2:claude-opus-5-5:low|ORDER:model=claude-opus-5-5,thought_level=low"
            );
            let m = metrics.as_ref().expect("Turn 2 must carry TurnMetrics");
            assert_eq!(m.model.as_deref(), Some("Claude Opus 5.5"));
            assert_eq!(m.effort.as_deref(), Some("Low"));
        }
        other => panic!("unexpected {other:?}"),
    }

    router.close_session(&turn1_resp.session_id).await.unwrap();
}

#[tokio::test]
async fn test_acp_telemetry_usage_parsing_metrics_and_persistence() {
    use crate::acp::client::{compute_cache_hit_rate, compute_turn_metrics};
    use crate::acp::protocol::{parse_prompt_usage, parse_session_update, ParsedSessionUpdate};
    use serde_json::json;
    use std::time::Instant;

    // 1. Real `agy acp --stdio` camelCase `usage` + `usage_update` (0% cache hit case)
    let agy_usage_update = parse_session_update(&json!({
        "sessionId": "agy-1",
        "update": {
            "sessionUpdate": "usage_update",
            "used": 20765,
            "size": 1048576
        }
    }));
    match agy_usage_update {
        Some(ParsedSessionUpdate::UsageUpdate(u)) => {
            assert_eq!(u.context_used, Some(20765));
            assert_eq!(u.context_size, Some(1048576));
        }
        other => panic!("expected UsageUpdate, got {other:?}"),
    }

    let agy_prompt_res = json!({
        "stopReason": "end_turn",
        "usage": {
            "inputTokens": 20742,
            "outputTokens": 23,
            "cachedReadTokens": 0,
            "cachedWriteTokens": 0,
            "thoughtTokens": 21,
            "totalTokens": 20765
        }
    });
    let mut agy_parsed = parse_prompt_usage(&agy_prompt_res).unwrap();
    agy_parsed.context_used = Some(20765);
    agy_parsed.context_size = Some(1048576);
    assert_eq!(agy_parsed.input_tokens, Some(20742));
    assert_eq!(agy_parsed.output_tokens, Some(23));
    assert_eq!(agy_parsed.cached_read_tokens, Some(0));
    assert_eq!(agy_parsed.thought_tokens, Some(21));
    assert_eq!(agy_parsed.total_tokens, Some(20765));
    assert_eq!(compute_cache_hit_rate(Some(20742), Some(0)), Some(0.0));

    // 2. snake_case usage keys (Anthropic / Codex adapters) + non-zero cache hit rates
    let snake_prompt_res = json!({
        "stopReason": "end_turn",
        "usage": {
            "input_tokens": 10000,
            "output_tokens": 250,
            "cache_read_input_tokens": 8200,
            "cache_creation_input_tokens": 500,
            "reasoning_tokens": 60,
            "total_tokens": 10250
        }
    });
    let snake_parsed = parse_prompt_usage(&snake_prompt_res).unwrap();
    assert_eq!(snake_parsed.input_tokens, Some(10000));
    assert_eq!(snake_parsed.output_tokens, Some(250));
    assert_eq!(snake_parsed.cached_read_tokens, Some(8200));
    assert_eq!(snake_parsed.cached_write_tokens, Some(500));
    assert_eq!(snake_parsed.thought_tokens, Some(60));
    assert_eq!(compute_cache_hit_rate(Some(10000), Some(8200)), Some(82.0));
    // When cached_read > input (Anthropic non-inclusive input_tokens), denom = input + cached_read
    assert_eq!(compute_cache_hit_rate(Some(2000), Some(8000)), Some(80.0));

    // Deterministic timing check for `compute_turn_metrics`
    let t0 = Instant::now();
    let t_first = t0 + Duration::from_millis(420);
    let t_last = t_first + Duration::from_millis(2000);
    let t_end = t_last + Duration::from_millis(80);
    let m = compute_turn_metrics(
        t0,
        Some(t_first),
        Some(t_last),
        t_end,
        &snake_parsed,
        Some("Claude Opus 5.5".to_string()),
        Some("High".to_string()),
    );
    assert_eq!(m.ttft_ms, Some(420));
    assert_eq!(m.duration_ms, Some(2500));
    assert_eq!(m.tps, Some(125.0)); // 250 tokens / 2.0s
    assert_eq!(m.cache_hit_rate, Some(82.0));
    assert_eq!(m.model.as_deref(), Some("Claude Opus 5.5"));
    assert_eq!(m.effort.as_deref(), Some("High"));

    // 3. End-to-end mock ACP server emitting live `usage_update` + final `usage` -> persisted on StreamItem::Assistant
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_telemetry_acp.py");
    let script = r#"#!/usr/bin/env python3
import json, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "telemetry-sess-1"

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"sessionCapabilities": {"close": {}}},
                "agentInfo": {"name": "Mock Telemetry ACP", "version": "1.0.0"}
            }
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": session_id,
                "configOptions": [
                    {
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "currentValue": "gemini-4-neon",
                        "options": [{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}]
                    },
                    {
                        "id": "thought_level",
                        "name": "Thinking Level",
                        "category": "thought_level",
                        "currentValue": "high",
                        "options": [{"value": "high", "name": "High"}]
                    }
                ]
            }
        })
    elif method == "session/prompt":
        time.sleep(0.04)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "Reasoning..."}
                }
            }
        })
        time.sleep(0.14)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 20765,
                    "size": 1048576
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "Telemetry verified."}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "stopReason": "end_turn",
                "usage": {
                    "inputTokens": 20742,
                    "outputTokens": 120,
                    "cachedReadTokens": 16594,
                    "cachedWriteTokens": 0,
                    "thoughtTokens": 21,
                    "totalTokens": 20862
                }
            }
        })
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
        break
"#;
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let prefs_dir = dir.path().join("keel-data");
    std::fs::create_dir_all(&prefs_dir).unwrap();
    let store = Arc::new(MockStore::new());
    {
        let mut s = store.settings.lock().unwrap();
        s.data_dir = prefs_dir.to_string_lossy().to_string();
    }
    store.set_override(
        EngineId::Cdx,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    let resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "measure telemetry".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
        .await
        .unwrap();

    // Verify Assistant StreamItem carries complete metrics AND was persisted in store
    match &resp.assistant_item {
        StreamItem::Assistant { text, metrics, .. } => {
            assert_eq!(text, "Telemetry verified.");
            let m = metrics.as_ref().expect("expected TurnMetrics on assistant_item");
            assert!(m.ttft_ms.unwrap_or(0) >= 20, "ttft_ms={:?}", m.ttft_ms);
            assert!(m.duration_ms.unwrap_or(0) >= 140, "duration_ms={:?}", m.duration_ms);
            assert!(m.tps.unwrap_or(0.0) > 0.0, "tps={:?}", m.tps);
            assert_eq!(m.input_tokens, Some(20742));
            assert_eq!(m.output_tokens, Some(120));
            assert_eq!(m.cached_read_tokens, Some(16594));
            assert_eq!(m.cached_write_tokens, Some(0));
            assert_eq!(m.thought_tokens, Some(21));
            assert_eq!(m.total_tokens, Some(20862));
            assert_eq!(m.cache_hit_rate, Some(80.0));
            assert_eq!(m.context_used, Some(20765));
            assert_eq!(m.context_size, Some(1048576));
            assert_eq!(m.model.as_deref(), Some("Gemini 4 Neon"));
            assert_eq!(m.effort.as_deref(), Some("High"));
        }
        other => panic!("unexpected {other:?}"),
    }

    // Verify persisted in thread store and JSON camelCase roundtrip
    let saved_thread = store.get_thread("thread-1").unwrap().unwrap();
    let saved_item = saved_thread.stream.last().expect("persisted assistant item");
    let serialized = serde_json::to_value(saved_item).unwrap();
    assert_eq!(serialized["metrics"]["inputTokens"], 20742);
    assert_eq!(serialized["metrics"]["outputTokens"], 120);
    assert_eq!(serialized["metrics"]["cachedReadTokens"], 16594);
    assert_eq!(serialized["metrics"]["cacheHitRate"], 80.0);
    assert_eq!(serialized["metrics"]["contextUsed"], 20765);
    assert_eq!(serialized["metrics"]["contextSize"], 1048576);
    assert_eq!(serialized["metrics"]["model"], "Gemini 4 Neon");
    assert_eq!(serialized["metrics"]["effort"], "High");

    // Verify BOTH live `usage` event and `done` event emitted metrics
    let events = sink.snapshot();
    let usage_ev = events
        .iter()
        .find(|(ev, p)| ev == "acp:session_update" && p.get("kind").and_then(Value::as_str) == Some("usage"))
        .map(|(_, p)| p)
        .expect("expected live usage AcpSessionUpdateEvent");
    assert_eq!(usage_ev["metrics"]["contextUsed"], 20765);
    assert_eq!(usage_ev["metrics"]["contextSize"], 1048576);

    let done_ev = events
        .iter()
        .find(|(ev, p)| ev == "acp:session_update" && p.get("kind").and_then(Value::as_str) == Some("done"))
        .map(|(_, p)| p)
        .expect("expected done AcpSessionUpdateEvent");
    assert_eq!(done_ev["metrics"]["outputTokens"], 120);
    assert_eq!(done_ev["metrics"]["cacheHitRate"], 80.0);
    assert!(done_ev["metrics"]["tps"].as_f64().unwrap_or(0.0) > 0.0);

    router.close_session(&resp.session_id).await.unwrap();
}

#[test]
fn test_all_eighteen_engine_id_serde_and_lossy_roundtrips() {
    assert_eq!(EngineId::ALL.len(), 18);

    let mut seen_ids = HashSet::new();
    let mut seen_strs = HashSet::new();
    for &engine in EngineId::ALL {
        assert!(seen_ids.insert(engine), "duplicate EngineId in ALL: {engine:?}");
        assert!(
            seen_strs.insert(engine.as_str()),
            "duplicate EngineId::as_str: {}",
            engine.as_str()
        );

        // Serde uppercase roundtrip
        let json_str = serde_json::to_string(&engine).unwrap();
        assert_eq!(json_str, format!("\"{}\"", engine.as_str()));
        let decoded: EngineId = serde_json::from_str(&json_str).unwrap();
        assert_eq!(decoded, engine);

        // Lossy parsing from canonical ID & catalog Orca slug
        assert_eq!(EngineId::from_str_lossy(engine.as_str()), engine);
        assert_eq!(
            EngineId::from_str_lossy(&format!("  {}  ", engine.as_str().to_lowercase())),
            engine
        );
        let entry = engine_catalog::catalog_entry(engine);
        assert_eq!(EngineId::from_str_lossy(entry.cli_slug), engine);
    }

    // Verify all short IDs and Orca CLI slugs/aliases resolve accurately
    let cases: &[(&str, EngineId)] = &[
        ("agy", EngineId::Agy),
        ("antigravity", EngineId::Agy),
        ("claude", EngineId::Claude),
        ("claude-code", EngineId::Claude),
        ("claude_code", EngineId::Claude),
        ("cdx", EngineId::Cdx),
        ("codex", EngineId::Cdx),
        ("opencode", EngineId::Opencode),
        ("gemini", EngineId::Gemini),
        ("gemini-cli", EngineId::Gemini),
        ("goose", EngineId::Goose),
        ("pi", EngineId::Pi),
        ("pi-coding-agent", EngineId::Pi),
        ("cursor", EngineId::Cursor),
        ("cursor-agent", EngineId::Cursor),
        ("agent", EngineId::Cursor),
        ("copilot", EngineId::Copilot),
        ("github-copilot", EngineId::Copilot),
        ("amp", EngineId::Amp),
        ("devin", EngineId::Devin),
        ("cline", EngineId::Cline),
        ("kimi", EngineId::Kimi),
        ("qwen", EngineId::Qwen),
        ("qwen-code", EngineId::Qwen),
        ("dsh", EngineId::Dsh),
        ("deepseek", EngineId::Dsh),
        ("kiro", EngineId::Kiro),
        ("kiro-cli", EngineId::Kiro),
        ("vibe", EngineId::Vibe),
        ("mistral-vibe", EngineId::Vibe),
        ("aider", EngineId::Aider),
        ("unknown-future-engine", EngineId::Agy),
    ];
    for &(input, expected) in cases {
        assert_eq!(
            EngineId::from_str_lossy(input),
            expected,
            "from_str_lossy({input:?}) mismatch"
        );
    }
}

#[test]
fn test_engine_catalog_discovery_specs_and_defaults() {
    let entries = engine_catalog::all_entries();
    assert_eq!(entries.len(), 18);

    let primary_count = entries
        .iter()
        .filter(|e| e.tier == engine_catalog::EngineTier::Primary)
        .count();
    let more_count = entries
        .iter()
        .filter(|e| e.tier == engine_catalog::EngineTier::More)
        .count();
    assert_eq!(primary_count, 6);
    assert_eq!(more_count, 12);

    let settings = AppSettings::default();
    let running = HashSet::new();

    for (idx, &engine) in EngineId::ALL.iter().enumerate() {
        let entry = engine_catalog::catalog_entry(engine);
        assert_eq!(entries[idx].id, engine);
        assert_eq!(entry.id, engine);
        assert_eq!(entry.name, engine.display_name());
        assert_eq!(entry.vendor, engine.vendor_logo());
        assert!(!entry.primary_binaries.is_empty());
        assert!(!entry.install_hint.trim().is_empty());
        assert!(!entry.default_models.is_empty());

        let defaults = engine_catalog::default_config_options(engine);
        assert!(
            defaults.iter().any(|o| o.category == "model" && !o.options.is_empty()),
            "missing default model option for {engine:?}"
        );

        // Resolving every engine must never panic
        let resolved = registry::resolve_engine_sync(engine, &settings, &running);
        assert_eq!(resolved.info.id, engine);
        assert_eq!(resolved.info.vendor, engine.vendor_logo());
    }

    // Verify specific Orca parity conventions
    let pi = engine_catalog::catalog_entry(EngineId::Pi);
    assert_eq!(pi.effort_flag, Some("--thinking"));
    assert_eq!(pi.fallback_binaries, &["pi"]);
    let pi_defaults = engine_catalog::default_config_options(EngineId::Pi);
    let pi_effort = pi_defaults
        .iter()
        .find(|o| o.category == "effort")
        .expect("Pi should expose thinking effort levels");
    assert_eq!(pi_effort.id, "thinking_level");
    assert!(pi_effort.options.iter().any(|c| c.value == "xhigh"));

    let cursor = engine_catalog::catalog_entry(EngineId::Cursor);
    assert_eq!(cursor.primary_binaries, &["cursor-agent", "agent"]);

    let kiro = engine_catalog::catalog_entry(EngineId::Kiro);
    assert_eq!(kiro.primary_binaries, &["kiro-cli", "kiro"]);

    // Verify disabled override cleanly marks status = "disabled" across new engines
    let mut disabled_settings = AppSettings::default();
    disabled_settings.acp_overrides.insert(
        "DSH".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Dsh,
            enabled: false,
            binary_path: String::new(),
            extra_args: Vec::new(),
            env: HashMap::new(),
        },
    );
    let dsh_resolved = registry::resolve_engine_sync(EngineId::Dsh, &disabled_settings, &running);
    assert!(!dsh_resolved.info.enabled);
    assert_eq!(dsh_resolved.info.status, "disabled");
}

#[test]
fn test_prepare_agy_app_data_dir_isolation_symlinks_settings_and_registry_args() {
    let tmp = tempfile::tempdir().unwrap();
    let keel_data_dir = tmp.path().join("keel-data");
    let fake_gemini_dir = tmp.path().join("fake-gemini");
    let src_cli = fake_gemini_dir.join("antigravity-cli");
    std::fs::create_dir_all(src_cli.join("mcp")).unwrap();
    std::fs::create_dir_all(src_cli.join("plugin_data")).unwrap();
    std::fs::write(src_cli.join("installation_id"), "install-uuid-999").unwrap();
    std::fs::write(src_cli.join("antigravity-oauth-token"), "oauth-tok-123").unwrap();
    std::fs::write(src_cli.join("mcp").join("servers.json"), r#"{"ok":true}"#).unwrap();
    std::fs::write(src_cli.join("mcp_oauth_tokens.json"), r#"{"tok":"abc"}"#).unwrap();
    std::fs::write(src_cli.join("plugin_data").join("p.txt"), "plugin-val").unwrap();
    std::fs::write(src_cli.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();

    let env = agy_env::prepare_agy_app_data_dir_with_gemini_dir(
        &keel_data_dir,
        &fake_gemini_dir,
        "My Pool/Key!",
    )
    .unwrap();

    assert_eq!(env.gemini_dir, fake_gemini_dir);
    assert!(env
        .app_data_dir_abs
        .ends_with(Path::new("agy-sessions").join("My-Pool-Key")));
    assert!(env.app_data_dir_abs.is_dir());

    // Relative path from fake_gemini_dir resolves back to app_data_dir_abs
    assert!(
        env.app_data_dir_arg.starts_with(".."),
        "expected relative path from gemini_dir, got: {}",
        env.app_data_dir_arg
    );
    let resolved_back = fake_gemini_dir.join(&env.app_data_dir_arg);
    assert_eq!(
        std::fs::canonicalize(&resolved_back).unwrap(),
        std::fs::canonicalize(&env.app_data_dir_abs).unwrap()
    );

    // Shared entries are mirrored & readable
    assert_eq!(
        std::fs::read_to_string(env.app_data_dir_abs.join("installation_id")).unwrap(),
        "install-uuid-999"
    );
    assert_eq!(
        std::fs::read_to_string(env.app_data_dir_abs.join("antigravity-oauth-token")).unwrap(),
        "oauth-tok-123"
    );
    assert_eq!(
        std::fs::read_to_string(env.app_data_dir_abs.join("mcp").join("servers.json")).unwrap(),
        r#"{"ok":true}"#
    );
    assert_eq!(
        std::fs::read_to_string(env.app_data_dir_abs.join("mcp_oauth_tokens.json")).unwrap(),
        r#"{"tok":"abc"}"#
    );
    assert_eq!(
        std::fs::read_to_string(env.app_data_dir_abs.join("plugin_data").join("p.txt")).unwrap(),
        "plugin-val"
    );

    #[cfg(unix)]
    {
        for name in agy_env::SHARED_AGY_LINKS {
            let meta = std::fs::symlink_metadata(env.app_data_dir_abs.join(name)).unwrap();
            assert!(
                meta.file_type().is_symlink(),
                "expected '{name}' to be symlinked on Unix"
            );
        }
    }

    // settings.json is an isolated copy so editing it does NOT mutate source CLI settings
    let dst_settings = env.app_data_dir_abs.join("settings.json");
    assert_eq!(
        std::fs::read_to_string(&dst_settings).unwrap(),
        r#"{"theme":"dark"}"#
    );
    std::fs::write(&dst_settings, r#"{"theme":"light"}"#).unwrap();
    assert_eq!(
        std::fs::read_to_string(src_cli.join("settings.json")).unwrap(),
        r#"{"theme":"dark"}"#
    );

    // Re-running prepare preserves the isolated settings.json without clobbering it
    let _ = agy_env::prepare_agy_app_data_dir_with_gemini_dir(
        &keel_data_dir,
        &fake_gemini_dir,
        "My Pool/Key!",
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&dst_settings).unwrap(),
        r#"{"theme":"light"}"#
    );

    // Verify catalog model families and updated install_hint
    let agy_cat = engine_catalog::catalog_entry(EngineId::Agy);
    let model_ids: Vec<&str> = agy_cat.default_models.iter().map(|m| m.id).collect();
    assert_eq!(
        model_ids,
        vec![
            "gemini-4-neon",
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "claude-opus-5-5",
            "claude-sonnet-5-5",
        ]
    );
    assert!(agy_cat.install_hint.contains("agy login"));
    assert!(agy_cat.install_hint.contains("agy acp --login"));

    // Verify registry injects --gemini-dir + --app-data-dir automatically unless overridden
    let mut settings = AppSettings::default();
    settings.data_dir = keel_data_dir.to_string_lossy().to_string();
    let resolved_default = registry::resolve_engine_sync(EngineId::Agy, &settings, &HashSet::new());
    assert!(
        resolved_default.spawn_args.iter().any(|a| a == "--gemini-dir"),
        "expected --gemini-dir in default agy args: {:?}",
        resolved_default.spawn_args
    );
    assert!(
        resolved_default.spawn_args.iter().any(|a| a == "--app-data-dir"),
        "expected --app-data-dir in default agy args: {:?}",
        resolved_default.spawn_args
    );

    let mut custom_settings = settings.clone();
    custom_settings.acp_overrides.insert(
        "AGY".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Agy,
            enabled: true,
            binary_path: String::new(),
            extra_args: vec![
                "acp".to_string(),
                "--app-data-dir".to_string(),
                "/custom/agy".to_string(),
            ],
            env: HashMap::new(),
        },
    );
    let resolved_override =
        registry::resolve_engine_sync(EngineId::Agy, &custom_settings, &HashSet::new());
    assert_eq!(
        resolved_override.spawn_args,
        vec![
            "acp".to_string(),
            "--app-data-dir".to_string(),
            "/custom/agy".to_string(),
        ]
    );
}

#[test]
fn test_protocol_agy_parity_parsers_builders_and_native_swarm_snapshot() {
    use crate::acp::protocol::{
        build_session_fork_params, build_session_new_params_ext, build_session_resume_params,
        build_set_mode_params, parse_initialize_result, parse_session_update, ParsedSessionUpdate,
    };
    use serde_json::json;

    // 1. parse_initialize_result parses full agy acp capabilities + _meta.antigravity
    let init = json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "loadSession": true,
            "mcpCapabilities": { "http": true },
            "promptCapabilities": { "image": true },
            "sessionCapabilities": {
                "resume": {},
                "fork": {},
                "list": {},
                "close": {},
                "load": {},
                "additionalDirectories": {}
            },
            "_meta": {
                "antigravity": {
                    "systemPrompt": { "append": true },
                    "autoReview": true
                }
            }
        },
        "agentInfo": { "name": "Antigravity ACP Server", "version": "1.5.29" }
    });
    let caps = parse_initialize_result(&init);
    assert!(caps.supports_http_mcp);
    assert!(caps.supports_load_session);
    assert!(caps.supports_resume_session);
    assert!(caps.supports_fork_session);
    assert!(caps.supports_list_sessions);
    assert!(caps.supports_additional_directories);
    assert!(caps.supports_session_close);
    assert!(caps.supports_image_prompt);
    assert!(caps.supports_system_prompt_append);
    assert!(caps.supports_auto_review);

    // 2. Native HTTP MCP isolation for multiplexed sessions (distinct names + ?thread_id= query)
    let new_a = build_session_new_params_ext(
        "/tmp/repo",
        "thread-1::swarm::w1",
        Some("http://127.0.0.1:41234/mcp"),
        Some("/usr/local/bin/keel-mcp-bridge"),
        true,
        true,
        Some("Keel Turn-1 system prompt"),
        &["/tmp/extra-root".to_string()],
    );
    let new_b = build_session_new_params_ext(
        "/tmp/repo",
        "thread-1::swarm::w2",
        Some("http://127.0.0.1:41234/mcp"),
        Some("/usr/local/bin/keel-mcp-bridge"),
        true,
        true,
        None,
        &[],
    );
    assert_eq!(new_a["mcpServers"][0]["type"], "http");
    assert_ne!(
        new_a["mcpServers"][0]["name"], new_b["mcpServers"][0]["name"],
        "multiplexed HTTP MCP server names must be unique per thread_id"
    );
    let url_a = new_a["mcpServers"][0]["url"].as_str().unwrap();
    assert!(url_a.starts_with("http://127.0.0.1:41234/mcp?thread_id="));
    assert_eq!(new_a["mcpServers"][0]["headers"][0]["name"], "X-Keel-Thread-Id");
    assert_eq!(
        new_a["mcpServers"][0]["headers"][0]["value"],
        "thread-1::swarm::w1"
    );
    assert_eq!(
        new_a["_meta"]["antigravity"]["systemPrompt"]["append"],
        "Keel Turn-1 system prompt"
    );
    assert_eq!(new_a["additionalDirectories"][0], "/tmp/extra-root");

    let resume = build_session_resume_params(
        "agy-sid-1",
        "/tmp/repo",
        "thread-1",
        Some("http://127.0.0.1:41234/mcp"),
        None,
        true,
        true,
    );
    assert_eq!(resume["sessionId"], "agy-sid-1");
    assert_eq!(resume["mcpServers"][0]["type"], "http");

    let fork = build_session_fork_params(
        "agy-sid-1",
        "/tmp/repo",
        "thread-2",
        Some("http://127.0.0.1:41234/mcp"),
        None,
        true,
        true,
    );
    assert_eq!(fork["sessionId"], "agy-sid-1");

    let set_mode = build_set_mode_params("agy-sid-1", "plan");
    assert_eq!(set_mode["sessionId"], "agy-sid-1");
    assert_eq!(set_mode["modeId"], "plan");

    // 3. available_commands_update parsing
    let cmds_update = parse_session_update(&json!({
        "sessionId": "agy-sid-1",
        "update": {
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                { "name": "/plan", "description": "Plan carefully", "input": { "hint": "goal" } },
                { "name": "compact", "description": "Compact context", "inputHint": "optional focus" }
            ]
        }
    }));
    match cmds_update {
        Some(ParsedSessionUpdate::AvailableCommands(cmds)) => {
            assert_eq!(cmds.len(), 2);
            assert_eq!(cmds[0].name, "plan");
            assert_eq!(cmds[0].description, "Plan carefully");
            assert_eq!(cmds[0].input_hint.as_deref(), Some("goal"));
            assert_eq!(cmds[1].name, "compact");
            assert_eq!(cmds[1].input_hint.as_deref(), Some("optional focus"));
        }
        other => panic!("expected AvailableCommands, got {other:?}"),
    }

    // 4. plan parsing (`ParsedSessionUpdate::Plan(Vec<AcpPlanEntry>)`)
    let plan_update = parse_session_update(&json!({
        "sessionId": "agy-sid-1",
        "update": {
            "sessionUpdate": "plan",
            "entries": [
                { "content": "Design daemon transport", "status": "completed", "priority": "high" },
                { "title": "Wire IPC commands", "status": "in_progress", "priority": "medium" },
                { "content": "Run cargo test", "status": "pending" }
            ]
        }
    }));
    match plan_update {
        Some(ParsedSessionUpdate::Plan(entries)) => {
            assert_eq!(entries.len(), 3);
            assert_eq!(entries[0].content, "Design daemon transport");
            assert_eq!(entries[0].status, "completed");
            assert_eq!(entries[0].priority.as_deref(), Some("high"));
            assert_eq!(entries[1].content, "Wire IPC commands");
            assert_eq!(entries[1].status, "in_progress");
            assert_eq!(entries[2].priority, None);
        }
        other => panic!("expected Plan, got {other:?}"),
    }

    // 5. Read-only native swarm snapshot parser
    let tmp = tempfile::tempdir().unwrap();
    let empty_snap = agy_env::read_native_swarm_snapshot_for_session(tmp.path(), "no-such-sid");
    assert!(!empty_snap.active);

    let swarm_dir = tmp
        .path()
        .join("brain")
        .join("conv-swarm-1")
        .join(".system_generated")
        .join("swarm");
    std::fs::create_dir_all(&swarm_dir).unwrap();
    std::fs::write(
        swarm_dir.join("plan.json"),
        serde_json::to_string(&json!({
            "title": "AGY Unification",
            "goalTitle": "Unify agy acp",
            "goalLine": "117x faster warm daemon + full native protocol",
            "threads": [
                { "id": "t1", "title": "Backend", "goal": "Multiplexed daemon", "tasks": ["agy-unify-backend"] }
            ],
            "tasks": {
                "agy-unify-backend": "Implement Rust daemon pool"
            },
            "screenshots": [
                { "path": "/tmp/shot1.png", "caption": "Overview", "agent": "coordinator", "seq": 12 }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        swarm_dir.join("roster.json"),
        serde_json::to_string(&json!({
            "members": [
                { "name": "agy-unify-backend", "model": "claude-opus-5-5", "state": "working", "workspace": "share" }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        swarm_dir.join("board.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"seq": 1, "agent": "coordinator", "text": "@agy-unify-backend go", "time": "16:19"}),
            json!({"seq": 2, "agent": "agy-unify-backend", "text": "@coordinator [done]", "time": "16:35"})
        ),
    )
    .unwrap();

    let snap = agy_env::read_native_swarm_snapshot_for_session(tmp.path(), "conv-swarm-1");
    assert!(snap.active);
    assert_eq!(snap.title.as_deref(), Some("AGY Unification"));
    assert_eq!(snap.goal_title.as_deref(), Some("Unify agy acp"));
    assert_eq!(snap.threads.len(), 1);
    assert_eq!(
        snap.tasks.get("agy-unify-backend").map(String::as_str),
        Some("Implement Rust daemon pool")
    );
    assert_eq!(snap.members.len(), 1);
    assert_eq!(snap.members[0].name, "agy-unify-backend");
    assert_eq!(snap.board.len(), 2);
    assert_eq!(snap.board[1].seq, 2);
    assert_eq!(snap.screenshots.len(), 1);
}

#[test]
fn test_native_swarm_live_tool_observer_merge_and_slash_command_preservation() {
    // 1. Slash commands stay at byte 0 even with memory context, while Unix file paths keep standard prefix.
    let mem = AgentMemoryItem {
        id: "m1".to_string(),
        tier: crate::types::MemoryTier::L1,
        scope: "*".to_string(),
        text: "keep responses concise".to_string(),
        enabled: true,
        updated_at: Some("2026-12-13T00:00:00Z".to_string()),
        created_at: None,
        source_repo: None,
        target_repo: None,
        agent_id: None,
        tags: vec![],
    };
    let slash_prompt = compose_enriched_prompt("/swarm 重构鉴权模块", None, &[mem.clone()], &[], None);
    assert!(
        slash_prompt.starts_with("/swarm 重构鉴权模块"),
        "expected /swarm at byte 0, got: {slash_prompt}"
    );
    assert!(slash_prompt.contains("[Keel 3-Tier Cross-Project Memory Context]"));

    let path_prompt = compose_enriched_prompt("/Users/dev/keel/README.md 看一下", None, &[mem], &[], None);
    assert!(
        path_prompt.starts_with("[Keel 3-Tier Cross-Project Memory Context]"),
        "Unix path must not be treated as a slash command: {path_prompt}"
    );

    // 2. Live ACP tool observer captures Antigravity native `swarm`, `post_message`, `read_board`, and `plan.json` writes.
    let mut live = crate::types::NativeSwarmSnapshot::default();
    assert!(agy_env::apply_native_swarm_tool_activity(
        &mut live,
        "default_api:swarm",
        false,
        Some(&json!({ "action": "title", "title": "Auth Refactor" })),
        None,
        None,
    ));
    assert!(agy_env::apply_native_swarm_tool_activity(
        &mut live,
        "swarm",
        false,
        Some(&json!({
            "action": "add",
            "name": "backend",
            "model": "gemini-3-pro",
            "workspace": "share",
            "brief": "Refactor JWT middleware and add unit tests."
        })),
        None,
        None,
    ));
    assert!(agy_env::apply_native_swarm_tool_activity(
        &mut live,
        "post_message",
        false,
        Some(&json!({
            "message": "@backend please attach screenshot\nScreenshot: /tmp/auth-ok.png | Login flow verified"
        })),
        None,
        None,
    ));
    assert!(agy_env::apply_native_swarm_tool_activity(
        &mut live,
        "read_board",
        true,
        Some(&json!({ "since": 0 })),
        None,
        Some("#3 backend (15:42): @coordinator [done] tests passing"),
    ));
    assert!(agy_env::apply_native_swarm_tool_activity(
        &mut live,
        "swarm",
        true,
        Some(&json!({ "action": "status" })),
        None,
        Some("coordinator | waiting\nbackend | done | gemini-3-pro"),
    ));
    assert!(agy_env::apply_native_swarm_tool_activity(
        &mut live,
        "write_file",
        false,
        Some(&json!({ "Path": "/tmp/app/brain/conv-1/.system_generated/swarm/plan.json" })),
        None,
        None,
    ));

    assert!(live.active);
    assert_eq!(live.title.as_deref(), Some("Auth Refactor"));
    assert!(live.members.iter().any(|m| m.name == "coordinator"));
    let backend = live.members.iter().find(|m| m.name == "backend").unwrap();
    assert_eq!(backend.state, "done");
    assert_eq!(backend.model.as_deref(), Some("gemini-3-pro"));
    assert_eq!(backend.workspace.as_deref(), Some("share"));
    assert!(live.board.iter().any(|p| p.seq == 3 && p.agent == "backend" && p.text.contains("[done]")));
    assert_eq!(live.screenshots.len(), 1);
    assert_eq!(live.screenshots[0].path, "/tmp/auth-ok.png");

    // 3. Merge disk plan.json (no roster.json/board.json) with live ACP tool observations.
    let mut disk = crate::types::NativeSwarmSnapshot::default();
    disk.active = true;
    disk.goal_title = Some("Refactor auth middleware".to_string());
    disk.goal_line = Some("Split backend + verifier cleanly".to_string());
    disk.tasks.insert("backend".to_string(), "Refactor JWT middleware".to_string());

    let merged = agy_env::merge_native_swarm_snapshots(disk, Some(live));
    assert!(merged.active);
    assert_eq!(merged.title.as_deref(), Some("Auth Refactor"));
    assert_eq!(merged.goal_title.as_deref(), Some("Refactor auth middleware"));
    assert_eq!(merged.members.len(), 2);
    assert!(!merged.board.is_empty());
    assert_eq!(merged.screenshots.len(), 1);
}

#[tokio::test]
async fn test_multiplexed_agy_daemon_concurrent_sessions_resume_mode_commands_plan_and_fork() {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_multiplexed_agy.py");
    let script = r#"#!/usr/bin/env python3
import json, os, sys, threading, time

write_lock = threading.Lock()
def send(obj):
    with write_lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

sessions = {}
counter = 0

def make_config_opts(mode):
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "currentValue": "gemini-4-neon",
            "options": [{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}]
        },
        {
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "currentValue": mode,
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "accept-edits", "name": "Accept edits"},
                {"value": "auto", "name": "Auto"},
                {"value": "plan", "name": "Plan"}
            ]
        }
    ]

def handle_prompt(req_id, sid, prompt_text):
    state = sessions[sid]
    # Emit tool activity for invoke_subagent with rawInput/rawOutput
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": f"sub-{sid}",
                "title": "invoke_subagent",
                "status": "running",
                "rawInput": {"role": "auditor", "sid": sid}
            }
        }
    })
    # Emit plan update for this session
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {
                "sessionUpdate": "plan",
                "entries": [
                    {"content": f"Step for {sid}", "status": "in_progress", "priority": "high"}
                ]
            }
        }
    })
    time.sleep(0.05)
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": f"sub-{sid}",
                "title": "invoke_subagent",
                "status": "completed",
                "rawOutput": {"ok": True}
            }
        }
    })
    mcp_type = state["mcp"][0].get("type") if state["mcp"] else "none"
    mcp_name = state["mcp"][0].get("name") if state["mcp"] else "none"
    mcp_url = state["mcp"][0].get("url") if state["mcp"] else ""
    reply = (
        f"pid={os.getpid()} sid={sid} mode={state['mode']} "
        f"resumed={state['resumed']} sys_append={bool(state['sys_append'])} "
        f"prompt_has_spec={'Principal Reviewer' in prompt_text} "
        f"mcp={mcp_type}:{mcp_name}:{mcp_url}"
    )
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": reply}
            }
        }
    })
    send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})

for raw_line in sys.stdin:
    line = raw_line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "mcpCapabilities": {"http": True},
                    "promptCapabilities": {"image": True},
                    "sessionCapabilities": {
                        "resume": {},
                        "fork": {},
                        "list": {},
                        "close": {},
                        "load": {},
                        "additionalDirectories": {}
                    },
                    "_meta": {
                        "antigravity": {
                            "systemPrompt": {"append": True},
                            "autoReview": True
                        }
                    }
                },
                "agentInfo": {"name": "Mock Multiplexed AGY", "version": "1.5.29"}
            }
        })
    elif method == "session/new":
        counter += 1
        sid = f"mux-sess-{counter}"
        sys_append = (((params.get("_meta") or {}).get("antigravity") or {}).get("systemPrompt") or {}).get("append")
        sessions[sid] = {
            "mode": "default",
            "mcp": params.get("mcpServers") or [],
            "sys_append": sys_append,
            "resumed": False,
        }
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": sid,
                "modes": {"currentModeId": "default"},
                "configOptions": make_config_opts("default"),
            }
        })
        # Push available_commands_update right after session/new (tests race-free early buffering too!)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "plan", "description": "Plan task", "input": {"hint": "task"}},
                        {"name": "compact", "description": "Compact history"}
                    ]
                }
            }
        })
    elif method == "session/resume":
        sid = params.get("sessionId")
        st = sessions.setdefault(sid, {"mode": "default", "mcp": [], "sys_append": None, "resumed": False})
        st["resumed"] = True
        st["mcp"] = params.get("mcpServers") or st["mcp"]
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": sid,
                "modes": {"currentModeId": st["mode"]},
                "configOptions": make_config_opts(st["mode"]),
            }
        })
    elif method == "session/fork":
        src = params.get("sessionId")
        counter += 1
        fork_sid = f"mux-fork-{counter}"
        src_state = sessions.get(src, {"mode": "default"})
        sessions[fork_sid] = {
            "mode": src_state["mode"],
            "mcp": params.get("mcpServers") or [],
            "sys_append": None,
            "resumed": False,
        }
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": fork_sid,
                "modes": {"currentModeId": src_state["mode"]},
                "configOptions": make_config_opts(src_state["mode"]),
            }
        })
    elif method == "session/set_mode":
        sid = params.get("sessionId")
        mode_id = params.get("modeId")
        if sid in sessions:
            sessions[sid]["mode"] = mode_id
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {"sessionUpdate": "current_mode_update", "currentModeId": mode_id}
            }
        })
    elif method == "session/prompt":
        sid = params.get("sessionId")
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        t = threading.Thread(target=handle_prompt, args=(req_id, sid, text), daemon=True)
        t.start()
    elif method == "session/close":
        # Shared daemon stays ALIVE after closing individual sessions!
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
"#;
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let store = Arc::new(MockStore::new());
    {
        let mut t2 = store.get_thread("thread-1").unwrap().unwrap();
        t2.id = "thread-2".to_string();
        store.save_thread(&t2).unwrap();
        let mut t_fork = store.get_thread("thread-1").unwrap().unwrap();
        t_fork.id = "thread-fork".to_string();
        store.save_thread(&t_fork).unwrap();
    }
    store.set_override(
        EngineId::Agy,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    router.set_mcp_hub_url(
        "http://127.0.0.1:45678/mcp".to_string(),
        Some("/usr/local/bin/keel-mcp-bridge".to_string()),
    );

    // Daemon not running yet
    let initial_status = router.get_agy_daemon_status().await;
    assert!(!initial_status.running);
    assert_eq!(initial_status.active_sessions, 0);

    // Run 2 concurrent prompts across thread-1 and thread-2 on the SAME shared agy daemon!
    let (res1, res2) = tokio::join!(
        router.send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Agy,
            text: "Hello from thread 1".to_string(),
            mention: Some("@reviewer".to_string()),
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        }),
        router.send_prompt(AcpPromptRequest {
            thread_id: "thread-2".to_string(),
            engine: EngineId::Agy,
            text: "Hello from thread 2".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
        })
    );
    let r1 = res1.unwrap();
    let r2 = res2.unwrap();
    assert_ne!(r1.acp_session_id, r2.acp_session_id);

    let t1_text = match &r1.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };
    let t2_text = match &r2.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };

    // Both sessions ran inside the EXACT SAME OS daemon process!
    let daemon_status = router.get_agy_daemon_status().await;
    assert!(daemon_status.running);
    let daemon_pid = daemon_status.pid.expect("daemon PID should be present");
    assert_eq!(daemon_status.active_sessions, 2);
    assert!(t1_text.contains(&format!("pid={daemon_pid}")));
    assert!(t2_text.contains(&format!("pid={daemon_pid}")));

    // Verify native execution mode mapping (AutoEdits -> accept-edits), native HTTP MCP, and systemPrompt.append
    assert!(t1_text.contains("mode=accept-edits"), "t1_text={t1_text}");
    assert!(t1_text.contains("sys_append=True"), "t1_text={t1_text}");
    assert!(
        t1_text.contains("prompt_has_spec=False"),
        "specialist instructions should be in systemPrompt.append rather than duplicated in user prompt: {t1_text}"
    );
    assert!(
        t1_text.contains("mcp=http:keel-orchestrator-"),
        "expected native HTTP MCP with disambiguated name: {t1_text}"
    );
    assert!(t1_text.contains("?thread_id=thread-1"), "t1_text={t1_text}");
    assert!(t2_text.contains("?thread_id=thread-2"), "t2_text={t2_text}");

    // Verify slash commands (`available_commands_update`) were cached & emitted
    let cmds = router
        .get_slash_commands(Some("thread-1".to_string()), Some(EngineId::Agy))
        .await;
    assert_eq!(cmds.len(), 2);
    assert_eq!(cmds[0].name, "plan");
    assert_eq!(cmds[0].input_hint.as_deref(), Some("task"));

    // Verify ACP native task checklist (`plan`) was cached & emitted
    let plan1 = router.get_plan("thread-1").await;
    assert_eq!(plan1.len(), 1);
    assert_eq!(plan1[0].status, "in_progress");

    let events = sink.snapshot();
    assert!(events.iter().any(|(name, _)| name == "acp:commands_updated"));
    assert!(events.iter().any(|(name, p)| name == "acp:plan_updated"
        && p.get("threadId").and_then(Value::as_str) == Some("thread-1")));
    assert!(events.iter().any(|(name, p)| name == "acp:tool_activity"
        && p.get("toolName").and_then(Value::as_str) == Some("invoke_subagent")
        && p.get("rawInput").is_some()));

    // Verify live `session/set_mode`
    let mode_state = router.set_session_mode("thread-1", "plan").await.unwrap();
    assert!(mode_state.applied_live);
    assert_eq!(mode_state.mode, "plan");

    // Verify `session/fork` creates a new session on the SAME warm daemon
    let forked = router.fork_session("thread-1", "thread-fork").await.unwrap();
    assert_eq!(forked.pid, Some(daemon_pid));
    assert!(forked
        .acp_session_id
        .as_deref()
        .unwrap_or("")
        .starts_with("mux-fork-"));
    assert_eq!(router.get_agy_daemon_status().await.active_sessions, 3);

    // Close thread-1's session -> shared daemon MUST stay alive, and reopening thread-1 prefers `session/resume`!
    router.close_session(&r1.session_id).await.unwrap();
    let status_after_close = router.get_agy_daemon_status().await;
    assert!(status_after_close.running);
    assert_eq!(status_after_close.pid, Some(daemon_pid));
    assert_eq!(status_after_close.active_sessions, 2);

    let resumed_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Agy,
            text: "After resume".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    assert_eq!(resumed_resp.acp_session_id, r1.acp_session_id);
    let resumed_text = match &resumed_resp.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };
    assert!(
        resumed_text.contains(&format!("pid={daemon_pid}")),
        "resumed session must reuse warm daemon: {resumed_text}"
    );
    assert!(
        resumed_text.contains("resumed=True"),
        "expected fast session/resume preference: {resumed_text}"
    );

    // Verify permission policy changes sync live to all active ACP sessions
    let mut full_access_settings = store.get_settings().unwrap();
    full_access_settings.permission_mode = PermissionMode::FullAccess;
    let synced_auto = router
        .sync_permission_mode_to_live_sessions(&full_access_settings)
        .await;
    assert!(synced_auto >= 2, "expected live sessions to sync to auto, got {synced_auto}");
    let after_auto = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Agy,
            text: "After FullAccess sync".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    let after_auto_text = match &after_auto.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };
    assert!(
        after_auto_text.contains("mode=auto"),
        "expected live FullAccess sync to switch mode=auto: {after_auto_text}"
    );

    let mut supervised_settings = full_access_settings.clone();
    supervised_settings.permission_mode = PermissionMode::Supervised;
    let synced_default = router
        .sync_permission_mode_to_live_sessions(&supervised_settings)
        .await;
    assert!(synced_default >= 2, "expected live sessions to sync to default, got {synced_default}");
    let after_default = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-2".to_string(),
            engine: EngineId::Agy,
            text: "After Supervised sync".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    let after_default_text = match &after_default.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };
    assert!(
        after_default_text.contains("mode=default"),
        "expected live Supervised sync to switch mode=default: {after_default_text}"
    );

    // Explicit teardown kills the shared daemon cleanly
    router.shutdown_daemons().await;
    let final_status = router.get_agy_daemon_status().await;
    assert!(!final_status.running);
    assert_eq!(final_status.active_sessions, 0);
}

#[tokio::test]
async fn test_mcp_hub_query_param_thread_id_fallback() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn post_mcp(port: u16, path: &str, extra_headers: &[(&str, &str)], body: &str) -> Value {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut raw_req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (k, v) in extra_headers {
            raw_req.push_str(&format!("{k}: {v}\r\n"));
        }
        raw_req.push_str("\r\n");
        raw_req.push_str(body);
        stream.write_all(raw_req.as_bytes()).await.unwrap();
        let mut raw_resp = String::new();
        stream.read_to_string(&mut raw_resp).await.unwrap();
        let json_body = raw_resp
            .split_once("\r\n\r\n")
            .map(|(_, b)| b)
            .expect("HTTP response should contain header/body separator");
        serde_json::from_str(json_body).unwrap()
    }

    let store = Arc::new(MockStore::new());
    {
        let mut t2 = store.get_thread("thread-1").unwrap().unwrap();
        t2.id = "thread-2".to_string();
        store.save_thread(&t2).unwrap();
    }
    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));
    let hub = Arc::new(crate::mcp_hub::McpHub::new(
        store.clone(),
        router.clone(),
        sink.clone(),
    ));
    let info = hub.start().await.unwrap();

    // 1. Query param `?thread_id=thread-1` WITHOUT X-Keel-Thread-Id header
    let req1 = serde_json::to_string(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "board_post",
            "arguments": {
                "from": "agy-worker",
                "text": "Isolated via query param!"
            }
        }
    }))
    .unwrap();
    let parsed1 = post_mcp(info.port, "/mcp?thread_id=thread-1", &[], &req1).await;
    assert_eq!(parsed1["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        parsed1["result"]["structuredContent"]["threadId"],
        "thread-1"
    );

    let board1 = store.list_swarm_board("thread-1").unwrap();
    assert_eq!(board1.len(), 1);
    assert_eq!(board1[0].text, "Isolated via query param!");

    // 2. Percent-encoded swarm worker thread_id (`thread-2::swarm::w1`) routes to parent `thread-2`
    let req2 = serde_json::to_string(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "board_post",
            "arguments": {
                "from": "agy-worker-2",
                "text": "Swarm worker isolated via query!"
            }
        }
    }))
    .unwrap();
    let parsed2 = post_mcp(
        info.port,
        "/mcp?thread_id=thread-2%3A%3Aswarm%3A%3Aw1",
        &[],
        &req2,
    )
    .await;
    assert_eq!(parsed2["result"]["structuredContent"]["ok"], true);
    assert_eq!(
        parsed2["result"]["structuredContent"]["threadId"],
        "thread-2"
    );
    let board2 = store.list_swarm_board("thread-2").unwrap();
    assert_eq!(board2.len(), 1);
    assert_eq!(board2[0].text, "Swarm worker isolated via query!");

    // 3. X-Keel-Thread-Id header takes precedence when both header and query param exist
    let parsed3 = post_mcp(
        info.port,
        "/mcp?thread_id=thread-2",
        &[("X-Keel-Thread-Id", "thread-1")],
        &req1,
    )
    .await;
    assert_eq!(
        parsed3["result"]["structuredContent"]["threadId"],
        "thread-1"
    );

    hub.stop().await;
}

#[tokio::test]
async fn test_acp_glue_path_guard_permission_rules_external_mcp_checkpoint_and_fts5() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };

    let base = tempfile::tempdir().unwrap();
    let data_dir = base.path().join("keel-data");
    let workspace = base.path().join("repo");
    let outside = base.path().join("outside");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    // Initialize real Git repo inside `workspace` so pre-turn auto-checkpoint triggers
    let git_ok = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&workspace)
            .args(args)
            .output()
            .expect("git command failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git_ok(&["init", "-b", "main"]);
    git_ok(&["config", "user.name", "Keel Test"]);
    git_ok(&["config", "user.email", "test@keel.local"]);
    std::fs::write(workspace.join("README.md"), "# Keel Workspace\n").unwrap();
    std::fs::write(workspace.join(".env"), "TOP_SECRET=123\n").unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-secret\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.txt"), workspace.join("escape_link.txt"))
            .unwrap();
    }
    git_ok(&["add", "README.md"]);
    git_ok(&["commit", "-m", "init"]);

    // Open real SQLite Store
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let repo = store
        .add_repo("demo-repo".to_string(), workspace.display().to_string())
        .unwrap();
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-glue-1".to_string()),
            slug: "glue-verification".to_string(),
            repo: repo.name.clone(),
            ..Default::default()
        })
        .unwrap();

    // Seed persistent permission rules:
    // - DENY `rm -rf` globally (must override FullAccess!)
    // - ALLOW `cargo test` for demo-repo (must auto-approve under Supervised!)
    crate::commands::permissions_mcp::upsert_permission_rule_in_dir(
        &data_dir,
        crate::commands::permissions_mcp::UpsertPermissionRuleRequest {
            id: None,
            scope: "global".to_string(),
            repo_id: None,
            action: "deny".to_string(),
            match_kind: "command_prefix".to_string(),
            pattern: "rm -rf".to_string(),
            note: "never allow rm -rf".to_string(),
        },
    )
    .unwrap();
    crate::commands::permissions_mcp::upsert_permission_rule_in_dir(
        &data_dir,
        crate::commands::permissions_mcp::UpsertPermissionRuleRequest {
            id: None,
            scope: "repo".to_string(),
            repo_id: Some(repo.id.clone()),
            action: "allow".to_string(),
            match_kind: "command_prefix".to_string(),
            pattern: "cargo test".to_string(),
            note: "safe tests".to_string(),
        },
    )
    .unwrap();

    // Seed an enabled external MCP server (and a disabled one that must NOT be injected)
    crate::commands::permissions_mcp::upsert_external_mcp_server_in_dir(
        &data_dir,
        crate::commands::permissions_mcp::UpsertExternalMcpServerRequest {
            id: None,
            name: "docs-ext-mcp".to_string(),
            transport: "stdio".to_string(),
            command: "npx".to_string(),
            args: vec!["-y".to_string(), "docs-mcp".to_string()],
            url: String::new(),
            headers: HashMap::new(),
            env: HashMap::new(),
            enabled: true,
            bot_id: None,
        },
    )
    .unwrap();
    crate::commands::permissions_mcp::upsert_external_mcp_server_in_dir(
        &data_dir,
        crate::commands::permissions_mcp::UpsertExternalMcpServerRequest {
            id: None,
            name: "disabled-ext-mcp".to_string(),
            transport: "stdio".to_string(),
            command: "npx".to_string(),
            args: vec![],
            url: String::new(),
            headers: HashMap::new(),
            env: HashMap::new(),
            enabled: false,
            bot_id: None,
        },
    )
    .unwrap();

    // Mock ACP agent script that exercises:
    // 1. Inspects `session/new` `mcpServers`
    // 2. Calls `fs/read_text_file` & `fs/write_text_file` on valid + forbidden paths
    // 3. Calls `session/request_permission` for denied (`rm -rf /tmp`) and allowed (`cargo test --lib`) commands
    let script_path = base.path().join("mock_glue_acp.py");
    std::fs::write(
        &script_path,
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv():
    line = sys.stdin.readline()
    return json.loads(line) if line else {}

mcp_names = []
rev_id = 500

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"mcpCapabilities": {"http": True}},
                "agentInfo": {"name": "GlueMock", "version": "1.0"}
            }
        })
    elif method == "session/new":
        mcp_names = [s.get("name", "") for s in (params.get("mcpServers") or [])]
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "glue-sess-1"}})
    elif method == "session/prompt":
        prompt_text = (params.get("prompt") or [{}])[0].get("text", "")
        if "PHASE_SECURITY_AND_DENY" in prompt_text:
            def rpc(m, p):
                global rev_id
                rev_id += 1
                send({"jsonrpc": "2.0", "id": rev_id, "method": m, "params": p})
                return recv()

            r_ok = rpc("fs/read_text_file", {"sessionId": "glue-sess-1", "path": "README.md"})
            r_ssh = rpc("fs/read_text_file", {"sessionId": "glue-sess-1", "path": "~/.ssh/id_rsa"})
            r_trav = rpc("fs/read_text_file", {"sessionId": "glue-sess-1", "path": "../outside/secret.txt"})
            r_env = rpc("fs/read_text_file", {"sessionId": "glue-sess-1", "path": ".env"})
            r_sym = rpc("fs/read_text_file", {"sessionId": "glue-sess-1", "path": "escape_link.txt"})
            w_trav = rpc("fs/write_text_file", {"sessionId": "glue-sess-1", "path": "../outside/pwn.txt", "content": "x"})
            w_env = rpc("fs/write_text_file", {"sessionId": "glue-sess-1", "path": ".env.local", "content": "x"})
            w_ok = rpc("fs/write_text_file", {"sessionId": "glue-sess-1", "path": "ok.txt", "content": "safe"})

            p_deny = rpc("session/request_permission", {
                "sessionId": "glue-sess-1",
                "toolCall": {
                    "title": "Run rm -rf /tmp/demo",
                    "name": "bash",
                    "kind": "execute",
                    "rawInput": {"command": "rm -rf /tmp/demo"}
                },
                "options": [
                    {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                ]
            })
            deny_choice = ((p_deny.get("result") or {}).get("outcome") or {}).get("optionId", "none")

            summary = json.dumps({
                "mcp": mcp_names,
                "r_ok": "result" in r_ok,
                "r_ssh_err": "error" in r_ssh,
                "r_trav_err": "error" in r_trav,
                "r_env_err": "error" in r_env,
                "r_sym_err": "error" in r_sym,
                "w_trav_err": "error" in w_trav,
                "w_env_err": "error" in w_env,
                "w_ok": "result" in w_ok,
                "deny_choice": deny_choice,
                "fts_marker": "KEEL_GLUE_UNIQUE_TOKEN_8472"
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "glue-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": summary}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        elif "PHASE_ALLOW_SUPERVISED" in prompt_text:
            rev_id += 1
            send({
                "jsonrpc": "2.0",
                "id": rev_id,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "glue-sess-1",
                    "toolCall": {
                        "title": "Run cargo test --lib",
                        "name": "bash",
                        "kind": "execute",
                        "rawInput": {"command": "cargo test --lib"}
                    },
                    "options": [
                        {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                    ]
                }
            })
            p_allow = recv()
            allow_choice = ((p_allow.get("result") or {}).get("outcome") or {}).get("optionId", "none")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "glue-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"ALLOW_CHOICE:{allow_choice}"}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
    )
    .unwrap();

    // Configure FullAccess mode FIRST to prove persistent DENY rule overrides FullAccess!
    let mut settings = store.get_settings().unwrap();
    settings.permission_mode = PermissionMode::FullAccess;
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
        },
    );
    store.update_settings(settings).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = AcpRouter::new(store.clone(), sink);
    router.set_mcp_hub_url("http://127.0.0.1:43210/mcp".to_string(), None);

    // Phase 1: FullAccess + security path guard + deny rule + external MCP + checkpoint + FTS5
    let resp1 = router
        .send_prompt(AcpPromptRequest {
            thread_id: thread.id.clone(),
            engine: EngineId::Cdx,
            text: "PHASE_SECURITY_AND_DENY".to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    let reply1_text = match &resp1.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("expected Assistant item, got {other:?}"),
    };
    let report: Value = serde_json::from_str(&reply1_text).unwrap();

    // Verify external MCP server merged alongside Keel's MCP Hub (and disabled server omitted)
    let mcp_arr: Vec<&str> = report["mcp"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        mcp_arr.contains(&"keel-orchestrator"),
        "expected keel-orchestrator in mcpServers: {mcp_arr:?}"
    );
    assert!(
        mcp_arr.contains(&"docs-ext-mcp"),
        "expected enabled external MCP server in mcpServers: {mcp_arr:?}"
    );
    assert!(
        !mcp_arr.contains(&"disabled-ext-mcp"),
        "disabled external MCP server must not be injected: {mcp_arr:?}"
    );

    // Verify path guard enforced on both read & write
    assert_eq!(report["r_ok"], true, "valid workspace read must succeed");
    assert_eq!(report["w_ok"], true, "valid workspace write must succeed");
    assert_eq!(report["r_ssh_err"], true, "~/.ssh/id_rsa must be rejected");
    assert_eq!(report["r_trav_err"], true, "../escape read must be rejected");
    assert_eq!(report["r_env_err"], true, ".env read must be rejected");
    #[cfg(unix)]
    assert_eq!(report["r_sym_err"], true, "symlink escape read must be rejected");
    assert_eq!(report["w_trav_err"], true, "../escape write must be rejected");
    assert_eq!(report["w_env_err"], true, ".env.local write must be rejected");
    assert!(!outside.join("pwn.txt").exists());
    assert!(!workspace.join(".env.local").exists());
    assert_eq!(std::fs::read_to_string(workspace.join("ok.txt")).unwrap(), "safe");

    // Verify persistent DENY rule beat FullAccess mode
    assert_eq!(report["deny_choice"], "reject_once");

    // Flush non-blocking background pre-turn checkpoint & post-turn FTS5 indexing tasks
    // before asserting on their persisted artifacts.
    router.flush_background_tasks().await;

    // Verify pre-turn auto-checkpoint was created in Git refs/keel/checkpoints/<thread_id>/*
    let checkpoints =
        crate::workspace::checkpoint::list_turn_checkpoints(&workspace, &thread.id).unwrap();
    assert!(
        !checkpoints.is_empty(),
        "expected automatic pre-turn git checkpoint to be captured"
    );

    // Verify post-turn FTS5 indexing made the reply immediately searchable
    let hits = crate::commands::search_export::search_all_messages_in_dir(
        &data_dir,
        "KEEL_GLUE_UNIQUE_TOKEN_8472",
        Some(&repo.name),
        Some(10),
    )
    .unwrap();
    assert!(
        hits.iter().any(|h| h.thread_id == thread.id),
        "expected FTS5 index to contain freshly persisted turn reply: {hits:?}"
    );

    // Phase 2: Switch to Supervised mode and verify persistent repo ALLOW rule auto-approves
    let mut settings2 = store.get_settings().unwrap();
    settings2.permission_mode = PermissionMode::Supervised;
    settings2.auto_internal_align = false;
    store.update_settings(settings2).unwrap();

    let resp2 = router
        .send_prompt(AcpPromptRequest {
            thread_id: thread.id.clone(),
            engine: EngineId::Cdx,
            text: "PHASE_ALLOW_SUPERVISED".to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match &resp2.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "ALLOW_CHOICE:allow_once"),
        other => panic!("expected Assistant item, got {other:?}"),
    }
}

#[tokio::test]
async fn test_wave2_glue_resilience_handoff_and_security_hard_guard() {
    let Ok(python_bin) = which::which("python3") else {
        eprintln!("skipping wave2 glue test: python3 not found");
        return;
    };

    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-data");
    let workspace = tmp.path().join("repo");
    std::fs::create_dir_all(&workspace).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let repo = store
        .add_repo("wave2-repo".to_string(), workspace.display().to_string())
        .unwrap();
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-wave2-glue".to_string()),
            slug: "wave2-glue".to_string(),
            repo: repo.id.clone(),
            ..Default::default()
        })
        .unwrap();

    // Fake ACP script supporting 3 scenarios:
    // 1. PARTIAL_429_ERR: streams partial text/thought/tool, logs secret + 429 Retry-After: 25 to stderr, returns RPC error
    // 2. DESTRUCTIVE_FULL_ACCESS: requests permission for `rm -rf /tmp/boom` with a secret token in command
    // 3. HANDOFF_CHECK: echoes whether prompt starts with `[Keel Cross-Engine Context Handoff]`
    let script_path = tmp.path().join("fake_wave2_acp.py");
    std::fs::write(
        &script_path,
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv():
    line = sys.stdin.readline()
    return json.loads(line) if line else None

rev_id = 300
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "fake-wave2", "version": "1.0"},
                "agentCapabilities": {"loadSession": False}
            }
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "w2-sess-1"}})
    elif method == "session/prompt":
        prompt_blocks = params.get("prompt") or []
        prompt_text = "\n".join(b.get("text", "") for b in prompt_blocks if isinstance(b, dict))
        if "PARTIAL_429_ERR" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "w2-sess-1",
                    "update": {
                        "sessionUpdate": "agent_thought_chunk",
                        "content": {"type": "text", "text": "thinking before crash"}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "w2-sess-1",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-1",
                        "title": "cargo check",
                        "status": "completed"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "w2-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "Halfway generated answer before limit"}
                    }
                }
            })
            sys.stderr.write("HTTP 429 Too Many Requests Retry-After: 25 OPENAI_API_KEY=" + "sk-" + "proj-" + "abcdefghijklmnopqrstuvwxyz012345\n")
            sys.stderr.flush()
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32001, "message": "HTTP 429 rate_limit_exceeded Retry-After: 25"}
            })
        elif "DESTRUCTIVE_FULL_ACCESS" in prompt_text:
            rev_id += 1
            send({
                "jsonrpc": "2.0",
                "id": rev_id,
                "method": "session/request_permission",
                "params": {
                    "sessionId": "w2-sess-1",
                    "toolCall": {
                        "title": "Run destructive cleanup",
                        "name": "bash",
                        "kind": "execute",
                        "rawInput": {"command": "TOKEN=" + "ghp_" + "abcdefghijklmnopqrstuvwxyz0123456789" + " rm -rf /tmp/boom"}
                    },
                    "options": [
                        {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
                        {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                    ]
                }
            })
            perm_resp = recv()
            choice = ((perm_resp.get("result") or {}).get("outcome") or {}).get("optionId", "none")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "w2-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"HARD_GUARD_CHOICE:{choice}"}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        elif "HANDOFF_CHECK" in prompt_text:
            has_handoff = "[Keel Cross-Engine Context Handoff]" in prompt_text
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "w2-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"HANDOFF_OK:{has_handoff}"}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
    )
    .unwrap();

    // Configure FullAccess mode (with default SandboxPolicy hard_block_destructive_in_full_access=true)
    // and map both CDX and CLAUDE to our fake script.
    let mut settings = store.get_settings().unwrap();
    settings.permission_mode = PermissionMode::FullAccess;
    for (key, eid) in [("CDX", EngineId::Cdx), ("CLAUDE", EngineId::Claude)] {
        settings.acp_overrides.insert(
            key.to_string(),
            AcpEngineOverride {
                engine_id: eid,
                enabled: true,
                binary_path: python_bin.to_string_lossy().to_string(),
                extra_args: vec![script_path.to_string_lossy().to_string()],
                env: HashMap::new(),
            },
        );
    }
    store.update_settings(settings).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    // 1. Track L: partial output preservation + structured `acp:turn_error` + secret redaction
    let err_res = router
        .send_prompt(AcpPromptRequest {
            thread_id: thread.id.clone(),
            engine: EngineId::Cdx,
            text: "PARTIAL_429_ERR".to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await;
    assert!(err_res.is_err(), "429 RPC error must propagate");

    let evs = sink.snapshot();
    let (_, turn_err_payload) = evs
        .iter()
        .find(|(name, _)| name == "acp:turn_error")
        .expect("expected structured acp:turn_error event");
    assert_eq!(turn_err_payload["threadId"], thread.id);
    assert_eq!(turn_err_payload["error"]["kind"]["type"], "rate_limit");
    assert_eq!(turn_err_payload["error"]["kind"]["retryAfterSec"], 25);
    assert_eq!(turn_err_payload["error"]["partialSaved"], true);
    let expected_openai_secret = ["sk-", "proj-", "abcdefghijklmnopqrstuvwxyz012345"].concat();
    if let Some(tail) = turn_err_payload["error"]["rawStderrTail"].as_str() {
        assert!(
            !tail.contains(&expected_openai_secret),
            "raw OpenAI secret must be redacted from stderr tail: {tail}"
        );
    }

    // Verify partial output was persisted in both threads table AND normalized thread_messages!
    let saved_page =
        crate::store::messages::load_thread_messages_page(&data_dir, &thread.id, 20, None).unwrap();
    assert_eq!(saved_page.total_count, 1);
    match &saved_page.items[0] {
        StreamItem::Assistant { text, thought, .. } => {
            assert!(text.contains("Halfway generated answer before limit"));
            assert!(text.contains("cargo check"));
            assert_eq!(thought.as_deref(), Some("thinking before crash"));
        }
        other => panic!("expected preserved Assistant partial item, got {other:?}"),
    }

    // 2. Track N: Hard destructive guard blocks silent auto-approve EVEN in FullAccess mode!
    let router_bg = router.clone();
    let sink_bg = sink.clone();
    let approver = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Some((_, payload)) = sink_bg
                .snapshot()
                .into_iter()
                .find(|(name, _)| name == "acp:permission_request")
            {
                let req_id = payload["requestId"].as_str().unwrap().to_string();
                let desc = payload["description"].as_str().unwrap_or("");
                assert!(desc.contains("高危操作硬拦截"));
                router_bg
                    .respond_permission(&req_id, "reject_once")
                    .await
                    .unwrap();
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    });

    let guard_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: thread.id.clone(),
            engine: EngineId::Cdx,
            text: "DESTRUCTIVE_FULL_ACCESS".to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    assert!(
        approver.await.unwrap(),
        "expected destructive command in FullAccess to escalate to manual acp:permission_request"
    );
    match &guard_resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "HARD_GUARD_CHOICE:reject_once"),
        other => panic!("expected Assistant item, got {other:?}"),
    }

    // Verify Track N audit log captured both hard_guard prompt and manual deny with secret redacted!
    let audits = crate::security::list_tool_audit_log(
        &data_dir,
        Some(&thread.id),
        None,
        Some("destructive_or_privilege"),
        Some(10),
    )
    .unwrap();
    assert!(
        audits
            .iter()
            .any(|a| a.decision == "prompted" && a.decision_source == "hard_guard"),
        "expected hard_guard audit entry: {audits:?}"
    );
    assert!(
        audits
            .iter()
            .any(|a| a.decision == "denied" && a.decision_source == "manual"),
        "expected manual denied audit entry: {audits:?}"
    );
    let expected_gh_token = ["ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    for a in &audits {
        assert!(
            !a.redacted_summary.contains(&expected_gh_token),
            "audit summary must redact github token: {}",
            a.redacted_summary
        );
    }

    // 3. Track L: Mid-thread cross-engine switch (CDX -> CLAUDE) triggers handoff & emits `acp:engine_handoff`
    let handoff_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: thread.id.clone(),
            engine: EngineId::Claude,
            text: "HANDOFF_CHECK".to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match &handoff_resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "HANDOFF_OK:True"),
        other => panic!("expected Assistant item, got {other:?}"),
    }
    let all_evs = sink.snapshot();
    let (_, handoff_payload) = all_evs
        .iter()
        .find(|(name, _)| name == "acp:engine_handoff")
        .expect("expected acp:engine_handoff event on mid-thread engine switch");
    assert_eq!(handoff_payload["threadId"], thread.id);
    assert_eq!(handoff_payload["fromEngine"], "CDX");
    assert_eq!(handoff_payload["toEngine"], "CLAUDE");
}

#[tokio::test]
async fn test_wave3_lifecycle_hooks_and_live_extended_memory_settings() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };

    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-data");
    let workspace = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let repo = store
        .add_repo("demo-repo".to_string(), workspace.display().to_string())
        .unwrap();
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-wave3-hooks".to_string()),
            slug: "wave3-hooks".to_string(),
            repo: repo.name.clone(),
            ..Default::default()
        })
        .unwrap();

    // 1. Seed memories (L1 + L3 with a secret token) and persist ExtendedAppSettings
    //    disabling L1 injection while keeping secret redaction ON.
    store
        .upsert_memory(&crate::types::MemoryUpsertRequest {
            id: Some("m-w3-l1".to_string()),
            agent_id: None,
            tier: MemoryTier::L1,
            scope: "*".to_string(),
            text: "Should be filtered out when inject_l1 is false".to_string(),
            tags: vec![],
            source_repo: None,
            target_repo: None,
            enabled: Some(true),
        })
        .unwrap();
    let fake_token = ["ghp_", "1234567890abcdef1234567890abcdef1234"].concat();
    store
        .upsert_memory(&crate::types::MemoryUpsertRequest {
            id: Some("m-w3-l3".to_string()),
            agent_id: None,
            tier: MemoryTier::L3,
            scope: repo.name.clone(),
            text: format!("Deploy with token {fake_token} on staging"),
            tags: vec![],
            source_repo: Some(repo.name.clone()),
            target_repo: None,
            enabled: Some(true),
        })
        .unwrap();
    crate::commands::permissions_mcp::update_extended_settings_in_dir(
        &data_dir,
        json!({
            "injectL1": false,
            "injectL2": true,
            "injectL3": true,
            "crossProjectIsolationGuard": true,
            "autoRedactSecretsInMemory": true
        }),
    )
    .unwrap();

    // 2. Register PreToolUse (blocks Bash with exit 2), PostToolUse, and OnTurnComplete hooks.
    #[cfg(unix)]
    let (pre_cmd, post_cmd, turn_cmd) = (
        "echo 'blocked by policy' >&2; exit 2".to_string(),
        "echo post_hook_ok".to_string(),
        "echo turn_complete_ok".to_string(),
    );
    #[cfg(windows)]
    let (pre_cmd, post_cmd, turn_cmd) = (
        "echo blocked by policy 1>&2 & exit /b 2".to_string(),
        "echo post_hook_ok".to_string(),
        "echo turn_complete_ok".to_string(),
    );

    crate::commands::rules_skills::upsert_lifecycle_hook_in_dir(
        &data_dir,
        crate::commands::rules_skills::UpsertLifecycleHookRequest {
            id: Some("hook-w3-pre".to_string()),
            event: "PreToolUse".to_string(),
            name: "Block Bash Hook".to_string(),
            matcher: "Bash".to_string(),
            command: pre_cmd,
            enabled: true,
            repo_id: Some(repo.id.clone()),
            timeout_ms: Some(5_000),
        },
    )
    .unwrap();
    crate::commands::rules_skills::upsert_lifecycle_hook_in_dir(
        &data_dir,
        crate::commands::rules_skills::UpsertLifecycleHookRequest {
            id: Some("hook-w3-post".to_string()),
            event: "PostToolUse".to_string(),
            name: "Post Tool Hook".to_string(),
            matcher: "Read".to_string(),
            command: post_cmd,
            enabled: true,
            repo_id: Some(repo.id.clone()),
            timeout_ms: Some(5_000),
        },
    )
    .unwrap();
    crate::commands::rules_skills::upsert_lifecycle_hook_in_dir(
        &data_dir,
        crate::commands::rules_skills::UpsertLifecycleHookRequest {
            id: Some("hook-w3-turn".to_string()),
            event: "OnTurnComplete".to_string(),
            name: "Turn Complete Hook".to_string(),
            matcher: "*".to_string(),
            command: turn_cmd,
            enabled: true,
            repo_id: Some(repo.id.clone()),
            timeout_ms: Some(5_000),
        },
    )
    .unwrap();

    let script_path = tmp.path().join("fake_acp_hooks.py");
    std::fs::write(
        &script_path,
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    return json.loads(line)

while True:
    msg = recv()
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": 1}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "w3-hook-sess"}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "id": 901,
            "method": "session/request_permission",
            "params": {
                "sessionId": "w3-hook-sess",
                "toolCall": {
                    "title": "Run shell command",
                    "toolName": "Bash",
                    "rawInput": {"command": "echo hello"}
                },
                "options": [
                    {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                ]
            }
        })
        perm_resp = recv()
        choice = ((perm_resp.get("result") or {}).get("outcome") or {}).get("optionId", "none")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "w3-hook-sess",
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc-read-1",
                    "title": "Read",
                    "status": "completed",
                    "rawInput": {"path": "README.md"},
                    "content": [{"type": "text", "text": "done"}]
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "w3-hook-sess",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": f"HOOK_CHOICE:{choice}"}
                }
            }
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
    )
    .unwrap();

    let mut settings = store.get_settings().unwrap();
    settings.permission_mode = PermissionMode::FullAccess;
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
        },
    );
    store.update_settings(settings).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    // Verify collect_injected_memories applies ExtendedAppSettings (injectL1=false + redaction=true)
    let injected = router.collect_injected_memories("staging", Some(&repo.name), None);
    assert!(
        !injected.iter().any(|m| m.id == "m-w3-l1"),
        "L1 memory must be suppressed when injectL1=false: {injected:?}"
    );
    let l3 = injected
        .iter()
        .find(|m| m.id == "m-w3-l3")
        .expect("expected L3 memory to be injected");
    assert!(
        !l3.text.contains(&fake_token),
        "injected memory must redact secrets: {}",
        l3.text
    );

    // Run a turn and verify PreToolUse blocks even in FullAccess, plus PostToolUse & OnTurnComplete fire!
    let resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: thread.id.clone(),
            engine: EngineId::Cdx,
            text: "trigger hooks".to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    match &resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "HOOK_CHOICE:reject_once"),
        other => panic!("expected Assistant item, got {other:?}"),
    }

    // Verify tool_audit_log recorded decision_source = "lifecycle_hook"
    let audits = crate::security::list_tool_audit_log(
        &data_dir,
        Some(&thread.id),
        None,
        None,
        Some(10),
    )
    .unwrap();
    assert!(
        audits
            .iter()
            .any(|a| a.decision == "denied" && a.decision_source == "lifecycle_hook"),
        "expected lifecycle_hook audit entry: {audits:?}"
    );

    // Wait briefly for spawned PostToolUse and OnTurnComplete hooks to emit `hooks:executed`
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_pre = false;
    let mut saw_post = false;
    let mut saw_turn = false;
    while tokio::time::Instant::now() < deadline {
        for (ev, payload) in sink.snapshot() {
            if ev == crate::acp::hooks_runner::HOOKS_EXECUTED_EVENT
                && payload["threadId"] == thread.id
            {
                match payload["hookId"].as_str() {
                    Some("hook-w3-pre") => saw_pre = true,
                    Some("hook-w3-post") => saw_post = true,
                    Some("hook-w3-turn") => saw_turn = true,
                    _ => {}
                }
            }
        }
        if saw_pre && saw_post && saw_turn {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_pre, "expected PreToolUse hooks:executed event");
    assert!(saw_post, "expected PostToolUse hooks:executed event");
    assert!(saw_turn, "expected OnTurnComplete hooks:executed event");
}

#[test]
fn test_sanitize_and_fallback_summarize_thread_title() {
    // Strips markdown headings, prefixes, quotes, and trailing punctuation
    assert_eq!(
        super::sanitize_generated_title("标题：「修复 Markdown 代码块渲染问题。」\n第二行说明"),
        Some("修复 Markdown 代码块渲染问题".to_string())
    );
    assert_eq!(
        super::sanitize_generated_title("Title: **Headless Linux Enrollment**!"),
        Some("Headless Linux Enrol…".to_string())
    );
    assert_eq!(super::sanitize_generated_title("新对话"), None);
    assert_eq!(super::sanitize_generated_title("  "), None);

    // Fallback strips filler prefixes ("帮我看看", "如果说是一个") and extracts first clause
    assert_eq!(
        super::fallback_summarize_title(
            Some("如果说是一个无头的linux服务器，没有GUI。我怎么添加呢？"),
            None,
            &[],
        ),
        "无头的linux服务器"
    );
    assert_eq!(
        super::fallback_summarize_title(None, None, &["screenshot.png".to_string()]),
        "screenshot.png"
    );
}

#[test]
fn test_extract_plan_focus_and_target_hint_from_tool_calls() {
    use crate::acp::protocol::{
        extract_focus_from_tool_call, extract_plan_entries_from_tool_call,
        extract_tool_target_hint, parse_session_update, ParsedSessionUpdate,
    };

    // 1. Antigravity `update_steps` with JSON-encoded string `steps` (matches live `agy acp` payloads)
    let agy_steps_raw = json!({
        "steps": "[{\"status\":\"done\",\"title\":\"修复大纲预览\"},{\"status\":\"in_progress\",\"title\":\"排查更新重启\"},{\"status\":\"pending\",\"title\":\"运行测试验证\"}]"
    });
    let entries = extract_plan_entries_from_tool_call("update_steps", Some(&agy_steps_raw), None)
        .expect("should extract plan entries from stringified update_steps");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].content, "修复大纲预览");
    assert_eq!(entries[0].status, "done");
    assert_eq!(entries[1].content, "排查更新重启");
    assert_eq!(entries[1].status, "in_progress");

    // 2. Claude Code `TodoWrite` with direct JSON array
    let todos_raw = json!({
        "todos": [
            {"content": "Inspect protocol parser", "status": "completed", "priority": "high"},
            {"content": "Wire TaskChecklistBar", "status": "in_progress"}
        ]
    });
    let todo_entries =
        extract_plan_entries_from_tool_call("TodoWrite", Some(&todos_raw), None).unwrap();
    assert_eq!(todo_entries.len(), 2);
    assert_eq!(todo_entries[0].priority.as_deref(), Some("high"));

    // 3. Unrelated tool with a `steps` field lacking statuses must NOT false-match
    let unrelated = json!({
        "steps": [{"title": "step without status"}]
    });
    assert!(extract_plan_entries_from_tool_call("custom_tool", Some(&unrelated), None).is_none());

    // 4. `update_focus` tool & native `focus_update` sessionUpdate
    let focus_input = json!({"focus": "排查更新重启新开窗口根因"});
    assert_eq!(
        extract_focus_from_tool_call("default_api:update_focus", Some(&focus_input)).as_deref(),
        Some("排查更新重启新开窗口根因")
    );
    match parse_session_update(&json!({
        "update": {
            "sessionUpdate": "focus_update",
            "focus": "正在运行 Rust 单测"
        }
    })) {
        Some(ParsedSessionUpdate::Status(s)) => assert_eq!(s, "focus:正在运行 Rust 单测"),
        other => panic!("expected focus status, got {other:?}"),
    }

    // 5. Compact target hints extracted from `rawInput` when ACP `content` is absent
    assert_eq!(
        extract_tool_target_hint(Some(&json!({"Path": "/Users/dev/keel/src-tauri/src/acp/mod.rs"})))
            .as_deref(),
        Some("acp/mod.rs")
    );
    assert_eq!(
        extract_tool_target_hint(Some(&json!({"file_path": "/Users/dev/keel/src/components/LiveStreamView.tsx"})))
            .as_deref(),
        Some("LiveStreamView.tsx")
    );
    assert_eq!(
        extract_tool_target_hint(Some(&json!({"CommandLine": "cargo test --lib", "toolSummary": "Run Rust unit tests"})))
            .as_deref(),
        Some("Run Rust unit tests")
    );
    match parse_session_update(&json!({
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "tc-1",
            "title": "edit_file",
            "rawInput": {"Path": "/repo/src/App.tsx"}
        }
    })) {
        Some(ParsedSessionUpdate::ToolCall { text, .. }) => {
            assert_eq!(text.as_deref(), Some("App.tsx"));
        }
        other => panic!("expected ToolCall with compact target hint, got {other:?}"),
    }
}

#[tokio::test]
async fn test_acp_update_steps_focus_and_interleaved_text_paragraph_break() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_progress_acp.py");
    let script = r####"import json, sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"protocolVersion": 1, "agentCapabilities": {}}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-progress-1"}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        updates = [
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-steps",
                "title": "update_steps",
                "rawInput": {
                    "steps": json.dumps([
                        {"title": "排查重启问题", "status": "done"},
                        {"title": "修复连接逻辑", "status": "in_progress"}
                    ], ensure_ascii=False)
                }
            },
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-focus",
                "title": "update_focus",
                "rawInput": {"focus": "正在修改 mesh_runtime.rs"}
            },
            {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "已完成第一步排查。"}
            },
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-edit",
                "title": "edit_file",
                "rawInput": {"Path": "/repo/src/mesh_runtime.rs"}
            },
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-edit",
                "title": "edit_file",
                "status": "completed"
            },
            {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "### 最终总结\n全部修复完成。"}
            },
        ]
        for u in updates:
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": "sess-progress-1", "update": u}
            }) + "\n")
            sys.stdout.flush()
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"####;
    std::fs::write(&script_path, script).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(dir.path().join("keel-data")).unwrap());
    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
        },
    );
    store.update_settings(settings).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store, sink.clone()));
    let resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-progress-1".to_string(),
            engine: EngineId::Cdx,
            text: "fix issues".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    // 1. Interleaved text across tool calls gets a clean paragraph separator so Markdown headings stay intact
    match &resp.assistant_item {
        StreamItem::Assistant { text, .. } => {
            assert_eq!(text, "已完成第一步排查。\n\n### 最终总结\n全部修复完成。");
        }
        other => panic!("expected Assistant item, got {other:?}"),
    }

    // 2. `update_steps` tool call bridged into `router.get_plan` & `acp:plan_updated`
    let plan = router.get_plan("thread-progress-1").await;
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[0].content, "排查重启问题");
    assert_eq!(plan[1].status, "in_progress");

    let events = sink.snapshot();
    assert!(
        events.iter().any(|(name, p)| name == "acp:plan_updated"
            && p["threadId"] == "thread-progress-1"
            && p["entries"].as_array().map(|a| a.len()) == Some(2)),
        "expected acp:plan_updated emitted from update_steps tool call: {events:?}"
    );
    assert!(
        events.iter().any(|(name, p)| name == "acp:session_update"
            && p["threadId"] == "thread-progress-1"
            && p["kind"] == "status"
            && p["status"] == "focus"
            && p["text"] == "正在修改 mesh_runtime.rs"),
        "expected focus status event emitted from update_focus tool call: {events:?}"
    );
}

#[test]
fn test_extract_questions_from_tool_call_formats_and_mcp_exclusion() {
    use crate::acp::protocol::extract_questions_from_tool_call;

    // 1. Exact `agy acp` payload: `questions` is a JSON-encoded string array with `(Recommended)` & `（推荐）`
    let agy_raw = json!({
        "questions": serde_json::to_string(&json!([
            {
                "is_multi_select": false,
                "options": [
                    "(Recommended) SQLite WAL 持久化",
                    "纯内存缓存",
                    "外部 PostgreSQL"
                ],
                "question": "希望采用哪种存储后端？"
            },
            {
                "is_multi_select": true,
                "options": [
                    "（推荐）支持快捷键 1-9",
                    "支持自定义补充输入"
                ],
                "question": "需要开启哪些交互增强？"
            }
        ]))
        .unwrap()
    });
    let (title, items) = extract_questions_from_tool_call("ask_question", Some(&agy_raw))
        .expect("should parse agy acp stringified questions payload");
    assert_eq!(title, "需要你的选择");
    assert_eq!(items.len(), 2);

    assert_eq!(items[0].id, "q-1");
    assert_eq!(items[0].question, "希望采用哪种存储后端？");
    assert!(!items[0].multi_select);
    assert!(items[0].allow_free_text);
    assert!(items[0].required);
    assert_eq!(items[0].options.len(), 3);
    assert_eq!(items[0].options[0].id, "opt-1");
    assert_eq!(items[0].options[0].label, "SQLite WAL 持久化");
    assert!(items[0].options[0].recommended);
    assert!(!items[0].options[1].recommended);

    assert_eq!(items[1].id, "q-2");
    assert!(items[1].multi_select);
    assert_eq!(items[1].options[0].label, "支持快捷键 1-9");
    assert!(items[1].options[0].recommended);

    // 2. Direct JSON array payload with `default_api:ask_question` & object-style options + explicit title
    let direct_raw = json!({
        "title": "架构方案确认",
        "questions": [
            {
                "prompt": "优先优化哪一层？",
                "multiSelect": false,
                "options": [
                    {
                        "id": "layer-acp",
                        "label": "ACP 桥接层",
                        "description": "统一拦截原生 tool_call 并去重落库",
                        "recommended": true
                    },
                    {
                        "id": "layer-ui",
                        "label": "前端交互卡片",
                        "description": "提升键盘与一键选择体验"
                    }
                ]
            }
        ]
    });
    let (direct_title, direct_items) =
        extract_questions_from_tool_call("default_api:ask_question", Some(&direct_raw))
            .expect("should parse direct array payload with object options");
    assert_eq!(direct_title, "架构方案确认");
    assert_eq!(direct_items.len(), 1);
    assert_eq!(direct_items[0].id, "q-1");
    assert_eq!(direct_items[0].options[0].id, "layer-acp");
    assert_eq!(
        direct_items[0].options[0].description.as_deref(),
        Some("统一拦截原生 tool_call 并去重落库")
    );
    assert!(direct_items[0].options[0].recommended);
    assert!(!direct_items[0].options[1].recommended);

    // 3. `rawInput` itself being a JSON-encoded string & Claude Code `AskUserQuestion` / `ask_questions`
    let stringified_raw = Value::String(
        serde_json::to_string(&json!({
            "questions": [
                {
                    "header": "部署方式",
                    "question": "选择部署目标环境",
                    "multi_select": false,
                    "options": ["本地桌面", "(Recommended) Linux 服务器"]
                }
            ]
        }))
        .unwrap(),
    );
    let (cc_title, cc_items) =
        extract_questions_from_tool_call("AskUserQuestion", Some(&stringified_raw))
            .expect("should parse AskUserQuestion with stringified rawInput");
    assert_eq!(cc_title, "部署方式");
    assert_eq!(cc_items.len(), 1);
    assert!(cc_items[0].options[1].recommended);
    assert_eq!(cc_items[0].options[1].label, "Linux 服务器");

    assert!(extract_questions_from_tool_call("ask_user_question", Some(&agy_raw)).is_some());
    assert!(extract_questions_from_tool_call("ask_questions", Some(&agy_raw)).is_some());

    // 4. Keel's own MCP tool `ask_user_questions` MUST NOT be double-triggered under any alias
    for mcp_name in [
        "ask_user_questions",
        "default_api:ask_user_questions",
        "mcp__keel-orchestrator__ask_user_questions",
        "keel-orchestrator-a1b2c3d4:ask_user_questions",
        "AskUserQuestions",
    ] {
        assert!(
            extract_questions_from_tool_call(mcp_name, Some(&direct_raw)).is_none(),
            "Keel MCP tool `{mcp_name}` must not be double-bridged"
        );
    }

    // 5. Unrelated tools must not match
    assert!(extract_questions_from_tool_call("edit_file", Some(&direct_raw)).is_none());
    assert!(extract_questions_from_tool_call("ask_question", None).is_none());
}

#[tokio::test]
async fn test_acp_ask_question_bridge_deduplicates_persists_and_excludes_mcp_tool() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_ask_question_acp.py");
    let script = r####"import json, sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"protocolVersion": 1, "agentCapabilities": {}}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-qa-1"}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        agy_questions_str = json.dumps([
            {
                "is_multi_select": False,
                "options": [
                    "(Recommended) 保留 SQLite 单文件",
                    "迁移到外部数据库"
                ],
                "question": "持久化层选型？"
            }
        ], ensure_ascii=False)
        streaming_questions = [
            {
                "question": "选择发布渠道",
                "multiSelect": True,
                "options": [
                    {"id": "gh", "label": "GitHub Releases", "recommended": True},
                    {"id": "gitea", "label": "Gitea 镜像"}
                ]
            }
        ]
        updates = [
            # 1a. Initial agy acp `ask_question` tool_call with stringified JSON questions
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-ask-1",
                "title": "ask_question",
                "status": "running",
                "rawInput": {"questions": agy_questions_str}
            },
            # 1b. Duplicate in_progress tool_call_update for SAME toolCallId -> MUST NOT duplicate
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-ask-1",
                "title": "ask_question",
                "status": "in_progress",
                "rawInput": {"questions": agy_questions_str}
            },
            # 1c. Completed tool_call_update for SAME toolCallId -> MUST NOT duplicate
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-ask-1",
                "title": "ask_question",
                "status": "completed",
                "rawInput": {"questions": agy_questions_str}
            },
            # 2a. Streamed tool_call without rawInput first, followed by partial update omitting title
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-ask-2",
                "title": "default_api:ask_question",
                "status": "pending"
            },
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-ask-2",
                "status": "in_progress",
                "rawInput": {"title": "发布渠道确认", "questions": streaming_questions}
            },
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-ask-2",
                "status": "completed",
                "rawInput": {"title": "发布渠道确认", "questions": streaming_questions}
            },
            # 3. Keel's own MCP tool `ask_user_questions` -> MUST be ignored by ACP bridge
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-mcp-1",
                "title": "mcp__keel-orchestrator__ask_user_questions",
                "status": "running",
                "rawInput": {"title": "MCP Direct", "questions": streaming_questions}
            },
            {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "请在上方交互卡片中选择你的偏好。"}
            },
        ]
        for u in updates:
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": "sess-qa-1", "update": u}
            }) + "\n")
            sys.stdout.flush()
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"####;
    std::fs::write(&script_path, script).unwrap();

    // A. Persistent SQLite store (`keel.db` exists): verify persistence + exact-once event emission
    let data_dir = dir.path().join("keel-data");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
        },
    );
    store.update_settings(settings).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store, sink.clone()));
    let _resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-qa-bridge-1".to_string(),
            engine: EngineId::Cdx,
            text: "/grill-me".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    let qa_events: Vec<Value> = sink
        .snapshot()
        .into_iter()
        .filter(|(name, _)| name == "qa:questions_created")
        .map(|(_, payload)| payload)
        .collect();
    assert_eq!(
        qa_events.len(),
        2,
        "expected exactly 2 qa:questions_created events (deduped tc-ask-1 + streamed tc-ask-2, excluding MCP ask_user_questions): {qa_events:?}"
    );
    assert_eq!(qa_events[0]["threadId"], "thread-qa-bridge-1");
    assert_eq!(qa_events[0]["questionSet"]["title"], "需要你的选择");
    assert_eq!(
        qa_events[0]["questionSet"]["questions"][0]["question"],
        "持久化层选型？"
    );
    assert_eq!(
        qa_events[0]["questionSet"]["questions"][0]["options"][0]["recommended"],
        true
    );
    assert_eq!(qa_events[1]["questionSet"]["title"], "发布渠道确认");
    assert_eq!(
        qa_events[1]["questionSet"]["questions"][0]["multiSelect"],
        true
    );

    // Verify SQLite `structured_question_sets` persisted exactly 2 sets matching emitted IDs
    let persisted =
        crate::commands::plan_qa::list_structured_questions_in_dir(&data_dir, "thread-qa-bridge-1")
            .unwrap();
    assert_eq!(persisted.len(), 2);
    let persisted_ids: std::collections::HashSet<&str> =
        persisted.iter().map(|s| s.id.as_str()).collect();
    assert!(persisted_ids.contains(qa_events[0]["questionSet"]["id"].as_str().unwrap()));
    assert!(persisted_ids.contains(qa_events[1]["questionSet"]["id"].as_str().unwrap()));
    assert!(persisted.iter().all(|s| s.status == "pending"));

    // B. In-memory MockStore fallback (no `keel.db`): must not panic and still emit deduped events
    let mem_store = Arc::new(MockStore::new());
    mem_store.set_override(
        EngineId::Cdx,
        python_bin.to_string_lossy().to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );
    let mem_sink = Arc::new(RecordingEventSink::new());
    let mem_router = Arc::new(AcpRouter::new(mem_store, mem_sink.clone()));
    let _mem_resp = mem_router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "/grill-me".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    let mem_qa_events: Vec<Value> = mem_sink
        .snapshot()
        .into_iter()
        .filter(|(name, _)| name == "qa:questions_created")
        .map(|(_, payload)| payload)
        .collect();
    assert_eq!(
        mem_qa_events.len(),
        2,
        "in-memory fallback should emit exactly 2 deduped qa:questions_created events without panicking"
    );
}

#[test]
fn test_agy_http_mcp_inference_from_agent_info_and_meta() {
    // 1. Real `agy acp --stdio` omits `agentCapabilities.mcpCapabilities.http`, yet exposes
    //    `agentInfo.name` ("Antigravity") and/or `_meta.antigravity`.
    let agy_by_meta = protocol::parse_initialize_result(&json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "sessionCapabilities": { "resume": {}, "fork": {}, "close": {} },
            "_meta": {
                "antigravity": {
                    "systemPrompt": { "append": true }
                }
            }
        },
        "agentInfo": { "name": "agy", "version": "1.0.0" }
    }));
    assert!(
        agy_by_meta.supports_http_mcp,
        "expected _meta.antigravity to infer supports_http_mcp = true"
    );
    assert!(agy_by_meta.supports_system_prompt_append);

    let agy_by_name = protocol::parse_initialize_result(&json!({
        "protocolVersion": 1,
        "agentCapabilities": {},
        "agentInfo": { "name": "Antigravity ACP", "version": "2.0" }
    }));
    assert!(
        agy_by_name.supports_http_mcp,
        "expected agentInfo.name containing 'antigravity' to infer supports_http_mcp = true"
    );

    // 2. Explicit `"http": false` opt-out must still be respected.
    let explicit_opt_out = protocol::parse_initialize_result(&json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "mcpCapabilities": { "http": false },
            "_meta": { "antigravity": {} }
        },
        "agentInfo": { "name": "Antigravity" }
    }));
    assert!(
        !explicit_opt_out.supports_http_mcp,
        "explicit mcpCapabilities.http = false must override inference"
    );

    // 3. Non-Antigravity agent omitting `mcpCapabilities.http` stays `false` (preserves stdio bridge).
    let other_agent = protocol::parse_initialize_result(&json!({
        "protocolVersion": 1,
        "agentCapabilities": {},
        "agentInfo": { "name": "codex-acp", "version": "0.1" }
    }));
    assert!(!other_agent.supports_http_mcp);

    // 4. `build_mcp_servers` selects native HTTP MCP for agy even when a bridge binary exists!
    let agy_servers = protocol::build_mcp_servers(
        "thread-agy-1",
        Some("http://127.0.0.1:41234/mcp"),
        Some("/usr/local/bin/keel-mcp-bridge"),
        agy_by_meta.supports_http_mcp,
        true,
    );
    assert_eq!(agy_servers.len(), 1);
    assert_eq!(agy_servers[0]["type"], "http");
    assert!(agy_servers[0]["command"].is_null());
    assert!(agy_servers[0]["url"]
        .as_str()
        .unwrap()
        .contains("thread_id=thread-agy-1"));
    assert_eq!(
        agy_servers[0]["headers"][0]["name"],
        "X-Keel-Thread-Id"
    );
    assert_eq!(agy_servers[0]["headers"][0]["value"], "thread-agy-1");
}

#[tokio::test]
async fn test_policy_runtime_cache_invalidation_and_async_audit_flush() {
    use crate::acp::policy_cache::{self, PolicyRuntimeCache};
    use crate::commands::permissions_mcp::{
        delete_permission_rule_in_dir, update_extended_settings_in_dir,
        upsert_permission_rule_in_dir, UpsertPermissionRuleRequest,
    };
    use crate::commands::rules_skills::{
        delete_lifecycle_hook_in_dir, upsert_lifecycle_hook_in_dir, UpsertLifecycleHookRequest,
    };
    use crate::security::{
        delete_sandbox_policy, list_tool_audit_log, upsert_sandbox_policy, RecordToolAuditInput,
        UpsertSandboxPolicyRequest,
    };

    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-cache-test");
    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let store_api: Arc<dyn StoreApi> = store.clone();
    let cache = PolicyRuntimeCache::global();
    cache.invalidate_all(&data_dir);

    let repo_cands = vec!["repo-fast".to_string()];

    // 1. Repeated hot-path reads hit in-memory cache with only 1 SQLite load each
    for _ in 0..10 {
        assert_eq!(
            cache.evaluate_permission_rules(&data_dir, &repo_cands, "bash", "cargo test"),
            None
        );
        let sb = cache.effective_sandbox_policy(Some(&data_dir), &repo_cands);
        assert!(!sb.enabled);
        assert!(sb.hard_block_destructive_in_full_access);
        let hooks = cache
            .enabled_lifecycle_hooks(&data_dir, "PreToolUse", Some("repo-fast"))
            .unwrap();
        assert!(hooks.is_empty());
        let ext = cache.extended_settings(&data_dir);
        assert_eq!(ext.proactive_delegation, "ask");
        let mode = cache.effective_permission_mode(Some(&data_dir), &store_api);
        assert_eq!(mode, PermissionMode::AutoEdits);
    }

    let counts1 = cache.load_counts(&data_dir);
    assert_eq!(counts1.rules, 1, "rules should load from SQLite once");
    assert_eq!(counts1.sandboxes, 1, "sandboxes should load from SQLite once");
    assert_eq!(counts1.hooks, 1, "hooks should load from SQLite once");
    assert_eq!(counts1.ext_settings, 1, "ext_settings should load from SQLite once");
    assert_eq!(counts1.settings, 1, "settings should load from SQLite once");

    // 2. Mutations immediately invalidate each cached slice and reflect fresh data
    let rule = upsert_permission_rule_in_dir(
        &data_dir,
        UpsertPermissionRuleRequest {
            id: None,
            scope: "repo".to_string(),
            repo_id: Some("repo-fast".to_string()),
            action: "deny".to_string(),
            match_kind: "command_prefix".to_string(),
            pattern: "cargo test".to_string(),
            note: "test deny".to_string(),
        },
    )
    .unwrap();
    assert_eq!(
        cache
            .evaluate_permission_rules(&data_dir, &repo_cands, "bash", "cargo test")
            .as_deref(),
        Some("deny")
    );
    delete_permission_rule_in_dir(&data_dir, &rule.id).unwrap();
    assert_eq!(
        cache.evaluate_permission_rules(&data_dir, &repo_cands, "bash", "cargo test"),
        None
    );

    upsert_sandbox_policy(
        &data_dir,
        UpsertSandboxPolicyRequest {
            repo_id: "repo-fast".to_string(),
            enabled: true,
            allow_network: false,
            extra_writable_dirs: vec![],
            hard_block_destructive_in_full_access: false,
        },
    )
    .unwrap();
    let sb2 = cache.effective_sandbox_policy(Some(&data_dir), &repo_cands);
    assert!(sb2.enabled);
    assert!(!sb2.hard_block_destructive_in_full_access);
    delete_sandbox_policy(&data_dir, "repo-fast").unwrap();
    assert!(!cache.effective_sandbox_policy(Some(&data_dir), &repo_cands).enabled);

    let hook = upsert_lifecycle_hook_in_dir(
        &data_dir,
        UpsertLifecycleHookRequest {
            id: None,
            event: "PreToolUse".to_string(),
            name: "Fast Hook".to_string(),
            matcher: "Bash".to_string(),
            command: "echo ok".to_string(),
            enabled: true,
            repo_id: Some("repo-fast".to_string()),
            timeout_ms: Some(2_000),
        },
    )
    .unwrap();
    assert_eq!(
        cache
            .enabled_lifecycle_hooks(&data_dir, "PreToolUse", Some("repo-fast"))
            .unwrap()
            .len(),
        1
    );
    delete_lifecycle_hook_in_dir(&data_dir, &hook.id).unwrap();
    assert!(cache
        .enabled_lifecycle_hooks(&data_dir, "PreToolUse", Some("repo-fast"))
        .unwrap()
        .is_empty());

    update_extended_settings_in_dir(&data_dir, json!({ "proactiveDelegation": "auto" })).unwrap();
    assert_eq!(cache.extended_settings(&data_dir).proactive_delegation, "auto");

    let mut settings = store.get_settings().unwrap();
    settings.permission_mode = PermissionMode::Supervised;
    settings.auto_internal_align = false;
    store.update_settings(settings).unwrap();
    assert_eq!(
        cache.effective_permission_mode(Some(&data_dir), &store_api),
        PermissionMode::Supervised
    );

    // 3. Fire-and-forget async audit queue preserves durability & mandatory secret redaction
    let fake_token = ["ghp_", "1234567890abcdef1234567890abcdef1234"].concat();
    for idx in 0..5 {
        policy_cache::enqueue_tool_audit(
            data_dir.clone(),
            RecordToolAuditInput {
                id: Some(format!("async-audit-{idx}")),
                thread_id: "thr-async-audit".to_string(),
                repo_id: "repo-fast".to_string(),
                engine: "AGY".to_string(),
                tool_name: "bash".to_string(),
                risk_level: "workspace_write".to_string(),
                decision: "allowed".to_string(),
                decision_source: "auto".to_string(),
                summary: format!("run step {idx} with token {fake_token}"),
                sandboxed: false,
                created_at: None,
            },
        );
    }
    policy_cache::flush_audit_queue_async(Some(data_dir.clone())).await;

    let rows =
        list_tool_audit_log(&data_dir, Some("thr-async-audit"), None, None, Some(20)).unwrap();
    assert_eq!(rows.len(), 5, "all 5 async audit entries must be durably persisted");
    for row in &rows {
        assert!(
            !row.redacted_summary.contains(&fake_token),
            "async audit writer must redact secrets: {}",
            row.redacted_summary
        );
    }
}

#[tokio::test]
async fn test_per_session_memory_dedup_across_turns_and_reset_on_compact() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };

    let tmp = tempfile::TempDir::new().unwrap();
    let data_dir = tmp.path().join("keel-mem-dedup");
    let workspace = tmp.path().join("repo");
    std::fs::create_dir_all(&workspace).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone()).unwrap());
    let repo = store
        .add_repo("dedup-repo".to_string(), workspace.display().to_string())
        .unwrap();
    let thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some("thr-mem-dedup".to_string()),
            slug: "mem-dedup".to_string(),
            repo: repo.name.clone(),
            ..Default::default()
        })
        .unwrap();

    // Seed two durable L1/L3 memories
    store
        .upsert_memory(&crate::types::MemoryUpsertRequest {
            id: Some("mem-dedup-1".to_string()),
            agent_id: None,
            tier: crate::types::MemoryTier::L1,
            scope: "*".to_string(),
            text: "MEM_MARKER_ALPHA: Always prefer concise Rust iterators.".to_string(),
            tags: vec!["rust".to_string()],
            source_repo: None,
            target_repo: None,
            enabled: Some(true),
        })
        .unwrap();
    store
        .upsert_memory(&crate::types::MemoryUpsertRequest {
            id: Some("mem-dedup-2".to_string()),
            agent_id: None,
            tier: crate::types::MemoryTier::L3,
            scope: repo.name.clone(),
            text: "MEM_MARKER_BETA: Repo uses cargo workspace builds.".to_string(),
            tags: vec!["build".to_string()],
            source_repo: Some(repo.name.clone()),
            target_repo: None,
            enabled: Some(true),
        })
        .unwrap();

    let script_path = tmp.path().join("mock_mem_dedup_acp.py");
    std::fs::write(
        &script_path,
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

mcp_count = 0
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"mcpCapabilities": {"http": True}},
                "agentInfo": {"name": "MemDedupMock", "version": "1.0"}
            }
        })
    elif method == "session/new":
        mcp_count = len(params.get("mcpServers") or [])
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "dedup-sess-1"}})
    elif method == "session/prompt":
        prompt_text = (params.get("prompt") or [{}])[0].get("text", "")
        payload = json.dumps({
            "has_mem_header": "[Keel 3-Tier Cross-Project Memory Context]" in prompt_text,
            "has_alpha": "MEM_MARKER_ALPHA" in prompt_text,
            "mcp_count": mcp_count,
            "prompt_len": len(prompt_text)
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "dedup-sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": payload}
                }
            }
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
    )
    .unwrap();

    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
        },
    );
    store.update_settings(settings).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = AcpRouter::new(store.clone(), sink);
    router.set_mcp_hub_url("http://127.0.0.1:43219/mcp".to_string(), None);

    let send_turn = |tid: &str, text: &str| {
        let req = AcpPromptRequest {
            thread_id: tid.to_string(),
            engine: EngineId::Cdx,
            text: text.to_string(),
            mention: None,
            cwd: Some(workspace.display().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        };
        router.send_prompt(req)
    };

    // Turn 1: injects both memories
    let r1 = send_turn(&thread.id, "rust build question 1").await.unwrap();
    assert_eq!(r1.injected_memory_count, 2);
    let v1: Value = match &r1.assistant_item {
        StreamItem::Assistant { text, .. } => serde_json::from_str(text).unwrap(),
        other => panic!("expected Assistant, got {other:?}"),
    };
    assert_eq!(v1["has_mem_header"], true);
    assert_eq!(v1["has_alpha"], true);
    assert_eq!(v1["mcp_count"], 1);

    // Turn 2 (same live session): already-injected memory IDs are skipped!
    let r2 = send_turn(&thread.id, "rust build follow-up 2").await.unwrap();
    assert_eq!(
        r2.injected_memory_count, 0,
        "Turn 2 on the same live session must deduplicate already-injected memories"
    );
    let v2: Value = match &r2.assistant_item {
        StreamItem::Assistant { text, .. } => serde_json::from_str(text).unwrap(),
        other => panic!("expected Assistant, got {other:?}"),
    };
    assert_eq!(v2["has_mem_header"], false);
    assert_eq!(v2["has_alpha"], false);

    // Turn 3: `/compact` injects 0 memories and resets the per-session dedup cache
    let r3 = send_turn(&thread.id, "/compact").await.unwrap();
    assert_eq!(r3.injected_memory_count, 0);
    let v3: Value = match &r3.assistant_item {
        StreamItem::Assistant { text, .. } => serde_json::from_str(text).unwrap(),
        other => panic!("expected Assistant, got {other:?}"),
    };
    assert_eq!(v3["has_mem_header"], false);

    // Turn 4 (post-compact): fresh memory context is re-injected cleanly!
    let r4 = send_turn(&thread.id, "rust build post-compact 4").await.unwrap();
    assert_eq!(r4.injected_memory_count, 2);
    let v4: Value = match &r4.assistant_item {
        StreamItem::Assistant { text, .. } => serde_json::from_str(text).unwrap(),
        other => panic!("expected Assistant, got {other:?}"),
    };
    assert_eq!(v4["has_mem_header"], true);
    assert_eq!(v4["has_alpha"], true);

    // Ephemeral `titlegen::*` session must pass 0 MCP servers (`mcpServers: []`)
    let r_eph = send_turn("titlegen::test-ephemeral", "summarize thread title")
        .await
        .unwrap();
    let v_eph: Value = match &r_eph.assistant_item {
        StreamItem::Assistant { text, .. } => serde_json::from_str(text).unwrap(),
        other => panic!("expected Assistant, got {other:?}"),
    };
    assert_eq!(
        v_eph["mcp_count"], 0,
        "ephemeral titlegen session must omit MCP servers"
    );

    router.flush_background_tasks().await;
}

#[test]
fn test_resolve_acp_mode_for_canonical_aliases() {
    use crate::acp::config::AcpConfigChoice;
    use crate::acp::resolve_acp_mode_for_canonical;

    let make_choice = |v: &str| AcpConfigChoice {
        value: v.to_string(),
        name: v.to_string(),
        description: None,
    };

    // Empty choices fall back to canonical
    assert_eq!(resolve_acp_mode_for_canonical("accept-edits", &[]), "accept-edits");

    // AGY exact match
    let agy_choices = vec![
        make_choice("default"),
        make_choice("accept-edits"),
        make_choice("auto"),
        make_choice("plan"),
    ];
    assert_eq!(resolve_acp_mode_for_canonical("default", &agy_choices), "default");
    assert_eq!(resolve_acp_mode_for_canonical("accept-edits", &agy_choices), "accept-edits");
    assert_eq!(resolve_acp_mode_for_canonical("auto", &agy_choices), "auto");

    // Claude camelCase choices
    let claude_choices = vec![
        make_choice("default"),
        make_choice("acceptEdits"),
        make_choice("bypassPermissions"),
        make_choice("plan"),
    ];
    assert_eq!(resolve_acp_mode_for_canonical("default", &claude_choices), "default");
    assert_eq!(resolve_acp_mode_for_canonical("accept-edits", &claude_choices), "acceptEdits");
    assert_eq!(resolve_acp_mode_for_canonical("auto", &claude_choices), "bypassPermissions");

    // Codex-style choices
    let codex_choices = vec![
        make_choice("ask"),
        make_choice("auto_edits"),
        make_choice("full-access"),
    ];
    assert_eq!(resolve_acp_mode_for_canonical("default", &codex_choices), "ask");
    assert_eq!(resolve_acp_mode_for_canonical("accept-edits", &codex_choices), "auto_edits");
    assert_eq!(resolve_acp_mode_for_canonical("auto", &codex_choices), "full-access");
}

#[tokio::test]
async fn test_subagent_live_turn_snapshot_and_throttled_checkpoint_persistence() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_subagent_live.py");
    let script = r####"import json, sys, time

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"protocolVersion": 1, "agentCapabilities": {}}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-sub-live-1"}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        updates = [
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-steps",
                "title": "update_steps",
                "rawInput": {
                    "steps": json.dumps([
                        {"title": "排查后端链路", "status": "done"},
                        {"title": "补齐实时快照", "status": "in_progress"}
                    ], ensure_ascii=False)
                }
            },
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-focus",
                "title": "update_focus",
                "rawInput": {"focus": "正在写入 live_snapshot"}
            },
            {
                "sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": "**检查子线程状态**\n准备补充快照接口。"}
            },
            {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-edit",
                "title": "edit_file",
                "rawInput": {"Path": "/repo/src-tauri/src/acp/client.rs"}
            },
        ]
        for u in updates:
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"sessionId": "sess-sub-live-1", "update": u}
            }) + "\n")
            sys.stdout.flush()
        # Hold turn open long enough for mid-run snapshot query + initial 3s throttled checkpoint
        time.sleep(3.6)
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-sub-live-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "子任务执行完毕。"}
                }
            }
        }) + "\n")
        sys.stdout.flush()
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"####;
    std::fs::write(&script_path, script).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(dir.path().join("keel-data")).unwrap());
    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec!["-u".into(), script_path.to_string_lossy().to_string()],
            env: HashMap::from([("PYTHONUNBUFFERED".into(), "1".into())]),
        },
    );
    store.update_settings(settings).unwrap();

    let tid = "sub-live-progress-1";
    let mut sub_thread = store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some(tid.into()),
            slug: "live-worker".into(),
            repo: "global".into(),
            ..Default::default()
        })
        .unwrap();
    sub_thread.thread_source = Some("subagent".into());
    sub_thread.delegated_status = Some("running".into());
    sub_thread.stream = vec![StreamItem::User {
        id: "u-init".into(),
        time: "12:00".into(),
        text: "执行长耗时任务".into(),
        mention: None,
        attachments: Vec::new(),
    }];
    store.save_thread(&sub_thread).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink));

    let router_run = router.clone();
    let cwd_str = dir.path().to_string_lossy().to_string();
    let run_handle = tokio::spawn(async move {
        router_run
            .send_prompt(AcpPromptRequest {
                thread_id: tid.to_string(),
                engine: EngineId::Cdx,
                text: "执行长耗时任务".to_string(),
                mention: None,
                cwd: Some(cwd_str),
                agent_handle: None,
                custom_agent_id: None,
                attachments: Vec::new(),
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
            })
            .await
    });

    // 1. Poll briefly for active mid-run in-memory snapshot (`get_live_turn_snapshot`)
    let mut observed_snap = None;
    for _ in 0..40 {
        if let Some(snap) = router.get_live_turn_snapshot(tid).await {
            if snap.total_tool_calls >= 1 && !snap.plan_entries.is_empty() {
                observed_snap = Some(snap);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let snap = observed_snap.expect("expected live mid-run snapshot with plan + tool call");
    assert_eq!(snap.thread_id, tid);
    assert_eq!(snap.total_tool_calls, 1);
    assert_eq!(snap.plan_entries.len(), 2);
    assert_eq!(snap.focus_text.as_deref(), Some("正在写入 live_snapshot"));
    assert!(snap.thought.contains("检查子线程状态"));
    assert!(snap
        .recent_tool_events
        .iter()
        .any(|e| e.tool_name.as_deref() == Some("edit_file")));

    // 2. Wait for throttled 3s checkpoint to flush `"live-progress"` into SQLite `threads.stream_json`
    let mut observed_ckpt = false;
    for _ in 0..45 {
        if let Ok(Some(reloaded)) = store.get_thread(tid) {
            if reloaded.stream.iter().any(|item| {
                matches!(item, StreamItem::AutoSummary { id, headline, steps, .. }
                    if id == "live-progress"
                        && headline.contains("阶段 1/2")
                        && headline.contains("已执行 1 项操作")
                        && !steps.is_empty())
            }) {
                observed_ckpt = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        observed_ckpt,
        "expected throttled live-progress checkpoint persisted into threads.stream_json mid-run"
    );

    // 3. After turn completes, snapshot returns None and `"live-progress"` is stripped cleanly
    let resp = run_handle.await.unwrap().unwrap();
    match resp.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "子任务执行完毕。"),
        other => panic!("expected Assistant item, got {other:?}"),
    }
    assert!(router.get_live_turn_snapshot(tid).await.is_none());
    let final_thread = store.get_thread(tid).unwrap().unwrap();
    assert!(final_thread.stream.iter().all(|item| {
        !matches!(item, StreamItem::AutoSummary { id, .. } if id == "live-progress")
    }));
    assert_eq!(final_thread.stream.len(), 2);

    router.flush_background_tasks().await;
}

#[tokio::test]
async fn test_acp_streaming_sanitizes_synthetic_wake_turn_and_xml_tags() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_acp_xml_leak.py");
    let script = r####"
import json, sys

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-agy-leak", "version": "1.0"},
                "agentCapabilities": {"loadSession": False}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-leak-1"}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        # Simulate AGY Gemini 4 Neon failing to stop at end_of_turn and streaming a synthetic
        # next wake turn split across arbitrary chunk boundaries.
        chunks = [
            "已收到，主任务继续推进。",
            "\n",
            "us",
            "er\n<USER_",
            "REQUEST>\n[Keel Bot Standalone Conversation: 研发主管 (@chief)]\n",
            "[User Request]\n[系统唤醒 · 子任务进展回报]\n",
            "以下受委派的子任务线程有新进展，请审阅并决定下一步行动：\n",
            "当前仍有 2 个子任务未完结：@polish-todo-panel-ui (running)、@keel-visual-taste (running)。\n",
            "如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。\n",
            "</USER_REQUEST>\n<ADDITIONAL_",
            "METADATA>\nThe current local time is: 2026-12-16T17:13:34+08:00.\n</ADDITIONAL_METADATA>"
        ]
        for ch in chunks:
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-leak-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": ch}
                    }
                }
            }) + "\n")
            sys.stdout.flush()
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"####;
    std::fs::write(&script_path, script).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(dir.path().join("keel-data")).unwrap());
    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec!["-u".into(), script_path.to_string_lossy().to_string()],
            env: HashMap::from([("PYTHONUNBUFFERED".into(), "1".into())]),
        },
    );
    store.update_settings(settings).unwrap();

    let tid = "thread-xml-leak-guard";
    store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some(tid.into()),
            slug: "xml-leak-guard".into(),
            repo: "global".into(),
            ..Default::default()
        })
        .unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    let resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: tid.to_string(),
            engine: EngineId::Cdx,
            text: "排查泄漏问题".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    match &resp.assistant_item {
        StreamItem::Assistant { text, .. } => {
            assert_eq!(text, "已收到，主任务继续推进。");
        }
        other => panic!("expected Assistant item, got {other:?}"),
    }

    // Verify ZERO leaked XML tags or raw wake content were emitted in live streaming deltas
    let streamed_text: String = sink
        .snapshot()
        .into_iter()
        .filter(|(ev, p)| {
            ev == "acp:session_update"
                && p.get("kind").and_then(Value::as_str) == Some("text_delta")
        })
        .filter_map(|(_, p)| p.get("text").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert_eq!(streamed_text.trim(), "已收到，主任务继续推进。");
    assert!(!streamed_text.contains("<USER_REQUEST>"));
    assert!(!streamed_text.contains("</USER_REQUEST>"));
    assert!(!streamed_text.contains("<ADDITIONAL_METADATA>"));
    assert!(!streamed_text.contains("[系统唤醒 · "));
    assert!(!streamed_text.contains("[Keel Bot Standalone Conversation:"));

    // Persisted SQLite thread stream must also be 100% clean
    let persisted = store.get_thread(tid).unwrap().unwrap();
    let assistant_texts: Vec<&str> = persisted
        .stream
        .iter()
        .filter_map(|s| match s {
            StreamItem::Assistant { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant_texts, vec!["已收到，主任务继续推进。"]);

    router.flush_background_tasks().await;
}

#[tokio::test]
async fn test_acp_session_deduplicates_specialist_persona_across_turns() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_acp_persona_dedup.py");
    let script = r####"
import json, sys

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-dedup", "version": "1.0"},
                "agentCapabilities": {
                    "loadSession": False,
                    "_meta": {"antigravity": {"systemPrompt": {"append": True}}}
                }
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": "sess-dedup-1"}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        prompt_blocks = msg.get("params", {}).get("prompt", [])
        prompt_text = "".join(b.get("text", "") for b in prompt_blocks if b.get("type") == "text")
        has_spec = "[Keel Specialist:" in prompt_text
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "sess-dedup-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": f"has_spec={has_spec}"}
                }
            }
        }) + "\n")
        sys.stdout.flush()
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"####;
    std::fs::write(&script_path, script).unwrap();

    let store = Arc::new(MockStore::new());
    {
        let mut settings = store.settings.lock().unwrap();
        settings.acp_overrides.insert(
            "CDX".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Cdx,
                enabled: true,
                binary_path: python_bin.to_string_lossy().to_string(),
                extra_args: vec!["-u".into(), script_path.to_string_lossy().to_string()],
                env: HashMap::from([("PYTHONUNBUFFERED".into(), "1".into())]),
            },
        );
    }

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink));

    // Turn 1: persona natively injected via `systemPrompt.append` -> NOT duplicated in user prompt
    let r1 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "第一轮问题".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@reviewer".to_string()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match r1.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(text, "has_spec=False"),
        other => panic!("unexpected {other:?}"),
    }

    // Turn 2 (same session, unchanged persona): must STILL NOT repeat persona in user prompt!
    let r2 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "第二轮追问".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@reviewer".to_string()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match r2.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(
            text, "has_spec=False",
            "Turn 2 must not re-prepend identical persona boilerplate into user prompt"
        ),
        other => panic!("unexpected {other:?}"),
    }

    // Turn 3: if specialist instructions change mid-session, updated persona IS injected once
    {
        let mut agents = store.agents.lock().unwrap();
        agents[0].instructions = "Updated rule: enforce strict boundary sanitization.".to_string();
    }
    let r3 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "第三轮追问".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@reviewer".to_string()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match r3.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(
            text, "has_spec=True",
            "Changed persona must be injected once on the next turn"
        ),
        other => panic!("unexpected {other:?}"),
    }

    // Turn 4: after injecting the updated persona once, subsequent turns deduplicate again
    let r4 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Cdx,
            text: "第四轮追问".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@reviewer".to_string()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match r4.assistant_item {
        StreamItem::Assistant { text, .. } => assert_eq!(
            text, "has_spec=False",
            "Turn 4 must deduplicate the newly recorded persona fingerprint"
        ),
        other => panic!("unexpected {other:?}"),
    }

    router.flush_background_tasks().await;
}

#[tokio::test]
async fn test_acp_active_wait_extends_idle_timeout_for_in_flight_tool_and_native_subagent() {
    let dir = tempfile::tempdir().unwrap();
    let cancel_marker = dir.path().join("cancel_after_tool.txt");
    let script_path = dir.path().join("mock_active_wait_acp.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys, time

MARKER = {marker:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

session_id = "active-wait-sess"

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {{}}

    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": 1,
                "agentCapabilities": {{"sessionCapabilities": {{"close": {{}}}}}},
                "agentInfo": {{"name": "Mock Active Wait ACP", "version": "1.0.0"}}
            }}
        }})
    elif method == "session/new":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"sessionId": session_id}}}})
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        if "LONG_TOOL" in text:
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-build-1",
                        "title": "run_command",
                        "status": "running",
                        "rawInput": {{"CommandLine": "cargo test"}}
                    }}
                }}
            }})
            # Duplicate in_progress update for the same toolCallId must stay deduplicated
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-build-1",
                        "title": "run_command",
                        "status": "in_progress"
                    }}
                }}
            }})
            time.sleep(0.42)
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-build-1",
                        "title": "run_command",
                        "status": "completed",
                        "rawOutput": {{"exitCode": 0}}
                    }}
                }}
            }})
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": "long-tool-ok"}}
                    }}
                }}
            }})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{"stopReason": "end_turn"}}}})
        elif "ASYNC_SUBAGENT" in text:
            # Launch Antigravity-style background invoke_subagent returning conversationId immediately,
            # then wait silently longer than base idle_timeout before subagent replies and parent finishes.
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-sub-1",
                        "title": "invoke_subagent",
                        "status": "running",
                        "rawInput": {{"Role": "独立四维红线 Code Review", "Prompt": "Review diff"}}
                    }}
                }}
            }})
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-sub-1",
                        "status": "completed",
                        "rawOutput": {{"conversationId": "conv-review-1"}}
                    }}
                }}
            }})
            time.sleep(0.42)
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "agent_message_chunk",
                        "content": {{"type": "text", "text": "subagent-review-ok"}}
                    }}
                }}
            }})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{"stopReason": "end_turn"}}}})
        elif "HANG_AFTER_FINISHED_TOOL" in text:
            # Emit tool_call + duplicate in_progress + completed, then hang silently with zero active work.
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-done-1",
                        "title": "read_file",
                        "status": "running"
                    }}
                }}
            }})
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-done-1",
                        "status": "in_progress"
                    }}
                }}
            }})
            send({{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {{
                    "sessionId": session_id,
                    "update": {{
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-done-1",
                        "status": "completed"
                    }}
                }}
            }})
            while True:
                next_msg = recv_line()
                if next_msg is None:
                    break
                if next_msg.get("method") == "session/cancel":
                    with open(MARKER, "w") as f:
                        f.write("CANCELLED")
                    break
            break
    elif method == "session/cancel":
        with open(MARKER, "w") as f:
            f.write("CANCELLED")
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{}}}})
        break
"#,
        marker = cancel_marker.to_string_lossy().to_string()
    );
    std::fs::write(&script_path, script).unwrap();

    let store = Arc::new(MockStore::new());
    let sink = Arc::new(RecordingEventSink::new());
    let pending_perms = Arc::new(RwLock::new(HashMap::new()));

    let client = AcpStdioClient::spawn_and_handshake(
        AcpLaunchConfig {
            session_id: "sess-active-wait".to_string(),
            thread_id: "thread-active-wait".to_string(),
            engine: EngineId::Agy,
            binary: "python3".to_string(),
            args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
            cwd: dir.path().to_string_lossy().to_string(),
            mcp_url: None,
            bridge_binary: None,
            resume_acp_session_id: None,
            handshake_timeout: Duration::from_secs(10),
            initial_config_overrides: Vec::new(),
        },
        store,
        sink,
        pending_perms,
    )
    .await
    .unwrap();

    // Base idle timeout = 240ms; extended active-wait ceiling = 720ms.
    let base_idle = Duration::from_millis(240);

    // 1. In-flight long-running tool silent for 420ms (> 240ms) MUST succeed while process is alive.
    let long_tool = client
        .prompt_with_images("LONG_TOOL", &[], None, base_idle)
        .await
        .expect("in-flight long-running tool must extend past base idle timeout");
    assert_eq!(long_tool.text, "long-tool-ok");

    // 2. Async invoke_subagent silent wait for 420ms (> 240ms) MUST succeed while process is alive.
    let async_sub = client
        .prompt_with_images("ASYNC_SUBAGENT", &[], None, base_idle)
        .await
        .expect("active async native subagent wait must extend past base idle timeout");
    assert_eq!(async_sub.text, "subagent-review-ok");

    // 3. After a normal tool completes (even with duplicate in_progress frames), hanging silently
    //    MUST time out around base idle timeout (240ms), NOT wait for the 720ms extended ceiling.
    let hang_started = std::time::Instant::now();
    let err = client
        .prompt_with_images("HANG_AFTER_FINISHED_TOOL", &[], None, base_idle)
        .await
        .expect_err("hung turn with no running tools or subagents must time out on schedule");
    let hang_elapsed = hang_started.elapsed();
    assert!(
        err.to_string().contains("idle timed out"),
        "expected 'idle timed out' error, got: {err}"
    );
    assert!(
        hang_elapsed < Duration::from_millis(550),
        "completed tool must not leak active wait window; elapsed={hang_elapsed:?}"
    );

    let mut saw_cancel = false;
    for _ in 0..40 {
        if cancel_marker.exists()
            && std::fs::read_to_string(&cancel_marker).unwrap_or_default() == "CANCELLED"
        {
            saw_cancel = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        saw_cancel,
        "session/cancel must be sent when hung turn times out after tool completion"
    );

    let _ = client.close("test_done").await;
}

#[tokio::test]
async fn test_acp_active_wait_detects_process_exit_fast_and_enforces_extended_ceiling() {
    let dir = tempfile::tempdir().unwrap();

    // Case 1: ACP process crashes mid-subagent wait (stdout closes) -> immediate failure (<800ms)
    let crash_script = dir.path().join("mock_crash_during_subagent.py");
    std::fs::write(
        &crash_script,
        r#"#!/usr/bin/env python3
import json, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

session_id = "crash-sess"
for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": session_id}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-sub-crash",
                    "title": "invoke_subagent",
                    "status": "running"
                }
            }
        })
        time.sleep(0.04)
        sys.exit(42)
"#,
    )
    .unwrap();

    let client_crash = AcpStdioClient::spawn_and_handshake(
        AcpLaunchConfig {
            session_id: "sess-crash".to_string(),
            thread_id: "thread-crash".to_string(),
            engine: EngineId::Agy,
            binary: "python3".to_string(),
            args: vec![crash_script.to_string_lossy().to_string()],
            env: HashMap::new(),
            cwd: dir.path().to_string_lossy().to_string(),
            mcp_url: None,
            bridge_binary: None,
            resume_acp_session_id: None,
            handshake_timeout: Duration::from_secs(10),
            initial_config_overrides: Vec::new(),
        },
        Arc::new(MockStore::new()),
        Arc::new(RecordingEventSink::new()),
        Arc::new(RwLock::new(HashMap::new())),
    )
    .await
    .unwrap();

    let crash_started = std::time::Instant::now();
    let crash_err = client_crash
        .prompt_with_images("TRIGGER_CRASH", &[], None, Duration::from_secs(3))
        .await
        .expect_err("crashed ACP child during active subagent wait must fail immediately");
    assert!(
        crash_started.elapsed() < Duration::from_millis(800),
        "process crash must be detected immediately instead of waiting for idle ceiling: elapsed={:?}",
        crash_started.elapsed()
    );
    assert!(
        !crash_err.to_string().contains("idle timed out"),
        "process crash must not be misclassified as idle timeout: {crash_err}"
    );
    assert!(client_crash.is_closed());

    // Case 2: ACP child exits while a grandchild inherits stdout (no EOF yet) -> liveness poll
    //         still catches exit promptly with exit code rather than waiting for 6s ceiling.
    #[cfg(unix)]
    {
        let leak_script = dir.path().join("mock_exit_leaked_stdout.py");
        std::fs::write(
            &leak_script,
            r#"#!/usr/bin/env python3
import json, subprocess, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

session_id = "leak-sess"
for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": session_id}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-leak",
                    "title": "run_command",
                    "status": "running"
                }
            }
        })
        subprocess.Popen(["sleep", "3"], close_fds=False)
        time.sleep(0.03)
        sys.exit(17)
"#,
        )
        .unwrap();

        let client_leak = AcpStdioClient::spawn_and_handshake(
            AcpLaunchConfig {
                session_id: "sess-leak".to_string(),
                thread_id: "thread-leak".to_string(),
                engine: EngineId::Agy,
                binary: "python3".to_string(),
                args: vec![leak_script.to_string_lossy().to_string()],
                env: HashMap::new(),
                cwd: dir.path().to_string_lossy().to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(10),
                initial_config_overrides: Vec::new(),
            },
            Arc::new(MockStore::new()),
            Arc::new(RecordingEventSink::new()),
            Arc::new(RwLock::new(HashMap::new())),
        )
        .await
        .unwrap();

        let leak_started = std::time::Instant::now();
        let leak_err = client_leak
            .prompt_with_images("TRIGGER_LEAK_EXIT", &[], None, Duration::from_secs(2))
            .await
            .expect_err("exited ACP child with leaked stdout FD must fail promptly via try_wait");
        assert!(
            leak_started.elapsed() < Duration::from_millis(1200),
            "try_wait liveness check must catch exited child well before base/extended timeout: elapsed={:?}",
            leak_started.elapsed()
        );
        let classified = resilience::classify_acp_error(&leak_err.to_string(), None, None, false);
        assert!(
            matches!(
                classified.kind,
                resilience::AcpTurnErrorKind::ProcessCrashed {
                    exit_code: Some(17),
                    ..
                }
            ),
            "expected ProcessCrashed(exit_code=17), got: {classified:?} (raw={leak_err})"
        );
    }

    // Case 3: Truly deadlocked active tool with live process MUST still stop at extended ceiling (3x).
    let deadlock_marker = dir.path().join("deadlock_cancel.txt");
    let deadlock_script = dir.path().join("mock_deadlock_tool.py");
    std::fs::write(
        &deadlock_script,
        format!(
            r#"#!/usr/bin/env python3
import json, sys

MARKER = {marker:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

session_id = "deadlock-sess"
for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"protocolVersion": 1, "agentCapabilities": {{}}}}}})
    elif method == "session/new":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"sessionId": session_id}}}})
    elif method == "session/prompt":
        send({{
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {{
                "sessionId": session_id,
                "update": {{
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-deadlock",
                    "title": "run_command",
                    "status": "running"
                }}
            }}
        }})
    elif method == "session/cancel":
        with open(MARKER, "w") as f:
            f.write("CANCELLED")
        break
"#,
            marker = deadlock_marker.to_string_lossy().to_string()
        ),
    )
    .unwrap();

    let client_deadlock = AcpStdioClient::spawn_and_handshake(
        AcpLaunchConfig {
            session_id: "sess-deadlock".to_string(),
            thread_id: "thread-deadlock".to_string(),
            engine: EngineId::Agy,
            binary: "python3".to_string(),
            args: vec![deadlock_script.to_string_lossy().to_string()],
            env: HashMap::new(),
            cwd: dir.path().to_string_lossy().to_string(),
            mcp_url: None,
            bridge_binary: None,
            resume_acp_session_id: None,
            handshake_timeout: Duration::from_secs(10),
            initial_config_overrides: Vec::new(),
        },
        Arc::new(MockStore::new()),
        Arc::new(RecordingEventSink::new()),
        Arc::new(RwLock::new(HashMap::new())),
    )
    .await
    .unwrap();

    let base_idle = Duration::from_millis(120);
    let deadlock_started = std::time::Instant::now();
    let deadlock_err = client_deadlock
        .prompt_with_images("DEADLOCK_TOOL", &[], None, base_idle)
        .await
        .expect_err("deadlocked active tool must still time out at extended ceiling");
    let deadlock_elapsed = deadlock_started.elapsed();
    assert!(
        deadlock_err.to_string().contains("idle timed out"),
        "expected idle timeout at active-wait ceiling, got: {deadlock_err}"
    );
    assert!(
        deadlock_elapsed >= Duration::from_millis(320),
        "active tool must be granted full 3x active-wait ceiling (~360ms), elapsed={deadlock_elapsed:?}"
    );

    let mut saw_cancel = false;
    for _ in 0..40 {
        if deadlock_marker.exists()
            && std::fs::read_to_string(&deadlock_marker).unwrap_or_default() == "CANCELLED"
        {
            saw_cancel = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        saw_cancel,
        "session/cancel must be sent when extended active-wait ceiling expires"
    );

    let _ = client_deadlock.close("test_done").await;
}

#[tokio::test]
async fn test_acp_active_wait_out_of_order_anon_rejected_and_manage_subagents_no_leak() {
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_edge_active_wait.py");
    std::fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

session_id = "edge-active-wait-sess"
for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": session_id}})
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        if "OUT_OF_ORDER_AND_ANON_AND_REJECTED" in text:
            # 1. Out-of-order terminal BEFORE late in_progress for tc-ooo
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-ooo",
                        "title": "run_command",
                        "status": "completed"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-ooo",
                        "title": "run_command",
                        "status": "running"
                    }
                }
            })
            # 2. Keyed tool + anonymous progress tool_call_update (no toolCallId) + keyed completion
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-keyed",
                        "title": "run_command",
                        "status": "running"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "title": "run_command",
                        "status": "in_progress"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-keyed",
                        "status": "succeeded"
                    }
                }
            })
            # 3. Rejected invoke_subagent must clear in_flight AND not register async subagent
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-rej",
                        "title": "invoke_subagent",
                        "status": "running"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-rej",
                        "status": "rejected"
                    }
                }
            })
            # 4. Async invoke_subagent returning plain-text conversationId, then killed by
            #    manage_subagents whose completed update omits rawInput, plus a duplicate
            #    completed frame for the killed invoke_subagent.
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-sub-plain",
                        "title": "invoke_subagent",
                        "status": "running"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-sub-plain",
                        "status": "completed",
                        "content": {"type": "text", "text": "Subagent launched (conversationId: conv-plain-1)."}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tc-kill-1",
                        "title": "manage_subagents",
                        "status": "running",
                        "rawInput": {"Action": "kill", "ConversationIds": ["conv-plain-1"]}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-kill-1",
                        "status": "completed"
                    }
                }
            })
            # Duplicate completed frame for tc-sub-plain must not re-register the killed subagent
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tc-sub-plain",
                        "status": "completed",
                        "content": {"type": "text", "text": "Subagent launched (conversationId: conv-plain-1)."}
                    }
                }
            })
            # Now hang silently: zero active tools or subagents should remain!
    elif method == "session/cancel":
        break
"#,
    )
    .unwrap();

    let client = AcpStdioClient::spawn_and_handshake(
        AcpLaunchConfig {
            session_id: "sess-edge-wait".to_string(),
            thread_id: "thread-edge-wait".to_string(),
            engine: EngineId::Agy,
            binary: "python3".to_string(),
            args: vec![script_path.to_string_lossy().to_string()],
            env: HashMap::new(),
            cwd: dir.path().to_string_lossy().to_string(),
            mcp_url: None,
            bridge_binary: None,
            resume_acp_session_id: None,
            handshake_timeout: Duration::from_secs(10),
            initial_config_overrides: Vec::new(),
        },
        Arc::new(MockStore::new()),
        Arc::new(RecordingEventSink::new()),
        Arc::new(RwLock::new(HashMap::new())),
    )
    .await
    .unwrap();

    // Base idle = 240ms, extended 3x ceiling = 720ms.
    // Because all out-of-order / anonymous / rejected / killed-subagent states must drain to zero,
    // hanging silently MUST time out around base idle (~240ms), NOT wait for 720ms.
    let started = std::time::Instant::now();
    let err = client
        .prompt_with_images(
            "OUT_OF_ORDER_AND_ANON_AND_REJECTED",
            &[],
            None,
            Duration::from_millis(240),
        )
        .await
        .expect_err("zero active work after edge-case events must time out at base idle");
    let elapsed = started.elapsed();
    assert!(
        err.to_string().contains("idle timed out"),
        "expected base idle timeout, got: {err}"
    );
    assert!(
        elapsed < Duration::from_millis(550),
        "out-of-order/anon/rejected/killed-subagent events must not leak active wait window; elapsed={elapsed:?}"
    );

    // Also verify stdout-EOF synthetic RPC error classifies deterministically as ProcessCrashed.
    let eof_classified = resilience::classify_acp_error(
        "ACP RPC 'session/prompt' error (-32000): ACP process closed stdout unexpectedly",
        None,
        None,
        false,
    );
    assert!(
        matches!(
            eof_classified.kind,
            resilience::AcpTurnErrorKind::ProcessCrashed { .. }
        ),
        "expected ProcessCrashed for unexpected stdout close, got: {eof_classified:?}"
    );

    let _ = client.close("test_done").await;
}

#[tokio::test]
async fn test_bot_standalone_chat_engine_switch_evicts_old_session_isolates_model_and_preserves_soul_memory() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::store::Store::open_in_dir(dir.path().to_path_buf()).unwrap());

    // Write Bot SOUL.md and MEMORY.md on disk under <data_dir>/bots/chief/
    let bot_dir = dir.path().join("bots").join("chief");
    std::fs::create_dir_all(&bot_dir).unwrap();
    std::fs::write(bot_dir.join("SOUL.md"), "SOUL_SENTINEL_CHIEF: strict persona").unwrap();
    std::fs::write(bot_dir.join("MEMORY.md"), "MEMORY_SENTINEL_CHIEF: remember context").unwrap();

    // Mock ACP stdio server parameterized by MOCK_ENGINE env var
    let script_path = dir.path().join("mock_acp_bot_switch.py");
    let script = r####"
import json, os, sys

engine_tag = os.environ.get("MOCK_ENGINE", "CLAUDE")
if engine_tag == "CLAUDE":
    cur_model = "claude-bot-default"
    cur_effort = "high"
    models = [
        {"value": "claude-bot-default", "name": "Claude Bot Default"},
        {"value": "claude-user-picked", "name": "Claude User Picked"},
    ]
    efforts = [
        {"value": "low", "name": "Low"},
        {"value": "high", "name": "High"},
    ]
else:
    cur_model = "deepseek-chat"
    cur_effort = ""
    models = [
        {"value": "deepseek-chat", "name": "DeepSeek Chat"},
        {"value": "deepseek-reasoner", "name": "DeepSeek Reasoner"},
    ]
    efforts = []

bad_override = False
session_id = f"sess-{engine_tag.lower()}-1"

def current_options():
    opts = [{
        "id": "model",
        "name": "Model",
        "category": "model",
        "currentValue": cur_model,
        "options": models,
    }]
    if efforts:
        opts.append({
            "id": "effort",
            "name": "Effort",
            "category": "effort",
            "currentValue": cur_effort,
            "options": efforts,
        })
    return opts

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": f"mock-{engine_tag.lower()}", "version": "1.0"},
                "agentCapabilities": {"loadSession": False}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": session_id,
                "configOptions": current_options(),
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/set_config_option":
        params = msg.get("params", {})
        cid = params.get("configId")
        val = params.get("value")
        if cid == "model":
            if any(m["value"] == val for m in models):
                cur_model = val
            else:
                bad_override = True
        elif cid == "effort":
            if any(e["value"] == val for e in efforts):
                cur_effort = val
            else:
                bad_override = True
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"configOptions": current_options()}
        }) + "\n")
        sys.stdout.flush()
    elif method == "session/prompt":
        prompt_blocks = msg.get("params", {}).get("prompt", [])
        prompt_text = "".join(b.get("text", "") for b in prompt_blocks if b.get("type") == "text")
        has_bot_hdr = "[Keel Bot Standalone Conversation:" in prompt_text
        has_soul = "SOUL_SENTINEL_CHIEF" in prompt_text
        has_mem = "MEMORY_SENTINEL_CHIEF" in prompt_text
        has_handoff = "跨引擎上下文交接" in prompt_text or "Engine Handoff" in prompt_text or "handoff" in prompt_text.lower()
        reply = (
            f"engine={engine_tag}|model={cur_model}|effort={cur_effort}|"
            f"has_bot_hdr={has_bot_hdr}|has_soul={has_soul}|has_mem={has_mem}|"
            f"has_handoff={has_handoff}|bad_override={bad_override}"
        )
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply}
                }
            }
        }) + "\n")
        sys.stdout.flush()
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"stopReason": "end_turn"}
        }) + "\n")
        sys.stdout.flush()
"####;
    std::fs::write(&script_path, script).unwrap();

    // Configure settings with data_dir pointing at temp store dir + CLAUDE & PI mock overrides
    let mut settings = store.get_settings().unwrap();
    settings.data_dir = dir.path().to_string_lossy().to_string();
    for (eng_key, eng_id) in [("CLAUDE", EngineId::Claude), ("PI", EngineId::Pi)] {
        settings.acp_overrides.insert(
            eng_key.to_string(),
            AcpEngineOverride {
                engine_id: eng_id,
                enabled: true,
                binary_path: python_bin.to_string_lossy().to_string(),
                extra_args: vec!["-u".into(), script_path.to_string_lossy().to_string()],
                env: HashMap::from([
                    ("PYTHONUNBUFFERED".into(), "1".into()),
                    ("MOCK_ENGINE".into(), eng_key.into()),
                ]),
            },
        );
    }
    store.update_settings(settings).unwrap();

    // Register Bot `@chief` with default engine CLAUDE, model `claude-bot-default`, effort `high`
    store
        .upsert_shared_bot(crate::types::UpsertSharedBotRequest {
            id: Some("bot-chief".into()),
            name: "研发主管".into(),
            handle: "@chief".into(),
            description: Some("Purpose: 总控调度\nInstructions: 严格遵守人设".into()),
            host_node_id: None,
            host_node_name: None,
            engine: "CLAUDE".into(),
            model_id: Some("claude-bot-default".into()),
            effort: Some("high".into()),
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: Some("bot-chat-chief".into()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })
        .unwrap();

    let bot_thread = ProjectRun {
        id: "bot-chat-chief".into(),
        slug: "研发主管 (@chief)".into(),
        title_source: Some("user".into()),
        repo: "global".into(),
        project_state: "chat".into(),
        ambient: "emerald".into(),
        selected_worker_id: String::new(),
        active_file_idx: 0,
        pr_number: None,
        pr_url: None,
        worktree_path: None,
        branch_name: None,
        acp_session_id: None,
        acp_engine: Some(EngineId::Claude),
        parent_thread_id: None,
        thread_source: Some("bot".into()),
        delegated_role: None,
        delegated_status: None,
        delegated_engine: None,
        delegated_model: None,
        delegated_effort: None,
        delegated_agent_handle: Some("@chief".into()),
        linked_todo_id: None,
        linked_todo_seq: None,
        pending_question: None,
        tests_label: "—".into(),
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
    };
    store.save_thread(&bot_thread).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink));

    // 1. Initial Bot turn on default engine CLAUDE -> applies bot default model/effort + SOUL.md/MEMORY.md
    let r1 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "bot-chat-chief".into(),
            engine: EngineId::Claude,
            text: "第一轮在默认引擎对话".into(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@chief".into()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match &r1.assistant_item {
        StreamItem::Assistant { engine, text, .. } => {
            assert_eq!(*engine, EngineId::Claude);
            assert!(text.contains("engine=CLAUDE"), "r1={text}");
            assert!(text.contains("model=claude-bot-default"), "r1={text}");
            assert!(text.contains("effort=high"), "r1={text}");
            assert!(text.contains("has_bot_hdr=True"), "r1={text}");
            assert!(text.contains("has_soul=True"), "r1={text}");
            assert!(text.contains("has_mem=True"), "r1={text}");
            assert!(text.contains("has_handoff=False"), "r1={text}");
            assert!(text.contains("bad_override=False"), "r1={text}");
        }
        other => panic!("unexpected r1: {other:?}"),
    }

    // 2. Same-engine manual model switch via `set_session_config` -> Turn 2 with model_override=None
    //    must keep `claude-user-picked` instead of snapping back to `claude-bot-default`!
    router
        .set_session_config(crate::acp::config::SetAcpConfigRequest {
            engine: EngineId::Claude,
            thread_id: Some("bot-chat-chief".into()),
            cwd: Some(dir.path().to_string_lossy().to_string()),
            config_id: "model".into(),
            value: "claude-user-picked".into(),
        })
        .await
        .unwrap();
    let r2 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "bot-chat-chief".into(),
            engine: EngineId::Claude,
            text: "同引擎切模型后追问".into(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@chief".into()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match &r2.assistant_item {
        StreamItem::Assistant { engine, text, .. } => {
            assert_eq!(*engine, EngineId::Claude);
            assert!(text.contains("model=claude-user-picked"), "r2={text}");
            assert!(
                text.contains("has_soul=False"),
                "reused session should dedup persona: r2={text}"
            );
        }
        other => panic!("unexpected r2: {other:?}"),
    }

    // 3. Cross-engine switch in Bot standalone chat from CLAUDE -> PI:
    //    - Must NOT reuse old CLAUDE session; must evict & close old CLAUDE session.
    //    - Must NOT leak CLAUDE's `claude-bot-default` / `high` onto PI.
    //    - Must inject Bot persona (`SOUL.md` + `MEMORY.md`) AND cross-engine handoff summary.
    let r3 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "bot-chat-chief".into(),
            engine: EngineId::Pi,
            text: "现在切到 Pi 引擎继续回答".into(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@chief".into()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match &r3.assistant_item {
        StreamItem::Assistant { engine, text, .. } => {
            assert_eq!(*engine, EngineId::Pi);
            assert!(text.contains("engine=PI"), "r3={text}");
            assert!(text.contains("model=deepseek-chat"), "r3={text}");
            assert!(text.contains("has_bot_hdr=True"), "r3={text}");
            assert!(
                text.contains("has_soul=True"),
                "PI session must receive SOUL.md: r3={text}"
            );
            assert!(
                text.contains("has_mem=True"),
                "PI session must receive MEMORY.md: r3={text}"
            );
            assert!(
                text.contains("has_handoff=True"),
                "PI session must receive handoff context: r3={text}"
            );
            assert!(
                text.contains("bad_override=False"),
                "must never leak CLAUDE model/effort onto PI: r3={text}"
            );
        }
        other => panic!("unexpected r3: {other:?}"),
    }

    // Verify old CLAUDE session was evicted and only PI session remains active for this thread
    let live_for_thread: Vec<AcpSessionInfo> = router
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.thread_id == "bot-chat-chief" && s.status != "closed")
        .collect();
    assert_eq!(live_for_thread.len(), 1, "live_for_thread={live_for_thread:?}");
    assert_eq!(live_for_thread[0].engine, EngineId::Pi);

    // Verify persisted thread binding & active_session_context_with_handle both report PI (not CLAUDE)
    let saved_thread = store.get_thread("bot-chat-chief").unwrap().unwrap();
    assert_eq!(saved_thread.acp_engine, Some(EngineId::Pi));
    let ctx_after_switch = router
        .active_session_context_with_handle("bot-chat-chief", None, Some("@chief"))
        .await;
    assert_eq!(ctx_after_switch.engine, Some(EngineId::Pi));
    assert_eq!(ctx_after_switch.active_model.as_deref(), Some("deepseek-chat"));
    assert_eq!(ctx_after_switch.active_effort, None);

    // 4. Subsequent turn on PI with explicit model override (`deepseek-reasoner`) reuses PI session
    //    and respects the chosen model cleanly
    let r4 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "bot-chat-chief".into(),
            engine: EngineId::Pi,
            text: "用 deepseek-reasoner 继续".into(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: Some("@chief".into()),
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: Some("deepseek-reasoner".into()),
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    match &r4.assistant_item {
        StreamItem::Assistant { engine, text, .. } => {
            assert_eq!(*engine, EngineId::Pi);
            assert!(text.contains("engine=PI"), "r4={text}");
            assert!(text.contains("model=deepseek-reasoner"), "r4={text}");
            assert!(
                text.contains("has_soul=False"),
                "reused PI session should dedup persona: r4={text}"
            );
            assert!(text.contains("bad_override=False"), "r4={text}");
        }
        other => panic!("unexpected r4: {other:?}"),
    }

    router.close_thread_sessions("bot-chat-chief").await;
    router.flush_background_tasks().await;
}

#[test]
fn test_agy_pool_key_routing_and_arg_rewriting() {
    let base_thread = ProjectRun {
        id: "thr-base".to_string(),
        slug: "base".to_string(),
        title_source: None,
        repo: "keel".to_string(),
        project_state: "ready".to_string(),
        ambient: "emerald".to_string(),
        selected_worker_id: String::new(),
        active_file_idx: 0,
        pr_number: None,
        pr_url: None,
        worktree_path: None,
        branch_name: Some("main".to_string()),
        acp_session_id: None,
        acp_engine: Some(EngineId::Agy),
        parent_thread_id: None,
        thread_source: None,
        delegated_role: None,
        delegated_status: None,
        delegated_engine: None,
        delegated_model: None,
        delegated_effort: None,
        delegated_agent_handle: None,
        linked_todo_id: None,
        linked_todo_seq: None,
        pending_question: None,
        tests_label: String::new(),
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
        stream: Vec::new(),
    };

    // Main repo & free space -> default pool
    assert_eq!(
        agy_env::resolve_agy_pool_key("/Users/dev/keel", Some(&base_thread)),
        agy_env::DEFAULT_AGY_POOL_KEY
    );
    assert_eq!(
        agy_env::resolve_agy_pool_key("/Users/dev", None),
        agy_env::DEFAULT_AGY_POOL_KEY
    );
    // Lookalike directory name that is NOT an exact `.keel-worktrees` path segment -> default pool
    assert_eq!(
        agy_env::resolve_agy_pool_key("/Users/dev/code/my.keel-worktrees-backup/repo", None),
        agy_env::DEFAULT_AGY_POOL_KEY
    );
    // `..` segments escaping `.keel-worktrees` back to main repo must NOT be treated as worktree
    assert!(!agy_env::is_worktree_path(
        "/Users/dev/keel/.keel-worktrees/wt1/../.."
    ));
    assert!(!agy_env::is_worktree_path(
        r"C:\code\keel\.keel-worktrees\wt1\..\.."
    ));
    assert!(agy_env::is_worktree_path(
        "/Users/dev/keel/.keel-worktrees/wt1/../wt2"
    ));

    // Safe worktree removal guard rejects roots, empty repo/wt, bare `~`, `.`/`..`, repo itself, and repo ancestors
    assert!(!agy_env::is_safe_worktree_removal_target("", "/Users/dev/keel/.keel-worktrees/wt1"));
    assert!(!agy_env::is_safe_worktree_removal_target("   ", "/Users/dev"));
    assert!(!agy_env::is_safe_worktree_removal_target("/Users/dev/keel", "/"));
    assert!(!agy_env::is_safe_worktree_removal_target("/Users/dev/keel", ""));
    assert!(!agy_env::is_safe_worktree_removal_target("/Users/dev/keel", "."));
    assert!(!agy_env::is_safe_worktree_removal_target("/Users/dev/keel", ".."));
    assert!(!agy_env::is_safe_worktree_removal_target("~/code/keel", "~"));
    assert!(!agy_env::is_safe_worktree_removal_target("/Users/dev/keel", "/Users/dev/keel"));
    assert!(!agy_env::is_safe_worktree_removal_target("/Users/dev/keel", "/Users/dev"));
    assert_eq!(
        agy_env::resolve_safe_worktree_removal_target("/Users/dev/keel", ".keel-worktrees/wt1"),
        Some(PathBuf::from("/Users/dev/keel/.keel-worktrees/wt1"))
    );
    assert!(agy_env::is_safe_worktree_removal_target(
        "/Users/dev/keel",
        "/Users/dev/keel/.keel-worktrees/keel-fix-1"
    ));
    assert!(agy_env::is_safe_worktree_removal_target(
        "/Users/dev/keel",
        "/tmp/custom-wt/sub-1"
    ));
    // Bare `~` expands to home dir
    if let Some(home) = dirs::home_dir() {
        assert_eq!(registry::expand_tilde("~"), home);
    }

    // Worktree paths across Unix, nested subdir, relative, and Windows separators -> worktrees pool
    for wt in [
        "/Users/dev/keel/.keel-worktrees/keel-fix-1",
        "/Users/dev/keel/.keel-worktrees/keel-fix-1/src-tauri",
        ".keel-worktrees/keel-fix-2",
        r"C:\code\keel\.keel-worktrees\keel-fix-3",
    ] {
        assert!(agy_env::is_worktree_path(wt), "expected worktree path: {wt}");
        assert_eq!(
            agy_env::resolve_agy_pool_key(wt, None),
            agy_env::WORKTREE_AGY_POOL_KEY,
            "path={wt}"
        );
    }

    // Delegated shared-cwd subagent (no branch_name, main repo cwd) -> default pool
    let mut shared_sub = base_thread.clone();
    shared_sub.parent_thread_id = Some("thr-base".to_string());
    shared_sub.thread_source = Some("subagent".to_string());
    shared_sub.worktree_path = Some("/Users/dev/keel".to_string());
    shared_sub.branch_name = None;
    assert_eq!(
        agy_env::resolve_agy_pool_key("/Users/dev/keel", Some(&shared_sub)),
        agy_env::DEFAULT_AGY_POOL_KEY
    );

    // Delegated worktree subagent (even with custom non-`.keel-worktrees` worktree path) -> worktrees pool
    let mut isolated_sub = shared_sub.clone();
    isolated_sub.worktree_path = Some("/tmp/custom-wt/sub-1".to_string());
    isolated_sub.branch_name = Some("keel/sub-1".to_string());
    assert_eq!(
        agy_env::resolve_agy_pool_key("/tmp/custom-wt/sub-1", Some(&isolated_sub)),
        agy_env::WORKTREE_AGY_POOL_KEY
    );

    // Arg rewriting updates `--app-data-dir` / `--gemini-dir` for target pool without touching non-AGY mocks
    let tmp = tempfile::tempdir().unwrap();
    let keel_dir = tmp.path().join("keel");
    let gemini_dir = tmp.path().join("gemini");
    let def_env = agy_env::compute_agy_app_data_env_with_gemini_dir(
        &keel_dir,
        &gemini_dir,
        agy_env::DEFAULT_AGY_POOL_KEY,
    );
    let wt_env = agy_env::compute_agy_app_data_env_with_gemini_dir(
        &keel_dir,
        &gemini_dir,
        agy_env::WORKTREE_AGY_POOL_KEY,
    );
    let mut base_args = vec!["acp".to_string()];
    assert!(agy_env::inject_agy_isolated_args(&mut base_args, &def_env));
    let rewritten = agy_env::rewrite_agy_isolated_args(&base_args, &wt_env);
    assert_eq!(
        rewritten,
        vec![
            "acp".to_string(),
            "--gemini-dir".to_string(),
            wt_env.gemini_dir.to_string_lossy().to_string(),
            "--app-data-dir".to_string(),
            wt_env.app_data_dir_arg.clone(),
        ]
    );
    let eq_args = vec![
        "acp".to_string(),
        "--gemini_dir=/old".to_string(),
        "--app-data-dir=/old-data".to_string(),
    ];
    let rewritten_eq = agy_env::rewrite_agy_isolated_args(&eq_args, &wt_env);
    assert_eq!(
        rewritten_eq,
        vec![
            "acp".to_string(),
            format!("--gemini_dir={}", wt_env.gemini_dir.to_string_lossy()),
            format!("--app-data-dir={}", wt_env.app_data_dir_arg),
        ]
    );
    // Non-AGY override args (e.g. python3 mock script) stay untouched
    let mock_args = vec!["/tmp/mock_acp.py".to_string()];
    assert_eq!(
        agy_env::rewrite_agy_isolated_args(&mock_args, &wt_env),
        mock_args
    );

    // Worktree pool falls back to default pool's OAuth token when ~/.gemini/antigravity-cli lacks one
    let default_prepared = agy_env::prepare_agy_app_data_dir_with_gemini_dir(
        &keel_dir,
        &gemini_dir,
        agy_env::DEFAULT_AGY_POOL_KEY,
    )
    .unwrap();
    std::fs::write(
        default_prepared.app_data_dir_abs.join("antigravity-oauth-token"),
        "default-pool-oauth-token",
    )
    .unwrap();
    let wt_prepared = agy_env::prepare_agy_app_data_dir_with_gemini_dir(
        &keel_dir,
        &gemini_dir,
        agy_env::WORKTREE_AGY_POOL_KEY,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(wt_prepared.app_data_dir_abs.join("antigravity-oauth-token"))
            .unwrap(),
        "default-pool-oauth-token"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = std::fs::metadata(&wt_prepared.app_data_dir_abs)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "isolated pool dir should be mode 0700");
    }
}

#[test]
fn test_compute_cache_hit_rate_and_resolve_total_input_tokens_boundaries() {
    use crate::acp::client::{
        compute_cache_hit_rate, compute_cache_hit_rate_for_usage, resolve_total_input_tokens,
    };
    use crate::acp::protocol::{parse_prompt_usage, ParsedUsage};

    // 1. Real AGY multi-step turn where cached_read <= input AND total = input + output + cached_read
    //    Old heuristic falsely reported 97.7%; true denominator is 283718 + 277304 = 561022 -> 49.4%.
    let agy_multistep = ParsedUsage {
        input_tokens: Some(283_718),
        output_tokens: Some(1_564),
        cached_read_tokens: Some(277_304),
        cached_write_tokens: Some(0),
        thought_tokens: Some(1_009),
        total_tokens: Some(562_586),
        ..Default::default()
    };
    assert_eq!(resolve_total_input_tokens(&agy_multistep), Some(561_022));
    assert_eq!(compute_cache_hit_rate_for_usage(&agy_multistep), Some(49.4));

    // 2. Real AGY steady-state cached turn (cached_read >> input)
    let agy_cached = ParsedUsage {
        input_tokens: Some(2_349),
        output_tokens: Some(835),
        cached_read_tokens: Some(282_420),
        cached_write_tokens: Some(0),
        thought_tokens: Some(474),
        total_tokens: Some(285_604),
        ..Default::default()
    };
    assert_eq!(resolve_total_input_tokens(&agy_cached), Some(284_769));
    assert_eq!(compute_cache_hit_rate_for_usage(&agy_cached), Some(99.2));

    // 3. Real AGY cold miss (0% hit)
    let agy_cold = ParsedUsage {
        input_tokens: Some(20_742),
        output_tokens: Some(23),
        cached_read_tokens: Some(0),
        cached_write_tokens: Some(0),
        thought_tokens: Some(21),
        total_tokens: Some(20_765),
        ..Default::default()
    };
    assert_eq!(resolve_total_input_tokens(&agy_cold), Some(20_742));
    assert_eq!(compute_cache_hit_rate_for_usage(&agy_cold), Some(0.0));

    // 4. 100% cache hit where uncached input == 0 and cached_read > 0
    assert_eq!(compute_cache_hit_rate(Some(0), Some(50_000)), Some(100.0));
    let full_hit = ParsedUsage {
        input_tokens: Some(0),
        output_tokens: Some(100),
        cached_read_tokens: Some(50_000),
        total_tokens: Some(50_100),
        ..Default::default()
    };
    assert_eq!(resolve_total_input_tokens(&full_hit), Some(50_000));
    assert_eq!(compute_cache_hit_rate_for_usage(&full_hit), Some(100.0));

    // 5. Zero total input or missing fields -> None (never NaN / div-by-zero)
    assert_eq!(compute_cache_hit_rate(Some(0), Some(0)), None);
    assert_eq!(compute_cache_hit_rate(None, Some(1000)), None);
    assert_eq!(compute_cache_hit_rate(Some(1000), None), None);
    assert_eq!(
        compute_cache_hit_rate_for_usage(&ParsedUsage {
            input_tokens: Some(0),
            cached_read_tokens: Some(0),
            ..Default::default()
        }),
        None
    );

    // 6. OpenAI / Codex inclusive payload (with `cached_input_tokens` alias)
    let codex_usage = parse_prompt_usage(&json!({
        "usage": {
            "input_tokens": 10_000,
            "output_tokens": 250,
            "cached_input_tokens": 8_200,
            "total_tokens": 10_250
        }
    }))
    .unwrap();
    assert_eq!(codex_usage.cached_read_tokens, Some(8_200));
    assert_eq!(resolve_total_input_tokens(&codex_usage), Some(10_000));
    assert_eq!(compute_cache_hit_rate_for_usage(&codex_usage), Some(82.0));

    // 7. Anthropic native payload without `total_tokens` where cached_read + cached_write > input
    let anthropic_no_total = ParsedUsage {
        input_tokens: Some(3_000),
        output_tokens: Some(200),
        cached_read_tokens: Some(2_000),
        cached_write_tokens: Some(5_000),
        total_tokens: None,
        ..Default::default()
    };
    assert_eq!(resolve_total_input_tokens(&anthropic_no_total), Some(10_000));
    assert_eq!(
        compute_cache_hit_rate_for_usage(&anthropic_no_total),
        Some(20.0)
    );

    // 8. Guard against unrelated cumulative session `total_tokens` on an inclusive turn
    let cumulative_total = ParsedUsage {
        input_tokens: Some(10_000),
        output_tokens: Some(200),
        cached_read_tokens: Some(8_000),
        total_tokens: Some(1_000_000),
        ..Default::default()
    };
    assert_eq!(resolve_total_input_tokens(&cumulative_total), Some(10_000));
    assert_eq!(
        compute_cache_hit_rate_for_usage(&cumulative_total),
        Some(80.0)
    );
}

#[tokio::test]
async fn test_agy_daemon_worktree_pool_isolation_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("repo");
    let wt1_dir = repo_dir.join(".keel-worktrees").join("keel-wt-alpha");
    let wt2_dir = repo_dir.join(".keel-worktrees").join("keel-wt-beta");
    let keel_data_dir = dir.path().join("keel-data");
    std::fs::create_dir_all(&wt1_dir).unwrap();
    std::fs::create_dir_all(&wt2_dir).unwrap();
    std::fs::create_dir_all(&keel_data_dir).unwrap();

    let script_path = dir.path().join("mock_agy_pool_isolation.py");
    let script = r#"#!/usr/bin/env python3
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def recv_line():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)

counter = 0
active_workspaces = []
sessions = {}

while True:
    msg = recv_line()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"close": {}, "resume": {}, "fork": {}}
                },
                "agentInfo": {"name": "Mock AGY Pool Isolation", "version": "1.0.0"}
            }
        })
    elif method == "session/new":
        counter += 1
        sid = f"pool-sess-{counter}"
        cwd = (msg.get("params") or {}).get("cwd") or ""
        if cwd and cwd not in active_workspaces:
            active_workspaces.append(cwd)
        sessions[sid] = {"cwd": cwd}
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid}})
    elif method == "session/fork":
        counter += 1
        sid = f"pool-fork-{counter}"
        cwd = (msg.get("params") or {}).get("cwd") or ""
        if cwd and cwd not in active_workspaces:
            active_workspaces.append(cwd)
        sessions[sid] = {"cwd": cwd}
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": sid}})
    elif method == "session/prompt":
        params = msg.get("params") or {}
        sid = params.get("sessionId")
        text = f"pid={os.getpid()}|proc_cwd={os.getcwd()}|workspaces={','.join(active_workspaces)}"
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": text}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "stopReason": "end_turn",
                "usage": {
                    "inputTokens": 2000,
                    "outputTokens": 50,
                    "cachedReadTokens": 198000,
                    "cachedWriteTokens": 0,
                    "totalTokens": 200050
                }
            }
        })
    elif method == "session/close":
        sid = (msg.get("params") or {}).get("sessionId")
        sessions.pop(sid, None)
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
"#;
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let store = Arc::new(MockStore::new());
    {
        let mut s = store.settings.lock().unwrap();
        s.data_dir = keel_data_dir.to_string_lossy().to_string();
    }
    store.set_override(
        EngineId::Agy,
        "python3".to_string(),
        vec![script_path.to_string_lossy().to_string()],
    );

    let base = store.get_thread("thread-1").unwrap().unwrap();
    let mut sub1 = base.clone();
    sub1.id = "sub-wt-1".to_string();
    sub1.parent_thread_id = Some("thread-1".to_string());
    sub1.thread_source = Some("subagent".to_string());
    sub1.worktree_path = Some(wt1_dir.to_string_lossy().to_string());
    sub1.branch_name = Some("keel/wt-alpha".to_string());
    store.save_thread(&sub1).unwrap();

    let mut sub2 = base.clone();
    sub2.id = "sub-wt-2".to_string();
    sub2.parent_thread_id = Some("thread-1".to_string());
    sub2.thread_source = Some("subagent".to_string());
    sub2.worktree_path = Some(wt2_dir.to_string_lossy().to_string());
    sub2.branch_name = Some("keel/wt-beta".to_string());
    store.save_thread(&sub2).unwrap();

    let mut sub_fork = base.clone();
    sub_fork.id = "sub-wt-fork".to_string();
    sub_fork.worktree_path = Some(wt1_dir.to_string_lossy().to_string());
    store.save_thread(&sub_fork).unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    // 1. Start main thread in main repo -> lands on `"default"` pool
    let main_r1 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Agy,
            text: "Main turn 1".to_string(),
            mention: None,
            cwd: Some(repo_dir.to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    let main_t1 = match &main_r1.assistant_item {
        StreamItem::Assistant { text, metrics, .. } => {
            assert_eq!(metrics.as_ref().and_then(|m| m.cache_hit_rate), Some(99.0));
            text.clone()
        }
        other => panic!("unexpected {other:?}"),
    };

    let def_status = router
        .get_agy_daemon_status_for_pool(agy_env::DEFAULT_AGY_POOL_KEY)
        .await;
    assert!(def_status.running);
    let default_pid = def_status.pid.expect("default daemon PID");
    assert!(def_status.app_data_dir.ends_with("default"));
    assert!(main_t1.contains(&format!("pid={default_pid}")));
    assert!(
        !router
            .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
            .await
            .running,
        "worktrees daemon should stay lazily unspawned until a worktree session starts"
    );

    // 2. Spawn 2 concurrent worktree subagents -> BOTH share ONE isolated `"worktrees"` daemon
    //    with a distinct PID and app_data_dir from `"default"`
    let (wt_r1, wt_r2) = tokio::join!(
        router.send_prompt(AcpPromptRequest {
            thread_id: "sub-wt-1".to_string(),
            engine: EngineId::Agy,
            text: "Worktree 1".to_string(),
            mention: None,
            cwd: Some(wt1_dir.to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        }),
        router.send_prompt(AcpPromptRequest {
            thread_id: "sub-wt-2".to_string(),
            engine: EngineId::Agy,
            text: "Worktree 2".to_string(),
            mention: None,
            cwd: Some(wt2_dir.to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
    );
    let wt_r1 = wt_r1.unwrap();
    let wt_r2 = wt_r2.unwrap();

    let wt_t1 = match &wt_r1.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };
    let wt_t2 = match &wt_r2.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };

    let wt_status = router
        .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
        .await;
    assert!(wt_status.running);
    let wt_pid = wt_status.pid.expect("worktrees daemon PID");
    assert_ne!(
        wt_pid, default_pid,
        "worktrees pool MUST run in a separate OS daemon process from default pool"
    );
    assert!(wt_status.app_data_dir.ends_with("worktrees"));
    assert_eq!(wt_status.active_sessions, 2);
    assert!(wt_t1.contains(&format!("pid={wt_pid}")), "wt_t1={wt_t1}");
    assert!(wt_t2.contains(&format!("pid={wt_pid}")), "wt_t2={wt_t2}");
    // Worktrees daemon OS process cwd must NOT be pinned to an ephemeral `.keel-worktrees/*` leaf dir
    assert!(
        !wt_t1.contains(&format!("proc_cwd={}", wt1_dir.display()))
            && !wt_t1.contains(&format!("proc_cwd={}", wt2_dir.display())),
        "worktrees daemon process cwd must not pin ephemeral worktree: {wt_t1}"
    );
    // Aggregated status reports primary default PID and total active sessions across both pools (1 + 2)
    let agg_status = router.get_agy_daemon_status().await;
    assert!(agg_status.running);
    assert_eq!(agg_status.pid, Some(default_pid));
    assert_eq!(agg_status.active_sessions, 3);

    // 3. Config probe, title generation & fork on a worktree thread MUST stay inside `"worktrees"` pool
    let _ = router
        .get_engine_config_options(
            EngineId::Agy,
            Some("sub-wt-1".to_string()),
            Some(wt1_dir.to_string_lossy().to_string()),
            true,
        )
        .await
        .unwrap();
    let _ = router
        .summarize_thread_title(SummarizeThreadTitleRequest {
            thread_id: "sub-wt-1".to_string(),
            engine: Some(EngineId::Agy),
            custom_agent_id: None,
            cwd: Some(wt1_dir.to_string_lossy().to_string()),
            user_message: Some("Fix cache isolation".to_string()),
            assistant_reply: Some("Done".to_string()),
            attachment_names: Vec::new(),
            force: true,
        })
        .await
        .unwrap();
    let forked = router.fork_session("sub-wt-1", "sub-wt-fork").await.unwrap();
    assert_eq!(forked.pid, Some(wt_pid));

    // Root path guard: `close_sessions_for_cwd("/")` MUST refuse and close 0 sessions
    assert_eq!(router.close_sessions_for_cwd("/").await, 0);
    assert_eq!(router.get_agy_daemon_status().await.active_sessions, 4);

    // Symlink canonicalization guard: symlink alias pointing to main repo or its parent MUST be rejected
    #[cfg(unix)]
    {
        let symlink_repo = dir.path().join("repo-alias");
        std::os::unix::fs::symlink(&repo_dir, &symlink_repo).unwrap();
        assert!(
            agy_env::resolve_safe_worktree_removal_target_async(
                &repo_dir.to_string_lossy(),
                &symlink_repo.to_string_lossy(),
            )
            .await
            .is_none(),
            "symlink aliasing main repo must be rejected as a worktree removal target"
        );
        let symlink_parent = dir.path().join("parent-alias");
        std::os::unix::fs::symlink(dir.path(), &symlink_parent).unwrap();
        assert!(
            agy_env::resolve_safe_worktree_removal_target_async(
                &repo_dir.to_string_lossy(),
                &symlink_parent.to_string_lossy(),
            )
            .await
            .is_none(),
            "symlink aliasing repo ancestor must be rejected as a worktree removal target"
        );
    }

    // 4. Main thread turn 2 MUST still see ZERO `.keel-worktrees/` contamination in `"default"` daemon
    let main_r2 = router
        .send_prompt(AcpPromptRequest {
            thread_id: "thread-1".to_string(),
            engine: EngineId::Agy,
            text: "Main turn 2".to_string(),
            mention: None,
            cwd: Some(repo_dir.to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    let main_t2 = match &main_r2.assistant_item {
        StreamItem::Assistant { text, .. } => text.clone(),
        other => panic!("unexpected {other:?}"),
    };
    assert!(main_t2.contains(&format!("pid={default_pid}")));
    assert!(
        !main_t2.contains(".keel-worktrees"),
        "default daemon workspaces MUST NOT be polluted by worktrees: {main_t2}"
    );

    // 5. Removing wt1 closes wt1's sessions (sub-wt-1 + forked) while wt2 & worktrees daemon stay alive
    let closed_wt1 = router
        .close_sessions_for_cwd(&wt1_dir.to_string_lossy())
        .await;
    assert_eq!(closed_wt1, 2);
    let wt_after_wt1 = router
        .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
        .await;
    assert!(wt_after_wt1.running);
    assert_eq!(wt_after_wt1.active_sessions, 1);

    // 6. Removing wt2 closes the last worktree session AND tears down the now-idle `"worktrees"` daemon,
    //    leaving the `"default"` daemon warm and completely untouched!
    let closed_wt2 = router
        .close_sessions_for_cwd(&wt2_dir.to_string_lossy())
        .await;
    assert_eq!(closed_wt2, 1);
    let wt_after_wt2 = router
        .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
        .await;
    assert!(
        !wt_after_wt2.running,
        "idle worktrees daemon should tear down once last worktree is cleaned up"
    );
    assert_eq!(wt_after_wt2.active_sessions, 0);

    let def_still_warm = router
        .get_agy_daemon_status_for_pool(agy_env::DEFAULT_AGY_POOL_KEY)
        .await;
    assert!(def_still_warm.running);
    assert_eq!(def_still_warm.pid, Some(default_pid));
    assert_eq!(def_still_warm.active_sessions, 1);

    // 6b. Custom non-`.keel-worktrees` worktree thread routed to `"worktrees"` pool is ALSO
    //     cleaned up & releases idle `"worktrees"` daemon on `close_sessions_for_cwd`, AND
    //     in-flight `DaemonOpGuard` lease prevents `shutdown_agy_pool_if_idle` from killing it mid-op!
    let custom_wt_dir = dir.path().join("external-wt-gamma");
    std::fs::create_dir_all(&custom_wt_dir).unwrap();
    let mut sub_custom = base.clone();
    sub_custom.id = "sub-wt-custom".to_string();
    sub_custom.parent_thread_id = Some("thread-1".to_string());
    sub_custom.thread_source = Some("subagent".to_string());
    sub_custom.worktree_path = Some(custom_wt_dir.to_string_lossy().to_string());
    sub_custom.branch_name = Some("keel/custom-gamma".to_string());
    store.save_thread(&sub_custom).unwrap();

    let custom_resp = router
        .send_prompt(AcpPromptRequest {
            thread_id: "sub-wt-custom".to_string(),
            engine: EngineId::Agy,
            text: "Custom worktree".to_string(),
            mention: None,
            cwd: Some(custom_wt_dir.to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    let wt_custom_status = router
        .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
        .await;
    assert!(wt_custom_status.running);
    assert_ne!(wt_custom_status.pid, Some(default_pid));

    // Acquire an in-flight op guard on `"worktrees"`, close the session, and verify
    // `shutdown_agy_pool_if_idle` refuses to tear down while the lease is held!
    let wt_transport = router
        .agy_daemons
        .read()
        .await
        .get(agy_env::WORKTREE_AGY_POOL_KEY)
        .cloned()
        .expect("worktrees daemon present");
    let op_lease = wt_transport
        .try_acquire_op_guard()
        .expect("lease should succeed while alive");
    router.close_session(&custom_resp.session_id).await.unwrap();
    assert!(
        !router
            .shutdown_agy_pool_if_idle(agy_env::WORKTREE_AGY_POOL_KEY)
            .await,
        "shutdown_agy_pool_if_idle MUST NOT tear down daemon while a DaemonOpGuard lease is active"
    );
    assert!(
        router
            .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
            .await
            .running
    );
    drop(op_lease);
    // Once lease drops, idle teardown succeeds cleanly
    assert!(
        router
            .shutdown_agy_pool_if_idle(agy_env::WORKTREE_AGY_POOL_KEY)
            .await
    );
    assert!(
        !router
            .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
            .await
            .running
    );

    // Re-open custom worktree session and verify `close_sessions_for_cwd` detects the worktrees
    // transport even though its path does not contain `.keel-worktrees`
    let _ = router
        .send_prompt(AcpPromptRequest {
            thread_id: "sub-wt-custom".to_string(),
            engine: EngineId::Agy,
            text: "Custom worktree 2".to_string(),
            mention: None,
            cwd: Some(custom_wt_dir.to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    assert_eq!(
        router
            .close_sessions_for_cwd(&custom_wt_dir.to_string_lossy())
            .await,
        1
    );
    assert!(
        !router
            .get_agy_daemon_status_for_pool(agy_env::WORKTREE_AGY_POOL_KEY)
            .await
            .running,
        "custom worktree removal must also release idle worktrees daemon"
    );

    // 7. Synchronous exit teardown kills remaining default daemon process cleanly (no orphan PID)
    router.shutdown_daemons_sync();
    #[cfg(unix)]
    {
        let mut exited = false;
        for _ in 0..20 {
            let alive = std::process::Command::new("kill")
                .args(["-0", &default_pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !alive {
                exited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            exited,
            "default daemon PID {default_pid} should terminate after shutdown_daemons_sync"
        );
    }
    router.shutdown_daemons().await;
    assert!(!router.get_agy_daemon_status().await.running);
    assert!(router.list_sessions().await.is_empty());
}

#[test]
fn test_pi_startup_info_notify_mode_and_error_helpers() {
    use crate::acp::client::{
        engine_uses_modes_for_execution_mode, extract_pi_notify_level, extract_startup_info_meta,
        extract_stop_reason_error, filter_pending_startup_info, sanitize_debug_log_line,
        StartupInfoFilter,
    };
    use crate::acp::config::{AcpConfigChoice, AcpConfigOption};
    use serde_json::json;

    let banner = "pi v1.9.0\n---\n\n## Skills\n- /Users/u/.pi/agent/skills/demo/SKILL.md\n\n## Prompts\n- /review\n";
    let new_res = json!({
        "sessionId": "pi-s1",
        "_meta": {
            "piAcp": {
                "startupInfo": banner
            }
        }
    });
    assert_eq!(
        extract_startup_info_meta(&new_res).as_deref(),
        Some(banner)
    );
    assert_eq!(
        extract_startup_info_meta(&json!({ "_meta": { "piAcp": { "startupInfo": null } } })),
        None
    );
    assert_eq!(
        extract_startup_info_meta(&json!({ "_meta": { "piAcp": { "startupInfo": "   " } } })),
        None
    );

    assert_eq!(
        extract_pi_notify_level(&json!({ "_meta": { "piAcp": { "notify": { "level": "warning" } } } })),
        Some("warning")
    );
    assert_eq!(
        extract_pi_notify_level(&json!({ "_meta": { "piAcp": { "notify": { "level": "error" } } } })),
        Some("error")
    );
    assert_eq!(extract_pi_notify_level(&json!({})), None);

    // 1. Exact & CRLF match drops and clears pending
    let mut pending = Some(banner.to_string());
    assert_eq!(
        filter_pending_startup_info(&mut pending, banner, true),
        StartupInfoFilter::Dropped
    );
    assert!(pending.is_none());

    let mut pending_crlf = Some(banner.to_string());
    let crlf_banner = banner.replace('\n', "\r\n");
    assert_eq!(
        filter_pending_startup_info(&mut pending_crlf, &crlf_banner, true),
        StartupInfoFilter::Dropped
    );
    assert!(pending_crlf.is_none());

    // 2. Leading prefix match strips banner and retains real reply text
    let mut pending_prefix = Some(banner.to_string());
    let combined = format!("{banner}\nDeepSeek reply");
    assert_eq!(
        filter_pending_startup_info(&mut pending_prefix, &combined, true),
        StartupInfoFilter::StrippedPrefix("DeepSeek reply".to_string())
    );
    assert!(pending_prefix.is_none());

    // 3. Off-turn mismatch (`clear_on_mismatch=false`) preserves pending for Turn 1 race defense
    let mut pending_off_turn = Some(banner.to_string());
    assert_eq!(
        filter_pending_startup_info(&mut pending_off_turn, "stray extension text", false),
        StartupInfoFilter::PassThrough
    );
    assert!(pending_off_turn.is_some());

    // 4. In-turn mismatch (`clear_on_mismatch=true`) clears pending so later legitimate echoes pass
    assert_eq!(
        filter_pending_startup_info(&mut pending_off_turn, "Real assistant output", true),
        StartupInfoFilter::PassThrough
    );
    assert!(pending_off_turn.is_none());
    assert_eq!(
        filter_pending_startup_info(&mut pending_off_turn, banner, true),
        StartupInfoFilter::PassThrough
    );

    // 4b. Edge cases: empty expected, blank chunk, no-trailing-newline inline collision, UTF-8 multibyte
    let mut empty_expected = Some("   ".to_string());
    assert_eq!(
        filter_pending_startup_info(&mut empty_expected, "\nhello", true),
        StartupInfoFilter::PassThrough
    );
    assert!(empty_expected.is_none());

    let mut blank_chunk_pending = Some(banner.to_string());
    assert_eq!(
        filter_pending_startup_info(&mut blank_chunk_pending, "  \n\t ", true),
        StartupInfoFilter::PassThrough
    );
    assert!(blank_chunk_pending.is_some());

    let mut inline_expected = Some("pi v1.9.0".to_string());
    assert_eq!(
        filter_pending_startup_info(&mut inline_expected, "pi v1.9.0 is currently installed", true),
        StartupInfoFilter::PassThrough
    );
    assert!(inline_expected.is_none());

    let utf8_banner = "pi v1.9.0\n---\n## 技能\n- 中文技能条目\n";
    let mut utf8_pending = Some(utf8_banner.to_string());
    assert_eq!(
        filter_pending_startup_info(&mut utf8_pending, &format!("{utf8_banner}\n中文正文回复"), true),
        StartupInfoFilter::StrippedPrefix("中文正文回复".to_string())
    );
    assert!(utf8_pending.is_none());

    // 5. Execution-mode guard for Pi (modes = thinking levels unless explicit `category == "mode"`)
    let pi_opts = vec![
        AcpConfigOption {
            id: "model".to_string(),
            name: "Model".to_string(),
            category: "model".to_string(),
            current_value: "acme-gateway/provider-a/deepseek-flash".to_string(),
            options: vec![AcpConfigChoice {
                value: "acme-gateway/provider-a/deepseek-flash".to_string(),
                name: "DeepSeek Flash".to_string(),
                description: None,
            }],
        },
        AcpConfigOption {
            id: "thought_level".to_string(),
            name: "Thinking".to_string(),
            category: "effort".to_string(),
            current_value: "high".to_string(),
            options: vec![AcpConfigChoice {
                value: "high".to_string(),
                name: "Thinking: high".to_string(),
                description: None,
            }],
        },
    ];
    assert!(!engine_uses_modes_for_execution_mode(EngineId::Pi, &pi_opts));
    assert!(engine_uses_modes_for_execution_mode(EngineId::Agy, &pi_opts));
    assert!(engine_uses_modes_for_execution_mode(
        EngineId::Claude,
        &pi_opts
    ));
    let mut pi_opts_with_mode = pi_opts.clone();
    pi_opts_with_mode.push(AcpConfigOption {
        id: "mode".to_string(),
        name: "Mode".to_string(),
        category: "mode".to_string(),
        current_value: "default".to_string(),
        options: Vec::new(),
    });
    assert!(engine_uses_modes_for_execution_mode(
        EngineId::Pi,
        &pi_opts_with_mode
    ));

    // 6. Explicit error stopReason normalization
    assert_eq!(
        extract_stop_reason_error(&json!({ "stopReason": "end_turn" })),
        None
    );
    assert_eq!(
        extract_stop_reason_error(&json!({ "stopReason": "cancelled" })),
        None
    );
    let err_msg = extract_stop_reason_error(&json!({
        "stopReason": "error",
        "errorMessage": "provider returned 502"
    }))
    .expect("expected error stopReason to surface");
    assert!(err_msg.contains("provider returned 502"), "err_msg={err_msg}");
    assert!(
        extract_stop_reason_error(&json!({ "stopReason": "failed" })).is_some()
    );
    let snake_err = extract_stop_reason_error(&json!({
        "stopReason": null,
        "stop_reason": "FAILED",
        "errorMessage": "",
        "error": { "message": "nested rpc failure" }
    }))
    .expect("expected snake_case FAILED stop_reason to surface past empty errorMessage");
    assert!(snake_err.contains("nested rpc failure"), "snake_err={snake_err}");

    // 7. Full ANSI / ECMA-48 stripping (CSI, 8-bit C1 CSI, OSC 8/0 BEL & ST, APC, 2-3 byte ESC) + secret redaction
    let fake_sk = ["sk-", "1234567890abcdefghijklmnop"].concat();
    let raw_noisy = format!(
        "\x1b[36mpi v1.9.0\x1b[0m \x1b]8;;https://pi.dev\x07docs\x1b]8;;\x07 \x1b]0;title\x1b\\\x1b_Gi=1;AAAA\x1b\\\x1b(B\x1b=\u{009b}31mwarn\u{009b}0m key={fake_sk}"
    );
    let sanitized = sanitize_debug_log_line(&raw_noisy);
    assert!(!sanitized.contains('\x1b'), "ESC leaked: {sanitized:?}");
    assert!(!sanitized.contains('\x07'), "BEL leaked: {sanitized:?}");
    assert!(!sanitized.contains('\u{009b}'), "C1 CSI leaked: {sanitized:?}");
    assert!(!sanitized.contains("]8;;"), "OSC 8 payload leaked: {sanitized:?}");
    assert!(!sanitized.contains("Gi=1"), "APC payload leaked: {sanitized:?}");
    assert!(
        !sanitized.contains(&fake_sk),
        "secret must be redacted: {sanitized}"
    );
    assert!(sanitized.contains("pi v1.9.0 docs warn"), "sanitized={sanitized:?}");
}

#[test]
fn test_pi_registry_default_env_and_resilience_capabilities() {
    use std::collections::HashSet;

    let settings = AppSettings::default();
    let running = HashSet::new();
    let resolved = registry::resolve_engine_sync(EngineId::Pi, &settings, &running);
    assert_eq!(
        resolved.spawn_env.get("PI_SKIP_VERSION_CHECK").map(String::as_str),
        Some("1"),
        "Pi should default PI_SKIP_VERSION_CHECK=1 to avoid synchronous npm view startup stalls"
    );

    // Explicit user override in settings wins over default
    let mut custom_settings = AppSettings::default();
    let mut custom_env = HashMap::new();
    custom_env.insert("PI_SKIP_VERSION_CHECK".to_string(), "".to_string());
    custom_settings.acp_overrides.insert(
        EngineId::Pi.as_str().to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Pi,
            binary_path: String::new(),
            extra_args: Vec::new(),
            env: custom_env,
            enabled: true,
        },
    );
    let resolved_custom = registry::resolve_engine_sync(EngineId::Pi, &custom_settings, &running);
    assert_eq!(
        resolved_custom
            .spawn_env
            .get("PI_SKIP_VERSION_CHECK")
            .map(String::as_str),
        Some("")
    );

    // Whitespace-padded user key must not be shadowed by a duplicate default key
    let mut padded_settings = AppSettings::default();
    let mut padded_env = HashMap::new();
    padded_env.insert(" PI_SKIP_VERSION_CHECK ".to_string(), "0".to_string());
    padded_settings.acp_overrides.insert(
        EngineId::Pi.as_str().to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Pi,
            binary_path: String::new(),
            extra_args: Vec::new(),
            env: padded_env,
            enabled: true,
        },
    );
    let resolved_padded = registry::resolve_engine_sync(EngineId::Pi, &padded_settings, &running);
    assert!(!resolved_padded.spawn_env.contains_key("PI_SKIP_VERSION_CHECK"));
    assert_eq!(
        resolved_padded
            .spawn_env
            .get(" PI_SKIP_VERSION_CHECK ")
            .map(String::as_str),
        Some("0")
    );

    // Pi must NOT advertise native execution set_mode (pi-acp maps modes to thinking levels)
    let caps = resilience::default_engine_capabilities(EngineId::Pi);
    assert!(!caps.supports_set_mode);

    // Pi auth detection should recognize ~/.pi/agent/models.json (never exposing apiKey) and DEEPSEEK_API_KEY
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(home.join(".pi/agent")).unwrap();
    let fake_pi_key = ["sk-", "1234567890abcdefghijklmnop"].concat();
    std::fs::write(
        home.join(".pi/agent/models.json"),
        format!(
            r#"{{"providers":{{"acme-gateway":{{"apiKey":"{fake_pi_key}","models":[{{"id":"provider-a/deepseek-flash"}}]}}}}}}"#
        ),
    )
    .unwrap();
    let outcome = resilience::detect_engine_auth_in_env(
        EngineId::Pi,
        &home,
        &data,
        &HashMap::new(),
        |_| false,
        false,
    );
    assert_eq!(
        outcome.status,
        resilience::EngineAuthStatus::Authenticated,
        "models.json should mark Pi authenticated: {outcome:?}"
    );
    let dbg_outcome = format!("{outcome:?}");
    assert!(
        !dbg_outcome.contains(&["sk-", "1234567890"].concat()),
        "auth probe must never read or leak models.json apiKey: {dbg_outcome}"
    );

    let empty_home = tmp.path().join("empty-home");
    std::fs::create_dir_all(&empty_home).unwrap();
    let env_outcome = resilience::detect_engine_auth_in_env(
        EngineId::Pi,
        &empty_home,
        &data,
        &HashMap::new(),
        |k| k == "DEEPSEEK_API_KEY",
        false,
    );
    assert_eq!(
        env_outcome.status,
        resilience::EngineAuthStatus::Authenticated
    );
}

#[tokio::test]
async fn test_pi_acp_banner_filtering_multislash_model_and_error_convergence() {
    use crate::acp::client::{AcpLaunchConfig, AcpStdioClient, SharedSessionCaches};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_pi_acp.py");
    let script = r###"#!/usr/bin/env python3
import json, os, sys, time

MODE = os.environ.get("MOCK_PI_MODE", "off_turn")
BANNER = "pi v1.9.0\n---\n\n## Skills\n- /tmp/skills/a/SKILL.md\n\n## Prompts\n- /review\n"
FFF_WARN = "(fff): Your cwd (/Users/demo) is too large. Indexing will take additional time."
MODEL_ID = "acme-gateway/provider-a/deepseek-flash"

# Emit noisy non-JSON ANSI stdout lines (including a fake secret) right on startup
sys.stdout.write("\x1b[36mpi v1.9.0 startup noise " + "sk-" + "1234567890abcdefghijklmnop\x1b[0m\n")
sys.stdout.write("## Skills\n- stray stdout line\n")
sys.stdout.flush()

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

set_mode_called = False
selected_model = "anthropic/claude-sonnet-4-5"
selected_effort = "high"

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "pi-acp", "version": "0.0.36"},
                "agentCapabilities": {
                    "loadSession": True,
                    "promptCapabilities": {"image": True},
                    "sessionCapabilities": {"fork": {}}
                }
            }
        })
    elif method == "session/fork":
        # Push early `pi-sess-fork` updates BEFORE the JSON-RPC response so stdout FIFO order
        # 100% guarantees they arrive prior to `fork_session` calling `register_session`.
        # Any bug that falls back to parent `default_slot` will misroute `fork-early-cmd` to parent!
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "pi-sess-fork",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "fork-early-cmd", "description": "early forked command"}
                    ]
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "pi-sess-fork",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": BANNER}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": "pi-sess-fork",
                "modes": {
                    "currentModeId": selected_effort,
                    "availableModes": [
                        {"id": "low", "name": "Thinking: low"},
                        {"id": "high", "name": "Thinking: high"},
                        {"id": "max", "name": "Thinking: max"}
                    ]
                },
                "configOptions": [
                    {
                        "type": "select",
                        "id": "model",
                        "category": "model",
                        "name": "Model",
                        "currentValue": selected_model,
                        "options": [
                            {"value": MODEL_ID, "name": "DeepSeek Flash"}
                        ]
                    },
                    {
                        "type": "select",
                        "id": "thought_level",
                        "category": "thought_level",
                        "name": "Thinking",
                        "currentValue": selected_effort,
                        "options": [
                            {"value": "low", "name": "Thinking: low"},
                            {"value": "high", "name": "Thinking: high"},
                            {"value": "max", "name": "Thinking: max"}
                        ]
                    }
                ],
                "_meta": {"piAcp": {"startupInfo": BANNER}}
            }
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessionId": "pi-sess-1",
                "modes": {
                    "currentModeId": selected_effort,
                    "availableModes": [
                        {"id": "low", "name": "Thinking: low"},
                        {"id": "high", "name": "Thinking: high"},
                        {"id": "max", "name": "Thinking: max"}
                    ]
                },
                "configOptions": [
                    {
                        "type": "select",
                        "id": "model",
                        "category": "model",
                        "name": "Model",
                        "currentValue": selected_model,
                        "options": [
                            {"value": "anthropic/claude-sonnet-4-5", "name": "Claude Sonnet"},
                            {"value": MODEL_ID, "name": "DeepSeek Flash"}
                        ]
                    },
                    {
                        "type": "select",
                        "id": "thought_level",
                        "category": "thought_level",
                        "name": "Thinking",
                        "currentValue": selected_effort,
                        "options": [
                            {"value": "low", "name": "Thinking: low"},
                            {"value": "high", "name": "Thinking: high"},
                            {"value": "max", "name": "Thinking: max"}
                        ]
                    }
                ],
                "_meta": {
                    "piAcp": {
                        "startupInfo": BANNER
                    }
                }
            }
        })
        if MODE == "off_turn":
            # Immediately push off-turn startup banner, fff warning, and stray thought
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "pi-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": BANNER}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "pi-sess-1",
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": FFF_WARN},
                        "_meta": {"piAcp": {"notify": {"level": "warning"}}}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "pi-sess-1",
                    "update": {
                        "sessionUpdate": "agent_thought_chunk",
                        "content": {"type": "text", "text": "stray off-turn thought"}
                    }
                }
            })
            # Also push legitimate off-turn control updates (`available_commands_update`,
            # `usage_update`, `config_option_update`) — these MUST still be preserved!
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "pi-sess-1",
                    "update": {
                        "sessionUpdate": "available_commands_update",
                        "availableCommands": [
                            {"name": "compact", "description": "Compact context"}
                        ]
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "pi-sess-1",
                    "update": {
                        "sessionUpdate": "usage_update",
                        "used": 1024,
                        "size": 1000000
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "pi-sess-1",
                    "update": {
                        "sessionUpdate": "config_option_update",
                        "configOptions": [
                            {
                                "type": "select",
                                "id": "model",
                                "category": "model",
                                "name": "Model",
                                "currentValue": selected_model,
                                "options": [
                                    {"value": "anthropic/claude-sonnet-4-5", "name": "Claude Sonnet"},
                                    {"value": MODEL_ID, "name": "DeepSeek Flash"}
                                ]
                            },
                            {
                                "type": "select",
                                "id": "thought_level",
                                "category": "thought_level",
                                "name": "Thinking",
                                "currentValue": selected_effort,
                                "options": [
                                    {"value": "low", "name": "Thinking: low"},
                                    {"value": "high", "name": "Thinking: high"},
                                    {"value": "max", "name": "Thinking: max"}
                                ]
                            }
                        ]
                    }
                }
            })
    elif method == "session/set_mode":
        set_mode_called = True
        selected_effort = "low"
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/set_config_option":
        cid = params.get("configId")
        val = params.get("value")
        if cid == "model":
            selected_model = val
        elif cid == "thought_level":
            selected_effort = val
        # Simulate pi-acp emitting current_mode_update with thinking level
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "pi-sess-1",
                "update": {
                    "sessionUpdate": "current_mode_update",
                    "currentModeId": selected_effort
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "configOptions": [
                    {
                        "type": "select",
                        "id": "model",
                        "category": "model",
                        "name": "Model",
                        "currentValue": selected_model,
                        "options": [
                            {"value": "anthropic/claude-sonnet-4-5", "name": "Claude Sonnet"},
                            {"value": MODEL_ID, "name": "DeepSeek Flash"}
                        ]
                    },
                    {
                        "type": "select",
                        "id": "thought_level",
                        "category": "thought_level",
                        "name": "Thinking",
                        "currentValue": selected_effort,
                        "options": [
                            {"value": "low", "name": "Thinking: low"},
                            {"value": "high", "name": "Thinking: high"},
                            {"value": "max", "name": "Thinking: max"}
                        ]
                    }
                ]
            }
        })
    elif method == "session/prompt":
        prompt_sid = params.get("sessionId") or "pi-sess-1"
        prompt_text = " ".join(
            b.get("text", "") for b in (params.get("prompt") or []) if b.get("type") == "text"
        )
        if MODE == "race_in_turn" and "TRIGGER_NORMAL" in prompt_text:
            # Simulate late announce() racing right after session/prompt began
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": prompt_sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": BANNER}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": prompt_sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": FFF_WARN},
                        "_meta": {"piAcp": {"notify": {"level": "warning"}}}
                    }
                }
            })
        if "TRIGGER_ECHO_BANNER" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": prompt_sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": BANNER}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        elif "TRIGGER_HANG" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": prompt_sid,
                    "update": {
                        "sessionUpdate": "agent_thought_chunk",
                        "content": {"type": "text", "text": "waiting-before-cancel"}
                    }
                }
            })
            time.sleep(2.0)
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled"}})
        elif "TRIGGER_RPC_ERROR" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32603, "message": "DeepSeek upstream 429 rate limited"}
            })
        elif "TRIGGER_STOP_ERROR" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"stopReason": "error", "errorMessage": "Model stream aborted upstream"}
            })
        elif "TRIGGER_CRASH" in prompt_text:
            sys.stderr.write("\x1b[31mfatal: pi child crashed with " + "sk-" + "9876543210abcdefghijklmnop\x1b[0m\n")
            sys.stderr.flush()
            os._exit(2)
        else:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": prompt_sid,
                    "update": {
                        "sessionUpdate": "agent_thought_chunk",
                        "content": {"type": "text", "text": "thinking-step"}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": prompt_sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {
                            "type": "text",
                            "text": f"OK model={selected_model} effort={selected_effort} set_mode={set_mode_called}"
                        }
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"###;
    std::fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();
    }

    let model_id = "acme-gateway/provider-a/deepseek-flash";

    // Phase A: off-turn announce() banner + fff warning + non-JSON ANSI stdout must NEVER leak before Turn 1
    {
        let store = Arc::new(MockStore::new());
        let sink = Arc::new(RecordingEventSink::new());
        let perms = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
        let mut env = HashMap::new();
        env.insert("MOCK_PI_MODE".to_string(), "off_turn".to_string());

        let client = AcpStdioClient::spawn_and_handshake_with_caches(
            AcpLaunchConfig {
                session_id: "pi-a".to_string(),
                thread_id: "thread-pi-a".to_string(),
                engine: EngineId::Pi,
                binary: "python3".to_string(),
                args: vec![script_path.to_string_lossy().to_string()],
                env,
                cwd: dir.path().to_string_lossy().to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(10),
                initial_config_overrides: vec![
                    ("model".to_string(), model_id.to_string()),
                    ("thought_level".to_string(), "high".to_string()),
                ],
            },
            Some("accept-edits".to_string()),
            None,
            Vec::new(),
            false,
            Vec::new(),
            store,
            sink.clone(),
            perms,
            SharedSessionCaches::default(),
        )
        .await
        .unwrap();

        // Give async stdout dispatcher a moment to process off-turn announce() updates
        tokio::time::sleep(Duration::from_millis(80)).await;

        let pre_turn_events = sink.snapshot();
        assert!(
            !pre_turn_events.iter().any(|(ev, p)| ev == "acp:session_update"
                && matches!(
                    p.get("kind").and_then(Value::as_str),
                    Some("text_delta") | Some("thought_delta")
                )),
            "off-turn startup banner / fff warning / thought must never emit before Turn 1: {pre_turn_events:?}"
        );
        // Legitimate off-turn control updates MUST still be preserved (available_commands, usage, config_options)
        assert!(
            client
                .get_available_commands()
                .await
                .iter()
                .any(|c| c.name == "compact"),
            "off-turn available_commands_update must be preserved"
        );
        assert!(
            pre_turn_events.iter().any(|(ev, p)| ev == "acp:commands_updated"
                && p.get("threadId").and_then(Value::as_str) == Some("thread-pi-a")),
            "off-turn acp:commands_updated event must reach frontend: {pre_turn_events:?}"
        );
        assert!(
            pre_turn_events.iter().any(|(ev, p)| ev == "acp:session_update"
                && p.get("kind").and_then(Value::as_str) == Some("usage")
                && p.get("metrics")
                    .and_then(|m| m.get("contextUsed"))
                    .and_then(Value::as_u64)
                    == Some(1024)),
            "off-turn usage_update must reach frontend without opening a text stream: {pre_turn_events:?}"
        );
        assert!(
            client
                .get_config_options()
                .await
                .iter()
                .any(|o| o.category == "model" && o.current_value == model_id),
            "off-turn config_option_update must preserve selected model"
        );
        // `current_mode` must remain None for Pi so execution mode updates cannot clobber thinking
        assert_eq!(client.get_current_mode().await, None);
        // Explicit `set_mode` on Pi must fail cleanly instead of mutating thinking level
        assert!(client.set_mode("accept-edits", Duration::from_secs(2)).await.is_err());

        let reply = client
            .prompt("TRIGGER_NORMAL", Some("Pi".to_string()), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(
            reply,
            format!("OK model={model_id} effort=high set_mode=False")
        );

        let all_events = sink.snapshot();
        let all_text: String = all_events
            .iter()
            .filter(|(ev, p)| {
                ev == "acp:session_update"
                    && p.get("kind").and_then(Value::as_str) == Some("text_delta")
            })
            .filter_map(|(_, p)| p.get("text").and_then(Value::as_str))
            .collect();
        assert!(!all_text.contains("pi v1.9.0"), "banner leaked: {all_text}");
        assert!(!all_text.contains("## Skills"), "skills leaked: {all_text}");
        assert!(!all_text.contains("(fff)"), "fff warning leaked: {all_text}");
        assert!(all_text.contains("OK model=acme-gateway/provider-a/deepseek-flash"));
        assert!(!client.is_busy());

        // Verify off-turn startupInfo was consumed cleanly during early_updates replay so
        // a later explicit user-requested echo of the banner text is NOT falsely stripped.
        let echoed = client
            .prompt(
                "TRIGGER_ECHO_BANNER",
                Some("Pi".to_string()),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert!(
            echoed.contains("pi v1.9.0"),
            "consumed startupInfo must not strip later legitimate echoes: {echoed}"
        );

        // Verify `fork_session` on Pi preserves `current_mode == None`, routes early `pi-sess-fork`
        // banner updates to the forked slot (never leaking to parent `sink`), and filters forked banners.
        let parent_events_before_fork = sink.snapshot().len();
        let fork_sink = Arc::new(RecordingEventSink::new());
        let forked = client
            .transport()
            .fork_session(
                &client.acp_session_id,
                "pi-a-fork".to_string(),
                "thread-pi-a-fork".to_string(),
                dir.path().to_string_lossy().to_string(),
                None,
                None,
                false,
                &[],
                Duration::from_secs(5),
                Arc::new(MockStore::new()),
                fork_sink.clone(),
                Arc::new(tokio::sync::RwLock::new(HashMap::new())),
                SharedSessionCaches::default(),
            )
            .await
            .unwrap();
        // Verify deterministic cross-session routing during `session/fork`:
        // `fork-early-cmd` arrived BEFORE `session/fork` response and MUST land ONLY on `forked`,
        // NEVER on parent `client` (`default_slot`), and early `BANNER` must be buffered & consumed.
        let parent_cmds = client.get_available_commands().await;
        assert!(
            !parent_cmds.iter().any(|c| c.name == "fork-early-cmd"),
            "forked session's early update must never misroute to parent default_slot: {parent_cmds:?}"
        );
        let forked_cmds = forked.get_available_commands().await;
        assert!(
            forked_cmds.iter().any(|c| c.name == "fork-early-cmd"),
            "forked session must receive its buffered early_updates on register_session: {forked_cmds:?}"
        );
        let parent_new_events = &sink.snapshot()[parent_events_before_fork..];
        assert!(
            !parent_new_events.iter().any(|(ev, p)| ev == "acp:session_update"
                && p.get("kind").and_then(Value::as_str) == Some("text_delta")),
            "forked session's early banner must never misroute to parent slot: {parent_new_events:?}"
        );
        assert!(
            !fork_sink.snapshot().iter().any(|(ev, p)| ev == "acp:session_update"
                && p.get("kind").and_then(Value::as_str) == Some("text_delta")),
            "forked session's early banner must be suppressed during early_updates replay"
        );
        assert_eq!(forked.get_current_mode().await, None);
        assert!(forked.set_mode("accept-edits", Duration::from_secs(2)).await.is_err());
        // Verify early `BANNER` already consumed `forked`'s `pending_startup_info` during replay
        let fork_echo = forked
            .prompt(
                "TRIGGER_ECHO_BANNER",
                Some("Pi".to_string()),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert!(
            fork_echo.contains("pi v1.9.0"),
            "early forked banner must have been consumed on register_session replay: {fork_echo}"
        );
        let fork_reply = forked
            .prompt(
                "TRIGGER_NORMAL",
                Some("Pi".to_string()),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert_eq!(
            fork_reply,
            format!("OK model={model_id} effort=high set_mode=False")
        );

        // Verify async future cancellation (`TurnGenerationGuard::drop`) cleans up busy,
        // `active_turn`, and `active_turn_id` immediately without waiting.
        let cancelled = tokio::time::timeout(
            Duration::from_millis(120),
            forked.prompt("TRIGGER_HANG", Some("Pi".to_string()), Duration::from_secs(10)),
        )
        .await;
        assert!(cancelled.is_err(), "expected prompt future to be cancelled by outer timeout");
        assert!(!forked.is_busy());
        assert!(forked.get_live_turn_snapshot().await.is_none());
        assert!(forked.active_turn_id().await.is_none());

        let _ = client.close("test_done").await;
    }

    // Phase B: in-turn race condition (announce() arrives right after prompt starts)
    // + RPC error, stopReason="error", and mid-turn process crash all converge cleanly without hanging
    {
        let store = Arc::new(MockStore::new());
        let sink = Arc::new(RecordingEventSink::new());
        let perms = Arc::new(tokio::sync::RwLock::new(HashMap::new()));
        let mut env = HashMap::new();
        env.insert("MOCK_PI_MODE".to_string(), "race_in_turn".to_string());

        let client = AcpStdioClient::spawn_and_handshake_with_caches(
            AcpLaunchConfig {
                session_id: "pi-b".to_string(),
                thread_id: "thread-pi-b".to_string(),
                engine: EngineId::Pi,
                binary: "python3".to_string(),
                args: vec![script_path.to_string_lossy().to_string()],
                env,
                cwd: dir.path().to_string_lossy().to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(10),
                initial_config_overrides: vec![
                    ("model".to_string(), model_id.to_string()),
                    ("thought_level".to_string(), "max".to_string()),
                ],
            },
            Some("auto".to_string()),
            None,
            Vec::new(),
            false,
            Vec::new(),
            store,
            sink.clone(),
            perms,
            SharedSessionCaches::default(),
        )
        .await
        .unwrap();

        // Turn 1: banner + fff warning race inside Turn 1 -> both stripped, real output preserved
        let reply = client
            .prompt("TRIGGER_NORMAL", Some("Pi".to_string()), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(
            reply,
            format!("OK model={model_id} effort=max set_mode=False")
        );
        let turn1_events = sink.snapshot();
        let turn1_text: String = turn1_events
            .iter()
            .filter(|(ev, p)| {
                ev == "acp:session_update"
                    && p.get("kind").and_then(Value::as_str) == Some("text_delta")
            })
            .filter_map(|(_, p)| p.get("text").and_then(Value::as_str))
            .collect();
        assert!(!turn1_text.contains("pi v1.9.0"), "raced banner leaked: {turn1_text}");
        assert!(!turn1_text.contains("(fff)"), "raced fff warning leaked: {turn1_text}");
        assert!(turn1_events.iter().any(|(ev, p)| {
            ev == "acp:session_update"
                && p.get("kind").and_then(Value::as_str) == Some("thought_delta")
                && p.get("text").and_then(Value::as_str) == Some("thinking-step")
        }));

        // Turn 2: JSON-RPC error converges immediately with error event & clears busy
        let rpc_err = client
            .prompt("TRIGGER_RPC_ERROR", Some("Pi".to_string()), Duration::from_secs(10))
            .await
            .expect_err("expected RPC error");
        assert!(
            rpc_err.to_string().contains("429 rate limited"),
            "rpc_err={rpc_err}"
        );
        assert!(!client.is_busy());
        let events_after_rpc_err = sink.snapshot();
        assert!(events_after_rpc_err.iter().any(|(ev, p)| {
            ev == "acp:session_update"
                && p.get("kind").and_then(Value::as_str) == Some("error")
                && p.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.contains("429 rate limited"))
        }));
        assert!(events_after_rpc_err.iter().any(|(ev, _)| ev == "acp:turn_error"));

        // Turn 3: stopReason="error" response converges via unified error path
        let stop_err = client
            .prompt("TRIGGER_STOP_ERROR", Some("Pi".to_string()), Duration::from_secs(10))
            .await
            .expect_err("expected stopReason=error to return Err");
        assert!(
            stop_err.to_string().contains("Model stream aborted upstream"),
            "stop_err={stop_err}"
        );
        assert!(!client.is_busy());

        // Turn 4: abrupt child exit converges immediately without hanging
        let crash_err = tokio::time::timeout(
            Duration::from_secs(5),
            client.prompt("TRIGGER_CRASH", Some("Pi".to_string()), Duration::from_secs(10)),
        )
        .await
        .expect("crash must converge promptly, not hang")
        .expect_err("expected process exit error");
        assert!(!crash_err.to_string().is_empty());
        assert!(!client.is_busy());
        assert!(client.is_closed());
        let all_b_events_json = serde_json::to_string(&sink.snapshot()).unwrap();
        assert!(
            !all_b_events_json.contains("sk-9876543210"),
            "stderr secret must be redacted from emitted error events"
        );
    }
}

#[test]
fn free_space_and_unsafe_cwd_never_fallback_to_home_root() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join(".keel");
    let expected_ws = data_dir.join("workspace");
    let real_home = dirs::home_dir();

    let make_req = |cwd: Option<String>| AcpPromptRequest {
        thread_id: "thr-free-1".to_string(),
        engine: EngineId::Agy,
        text: "hi".to_string(),
        mention: None,
        cwd,
        agent_handle: None,
        custom_agent_id: None,
        attachments: Vec::new(),
        model_override: None,
        effort_override: None,
        skip_orchestration_hint: true,
    };

    for sentinel in ["global", "global-space", "free", "自由空间", ""] {
        let thread = ProjectRun {
            id: "thr-free-1".to_string(),
            slug: "free".to_string(),
            repo: sentinel.to_string(),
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
            thread_source: None,
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle: None,
            pending_question: None,
            title_source: None,
            linked_todo_id: None,
            linked_todo_seq: None,
            tests_label: "—".to_string(),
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
            stream: Vec::new(),
        };
        let (repo_opt, resolved_cwd) = super::resolve_repo_and_cwd_from_snapshot(
            &make_req(None),
            Some(&thread),
            &[],
            Some(&data_dir),
        );
        assert!(repo_opt.is_none(), "sentinel '{sentinel}' must yield None repo");
        assert_eq!(resolved_cwd, expected_ws.to_string_lossy().to_string());
        assert!(expected_ws.is_dir());
        if let Some(ref home) = real_home {
            assert_ne!(Path::new(&resolved_cwd), home.as_path());
        }
    }

    // Explicitly passing `~`, `~/Music`, `$HOME`, or `/` as `req.cwd` is redirected to isolated workspace
    for unsafe_cwd in ["/", "~", "~/", "~/Music", "~/Pictures"] {
        let (_, redirected) = super::resolve_repo_and_cwd_from_snapshot(
            &make_req(Some(unsafe_cwd.to_string())),
            None,
            &[],
            Some(&data_dir),
        );
        assert_eq!(
            redirected,
            expected_ws.to_string_lossy().to_string(),
            "unsafe cwd `{unsafe_cwd}` must redirect to isolated workspace"
        );
    }

    if let Some(ref home) = real_home {
        let (_, from_home) = super::resolve_repo_and_cwd_from_snapshot(
            &make_req(Some(home.to_string_lossy().to_string())),
            None,
            &[],
            Some(&data_dir),
        );
        assert_eq!(from_home, expected_ws.to_string_lossy().to_string());
    }

    // macOS TCC guardrail appends cleanly into Turn-1 system prompt
    let appended = super::build_system_prompt_append(
        None,
        None,
        None,
        Some(super::MACOS_TCC_GUARDRAIL_HINT),
    )
    .expect("guardrail present");
    assert!(appended.contains("[macOS Privacy / TCC Guardrail]"));
    assert!(appended.contains("~/Music"));
    assert!(appended.contains("~/Pictures"));
}

#[tokio::test]
async fn test_empty_body_tool_thinking_turn_and_ghost_turn_persistence_invariants() {
    let Ok(python_bin) = which::which("python3") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("mock_acp_empty_turns.py");
    let script = r####"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-empty-turns", "version": "1.0"}
            }
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "s-empty-turns"}})
    elif method == "session/prompt":
        prompt_text = ""
        for blk in params.get("prompt") or []:
            if isinstance(blk, dict) and blk.get("type") == "text":
                prompt_text += blk.get("text") or ""
        if "SCENARIO_TOOL_ONLY" in prompt_text:
            # Long thought >16,000 chars with a secret genuinely straddling the 16,000-char
            # left truncation boundary (tail starts mid-secret if truncated before redaction!).
            boundary_thought = (
                "prefix "
                + ("a" * 50)
                + " sk-boundarysecret0123456789abcdef "
                + ("b" * 15968)
                + " 已分析代码，直接派发子任务处理"
            )
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "agent_thought_chunk",
                        "content": {"type": "text", "text": boundary_thought}
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call-1",
                        "title": "delegate_task",
                        "rawInput": {"slug": "release-v0424"},
                        "status": "in_progress"
                    }
                }
            })
            # Repeated in_progress update for same toolCallId must update in place (no duplicate)
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call-1",
                        "status": "in_progress"
                    }
                }
            })
            # Terminal update omitting title must match by toolCallId and preserve original tool name
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call-1",
                        "status": "completed",
                        "content": [{"type": "content", "content": {"type": "text", "text": "spawned sub-1"}}]
                    }
                }
            })
            # Meta-progress tool (`update_steps`) with terminal update omitting title MUST be ignored
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "meta-steps-1",
                        "title": "update_steps",
                        "status": "in_progress"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "meta-steps-1",
                        "status": "completed"
                    }
                }
            })
            # Second tool rejected with JWT in command + >140 char boundary API key in result
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "call-2",
                        "title": "run_command",
                        "rawInput": {"command": "curl -H 'Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c'"},
                        "status": "in_progress"
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "s-empty-turns",
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "call-2",
                        "status": "rejected",
                        "content": [{"type": "content", "content": {"type": "text", "text": ("x" * 115) + " denied sk-1234567890abcdefghijklmnop"}}]
                    }
                }
            })
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "stopReason": "end_turn",
                    "usage": {"inputTokens": 1200, "outputTokens": 300}
                }
            })
        elif "SCENARIO_GHOST_EMPTY" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"stopReason": "end_turn"}
            })
        elif "SCENARIO_STOP_ERROR" in prompt_text:
            send({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "stopReason": "error",
                    "errorMessage": "Upstream model connection reset"
                }
            })
"####;
    std::fs::write(&script_path, script).unwrap();

    let store = Arc::new(crate::store::Store::open_in_dir(dir.path().join("keel-data")).unwrap());
    let mut settings = store.get_settings().unwrap();
    settings.acp_overrides.insert(
        "CDX".to_string(),
        AcpEngineOverride {
            engine_id: EngineId::Cdx,
            enabled: true,
            binary_path: python_bin.to_string_lossy().to_string(),
            extra_args: vec!["-u".to_string(), script_path.to_string_lossy().to_string()],
            env: HashMap::from([("PYTHONUNBUFFERED".into(), "1".into())]),
        },
    );
    store.update_settings(settings).unwrap();

    let tid = "thread-empty-turn-invariants";
    store
        .create_thread(crate::types::CreateThreadRequest {
            id: Some(tid.into()),
            slug: "empty-turn-invariants".into(),
            repo: "global".into(),
            ..Default::default()
        })
        .unwrap();

    let sink = Arc::new(RecordingEventSink::new());
    let router = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

    // Scenario B: thinking + tool call turn with zero body text
    let resp_tool = router
        .send_prompt(AcpPromptRequest {
            thread_id: tid.to_string(),
            engine: EngineId::Cdx,
            text: "SCENARIO_TOOL_ONLY".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();

    assert!(!resp_tool.cancelled, "tool/thinking-only turn must NOT be marked cancelled");
    match &resp_tool.assistant_item {
        StreamItem::Assistant {
            text,
            thought,
            thought_sec,
            tool_calls,
            ..
        } => {
            assert_eq!(text, "", "must NEVER inject legacy empty-turn placeholder copy");
            let th = thought.as_deref().expect("thought must be captured");
            assert!(
                th.ends_with("已分析代码，直接派发子任务处理"),
                "thought tail must be preserved"
            );
            assert!(
                !th.contains("boundarysecret") && !th.contains("456789abcdef"),
                "secret straddling 16k thought left boundary must be redacted before truncation"
            );
            assert!(thought_sec.is_some());
            let calls = tool_calls.as_ref().expect("tool_calls must be captured and persisted");
            assert_eq!(
                calls.len(),
                2,
                "repeated in_progress updates with same toolCallId must deduplicate: {calls:?}"
            );
            assert_eq!(calls[0].id, "call-1");
            assert_eq!(calls[0].tool_name, "delegate_task");
            assert_eq!(calls[0].status, "done");
            assert_eq!(calls[0].summary.as_deref(), Some("spawned sub-1"));
            assert_eq!(calls[1].id, "call-2");
            assert_eq!(calls[1].tool_name, "run_command");
            assert_eq!(
                calls[1].status, "error",
                "rejected tool status must map to error"
            );
            let calls_json = serde_json::to_string(calls).unwrap();
            assert!(
                !calls_json.contains("meta-steps-1"),
                "omitted-title terminal update for ignored meta tool must not leak into tool_calls: {calls_json}"
            );
            assert!(
                calls_json.contains("[REDACTED:bearer_jwt]"),
                "bearer JWT must be redacted BEFORE truncation (no false-green partial prefix): {calls_json}"
            );
            assert!(
                !calls_json.contains("eyJhbGci"),
                "no raw JWT prefix may survive in tool target: {calls_json}"
            );
            assert!(
                calls_json.contains("[REDACTED:") && !calls_json.contains("sk-123"),
                "API key crossing 140-char truncation boundary must be redacted BEFORE truncation: {calls_json}"
            );
        }
        other => panic!("expected Assistant item, got {other:?}"),
    }

    // Live acp:session_update events must ALSO suppress omitted-title meta-tool updates & redact secrets
    let session_updates: Vec<Value> = sink
        .snapshot()
        .into_iter()
        .filter(|(ev, _)| ev == "acp:session_update")
        .map(|(_, p)| p)
        .collect();
    assert!(
        !session_updates
            .iter()
            .any(|p| p.get("toolName").and_then(Value::as_str) == Some("meta-steps-1")),
        "omitted-title terminal update for meta-progress tool must not emit acp:session_update: {session_updates:?}"
    );
    let session_updates_json = serde_json::to_string(&session_updates).unwrap();
    assert!(
        !session_updates_json.contains("eyJhbGci")
            && !session_updates_json.contains("sk-123"),
        "live acp:session_update tool events must not expose raw secrets: {session_updates_json}"
    );

    let after_tool = store.get_thread(tid).unwrap().unwrap();
    assert_eq!(after_tool.stream.len(), 1, "tool/thinking-only turn must be persisted to SQLite");
    match &after_tool.stream[0] {
        StreamItem::Assistant { text, thought, tool_calls, .. } => {
            assert_eq!(text, "");
            assert!(thought.is_some());
            assert_eq!(tool_calls.as_ref().map(Vec::len), Some(2));
        }
        other => panic!("unexpected persisted item: {other:?}"),
    }

    // Scenario D: completely empty turn (no text, no thought, no tools) must NOT persist ghost card
    let resp_ghost = router
        .send_prompt(AcpPromptRequest {
            thread_id: tid.to_string(),
            engine: EngineId::Cdx,
            text: "SCENARIO_GHOST_EMPTY".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .unwrap();
    assert!(!resp_ghost.cancelled);
    match &resp_ghost.assistant_item {
        StreamItem::Assistant { text, thought, tool_calls, .. } => {
            assert_eq!(text, "");
            assert!(thought.is_none());
            assert!(tool_calls.is_none());
        }
        other => panic!("expected Assistant item, got {other:?}"),
    }
    let after_ghost = store.get_thread(tid).unwrap().unwrap();
    assert_eq!(
        after_ghost.stream.len(),
        1,
        "truly empty ghost turn must NOT be appended to SQLite stream"
    );

    // Scenario D (error unaffected): explicit stopReason=error still errors & emits acp:turn_error
    let err = router
        .send_prompt(AcpPromptRequest {
            thread_id: tid.to_string(),
            engine: EngineId::Cdx,
            text: "SCENARIO_STOP_ERROR".to_string(),
            mention: None,
            cwd: Some(dir.path().to_string_lossy().to_string()),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .expect_err("stopReason=error must still fail via unified error path");
    assert!(err.to_string().contains("Upstream model connection reset"));
    assert!(sink.snapshot().iter().any(|(ev, _)| ev == "acp:turn_error"));

    router.flush_background_tasks().await;
}

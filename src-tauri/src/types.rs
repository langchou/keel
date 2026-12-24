use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum EngineId {
    Agy,
    Claude,
    Cdx,
    Opencode,
    Gemini,
    Goose,
    Pi,
    Cursor,
    Copilot,
    Amp,
    Devin,
    Cline,
    Kimi,
    Qwen,
    Dsh,
    Kiro,
    Vibe,
    Aider,
}

impl EngineId {
    pub const ALL: &'static [EngineId] = &[
        EngineId::Agy,
        EngineId::Claude,
        EngineId::Cdx,
        EngineId::Opencode,
        EngineId::Gemini,
        EngineId::Goose,
        EngineId::Pi,
        EngineId::Cursor,
        EngineId::Copilot,
        EngineId::Amp,
        EngineId::Devin,
        EngineId::Cline,
        EngineId::Kimi,
        EngineId::Qwen,
        EngineId::Dsh,
        EngineId::Kiro,
        EngineId::Vibe,
        EngineId::Aider,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            EngineId::Agy => "AGY",
            EngineId::Claude => "CLAUDE",
            EngineId::Cdx => "CDX",
            EngineId::Opencode => "OPENCODE",
            EngineId::Gemini => "GEMINI",
            EngineId::Goose => "GOOSE",
            EngineId::Pi => "PI",
            EngineId::Cursor => "CURSOR",
            EngineId::Copilot => "COPILOT",
            EngineId::Amp => "AMP",
            EngineId::Devin => "DEVIN",
            EngineId::Cline => "CLINE",
            EngineId::Kimi => "KIMI",
            EngineId::Qwen => "QWEN",
            EngineId::Dsh => "DSH",
            EngineId::Kiro => "KIRO",
            EngineId::Vibe => "VIBE",
            EngineId::Aider => "AIDER",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        let normalized = s.trim().to_ascii_uppercase().replace('_', "-");
        match normalized.as_str() {
            "AGY" | "ANTIGRAVITY" => EngineId::Agy,
            "CLAUDE" | "CLD" | "CLAUDECODE" | "CLAUDE-CODE" | "CLAUDE-CODE-ACP" => EngineId::Claude,
            "CDX" | "CODEX" | "CODEX-ACP" => EngineId::Cdx,
            "OPENCODE" | "OPC" => EngineId::Opencode,
            "GEMINI" | "GEM" | "GEMINICLI" | "GEMINI-CLI" => EngineId::Gemini,
            "GOOSE" | "GOS" => EngineId::Goose,
            "PI" | "PI-AGENT" | "PI-CODING-AGENT" | "PI-ACP" => EngineId::Pi,
            "CURSOR" | "CURSOR-AGENT" | "CURSOR-CLI" | "AGENT" => EngineId::Cursor,
            "COPILOT" | "GITHUB-COPILOT" | "GITHUBCOPILOT" | "GH-COPILOT" => EngineId::Copilot,
            "AMP" | "SOURCEGRAPH-AMP" | "AMP-ACP" => EngineId::Amp,
            "DEVIN" | "DEVIN-CLI" => EngineId::Devin,
            "CLINE" | "CLINE-CLI" => EngineId::Cline,
            "KIMI" | "KIMI-CLI" | "MOONSHOT" => EngineId::Kimi,
            "QWEN" | "QWEN-CODE" | "QWENCODE" => EngineId::Qwen,
            "DSH" | "DEEPSEEK" | "DEEPSEEK-HARNESS" => EngineId::Dsh,
            "KIRO" | "KIRO-CLI" | "KIROCLI" => EngineId::Kiro,
            "VIBE" | "MISTRAL" | "MISTRAL-VIBE" | "VIBE-ACP" => EngineId::Vibe,
            "AIDER" | "AIDER-CHAT" | "AIDER-ACP" => EngineId::Aider,
            _ => EngineId::Agy,
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            EngineId::Agy => "Antigravity",
            EngineId::Claude => "Claude Code",
            EngineId::Cdx => "Codex",
            EngineId::Opencode => "OpenCode",
            EngineId::Gemini => "Gemini CLI",
            EngineId::Goose => "Goose",
            EngineId::Pi => "Pi",
            EngineId::Cursor => "Cursor CLI",
            EngineId::Copilot => "GitHub Copilot",
            EngineId::Amp => "Amp",
            EngineId::Devin => "Devin CLI",
            EngineId::Cline => "Cline CLI",
            EngineId::Kimi => "Kimi CLI",
            EngineId::Qwen => "Qwen Code",
            EngineId::Dsh => "DeepSeek Harness",
            EngineId::Kiro => "Kiro CLI",
            EngineId::Vibe => "Mistral Vibe",
            EngineId::Aider => "Aider",
        }
    }

    pub fn vendor_logo(&self) -> &'static str {
        match self {
            EngineId::Agy => "antigravity",
            EngineId::Claude => "claudecode",
            EngineId::Cdx => "codex",
            EngineId::Opencode => "opencode",
            EngineId::Gemini => "gemini",
            EngineId::Goose => "goose",
            EngineId::Pi => "pi",
            EngineId::Cursor => "cursor",
            EngineId::Copilot => "githubcopilot",
            EngineId::Amp => "amp",
            EngineId::Devin => "devin",
            EngineId::Cline => "cline",
            EngineId::Kimi => "kimi",
            EngineId::Qwen => "qwen",
            EngineId::Dsh => "deepseek",
            EngineId::Kiro => "kiro",
            EngineId::Vibe => "mistral",
            EngineId::Aider => "aider",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkerStatus {
    Done,
    Run,
    Gate,
    Wait,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeId {
    Geist,
    Linear,
    Vesper,
    Flexoki,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryTier {
    L1,
    L2,
    L3,
}

impl MemoryTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryTier::L1 => "L1",
            MemoryTier::L2 => "L2",
            MemoryTier::L3 => "L3",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_uppercase().as_str() {
            "L1" => MemoryTier::L1,
            "L2" => MemoryTier::L2,
            _ => MemoryTier::L3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryScope {
    Off,
    Project,
    Global,
}

impl Default for MemoryScope {
    fn default() -> Self {
        MemoryScope::Project
    }
}

impl MemoryScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryScope::Off => "off",
            MemoryScope::Project => "project",
            MemoryScope::Global => "global",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "off" => MemoryScope::Off,
            "global" => MemoryScope::Global,
            _ => MemoryScope::Project,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MemoryProjects {
    All(String),
    Repos(Vec<String>),
}

impl Default for MemoryProjects {
    fn default() -> Self {
        MemoryProjects::all()
    }
}

impl MemoryProjects {
    pub fn all() -> Self {
        MemoryProjects::All("all".to_string())
    }

    pub fn is_all(&self) -> bool {
        matches!(self, MemoryProjects::All(s) if s == "all")
    }

    pub fn allows_repo(&self, repo_id: &str) -> bool {
        match self {
            MemoryProjects::All(_) => true,
            MemoryProjects::Repos(list) => list.iter().any(|r| r == repo_id),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryWriteNote {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoWorkspace {
    pub id: String,
    pub short: String,
    pub name: String,
    pub path: String,
    pub accent: String,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub firewall: bool,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerNode {
    pub id: String,
    pub stage: u8,
    pub group: String,
    pub slug: String,
    pub engine: EngineId,
    pub branch: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
    pub status: WorkerStatus,
    pub elapsed: String,
    pub deps: Vec<String>,
    pub add: i64,
    pub del: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmBoardPost {
    pub id: String,
    pub from: String,
    pub engine: EngineId,
    pub time: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmSnapshot {
    pub id: String,
    pub label: String,
    pub time: String,
    pub worker: String,
    pub caption: String,
    pub kind: String, // "ui" | "diff" | "test"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoStep {
    pub id: String,
    pub actors: Vec<EngineId>,
    pub tag: String,
    pub summary: String,
    pub time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub ln: i64,
    pub kind: String, // "ctx" | "add" | "del"
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    pub path: String,
    pub short: String,
    pub summary: String,
    pub worker_id: String,
    pub add: i64,
    pub del: i64,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineNote {
    pub id: String,
    pub file_idx: usize,
    pub line: i64,
    pub author: String,
    pub text: String,
    pub dispatched: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LivingArtifact {
    pub id: String,
    pub title: String,
    pub kind: String, // "ui" | "image" | "diagram" | "doc"
    pub badge: String,
    pub version: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeelExtension {
    pub id: String,
    pub name: String,
    pub category: String, // "MCP" | "Skill" | "连接器" | "ADE 扩展"
    pub author: String,
    pub desc: String,
    pub installed: bool,
    #[serde(default)]
    pub connected: Option<bool>,
    #[serde(default)]
    pub panel_enabled: Option<bool>,
    #[serde(default)]
    pub vendor_logo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryItem {
    pub id: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub tier: MemoryTier,
    pub scope: String,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source_repo: Option<String>,
    #[serde(default)]
    pub target_repo: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalAgent {
    pub id: String,
    pub handle: String,
    pub name: String,
    pub engine: EngineId,
    pub role: String,
    pub instructions: String,
    pub auto_trigger: Option<String>,
    pub skills: Vec<String>,
    #[serde(default)]
    pub global_memory_enabled: bool,
    #[serde(default)]
    pub memory_scope: MemoryScope,
    #[serde(default)]
    pub memory_projects: MemoryProjects,
    pub memory_items: Vec<AgentMemoryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub primary: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PromptAttachment {
    pub id: String,
    /// `"file"` (path reference only — never read/uploaded) or `"image"`.
    pub kind: String,
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub is_directory: bool,
    /// Stable 1-based monotonic image index within a draft/turn (e.g. `1` -> `[图片 #1]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_index: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TurnMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingDelegationQuestion {
    pub id: String,
    pub from_slug: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallSummary {
    pub id: String,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub status: String, // "running" | "done" | "error"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamItem {
    User {
        id: String,
        time: String,
        text: String,
        #[serde(default)]
        mention: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<PromptAttachment>,
    },
    Assistant {
        id: String,
        engine: EngineId,
        #[serde(default)]
        author: Option<String>,
        #[serde(default)]
        badge: Option<String>,
        time: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thought: Option<String>,
        #[serde(default, rename = "thoughtSec", skip_serializing_if = "Option::is_none")]
        thought_sec: Option<u64>,
        #[serde(default, rename = "toolCalls", skip_serializing_if = "Option::is_none")]
        tool_calls: Option<Vec<ToolCallSummary>>,
        #[serde(default, rename = "artifactId")]
        artifact_id: Option<String>,
        #[serde(default, rename = "artifactIds")]
        artifact_ids: Option<Vec<String>>,
        #[serde(default, rename = "memoryRefs")]
        memory_refs: Option<Vec<String>>,
        #[serde(default, rename = "memoryWrite")]
        memory_write: Option<MemoryWriteNote>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metrics: Option<TurnMetrics>,
    },
    PlanProposal {
        id: String,
        title: String,
        summary: String,
        #[serde(rename = "suggestedSlug")]
        suggested_slug: String,
        launched: bool,
    },
    AutoSummary {
        id: String,
        headline: String,
        duration: String,
        steps: Vec<AutoStep>,
    },
    Deliverable {
        id: String,
        time: String,
        text: String,
        #[serde(rename = "filesCount")]
        files_count: usize,
        add: i64,
        del: i64,
        #[serde(rename = "testsSummary")]
        tests_summary: String,
        #[serde(default, rename = "artifactId")]
        artifact_id: Option<String>,
        #[serde(default, rename = "artifactIds")]
        artifact_ids: Option<Vec<String>>,
        #[serde(default, rename = "memoryRefs")]
        memory_refs: Option<Vec<String>>,
        #[serde(default, rename = "memoryWrite")]
        memory_write: Option<MemoryWriteNote>,
    },
    ProductDecision {
        id: String,
        title: String,
        options: Vec<DecisionOption>,
        resolved: Option<String>,
    },
    #[serde(rename = "delegation_card", rename_all = "camelCase")]
    DelegationCard {
        id: String,
        child_thread_id: String,
        role: String,
        slug: String,
        engine: EngineId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        isolation: String, // "shared" | "worktree"
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_name: Option<String>,
        status: String, // "running" | "waiting_reply" | "done" | "failed" | "cancelled"
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed: Option<String>,
        #[serde(default)]
        add: i64,
        #[serde(default)]
        del: i64,
        time: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRun {
    pub id: String,
    pub slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_source: Option<String>, // "default" | "auto_seed" | "ai_summary" | "user"
    pub repo: String,
    pub project_state: String, // "chat" | "ready" | "decision" | "running" | "shipped"
    pub ambient: String,       // "emerald" | "amber"
    pub selected_worker_id: String,
    pub active_file_idx: usize,
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub acp_session_id: Option<String>,
    #[serde(default)]
    pub acp_engine: Option<EngineId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_source: Option<String>, // "user" | "subagent" | "handoff"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_status: Option<String>, // "running" | "waiting_reply" | "done" | "failed" | "cancelled"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_engine: Option<EngineId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated_agent_handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_todo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_todo_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_question: Option<PendingDelegationQuestion>,
    pub tests_label: String,
    pub tests_log: String,
    #[serde(default)]
    pub swarm_goal: Option<String>,
    #[serde(default)]
    pub swarm_board: Vec<SwarmBoardPost>,
    #[serde(default)]
    pub swarm_snapshots: Vec<SwarmSnapshot>,
    pub artifacts: Vec<LivingArtifact>,
    pub workers: Vec<WorkerNode>,
    pub pty_mounted: HashMap<String, bool>,
    pub pty_logs: HashMap<String, Vec<String>>,
    pub files: Vec<DiffFile>,
    pub notes: Vec<InlineNote>,
    pub stream: Vec<StreamItem>,
}

/// Tri-state serde deserializer distinguishing omitted field (`None`),
/// explicit JSON `null` (`Some(None)`), and concrete value (`Some(Some(v))`).
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

/// Narrow single-writer UI metadata patch for `patch_thread_ui_meta`.
///
/// Tri-state semantics for nullable/resettable fields (`Option<Option<T>>`):
/// - Field omitted from JSON -> `None` (leave SQLite column untouched)
/// - Field explicitly `null` -> `Some(None)` (set nullable SQLite column to `NULL`, or reset `NOT NULL` columns to their schema default)
/// - Field set to a value -> `Some(Some(v))` (update SQLite column)
///
/// Strictly excludes backend source-of-truth fields (`stream`, `messages`, `files`, `ptyLogs`,
/// `projectState`, `delegatedStatus`, `workers`, `artifacts`, `swarmBoard`, `swarmSnapshots`)
/// so frontend UI patches can never overwrite concurrent agent state or output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUiMetaPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub selected_worker_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_file_idx: Option<usize>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub ambient: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub pr_number: Option<Option<i64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub pr_url: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub tests_label: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub title_source: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub worktree_path: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub branch_name: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub acp_session_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub acp_engine: Option<Option<EngineId>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub thread_source: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub delegated_agent_handle: Option<Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Supervised,
    AutoEdits,
    FullAccess,
}

impl Default for PermissionMode {
    fn default() -> Self {
        PermissionMode::AutoEdits
    }
}

impl PermissionMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionMode::Supervised => "supervised",
            PermissionMode::AutoEdits => "auto_edits",
            PermissionMode::FullAccess => "full_access",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "supervised" | "manual" => PermissionMode::Supervised,
            "full_access" | "full" | "auto_all" => PermissionMode::FullAccess,
            _ => PermissionMode::AutoEdits,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpEngineOverride {
    pub engine_id: EngineId,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub binary_path: String,
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAcpAgent {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

const fn non_empty_str_or(candidate: Option<&'static str>, fallback: &'static str) -> &'static str {
    match candidate {
        Some(v) => match v.as_bytes() {
            [] => fallback,
            _ => v,
        },
        None => fallback,
    }
}

pub const DEFAULT_UPDATE_URL: &str =
    non_empty_str_or(option_env!("KEEL_DEFAULT_UPDATE_URL"), "https://github.com");
pub const DEFAULT_UPDATE_REPO: &str =
    non_empty_str_or(option_env!("KEEL_DEFAULT_UPDATE_REPO"), "langchou/keel");

/// Backwards-compatible aliases kept for existing callers and SQLite schema naming.
pub const DEFAULT_UPDATE_GITEA_URL: &str = DEFAULT_UPDATE_URL;
pub const DEFAULT_UPDATE_GITEA_REPO: &str = DEFAULT_UPDATE_REPO;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSourceKind {
    Github,
    GithubMirror,
    Gitea,
}

fn default_update_gitea_url() -> String {
    DEFAULT_UPDATE_GITEA_URL.to_string()
}

fn default_update_gitea_repo() -> String {
    DEFAULT_UPDATE_GITEA_REPO.to_string()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub theme: ThemeId,
    pub default_editor: String, // "Zed" | "Cursor" | "VS Code"
    pub auto_internal_align: bool,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    pub default_engine: EngineId,
    #[serde(default)]
    pub acp_overrides: HashMap<String, AcpEngineOverride>,
    #[serde(default)]
    pub custom_acp_agents: Vec<CustomAcpAgent>,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub auto_install_updates: bool,
    #[serde(default = "default_update_gitea_url")]
    pub update_gitea_url: String,
    #[serde(default = "default_update_gitea_repo")]
    pub update_gitea_repo: String,
    #[serde(default)]
    pub update_gitea_token: Option<String>,
    #[serde(default)]
    pub update_include_prerelease: bool,
    #[serde(default)]
    pub push_webhook_url: Option<String>,
    #[serde(default = "default_true")]
    pub queue_follow_ups_while_busy: bool,
    #[serde(default)]
    pub embedded_kernel_fallback: bool,
    pub data_dir: String,
    pub config_path: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeId::Geist,
            default_editor: "Zed".to_string(),
            auto_internal_align: true,
            permission_mode: PermissionMode::AutoEdits,
            default_engine: EngineId::Agy,
            acp_overrides: HashMap::new(),
            custom_acp_agents: Vec::new(),
            auto_check_updates: true,
            auto_install_updates: false,
            update_gitea_url: default_update_gitea_url(),
            update_gitea_repo: default_update_gitea_repo(),
            update_gitea_token: None,
            update_include_prerelease: false,
            push_webhook_url: None,
            queue_follow_ups_while_busy: true,
            embedded_kernel_fallback: false,
            data_dir: "~/.keel".to_string(),
            config_path: "~/.keel/config.toml".to_string(),
        }
    }
}

impl std::fmt::Debug for AppSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSettings")
            .field("theme", &self.theme)
            .field("default_editor", &self.default_editor)
            .field("auto_internal_align", &self.auto_internal_align)
            .field("permission_mode", &self.permission_mode)
            .field("default_engine", &self.default_engine)
            .field("acp_overrides", &self.acp_overrides)
            .field("custom_acp_agents", &self.custom_acp_agents)
            .field("auto_check_updates", &self.auto_check_updates)
            .field("auto_install_updates", &self.auto_install_updates)
            .field("update_gitea_url", &self.update_gitea_url)
            .field("update_gitea_repo", &self.update_gitea_repo)
            .field(
                "update_gitea_token",
                &self.update_gitea_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("update_include_prerelease", &self.update_include_prerelease)
            .field(
                "push_webhook_url",
                &self.push_webhook_url.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "queue_follow_ups_while_busy",
                &self.queue_follow_ups_while_busy,
            )
            .field("embedded_kernel_fallback", &self.embedded_kernel_fallback)
            .field("data_dir", &self.data_dir)
            .field("config_path", &self.config_path)
            .finish()
    }
}

/// Runtime status of the local `keeld` microkernel daemon (or in-process embedded fallback)
/// returned by `host_daemon_status` / `host_daemon_ensure` / `host_daemon_drain_restart`
/// and broadcast via Tauri event `"host:daemon_state_changed"`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDaemonStatus {
    /// `"daemon"` | `"embedded"`
    pub mode: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub version: String,
    pub protocol_version: u32,
    pub http_base_url: Option<String>,
    pub ws_url: Option<String>,
    /// Local loopback auth token read by the Tauri thin host from `0600 keeld.token`.
    /// Never transmitted over remote RPC.
    pub auth_token: Option<String>,
    pub draining: bool,
    pub pending_upgrade_version: Option<String>,
    pub active_turns: usize,
    pub active_ptys: usize,
    pub latest_seq: u64,
    pub socket_path: Option<String>,
}

impl std::fmt::Debug for HostDaemonStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostDaemonStatus")
            .field("mode", &self.mode)
            .field("running", &self.running)
            .field("pid", &self.pid)
            .field("version", &self.version)
            .field("protocol_version", &self.protocol_version)
            .field("http_base_url", &self.http_base_url)
            .field("ws_url", &self.ws_url)
            .field(
                "auth_token",
                &self.auth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("draining", &self.draining)
            .field("pending_upgrade_version", &self.pending_upgrade_version)
            .field("active_turns", &self.active_turns)
            .field("active_ptys", &self.active_ptys)
            .field("latest_seq", &self.latest_seq)
            .field("socket_path", &self.socket_path)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub id: EngineId,
    pub name: String,
    pub vendor: String,
    pub binary: String,
    pub resolved_path: Option<String>,
    pub installed: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub supports_acp: bool,
    #[serde(default)]
    pub adapter_required: bool,
    #[serde(default)]
    pub install_hint: String,
    pub version: Option<String>,
    pub protocol: String, // "acp" | "cli"
    pub default_args: Vec<String>,
    pub status: String, // "ready" | "missing" | "running" | "error" | "adapter_needed" | "disabled"
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AcpTestRequest {
    #[serde(default)]
    pub engine_id: Option<EngineId>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTestResult {
    pub ok: bool,
    pub command: String,
    pub args: Vec<String>,
    pub latency_ms: u64,
    pub protocol_version: Option<u64>,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub supports_http_mcp: bool,
    pub supports_load_session: bool,
    pub auth_methods: Vec<String>,
    pub error: Option<String>,
    pub stderr: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpHubInfo {
    pub running: bool,
    pub url: String,
    pub port: u16,
    pub bridge_binary: Option<String>,
    pub tools: Vec<String>,
    pub connected_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapState {
    pub repos: Vec<RepoWorkspace>,
    pub projects: Vec<ProjectRun>,
    pub global_agents: Vec<GlobalAgent>,
    pub extensions: Vec<KeelExtension>,
    pub settings: AppSettings,
    pub engines: Vec<EngineInfo>,
    pub mcp_hub: McpHubInfo,
}

/* ── ACP Session & Streaming ── */
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionInfo {
    pub session_id: String,
    pub engine: EngineId,
    pub thread_id: String,
    pub cwd: String,
    pub status: String,
    pub pid: Option<u32>,
    pub acp_session_id: Option<String>,
    pub is_simulated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPromptRequest {
    pub thread_id: String,
    pub engine: EngineId,
    pub text: String,
    #[serde(default)]
    pub mention: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub agent_handle: Option<String>,
    #[serde(default)]
    pub custom_agent_id: Option<String>,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub effort_override: Option<String>,
    #[serde(default)]
    pub skip_orchestration_hint: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPromptResponse {
    pub session_id: String,
    pub turn_id: String,
    pub assistant_item: StreamItem,
    pub is_simulated: bool,
    pub injected_memory_count: usize,
    #[serde(default)]
    pub acp_session_id: Option<String>,
    #[serde(default)]
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionUpdateEvent {
    pub session_id: String,
    pub thread_id: String,
    pub engine: EngineId,
    pub kind: String,
    pub text: Option<String>,
    pub tool_name: Option<String>,
    pub status: Option<String>,
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<TurnMetrics>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPermissionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPermissionRequestEvent {
    pub request_id: String,
    pub session_id: String,
    pub thread_id: String,
    pub engine: EngineId,
    pub title: String,
    pub description: String,
    pub options: Vec<AcpPermissionOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionClosedEvent {
    pub session_id: String,
    pub thread_id: String,
    pub engine: EngineId,
    pub reason: String,
}

/* ── Swarm & Orchestrator MCP ── */
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmWorkerSpec {
    pub slug: String,
    pub engine: EngineId,
    pub group: String,
    pub stage: u8,
    pub deps: Vec<String>,
    pub prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmStartRequest {
    pub thread_id: String,
    pub goal: String,
    #[serde(default)]
    pub repo_id: Option<String>,
    pub lead_engine: EngineId,
    #[serde(default)]
    pub worker_specs: Option<Vec<SwarmWorkerSpec>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchSwarmWorkerRequest {
    pub thread_id: String,
    pub slug: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub stage: Option<u8>,
    pub brief: String,
    #[serde(default)]
    pub isolated_worktree: Option<bool>,
    #[serde(default)]
    pub deps: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmRunResponse {
    pub run_id: String,
    pub thread_id: String,
    pub goal: String,
    pub workers: Vec<WorkerNode>,
    pub board: Vec<SwarmBoardPost>,
    pub auto_summary: StreamItem,
}

/* ── Unified Multi-Agent Orchestration V2 (Parent-Child Delegation, Gates & Handoff) ── */
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegateTaskRequest {
    pub parent_thread_id: String,
    pub prompt: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub isolation: Option<String>, // "shared" | "worktree"
    #[serde(default)]
    pub mode: Option<String>, // "async" | "wait"
    #[serde(default)]
    pub agent_handle: Option<String>, // Optional global specialist / bot `@handle`
    #[serde(default)]
    pub wake_parent: Option<bool>, // Default true; set false for user-initiated `@Bot` parallel routing
    #[serde(default)]
    pub respect_agent_config: Option<bool>, // User-initiated `@Bot` routing honors the Bot/Agent's own engine/model/effort
    #[serde(default)]
    pub repo: Option<String>, // Optional target workspace repo (id, name, or registered path) for cross-repo dispatch
    #[serde(default)]
    pub target_node: Option<String>, // Optional Mesh node id, display name, or capability tag (e.g. "macos", "xcode")
    #[serde(default)]
    pub allow_global_space: Option<bool>, // Explicit opt-in to run in global-space without a repo
    #[serde(default)]
    pub todo_id: Option<String>, // Optional linked Bot Todo ID or #seq
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendChildMessageRequest {
    pub child_thread_id: String,
    pub text: String,
    #[serde(default)]
    pub from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyDelegatedQuestionRequest {
    pub child_thread_id: String,
    #[serde(default)]
    pub question_id: Option<String>,
    pub answer: String,
    #[serde(default)]
    pub from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffThreadRequest {
    pub source_thread_id: String,
    pub goal: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub isolation: Option<String>, // "shared" | "worktree"
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub target_bot: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub todo_id: Option<String>,
}

/* ── Git Worktree, Diff, PR, Editor & Lazy PTY ── */
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: String,
    pub head: String,
    pub is_main: bool,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffResponse {
    pub files: Vec<DiffFile>,
    pub total_add: i64,
    pub total_del: i64,
    pub branch: String,
    pub is_dirty: bool,
    pub repo_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePrRequest {
    pub repo_path: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub head_branch: Option<String>,
    #[serde(default)]
    pub draft: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePrResponse {
    pub pr_number: Option<i64>,
    pub url: String,
    pub command_output: String,
    pub simulated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtySpawnRequest {
    pub session_key: String,
    pub cwd: String,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub repo_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyInfo {
    pub session_key: String,
    pub cwd: String,
    pub shell: String,
    pub alive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyOutputEvent {
    pub session_key: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyExitEvent {
    pub session_key: String,
    pub exit_code: Option<i32>,
}

/* ── Store / Memory / Agent CRUD Requests ── */
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryQueryRequest {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub tier: Option<MemoryTier>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub include_cross_project: Option<bool>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryUpsertRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub tier: MemoryTier,
    pub scope: String,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source_repo: Option<String>,
    #[serde(default)]
    pub target_repo: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGlobalAgentRequest {
    pub handle: String,
    pub name: String,
    pub engine: EngineId,
    pub role: String,
    pub instructions: String,
    #[serde(default)]
    pub auto_trigger: Option<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub global_memory_enabled: bool,
    #[serde(default)]
    pub memory_scope: MemoryScope,
    #[serde(default)]
    pub memory_projects: MemoryProjects,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateGlobalAgentRequest {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub auto_trigger: Option<String>,
    #[serde(default)]
    pub clear_auto_trigger: Option<bool>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub global_memory_enabled: Option<bool>,
    #[serde(default)]
    pub memory_scope: Option<MemoryScope>,
    #[serde(default)]
    pub memory_projects: Option<MemoryProjects>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateThreadRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub slug: String,
    pub repo: String,
    #[serde(default)]
    pub title_source: Option<String>,
    #[serde(default)]
    pub thread_source: Option<String>,
    #[serde(default)]
    pub delegated_agent_handle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummarizeThreadTitleRequest {
    pub thread_id: String,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub custom_agent_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub user_message: Option<String>,
    #[serde(default)]
    pub assistant_reply: Option<String>,
    #[serde(default)]
    pub attachment_names: Vec<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummarizeThreadTitleResponse {
    pub thread_id: String,
    pub title: String,
    pub title_source: String,
    pub updated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitLocalProjectRequest {
    pub slug: String,
    #[serde(default)]
    pub parent_dir: Option<String>,
    #[serde(default)]
    pub init_git: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDirEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFilePreviewResponse {
    pub path: String,
    pub name: String,
    pub ext: String,
    /// "markdown" | "code" | "image" | "directory" | "binary"
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default)]
    pub entries: Vec<LocalDirEntry>,
    pub size: u64,
    pub line_count: usize,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

/* ── Self-Bootstrap & Runtime Diagnostics ── */
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticLogEntry {
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfDebugLogLine {
    pub instance_id: String,
    pub timestamp: String,
    pub stream: String,
    pub line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfDebugInstanceInfo {
    pub id: String,
    pub pid: u32,
    pub mode: String,
    pub status: String,
    pub port: Option<u16>,
    pub dev_url: Option<String>,
    pub instance_label: Option<String>,
    pub data_dir: Option<String>,
    pub repo_root: String,
    pub started_at: String,
    pub exit_code: Option<i32>,
    pub log_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfCheckStepResult {
    pub name: String,
    pub command: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfCheckResult {
    pub ok: bool,
    pub scope: String,
    pub duration_ms: u64,
    pub finished_at: String,
    pub steps: Vec<SelfCheckStepResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeDiagnostics {
    pub pid: u32,
    pub version: String,
    pub instance_label: Option<String>,
    pub is_debug_build: bool,
    pub data_dir: String,
    pub db_path: String,
    pub config_path: String,
    pub dev_url: Option<String>,
    pub mcp_hub: McpHubInfo,
    pub acp_sessions: Vec<AcpSessionInfo>,
    pub pty_sessions: Vec<PtyInfo>,
    pub recent_logs: Vec<DiagnosticLogEntry>,
    #[serde(default)]
    pub managed_instances: Vec<SelfDebugInstanceInfo>,
    #[serde(default)]
    pub last_self_check: Option<SelfCheckResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfDebugLaunchResult {
    #[serde(default)]
    pub instance_id: Option<String>,
    pub pid: Option<u32>,
    pub mode: String,
    pub message: String,
}

/* ── Multi-Device Co-Connection (Pure Rust iroh P2P + Seq EventBus, UniFFI-ready) ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceScope {
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "chat")]
    Chat,
    #[serde(rename = "approve")]
    Approve,
    #[serde(rename = "write")]
    Write,
    #[serde(rename = "terminal")]
    Terminal,
    #[serde(rename = "admin")]
    Admin,
    /// Reserved for future low-priority Remote Desktop view access (never granted by default).
    #[serde(rename = "desktop:view")]
    DesktopView,
    /// Reserved for future low-priority Remote Desktop control access (never granted by default).
    #[serde(rename = "desktop:control")]
    DesktopControl,
}

impl DeviceScope {
    pub fn default_client_scopes() -> Vec<Self> {
        vec![
            Self::Read,
            Self::Chat,
            Self::Approve,
            Self::Write,
            Self::Terminal,
        ]
    }

    pub fn full_owner_scopes() -> Vec<Self> {
        vec![
            Self::Read,
            Self::Chat,
            Self::Approve,
            Self::Write,
            Self::Terminal,
            Self::Admin,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub endpoint_id: String,
    pub device_name: String,
    pub platform: String,
    pub scopes: Vec<DeviceScope>,
    pub paired_at: String,
    pub last_seen_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostRecord {
    pub endpoint_id: String,
    pub host_name: String,
    pub endpoint_addr_json: String,
    pub scopes: Vec<DeviceScope>,
    pub always_on: bool,
    pub last_seq: u64,
    pub paired_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingTicketInfo {
    pub uri: String,
    pub host_name: String,
    pub endpoint_id: String,
    pub expires_at: String,
    pub default_scopes: Vec<DeviceScope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct P2pStatusInfo {
    pub running: bool,
    pub endpoint_id: Option<String>,
    pub host_name: String,
    pub relay_url: Option<String>,
    pub direct_addrs: Vec<String>,
    pub active_connections: usize,
    pub paired_device_count: usize,
    pub latest_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostStatus {
    pub endpoint_id: String,
    pub host_name: String,
    pub scopes: Vec<DeviceScope>,
    pub always_on: bool,
    /// "connected" | "connecting" | "offline"
    pub state: String,
    pub last_seq: u64,
    pub paired_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/* ── Gitea Online Auto-Updater & Blind Push Webhook ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAssetInfo {
    pub name: String,
    pub download_url: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckRequest {
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub release_tag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub release_tag: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub html_url: Option<String>,
    pub matched_asset: Option<UpdateAssetInfo>,
    pub all_assets: Vec<UpdateAssetInfo>,
    pub auth_source: String,
    pub checked_at: String,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<UpdateSourceKind>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallRequest {
    #[serde(default)]
    pub release_tag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallResult {
    pub ok: bool,
    pub version: String,
    pub downloaded_path: String,
    pub installed_path: Option<String>,
    pub relaunch_triggered: bool,
    #[serde(default)]
    pub ready_to_restart: bool,
    pub sha256_verified: bool,
    #[serde(default)]
    pub release_tag: Option<String>,
    #[serde(default)]
    pub release_name: Option<String>,
    #[serde(default)]
    pub release_notes: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingUpdateRecord {
    pub version: String,
    #[serde(default)]
    pub release_tag: String,
    #[serde(default)]
    pub release_name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub downloaded_path: String,
    #[serde(default)]
    pub staged_app_path: Option<String>,
    #[serde(default)]
    pub target_app_path: Option<String>,
    #[serde(default)]
    pub ready_to_restart: bool,
    #[serde(default)]
    pub sha256_verified: bool,
    #[serde(default)]
    pub saved_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterStateSnapshot {
    pub current_version: String,
    #[serde(default)]
    pub last_seen_version: Option<String>,
    #[serde(default)]
    pub pending_update: Option<PendingUpdateRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRelaunchRequest {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub release_tag: Option<String>,
    #[serde(default)]
    pub release_name: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub pub_date: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRelaunchResult {
    pub ok: bool,
    pub version: String,
    pub relaunch_triggered: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    pub stage: String,
    pub version: Option<String>,
    pub percent: Option<f64>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushWebhookTestResult {
    pub ok: bool,
    pub message: String,
}

/* ── Personal Mesh Identity, Governance, Capability Probe & Shared BOTs ── */

fn default_privacy_mode() -> String {
    "auto".to_string()
}

fn default_ephemeral_disk_budget_gb() -> u32 {
    8
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInboundPolicy {
    #[serde(default = "default_true")]
    pub allow_remote_exec: bool,
    #[serde(default)]
    pub allow_tunnel_ports: Vec<u16>,
    #[serde(default)]
    pub allow_desktop_view: bool,
    #[serde(default)]
    pub allow_desktop_control: bool,
    #[serde(default = "default_privacy_mode")]
    pub privacy_mode: String,
    #[serde(default = "default_ephemeral_disk_budget_gb")]
    pub ephemeral_disk_budget_gb: u32,
}

impl Default for LocalInboundPolicy {
    fn default() -> Self {
        Self {
            allow_remote_exec: true,
            allow_tunnel_ports: Vec::new(),
            allow_desktop_view: false,
            allow_desktop_control: false,
            privacy_mode: default_privacy_mode(),
            ephemeral_disk_budget_gb: default_ephemeral_disk_budget_gb(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCapabilityManifest {
    pub os: String,
    pub arch: String,
    pub hostname: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub engines: Vec<String>,
    #[serde(default)]
    pub bound_repos: Vec<String>,
    pub free_disk_gb: f64,
    pub disk_budget_gb: u32,
    pub probed_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshTransportMode {
    Auto,
    Ssh,
    P2p,
}

impl Default for MeshTransportMode {
    fn default() -> Self {
        Self::Auto
    }
}

impl MeshTransportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ssh => "ssh",
            Self::P2p => "p2p",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ssh" => Self::Ssh,
            "p2p" => Self::P2p,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshHostKeyPolicy {
    AcceptNew,
    Strict,
}

impl Default for SshHostKeyPolicy {
    fn default() -> Self {
        Self::AcceptNew
    }
}

impl SshHostKeyPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AcceptNew => "accept_new",
            Self::Strict => "strict",
        }
    }

    pub fn ssh_cli_value(self) -> &'static str {
        match self {
            Self::AcceptNew => "accept-new",
            Self::Strict => "yes",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "strict" | "yes" => Self::Strict,
            _ => Self::AcceptNew,
        }
    }
}

pub const DEFAULT_REMOTE_API_PORT: u16 = 8790;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshNodeTransportConfig {
    pub node_id: String,
    #[serde(default)]
    pub transport_mode: MeshTransportMode,
    #[serde(default)]
    pub ssh_target: Option<String>,
    #[serde(default)]
    pub ssh_port: Option<u16>,
    #[serde(default)]
    pub ssh_identity_file: Option<String>,
    #[serde(default = "default_remote_api_port")]
    pub remote_api_port: u16,
    #[serde(default)]
    pub host_key_policy: SshHostKeyPolicy,
}

fn default_remote_api_port() -> u16 {
    DEFAULT_REMOTE_API_PORT
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshConfigureNodeTransportRequest {
    pub node_id: String,
    pub transport_mode: MeshTransportMode,
    #[serde(default)]
    pub ssh_target: Option<String>,
    #[serde(default)]
    pub ssh_port: Option<u16>,
    #[serde(default)]
    pub ssh_identity_file: Option<String>,
    #[serde(default)]
    pub remote_api_port: Option<u16>,
    #[serde(default)]
    pub host_key_policy: Option<SshHostKeyPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshProbeNodeTransportResult {
    pub node_id: String,
    pub ok: bool,
    pub active_path_kind: String,
    pub rtt_ms: Option<u32>,
    pub server_version: Option<String>,
    pub diag_code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshEnrollServerViaSshRequest {
    pub ssh_target: String,
    #[serde(default)]
    pub ssh_port: Option<u16>,
    #[serde(default)]
    pub ssh_identity_file: Option<String>,
    #[serde(default)]
    pub remote_api_port: Option<u16>,
    #[serde(default)]
    pub host_key_policy: Option<SshHostKeyPolicy>,
    #[serde(default)]
    pub transport_mode: Option<MeshTransportMode>,
    #[serde(default)]
    pub host_name: Option<String>,
    #[serde(default)]
    pub data_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshEnrollServerViaSshResult {
    pub ok: bool,
    pub node_id: String,
    pub display_name: String,
    pub mesh_id: String,
    pub sas_code: String,
    pub daemon_ready: bool,
    pub active_path_kind: String,
    pub rtt_ms: Option<u32>,
    pub server_version: Option<String>,
    pub diag_code: Option<String>,
    pub message: String,
    pub status: MeshStatusSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshPrebindServerSshRequest {
    pub ssh_target: String,
    #[serde(default)]
    pub ssh_port: Option<u16>,
    #[serde(default)]
    pub ssh_identity_file: Option<String>,
    #[serde(default)]
    pub remote_api_port: Option<u16>,
    #[serde(default)]
    pub host_key_policy: Option<SshHostKeyPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshNodeRecord {
    pub node_id: String,
    pub display_name: String,
    pub role: String,
    pub platform: String,
    pub os: String,
    pub arch: String,
    pub online: bool,
    pub path_kind: String,
    pub rtt_ms: Option<u32>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub bound_repos: Vec<String>,
    pub is_self: bool,
    pub is_revoked: bool,
    pub last_seen_at: String,
    #[serde(default)]
    pub transport_mode: Option<MeshTransportMode>,
    #[serde(default)]
    pub ssh_target: Option<String>,
    #[serde(default)]
    pub ssh_port: Option<u16>,
    #[serde(default)]
    pub ssh_identity_file: Option<String>,
    #[serde(default)]
    pub remote_api_port: Option<u16>,
    #[serde(default)]
    pub host_key_policy: Option<SshHostKeyPolicy>,
    #[serde(default)]
    pub transport_diag_code: Option<String>,
    #[serde(default)]
    pub transport_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshStatusSnapshot {
    pub initialized: bool,
    pub mesh_id: Option<String>,
    pub mesh_name: String,
    pub self_node_id: Option<String>,
    pub self_role: String,
    pub privacy_mode: String,
    pub relay_url: Option<String>,
    pub online_count: usize,
    pub total_count: usize,
    #[serde(default)]
    pub nodes: Vec<MeshNodeRecord>,
    pub self_capabilities: NodeCapabilityManifest,
    pub inbound_policy: LocalInboundPolicy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshInitResult {
    pub status: MeshStatusSnapshot,
    pub recovery_phrase: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshCreateEnrollTicketRequest {
    #[serde(default, alias = "role", alias = "intendedRole")]
    pub target_role: Option<String>,
    #[serde(default)]
    pub ttl_secs: Option<u64>,
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
    #[serde(default)]
    pub relay_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshEnrollTicketResult {
    pub ticket_uri: String,
    pub sas_code: String,
    pub expires_at: String,
    pub target_role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshEnrollDeviceRequest {
    #[serde(alias = "uri", alias = "ticket")]
    pub ticket_uri: String,
    #[serde(default, alias = "deviceName", alias = "name")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub sas_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshRevokeNodeRequest {
    pub node_id: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default, alias = "cascadeIssuedCerts")]
    pub cascade: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedBotRecord {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub description: String,
    pub host_node_id: String,
    pub host_node_name: String,
    pub engine: String,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub schedule_cron: Option<String>,
    pub status: String,
    pub scope_summary: String,
    pub thread_id: Option<String>,
    pub last_run_at: Option<String>,
    pub last_summary: Option<String>,
    #[serde(default)]
    pub is_native: bool,
    #[serde(default)]
    pub is_supervisor: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSharedBotRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub handle: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub host_node_id: Option<String>,
    #[serde(default)]
    pub host_node_name: Option<String>,
    pub engine: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub schedule_cron: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub scope_summary: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub last_summary: Option<String>,
    #[serde(default)]
    pub is_supervisor: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshAuditLogEntry {
    pub id: i64,
    pub timestamp: i64,
    pub event_kind: String,
    pub actor_node_id: Option<String>,
    pub target_node_id: Option<String>,
    pub scope_mask: Option<i64>,
    pub detail_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBindingRecord {
    pub project_key: String,
    pub local_repo_id: Option<String>,
    pub local_path: Option<String>,
    pub binding_role: String,
    pub preferred_remote: String,
    pub disk_quota_bytes: Option<i64>,
    pub estimated_disk_bytes: i64,
    pub last_accessed_at: String,
}

/* ── M3 Live Mesh Runtime: Loopback Tunnels, Local-First Sync, Disk Budget & Shared BOT Runs ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTunnelRecord {
    pub tunnel_id: String,
    pub node_id: String,
    pub node_name: String,
    pub target_host: String,
    pub remote_port: u16,
    pub local_bind_addr: String,
    pub local_port: u16,
    pub preview_url: String,
    pub label: String,
    pub status: String,
    pub alpn: String,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTunnelRequest {
    pub node_id: String,
    #[serde(default)]
    pub remote_host: Option<String>,
    pub remote_port: u16,
    #[serde(default)]
    pub local_port: Option<u16>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshSyncNowRequest {
    #[serde(default)]
    pub mailbox_mode: Option<String>,
    #[serde(default)]
    pub mailbox_path: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub dry_run: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLeaseSummary {
    pub thread_id: String,
    pub holder_node_id: String,
    pub holder_node_name: String,
    pub lease_epoch: u64,
    pub fencing_token: String,
    pub is_local_holder: bool,
    pub released: bool,
    pub wip_commit_oid: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshSyncStatusSnapshot {
    pub ok: bool,
    pub mailbox_mode: String,
    pub mailbox_target: String,
    pub atomic_cas_lease: bool,
    pub pushed_events: usize,
    pub pulled_events: usize,
    pub synced_threads: usize,
    #[serde(default)]
    pub active_leases: Vec<ThreadLeaseSummary>,
    pub last_synced_at: String,
    pub summary: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshTakeOverThreadRequest {
    pub thread_id: String,
    #[serde(default)]
    pub mailbox_mode: Option<String>,
    #[serde(default)]
    pub mailbox_path: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub capture_shadow_wip: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshTakeOverResult {
    pub ok: bool,
    pub thread_id: String,
    pub previous_holder_node_id: Option<String>,
    pub holder_node_id: String,
    pub lease_epoch: u64,
    pub fencing_token: String,
    pub wip_ref: Option<String>,
    pub wip_commit_oid: Option<String>,
    pub diverged_ref: Option<String>,
    pub rehydration_pack_bytes: usize,
    pub rehydration_estimated_tokens: usize,
    pub rehydration_was_compressed: bool,
    pub rehydration_preview: String,
    #[serde(default)]
    pub skipped_secret_files: Vec<String>,
    pub taken_over_at: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralDiskEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub tier: String,
    pub protected: bool,
    pub size_bytes: u64,
    pub last_accessed_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskBudgetStatusSnapshot {
    pub ephemeral_root: String,
    pub budget_gb: u32,
    pub budget_bytes: u64,
    pub used_bytes: u64,
    pub used_gb: f64,
    pub usage_percent: f64,
    pub host_free_gb: f64,
    pub host_free_floor_gb: f64,
    pub pinned_count: usize,
    pub warm_count: usize,
    #[serde(default)]
    pub entries: Vec<EphemeralDiskEntry>,
    pub needs_gc: bool,
    pub scanned_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskGcResult {
    pub ok: bool,
    pub reclaimed_bytes: u64,
    pub reclaimed_gb: f64,
    #[serde(default)]
    pub evicted_paths: Vec<String>,
    pub preserved_pinned_count: usize,
    pub status: DiskBudgetStatusSnapshot,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedBotRunResult {
    pub ok: bool,
    pub bot: SharedBotRecord,
    pub thread_id: String,
    pub executed_locally: bool,
    pub summary: String,
    pub ran_at: String,
    pub duration_ms: u64,
}

/* ── M4 In-App Remote Desktop Media (`keel/media/1`) & Triple-Lock Consent Types ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopMediaCapsInfo {
    pub os: String,
    pub arch: String,
    pub screen_width: u16,
    pub screen_height: u16,
    pub capture_backend: String,
    pub screen_permission_granted: bool,
    pub hardware_h264_encode: bool,
    pub hardware_hevc_encode: bool,
    pub supports_input_injection: bool,
    pub supported_codecs: Vec<String>,
    pub lock_watchdog_supported: bool,
}

fn default_desktop_consent_direction() -> String {
    "inbound".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopConsentRequestRecord {
    pub request_id: String,
    #[serde(default = "default_desktop_consent_direction")]
    pub direction: String, // "inbound" | "outbound"
    pub peer_node_id: String,
    pub peer_display_name: String,
    pub peer_short_fingerprint: String,
    pub peer_role: String,
    pub peer_platform: String,
    pub path_kind: String,
    pub rtt_ms: Option<u32>,
    pub requested_scopes: Vec<String>,
    pub ttl_secs: i64,
    pub allow_clipboard: bool,
    pub reason: String,
    pub created_at: String,
    pub expires_at: String,
    pub remaining_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopConsentGrantRecord {
    pub grant_id: String,
    #[serde(default = "default_desktop_consent_direction")]
    pub direction: String, // "inbound" | "outbound"
    pub peer_node_id: String,
    pub peer_display_name: String,
    pub peer_short_fingerprint: String,
    pub mode: String, // "view_only" | "control"
    pub granted_scopes: Vec<String>,
    pub media_stream_active: bool,
    pub allow_clipboard: bool,
    pub issued_at: String,
    pub expires_at: String,
    pub remaining_secs: i64,
    pub idle_remaining_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopViewportSessionRecord {
    pub session_id: u8,
    pub grant_id: String,
    pub target_node_id: String,
    pub target_display_name: String,
    pub target_os: String,
    pub mode: String, // "view_only" | "control"
    pub codec: String, // "h264" | "jpeg" | "telemetry"
    pub capture_backend: String,
    pub width: u16,
    pub height: u16,
    pub target_fps: u16,
    pub current_fps: f32,
    pub target_bitrate_kbps: u32,
    pub path_kind: String,
    pub rtt_ms: u32,
    pub loss_permille: u16,
    pub fec_enabled: bool,
    pub fec_recovered_shards: u64,
    pub frames_sent: u64,
    pub frames_dropped_early: u64,
    pub cursor_hz: u16,
    pub relay_degraded: bool,
    pub started_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopAuditEntry {
    pub id: String,
    pub timestamp: String,
    pub action: String,
    pub peer_node_id: Option<String>,
    pub outcome: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopMediaStatusSnapshot {
    pub caps: DesktopMediaCapsInfo,
    pub guard_mode_engaged: bool,
    pub physical_input_suppressed_ms: u64,
    pub os_screen_locked: bool,
    #[serde(default)]
    pub pending_requests: Vec<DesktopConsentRequestRecord>,
    #[serde(default)]
    pub active_grants: Vec<DesktopConsentGrantRecord>,
    pub active_viewport: Option<DesktopViewportSessionRecord>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub audit_log: Vec<DesktopAuditEntry>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestDesktopConsentRequest {
    pub node_id: String,
    #[serde(default)]
    pub request_control: bool,
    #[serde(default)]
    pub ttl_secs: Option<i64>,
    #[serde(default)]
    pub allow_clipboard: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RespondDesktopConsentRequest {
    pub request_id: String,
    /// "deny" | "view_only" | "control"
    pub decision: String,
    #[serde(default)]
    pub ttl_secs: Option<i64>,
    #[serde(default)]
    pub allow_clipboard: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartDesktopStreamRequest {
    pub node_id: String,
    #[serde(default)]
    pub grant_id: Option<String>,
    #[serde(default)]
    pub preferred_codec: Option<String>,
    #[serde(default)]
    pub max_width: Option<u16>,
    #[serde(default)]
    pub max_height: Option<u16>,
    #[serde(default)]
    pub max_fps: Option<u16>,
    #[serde(default)]
    pub simulated_loss_permille: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendDesktopInputRequest {
    pub grant_id: String,
    pub session_id: u8,
    pub input_seq: u32,
    pub kind: String, // "pointer_move_abs" | "pointer_move_rel" | "mouse_button" | "wheel" | "key" | "ime_commit_text" | "clipboard_sync" | "release_all_keys"
    #[serde(default)]
    pub display_id: u32,
    #[serde(default)]
    pub x_norm: u16,
    #[serde(default)]
    pub y_norm: u16,
    #[serde(default)]
    pub dx: i16,
    #[serde(default)]
    pub dy: i16,
    #[serde(default)]
    pub button: u8,
    #[serde(default)]
    pub pressed: bool,
    #[serde(default)]
    pub precise_pixels: bool,
    #[serde(default)]
    pub usb_hid_usage: u16,
    #[serde(default)]
    pub modifiers: u8,
    #[serde(default)]
    pub utf8_text: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub clipboard_b64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendDesktopInputResult {
    pub accepted: bool,
    pub suppressed_by_physical_input: bool,
    pub physical_suppress_remaining_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyKillDesktopResult {
    pub ok: bool,
    pub revoked_grants: usize,
    pub stopped_sessions: usize,
    pub release_all_keys_dispatched: bool,
    pub elapsed_ms: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopFrameEventPayload {
    pub session_id: u8,
    pub frame_id: u32,
    pub codec: String, // "h264" | "jpeg" | "telemetry"
    pub is_keyframe: bool,
    pub width: u16,
    pub height: u16,
    pub capture_ts_ms: i64,
    pub sps_pps_b64: Option<String>,
    pub data_b64: String,
    pub fec_recovered_shards: usize,
    pub bitrate_kbps: u32,
    pub fps: f32,
    pub loss_permille: u16,
    pub fec_enabled: bool,
    pub relay_degraded: bool,
    pub host_name: String,
    pub capture_backend: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCursorEventPayload {
    pub session_id: u8,
    pub display_id: u32,
    pub x_norm: u16,
    pub y_norm: u16,
    pub visible: bool,
    pub capture_ts_us: u32,
}

/* ── Antigravity (`agy acp`) Unification: Slash Commands, Modes, Plan, Daemon & Native Swarm ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSlashCommand {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub input_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPlanEntry {
    pub content: String,
    pub status: String,
    #[serde(default)]
    pub priority: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSessionModeState {
    pub thread_id: String,
    pub session_id: Option<String>,
    pub engine: Option<EngineId>,
    pub mode: String,
    pub applied_live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgyDaemonStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub active_sessions: usize,
    pub app_data_dir: String,
    pub gemini_dir: String,
    pub isolated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLoginResult {
    pub ok: bool,
    pub engine: EngineId,
    pub authenticated: bool,
    pub launched: bool,
    pub command: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSwarmThreadGroup {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSwarmMember {
    pub name: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub state: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSwarmBoardPost {
    pub seq: u64,
    pub agent: String,
    pub text: String,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSwarmScreenshot {
    pub path: String,
    pub caption: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub seq: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSwarmSnapshot {
    pub active: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub goal_title: Option<String>,
    #[serde(default)]
    pub goal_line: Option<String>,
    #[serde(default)]
    pub threads: Vec<NativeSwarmThreadGroup>,
    #[serde(default)]
    pub tasks: HashMap<String, String>,
    #[serde(default)]
    pub members: Vec<NativeSwarmMember>,
    #[serde(default)]
    pub board: Vec<NativeSwarmBoardPost>,
    #[serde(default)]
    pub screenshots: Vec<NativeSwarmScreenshot>,
}

/* ── Authoritative Thread Message Queue & Mid-Turn Steering ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteeringCapability {
    /// Natively supports concurrent `session/prompt` during an active turn (e.g., `agy acp --stdio`).
    ConcurrentPrompt,
    /// Supports ACP `_session/steering` extension advertised via initialize `_meta`.
    ExtensionSteer,
    /// Supports `/steer <text>` advertised via `available_commands_update`.
    SlashSteerCommand,
    /// Does not support lossless mid-turn steering (queue + explicit interrupt-and-send).
    #[default]
    QueueOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedMessageSource {
    #[default]
    User,
    AgentWake,
    Automation,
    Remote,
}

impl QueuedMessageSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::AgentWake => "agent_wake",
            Self::Automation => "automation",
            Self::Remote => "remote",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "agent_wake" => Self::AgentWake,
            "automation" => Self::Automation,
            "remote" => Self::Remote,
            _ => Self::User,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedDeliveryMode {
    #[default]
    Queue,
    Steer,
}

impl QueuedDeliveryMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Steer => "steer",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "steer" => Self::Steer,
            _ => Self::Queue,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedMessageState {
    #[default]
    Waiting,
    Dispatched,
    Returned,
    Withdrawn,
}

impl QueuedMessageState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Dispatched => "dispatched",
            Self::Returned => "returned",
            Self::Withdrawn => "withdrawn",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dispatched" => Self::Dispatched,
            "returned" => Self::Returned,
            "withdrawn" => Self::Withdrawn,
            _ => Self::Waiting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuePauseReason {
    Stopped,
    Failed,
    Cleared,
    Restarted,
}

impl QueuePauseReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Cleared => "cleared",
            Self::Restarted => "restarted",
        }
    }

    pub fn from_str_opt(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stopped" => Some(Self::Stopped),
            "failed" => Some(Self::Failed),
            "cleared" => Some(Self::Cleared),
            "restarted" => Some(Self::Restarted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchBlockReason {
    Changed,
    Working,
    Stopping,
    Prompt,
    Editing,
    Held,
    Command,
    Separate,
    Settings,
    Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDeliveryPreference {
    #[default]
    Auto,
    QueueIfActive,
    SteerNow,
    InterruptAndSend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedSendNowMode {
    #[default]
    Auto,
    Steer,
    Interrupt,
    Send,
    Retry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditLeaseAction {
    Acquire,
    Renew,
    Release,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessageCard {
    pub id: String,
    pub thread_id: String,
    pub position: i64,
    pub source: QueuedMessageSource,
    pub delivery_mode: QueuedDeliveryMode,
    pub state: QueuedMessageState,
    #[serde(default)]
    pub hold_reason: Option<String>,
    #[serde(default)]
    pub returned_reason: Option<String>,
    pub engine: EngineId,
    #[serde(default)]
    pub custom_agent_id: Option<String>,
    #[serde(default)]
    pub mention: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub agent_handle: Option<String>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub effort_override: Option<String>,
    #[serde(default)]
    pub skip_orchestration_hint: bool,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
    pub body_fingerprint: String,
    #[serde(default)]
    pub steer_into_turn_id: Option<String>,
    pub queued_seq: i64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub firewall_tainted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editing_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_lease_expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadQueuePause {
    pub reason: QueuePauseReason,
    pub pause_seq: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadQueueStateRow {
    pub thread_id: String,
    pub queue_seq: i64,
    pub pause_reason: Option<QueuePauseReason>,
    pub pause_seq: i64,
    pub resumed_seq: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedEditLease {
    pub thread_id: String,
    pub message_id: String,
    pub editor_id: String,
    pub expected_fingerprint: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadQueueSnapshot {
    pub thread_id: String,
    pub cards: Vec<QueuedMessageCard>,
    #[serde(default)]
    pub queue_pause: Option<ThreadQueuePause>,
    #[serde(default)]
    pub next_eligible_id: Option<String>,
    #[serde(default)]
    pub blocked_by_interaction: bool,
    #[serde(default)]
    pub editing_blocked_from_id: Option<String>,
    pub batch_revision: i64,
    #[serde(default)]
    pub batch_block: Option<BatchBlockReason>,
    pub steering_capability: SteeringCapability,
    #[serde(default)]
    pub is_busy: bool,
    #[serde(default)]
    pub active_turn_id: Option<String>,
    #[serde(default)]
    pub active_model: Option<String>,
    #[serde(default)]
    pub active_effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueThreadPromptRequest {
    pub thread_id: String,
    pub engine: EngineId,
    pub text: String,
    #[serde(default)]
    pub client_operation_id: Option<String>,
    #[serde(default)]
    pub source: QueuedMessageSource,
    #[serde(default)]
    pub delivery: PromptDeliveryPreference,
    #[serde(default)]
    pub mention: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub agent_handle: Option<String>,
    #[serde(default)]
    pub custom_agent_id: Option<String>,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
    #[serde(default)]
    pub model_override: Option<String>,
    #[serde(default)]
    pub effort_override: Option<String>,
    #[serde(default)]
    pub skip_orchestration_hint: bool,
    #[serde(default)]
    pub steer_into_turn_id: Option<String>,
    #[serde(default)]
    pub firewall_tainted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueThreadPromptResponse {
    pub status: String, // "dispatched" | "queued" | "steered"
    #[serde(default)]
    pub card: Option<QueuedMessageCard>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub user_item: Option<StreamItem>,
    pub snapshot: ThreadQueueSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateQueuedMessageRequest {
    pub thread_id: String,
    pub message_id: String,
    pub expected_fingerprint: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
    #[serde(default)]
    pub editor_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateQueuedMessageResponse {
    pub updated: bool,
    #[serde(default)]
    pub conflict_reason: Option<String>,
    #[serde(default)]
    pub card: Option<QueuedMessageCard>,
    pub snapshot: ThreadQueueSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManageQueuedEditLeaseRequest {
    pub thread_id: String,
    pub message_id: String,
    pub editor_id: String,
    pub action: EditLeaseAction,
    #[serde(default)]
    pub expected_fingerprint: Option<String>,
    #[serde(default)]
    pub ttl_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditLeaseResult {
    pub ok: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    pub snapshot: ThreadQueueSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveQueuedMessageRequest {
    pub thread_id: String,
    pub message_id: String,
    #[serde(default)]
    pub before_id: Option<String>,
    #[serde(default)]
    pub after_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendAllQueuedRequest {
    pub thread_id: String,
    pub expected_revision: i64,
    pub message_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendAllQueuedResponse {
    pub ok: bool,
    #[serde(default)]
    pub block_reason: Option<BatchBlockReason>,
    #[serde(default)]
    pub dispatched_card_id: Option<String>,
    #[serde(default)]
    pub split_card_ids: Vec<String>,
    pub snapshot: ThreadQueueSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerStatusPhase {
    WaitingRead,
    Read,
    Answered,
    NotAnsweredBeforeStop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSteerStatusEvent {
    pub thread_id: String,
    pub session_id: String,
    pub message_id: String,
    pub phase: SteerStatusPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTurnStartedEvent {
    pub thread_id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    pub engine: EngineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_agent_id: Option<String>,
    pub source: QueuedMessageSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_item: Option<StreamItem>,
    pub is_steer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTurnFinishedEvent {
    pub thread_id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    pub engine: EngineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_item: Option<StreamItem>,
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub is_steer: bool,
}

/* =========================================================================
 * Bot TodoList & Activity Timeline (v1.2)
 * ========================================================================= */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedSubtaskBrief {
    pub child_thread_id: String,
    pub slug: String,
    pub role: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<EngineId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodoActivity {
    pub id: String,
    pub todo_id: String,
    /// `"bot" | "user" | "system"`
    pub actor_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    pub actor_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_handle: Option<String>,
    /// `"created" | "status_changed" | "delegated" | "subtask_settled" | "question_asked" | "question_answered" | "comment" | "reassigned"`
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_status: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_set_id: Option<String>,
    #[serde(default)]
    pub meta: serde_json::Value,
    pub created_at: String,
}

fn default_bot_todo_version() -> i64 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodoDeliverableLink {
    /// `"spec" | "file" | "diff" | "commit" | "release" | "url" | "chat_anchor"`
    pub kind: String,
    pub label: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodoDeliverablePayload {
    #[serde(default)]
    pub summary_markdown: String,
    #[serde(default)]
    pub links: Vec<BotTodoDeliverableLink>,
    #[serde(default)]
    pub delivered_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_stream_item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodoRecord {
    pub id: String,
    pub seq: i64,
    pub bot_id: String,
    pub bot_handle: String,
    pub bot_name: String,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_subtasks: Vec<LinkedSubtaskBrief>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_set_id: Option<String>,
    #[serde(default)]
    pub has_pending_decision: bool,
    pub title: String,
    pub acceptance_criteria: String,
    /// `"todo" | "in_progress" | "waiting" | "done" | "cancelled"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_summary: Option<String>,
    /// `"bot" | "user" | "system"`
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub firewall_tainted: bool,
    #[serde(default)]
    pub deliverable_unread: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliverable: Option<BotTodoDeliverablePayload>,
    #[serde(default = "default_bot_todo_version")]
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodoDetail {
    pub todo: BotTodoRecord,
    pub activities: Vec<BotTodoActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_question_set: Option<crate::commands::plan_qa::StructuredQuestionSet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBotTodoParams {
    pub bot_id: String,
    pub bot_handle: String,
    pub bot_name: String,
    pub thread_id: String,
    #[serde(default)]
    pub repo_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub acceptance_criteria: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub actor_id: Option<String>,
    #[serde(default)]
    pub actor_name: Option<String>,
    #[serde(default)]
    pub actor_handle: Option<String>,
    #[serde(default)]
    pub initial_body: Option<String>,
    #[serde(default)]
    pub child_thread_id: Option<String>,
    #[serde(default)]
    pub question_set_id: Option<String>,
    #[serde(default)]
    pub client_op_id: Option<String>,
    #[serde(default)]
    pub firewall_tainted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTodoCreateOutcome {
    pub detail: BotTodoDetail,
    pub deduped: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBotTodoParams {
    pub todo_ref: String,
    #[serde(default)]
    pub bot_id_hint: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub acceptance_criteria: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub resolution_summary: Option<String>,
    #[serde(default)]
    pub assignee_bot_id: Option<String>,
    #[serde(default)]
    pub assignee_bot_handle: Option<String>,
    #[serde(default)]
    pub assignee_bot_name: Option<String>,
    #[serde(default)]
    pub child_thread_id: Option<String>,
    #[serde(default)]
    pub question_set_id: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub actor_kind: Option<String>,
    #[serde(default)]
    pub actor_id: Option<String>,
    #[serde(default)]
    pub actor_name: Option<String>,
    #[serde(default)]
    pub actor_handle: Option<String>,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub force_reason: Option<String>,
    #[serde(default)]
    pub waiting_note: Option<String>,
    #[serde(default)]
    pub deliverable_links: Option<Vec<BotTodoDeliverableLink>>,
    #[serde(default)]
    pub anchor_stream_item_id: Option<String>,
    #[serde(default)]
    pub mark_deliverable_read: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkBotTodoDeliverableReadResponse {
    pub updated_count: usize,
    pub updated_todos: Vec<BotTodoRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddBotTodoActivityParams {
    pub todo_ref: String,
    #[serde(default)]
    pub bot_id_hint: Option<String>,
    pub actor_kind: String,
    #[serde(default)]
    pub actor_id: Option<String>,
    pub actor_name: String,
    #[serde(default)]
    pub actor_handle: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub from_status: Option<String>,
    #[serde(default)]
    pub to_status: Option<String>,
    pub body: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub child_thread_id: Option<String>,
    #[serde(default)]
    pub question_set_id: Option<String>,
    #[serde(default)]
    pub meta: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListBotTodosParams {
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    /// `"active" | "closed" | "all"`
    #[serde(default)]
    pub status_filter: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddBotTodoCommentResponse {
    pub detail: BotTodoDetail,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enqueued_message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteBotTodoResponse {
    pub deleted_id: String,
    pub seq: i64,
}

/* ── Active-Turn Live Progress Snapshot (Mid-Run Subthread Continuity) ── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLiveTurnToolEvent {
    /// `"tool_call" | "tool_result" | "status"`
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub text: String,
    pub time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLiveTurnSnapshot {
    pub thread_id: String,
    pub session_id: String,
    pub engine: EngineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Unix epoch milliseconds when the active turn started.
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    /// `"thinking" | "tool" | "streaming" | "cancelling"`
    pub phase: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub thought: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tool_name: Option<String>,
    pub total_tool_calls: usize,
    #[serde(default)]
    pub recent_tool_events: Vec<AcpLiveTurnToolEvent>,
    #[serde(default)]
    pub plan_entries: Vec<AcpPlanEntry>,
}

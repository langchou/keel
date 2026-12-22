use crate::bot_runner::{
    sanitize_host_name, sanitize_identifier, BlindPushKind, BlindPushNotifier, BlindPushPayload,
};
use crate::error::{ServerError, ServerResult};
use chrono::Utc;
use keel_mesh::identity::csprng_bytes;
use keel_mesh::{ExecOutputChannel, RpcStreamSender};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};

/// Default per-turn timeout for remote interactive ACP prompts (5 minutes).
pub const DEFAULT_ACP_TURN_TIMEOUT_SECS: u64 = 300;

/// Default remote permission approval wait timeout before fail-closed rejection (5 minutes).
pub const DEFAULT_PERMISSION_TIMEOUT_SECS: u64 = 300;

/// Maximum bytes read by `fs/read_text_file` (2 MiB).
const MAX_FS_READ_BYTES: usize = 2 * 1024 * 1024;

/// Maximum characters accumulated in assistant reply text for safety (1 MiB).
const MAX_REPLY_TEXT_BYTES: usize = 1024 * 1024;

/// Sensitive server environment variables scrubbed from spawned ACP child processes.
const SCRUBBED_ACP_ENV_VARS: &[&str] = &[
    "KEEL_SERVER_API_TOKEN",
    "KEEL_PUSH_WEBHOOK_URL",
    "KEEL_ENROLL_TICKET",
    "KEEL_MESH_ROOT_MNEMONIC",
];

/// Supported universal ACP engines hosted by `keel-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AcpEngineId {
    Agy,
    Claude,
    Cdx,
    Gemini,
    Opencode,
}

impl AcpEngineId {
    pub const ALL: [Self; 5] = [
        Self::Agy,
        Self::Claude,
        Self::Cdx,
        Self::Gemini,
        Self::Opencode,
    ];

    /// Parses canonical or alias engine identifiers (`AGY`, `antigravity`, `CLAUDE`, `CDX`, `codex`,
    /// `GEMINI`, `OPENCODE`). Returns `None` for non-ACP shell engines (`DIAGNOSTIC`, `OPS_CLI`).
    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "agy" | "antigravity" => Some(Self::Agy),
            "claude" | "claudecode" | "claude-code" | "claude_code" => Some(Self::Claude),
            "cdx" | "codex" => Some(Self::Cdx),
            "gemini" | "gemini-cli" | "gemini_cli" => Some(Self::Gemini),
            "opencode" | "open-code" | "open_code" => Some(Self::Opencode),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agy => "AGY",
            Self::Claude => "CLAUDE",
            Self::Cdx => "CDX",
            Self::Gemini => "GEMINI",
            Self::Opencode => "OPENCODE",
        }
    }

    pub const fn cli_slug(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Cdx => "codex",
            Self::Gemini => "gemini",
            Self::Opencode => "opencode",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Agy => "Antigravity",
            Self::Claude => "Claude Code",
            Self::Cdx => "Codex",
            Self::Gemini => "Gemini CLI",
            Self::Opencode => "OpenCode",
        }
    }

    pub const fn primary_binaries(self) -> &'static [&'static str] {
        match self {
            Self::Agy => &["agy"],
            Self::Claude => &["claude-code-acp"],
            Self::Cdx => &["codex-acp"],
            Self::Gemini => &["gemini"],
            Self::Opencode => &["opencode"],
        }
    }

    pub const fn primary_args(self) -> &'static [&'static str] {
        match self {
            Self::Agy => &["acp", "--stdio"],
            Self::Claude => &[],
            Self::Cdx => &[],
            Self::Gemini => &["--experimental-acp"],
            Self::Opencode => &["acp"],
        }
    }

    pub const fn fallback_binaries(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["claude"],
            Self::Cdx => &["codex"],
            Self::Agy | Self::Gemini | Self::Opencode => &[],
        }
    }

    pub const fn extra_search_paths(self) -> &'static [&'static str] {
        match self {
            Self::Agy => &["~/.local/bin/agy", "/opt/homebrew/bin/agy", "/usr/local/bin/agy"],
            Self::Claude => &[
                "~/.local/bin/claude-code-acp",
                "~/.npm-global/bin/claude-code-acp",
                "~/.cargo/bin/claude-code-acp",
                "/opt/homebrew/bin/claude-code-acp",
                "/usr/local/bin/claude-code-acp",
            ],
            Self::Cdx => &[
                "~/.local/bin/codex-acp",
                "~/.npm-global/bin/codex-acp",
                "~/.cargo/bin/codex-acp",
                "/opt/homebrew/bin/codex-acp",
                "/usr/local/bin/codex-acp",
            ],
            Self::Gemini => &[
                "~/.local/bin/gemini",
                "~/.npm-global/bin/gemini",
                "/opt/homebrew/bin/gemini",
                "/usr/local/bin/gemini",
            ],
            Self::Opencode => &[
                "~/.opencode/bin/opencode",
                "~/.local/bin/opencode",
                "/opt/homebrew/bin/opencode",
                "/usr/local/bin/opencode",
            ],
        }
    }

    pub const fn extra_fallback_paths(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &[
                "~/.local/bin/claude",
                "~/.npm-global/bin/claude",
                "/opt/homebrew/bin/claude",
                "/usr/local/bin/claude",
            ],
            Self::Cdx => &[
                "~/.local/bin/codex",
                "~/.npm-global/bin/codex",
                "/opt/homebrew/bin/codex",
                "/usr/local/bin/codex",
            ],
            Self::Agy | Self::Gemini | Self::Opencode => &[],
        }
    }

    pub const fn install_hint(self) -> &'static str {
        match self {
            Self::Agy => "Install Antigravity CLI (`agy`) and run `agy login`",
            Self::Claude => "npm i -g @zed-industries/claude-code-acp",
            Self::Cdx => "npm i -g @zed-industries/codex-acp",
            Self::Gemini => "npm i -g @google/gemini-cli",
            Self::Opencode => "curl -fsSL https://opencode.ai/install | bash",
        }
    }

    fn env_bin_key(self) -> &'static str {
        match self {
            Self::Agy => "KEEL_SERVER_ACP_AGY_BIN",
            Self::Claude => "KEEL_SERVER_ACP_CLAUDE_BIN",
            Self::Cdx => "KEEL_SERVER_ACP_CDX_BIN",
            Self::Gemini => "KEEL_SERVER_ACP_GEMINI_BIN",
            Self::Opencode => "KEEL_SERVER_ACP_OPENCODE_BIN",
        }
    }

    fn env_args_key(self) -> &'static str {
        match self {
            Self::Agy => "KEEL_SERVER_ACP_AGY_ARGS",
            Self::Claude => "KEEL_SERVER_ACP_CLAUDE_ARGS",
            Self::Cdx => "KEEL_SERVER_ACP_CDX_ARGS",
            Self::Gemini => "KEEL_SERVER_ACP_GEMINI_ARGS",
            Self::Opencode => "KEEL_SERVER_ACP_OPENCODE_ARGS",
        }
    }
}

/// Per-Bot ACP permission approval policy on `keel-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotPermissionMode {
    /// Automatically approve all ACP `session/request_permission` prompts (default for 7x24 bots).
    #[default]
    Auto,
    /// Auto-approve safe/routine actions; intercept destructive/high-risk actions and require remote approval.
    GuardDestructive,
    /// Require remote approval for every ACP permission prompt.
    AskAll,
}

impl BotPermissionMode {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "guard_destructive" | "guard-destructive" | "guard" | "destructive" => {
                Self::GuardDestructive
            }
            "ask_all" | "ask-all" | "ask" | "strict" | "manual" => Self::AskAll,
            _ => Self::Auto,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::GuardDestructive => "guard_destructive",
            Self::AskAll => "ask_all",
        }
    }
}

/// Discovery record for each universal ACP engine on this `keel-server` host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAcpEngineInfo {
    pub id: String,
    pub name: String,
    pub cli_slug: String,
    pub installed: bool,
    pub acp_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    pub install_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAcpPermissionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRemotePermissionView {
    pub request_id: String,
    pub session_id: String,
    pub thread_id: String,
    pub bot_id: String,
    pub engine: String,
    pub title: String,
    pub description: String,
    pub tool_name: String,
    pub is_destructive: bool,
    pub options: Vec<RemoteAcpPermissionOption>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAuditEntry {
    pub request_id: String,
    pub title: String,
    pub tool_name: String,
    pub is_destructive: bool,
    pub mode: String,
    pub decision: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAcpPromptRequest {
    pub bot_id: String,
    pub thread_id: String,
    pub engine: String,
    pub prompt: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub bot_handle: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub permission_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAcpPromptResponse {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    pub thread_id: String,
    pub engine: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought: Option<String>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default)]
    pub permission_decisions: Vec<PermissionAuditEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAcpSessionSummary {
    pub session_id: String,
    pub acp_session_id: String,
    pub bot_id: String,
    pub thread_id: String,
    pub engine: String,
    pub cwd: String,
    pub permission_mode: String,
    pub created_at: String,
    pub last_used_at: String,
}

#[derive(Debug, Clone)]
struct ResolvedLaunchSpec {
    binary: String,
    args: Vec<String>,
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn resolve_candidate_binary(names: &[&str], extra_paths: &[&str]) -> Option<PathBuf> {
    for name in names {
        if let Some(found) = find_in_path(name) {
            return Some(found);
        }
    }
    for raw_path in extra_paths {
        let p = expand_tilde(raw_path);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn parse_args_override(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed) {
            return parsed;
        }
    }
    trimmed.split_whitespace().map(str::to_string).collect()
}

fn resolve_engine_launch_spec(
    engine: AcpEngineId,
    overrides: &HashMap<AcpEngineId, (String, Vec<String>)>,
) -> Option<ResolvedLaunchSpec> {
    if let Some((bin, args)) = overrides.get(&engine) {
        if !bin.trim().is_empty() {
            return Some(ResolvedLaunchSpec {
                binary: bin.clone(),
                args: args.clone(),
            });
        }
    }
    if let Ok(env_bin) = std::env::var(engine.env_bin_key()) {
        let trimmed = env_bin.trim();
        if !trimmed.is_empty() {
            let args = std::env::var(engine.env_args_key())
                .ok()
                .map(|raw| parse_args_override(&raw))
                .unwrap_or_default();
            return Some(ResolvedLaunchSpec {
                binary: trimmed.to_string(),
                args,
            });
        }
    }
    let found = resolve_candidate_binary(engine.primary_binaries(), engine.extra_search_paths())?;
    let args = std::env::var(engine.env_args_key())
        .ok()
        .map(|raw| parse_args_override(&raw))
        .unwrap_or_else(|| {
            engine
                .primary_args()
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        });
    Some(ResolvedLaunchSpec {
        binary: found.to_string_lossy().into_owned(),
        args,
    })
}

/// Probes all 5 universal ACP engines on the local server host.
pub fn probe_acp_engines_with_overrides(
    overrides: &HashMap<AcpEngineId, (String, Vec<String>)>,
) -> Vec<RemoteAcpEngineInfo> {
    AcpEngineId::ALL
        .iter()
        .copied()
        .map(|engine| {
            if let Some(spec) = resolve_engine_launch_spec(engine, overrides) {
                RemoteAcpEngineInfo {
                    id: engine.as_str().to_string(),
                    name: engine.display_name().to_string(),
                    cli_slug: engine.cli_slug().to_string(),
                    installed: true,
                    acp_ready: true,
                    binary_path: Some(spec.binary),
                    install_hint: engine.install_hint().to_string(),
                }
            } else if let Some(fallback) =
                resolve_candidate_binary(engine.fallback_binaries(), engine.extra_fallback_paths())
            {
                RemoteAcpEngineInfo {
                    id: engine.as_str().to_string(),
                    name: engine.display_name().to_string(),
                    cli_slug: engine.cli_slug().to_string(),
                    installed: true,
                    acp_ready: false,
                    binary_path: Some(fallback.to_string_lossy().into_owned()),
                    install_hint: engine.install_hint().to_string(),
                }
            } else {
                RemoteAcpEngineInfo {
                    id: engine.as_str().to_string(),
                    name: engine.display_name().to_string(),
                    cli_slug: engine.cli_slug().to_string(),
                    installed: false,
                    acp_ready: false,
                    binary_path: None,
                    install_hint: engine.install_hint().to_string(),
                }
            }
        })
        .collect()
}

/// Probes all 5 universal ACP engines using PATH, standard user bin dirs, and env overrides.
pub fn probe_acp_engines() -> Vec<RemoteAcpEngineInfo> {
    probe_acp_engines_with_overrides(&HashMap::new())
}

/// Classifies whether an ACP permission request represents a destructive or high-risk operation.
pub fn is_destructive_permission(tool_kind: Option<&str>, title: &str, detail: &str) -> bool {
    if matches!(
        tool_kind.map(str::to_ascii_lowercase).as_deref(),
        Some("delete") | Some("destructive")
    ) {
        return true;
    }

    let combined = format!(
        "{} {}",
        title.to_ascii_lowercase(),
        detail.to_ascii_lowercase()
    );
    const RISKY_PATTERNS: &[&str] = &[
        "rm -rf",
        "rm -fr",
        "rm -r ",
        "unlink ",
        "shred ",
        "drop table",
        "drop database",
        "truncate ",
        "git push --force",
        "git push -f",
        "git reset --hard",
        "git clean -fd",
        "sudo ",
        "chmod 777",
        "chown -r",
        "mkfs",
        "dd if=",
        "iptables ",
        "ufw ",
        "systemctl stop",
        "systemctl restart",
        "systemctl disable",
        "service stop",
        "docker rm",
        "docker rmi",
        "docker kill",
        "docker compose down",
        "docker-compose down",
        "docker system prune",
        "reboot",
        "shutdown",
        "poweroff",
        "kill -9",
        "killall ",
        "pkill ",
        "deploy",
        "publish",
        "delete",
    ];
    RISKY_PATTERNS.iter().any(|pat| combined.contains(pat))
}

#[derive(Debug, Clone)]
struct ParsedPermission {
    title: String,
    description: String,
    tool_name: String,
    is_destructive: bool,
    options: Vec<RemoteAcpPermissionOption>,
}

fn parse_permission_params(params: &Value) -> ParsedPermission {
    let tool_call = params.get("toolCall");
    let title = tool_call
        .and_then(|t| t.get("title"))
        .or_else(|| params.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("Agent Permission Request")
        .to_string();

    let tool_kind = tool_call
        .and_then(|t| t.get("kind"))
        .or_else(|| params.get("kind"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let tool_name = tool_call
        .and_then(|t| {
            t.get("toolName")
                .or_else(|| t.get("tool_name"))
                .or_else(|| t.get("name"))
        })
        .or_else(|| params.get("toolName").or_else(|| params.get("tool_name")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| tool_kind.clone())
        .unwrap_or_else(|| title.clone());

    let raw_input_val = tool_call.and_then(|t| t.get("rawInput").or_else(|| t.get("raw_input")));
    let raw_input_text = raw_input_val
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();

    let description = params
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            if !raw_input_text.is_empty() {
                raw_input_text.clone()
            } else if let Some(ref kind) = tool_kind {
                format!("Operation kind: {kind}")
            } else {
                title.clone()
            }
        });

    let mut options: Vec<RemoteAcpPermissionOption> = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let id = opt
                        .get("optionId")
                        .or_else(|| opt.get("id"))
                        .and_then(Value::as_str)?
                        .to_string();
                    let label = opt
                        .get("name")
                        .or_else(|| opt.get("label"))
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let kind = opt.get("kind").and_then(Value::as_str).map(str::to_string);
                    Some(RemoteAcpPermissionOption { id, label, kind })
                })
                .collect()
        })
        .unwrap_or_default();

    if options.is_empty() {
        options = vec![
            RemoteAcpPermissionOption {
                id: "allow_once".to_string(),
                label: "Allow once".to_string(),
                kind: Some("allow_once".to_string()),
            },
            RemoteAcpPermissionOption {
                id: "reject_once".to_string(),
                label: "Reject".to_string(),
                kind: Some("reject_once".to_string()),
            },
        ];
    }

    let is_destructive = is_destructive_permission(tool_kind.as_deref(), &title, &description);

    ParsedPermission {
        title,
        description,
        tool_name,
        is_destructive,
        options,
    }
}

fn pick_auto_allow_option(options: &[RemoteAcpPermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| matches!(o.kind.as_deref(), Some("allow_once") | Some("allow_always")))
        .or_else(|| {
            options.iter().find(|o| {
                let lower = o.id.to_ascii_lowercase();
                lower.contains("allow") || lower.contains("approve")
            })
        })
        .map(|o| o.id.clone())
}

fn pick_auto_reject_option(options: &[RemoteAcpPermissionOption]) -> Option<String> {
    options
        .iter()
        .find(|o| matches!(o.kind.as_deref(), Some("reject_once") | Some("reject_always")))
        .or_else(|| {
            options.iter().find(|o| {
                let lower = o.id.to_ascii_lowercase();
                lower.contains("reject") || lower.contains("deny") || lower.contains("cancel")
            })
        })
        .map(|o| o.id.clone())
}

fn build_permission_response(option_id: &str) -> Value {
    let lower = option_id.trim().to_ascii_lowercase();
    if lower == "cancelled" || lower == "cancel" {
        json!({ "outcome": { "outcome": "cancelled" } })
    } else {
        json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            }
        })
    }
}

fn extract_text_from_content(value: &Value) -> Option<String> {
    if let Some(s) = value.as_str() {
        return Some(s.to_string());
    }
    if let Some(obj) = value.as_object() {
        if let Some(t) = obj.get("text").and_then(Value::as_str) {
            return Some(t.to_string());
        }
        if let Some(inner) = obj.get("content") {
            return extract_text_from_content(inner);
        }
    }
    if let Some(arr) = value.as_array() {
        let joined: String = arr
            .iter()
            .filter_map(extract_text_from_content)
            .collect::<Vec<_>>()
            .join("");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

fn extract_u64_field(value: &Value, keys: &[&str]) -> Option<u64> {
    let obj = value.as_object()?;
    for key in keys {
        if let Some(raw) = obj.get(*key) {
            if let Some(n) = raw.as_u64() {
                return Some(n);
            }
            if let Some(f) = raw.as_f64() {
                if f.is_finite() && f >= 0.0 {
                    return Some(f.round() as u64);
                }
            }
        }
    }
    None
}

struct PendingPermissionEntry {
    view: PendingRemotePermissionView,
    tx: oneshot::Sender<String>,
}

struct ActiveTurnState {
    bot_id: String,
    bot_handle: String,
    author: Option<String>,
    permission_mode: BotPermissionMode,
    permission_timeout_secs: u64,
    stream: RpcStreamSender,
    text: String,
    thought: String,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    total_tokens: Option<u64>,
    permission_decisions: Vec<PermissionAuditEntry>,
}

struct ManagedAcpSession {
    session_id: String,
    acp_session_id: String,
    bot_id: String,
    thread_id: String,
    engine: AcpEngineId,
    cwd: String,
    created_at: String,
    last_used_at: StdMutex<String>,
    permission_mode: StdMutex<BotPermissionMode>,
    system_prompt_applied: AtomicBool,
    closed: AtomicBool,
    next_rpc_id: AtomicU64,
    stdin_tx: mpsc::UnboundedSender<String>,
    pending_rpc: Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    active_turn: Arc<StdMutex<Option<ActiveTurnState>>>,
    turn_lock: Mutex<()>,
    child_kill_tx: StdMutex<Option<oneshot::Sender<()>>>,
}

impl ManagedAcpSession {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn rpc_call(&self, method: &str, params: Value, timeout: Duration) -> ServerResult<Value> {
        if self.is_closed() {
            return Err(ServerError::BotExecution(format!(
                "ACP session '{}' is already closed",
                self.session_id
            )));
        }
        let id = self.next_rpc_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .pending_rpc
                .lock()
                .map_err(|_| ServerError::BotExecution("ACP rpc map poisoned".into()))?;
            map.insert(id, tx);
        }

        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        if self.stdin_tx.send(line).is_err() {
            if let Ok(mut map) = self.pending_rpc.lock() {
                map.remove(&id);
            }
            return Err(ServerError::BotExecution(format!(
                "ACP stdin closed while sending '{method}'"
            )));
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(err_msg))) => Err(ServerError::BotExecution(format!(
                "ACP '{method}' error: {err_msg}"
            ))),
            Ok(Err(_)) => Err(ServerError::BotExecution(format!(
                "ACP session closed before '{method}' replied"
            ))),
            Err(_) => {
                if let Ok(mut map) = self.pending_rpc.lock() {
                    map.remove(&id);
                }
                Err(ServerError::BotExecution(format!(
                    "ACP '{method}' timed out after {}s",
                    timeout.as_secs()
                )))
            }
        }
    }

    fn send_notification(&self, method: &str, params: Value) -> ServerResult<()> {
        if self.is_closed() {
            return Ok(());
        }
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))?;
        let _ = self.stdin_tx.send(line);
        Ok(())
    }

    fn close_now(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child_kill_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(());
            }
        }
        if let Ok(mut map) = self.pending_rpc.lock() {
            for (_, tx) in map.drain() {
                let _ = tx.send(Err("ACP session closed".to_string()));
            }
        }
    }

    fn summary(&self) -> RemoteAcpSessionSummary {
        RemoteAcpSessionSummary {
            session_id: self.session_id.clone(),
            acp_session_id: self.acp_session_id.clone(),
            bot_id: self.bot_id.clone(),
            thread_id: self.thread_id.clone(),
            engine: self.engine.as_str().to_string(),
            cwd: self.cwd.clone(),
            permission_mode: self
                .permission_mode
                .lock()
                .map(|g| g.as_str().to_string())
                .unwrap_or_else(|_| "auto".to_string()),
            created_at: self.created_at.clone(),
            last_used_at: self
                .last_used_at
                .lock()
                .map(|g| g.clone())
                .unwrap_or_else(|_| self.created_at.clone()),
        }
    }
}

/// Headless universal ACP engine runtime embedded in `keel-server`.
///
/// Supports AGY / Claude Code / Codex / Gemini CLI / OpenCode over standard ACP stdio JSON-RPC,
/// streaming incremental updates over `keel/rpc/1` and enforcing per-Bot permission policies
/// (`auto` | `guard_destructive` | `ask_all`).
pub struct AcpRuntime {
    host_name: String,
    notifier: BlindPushNotifier,
    sessions: RwLock<HashMap<String, Arc<ManagedAcpSession>>>,
    pending_permissions: Arc<RwLock<HashMap<String, PendingPermissionEntry>>>,
    binary_overrides: StdMutex<HashMap<AcpEngineId, (String, Vec<String>)>>,
}

impl std::fmt::Debug for AcpRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpRuntime")
            .field("host_name", &self.host_name)
            .finish()
    }
}

impl AcpRuntime {
    pub fn new(host_name: impl Into<String>, notifier: BlindPushNotifier) -> Self {
        Self {
            host_name: sanitize_host_name(&host_name.into()),
            notifier,
            sessions: RwLock::new(HashMap::new()),
            pending_permissions: Arc::new(RwLock::new(HashMap::new())),
            binary_overrides: StdMutex::new(HashMap::new()),
        }
    }

    /// Registers a custom binary + args override for an engine (useful for custom deployments & tests).
    pub fn set_engine_override(
        &self,
        engine: AcpEngineId,
        binary: impl Into<String>,
        args: Vec<String>,
    ) {
        if let Ok(mut map) = self.binary_overrides.lock() {
            map.insert(engine, (binary.into(), args));
        }
    }

    pub fn probe_engines(&self) -> Vec<RemoteAcpEngineInfo> {
        let overrides = self
            .binary_overrides
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        probe_acp_engines_with_overrides(&overrides)
    }

    pub async fn list_sessions(&self) -> Vec<RemoteAcpSessionSummary> {
        let guard = self.sessions.read().await;
        guard
            .values()
            .filter(|s| !s.is_closed())
            .map(|s| s.summary())
            .collect()
    }

    pub async fn list_pending_permissions(&self) -> Vec<PendingRemotePermissionView> {
        let guard = self.pending_permissions.read().await;
        guard.values().map(|e| e.view.clone()).collect()
    }

    /// Resolves a pending remote ACP permission request (invoked via `bot_acp_respond_permission` RPC).
    pub async fn respond_permission(
        &self,
        request_id: &str,
        option_id: &str,
    ) -> ServerResult<()> {
        let trimmed_id = request_id.trim();
        let trimmed_opt = option_id.trim();
        if trimmed_id.is_empty() || trimmed_opt.is_empty() {
            return Err(ServerError::InvalidRequest(
                "requestId and optionId cannot be empty".into(),
            ));
        }
        let entry = self
            .pending_permissions
            .write()
            .await
            .remove(trimmed_id)
            .ok_or_else(|| {
                ServerError::NotFound(format!(
                    "pending ACP permission request '{trimmed_id}' not found or already resolved"
                ))
            })?;
        entry.tx.send(trimmed_opt.to_string()).map_err(|_| {
            ServerError::BotExecution(format!(
                "permission waiter '{trimmed_id}' already closed"
            ))
        })
    }

    /// Sends ACP `session/cancel` to an active session for `thread_id` (or `session_id`)
    /// and rejects any pending remote permission prompt belonging to that thread/session.
    pub async fn cancel_session(
        &self,
        thread_id: Option<&str>,
        session_id: Option<&str>,
    ) -> ServerResult<bool> {
        let target: Option<Arc<ManagedAcpSession>> = {
            let guard = self.sessions.read().await;
            if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
                guard.get(tid).cloned()
            } else if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
                guard.values().find(|s| s.session_id == sid).cloned()
            } else {
                None
            }
        };

        // Cancel any pending permission waiters for this thread/session so the turn unblocks immediately.
        {
            let mut perms = self.pending_permissions.write().await;
            let matching_ids: Vec<String> = perms
                .iter()
                .filter(|(_, entry)| {
                    thread_id.is_some_and(|tid| entry.view.thread_id == tid)
                        || session_id.is_some_and(|sid| entry.view.session_id == sid)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for pid in matching_ids {
                if let Some(entry) = perms.remove(&pid) {
                    let _ = entry.tx.send("cancelled".to_string());
                }
            }
        }

        let Some(session) = target else {
            return Ok(false);
        };
        if session.is_closed() {
            return Ok(false);
        }
        let _ = session.send_notification(
            "session/cancel",
            json!({ "sessionId": session.acp_session_id }),
        );
        Ok(true)
    }

    pub async fn close_session(
        &self,
        thread_id: Option<&str>,
        session_id: Option<&str>,
    ) -> ServerResult<bool> {
        let removed = {
            let mut guard = self.sessions.write().await;
            if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
                guard.remove(tid)
            } else if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
                let key = guard
                    .iter()
                    .find(|(_, v)| v.session_id == sid)
                    .map(|(k, _)| k.clone());
                key.and_then(|k| guard.remove(&k))
            } else {
                None
            }
        };

        if let Some(session) = removed {
            let _ = self
                .cancel_session(Some(&session.thread_id), Some(&session.session_id))
                .await;
            session.close_now();
            return Ok(true);
        }
        Ok(false)
    }

    /// Executes an interactive or scheduled ACP prompt turn on this `keel-server` host,
    /// streaming incremental `session_update` & `permission_request` frames over `stream`.
    pub async fn send_prompt(
        &self,
        req: RemoteAcpPromptRequest,
        stream: RpcStreamSender,
    ) -> ServerResult<RemoteAcpPromptResponse> {
        let engine = AcpEngineId::from_str_lossy(&req.engine).ok_or_else(|| {
            ServerError::InvalidRequest(format!(
                "unsupported ACP engine '{}' (supported: AGY, CLAUDE, CDX, GEMINI, OPENCODE)",
                req.engine
            ))
        })?;
        let prompt_clean = req.prompt.trim().to_string();
        if prompt_clean.is_empty() {
            return Err(ServerError::InvalidRequest(
                "prompt cannot be empty".into(),
            ));
        }

        let cwd = resolve_working_dir(req.working_dir.as_deref());
        let permission_mode = req
            .permission_mode
            .as_deref()
            .map(BotPermissionMode::from_str_lossy)
            .unwrap_or(BotPermissionMode::Auto);
        let turn_timeout_secs = req
            .timeout_secs
            .unwrap_or(DEFAULT_ACP_TURN_TIMEOUT_SECS)
            .clamp(5, 1800);
        let permission_timeout_secs = req
            .permission_timeout_secs
            .unwrap_or(DEFAULT_PERMISSION_TIMEOUT_SECS)
            .clamp(5, 900);

        let session = self
            .get_or_spawn_session(
                &req.bot_id,
                &req.thread_id,
                engine,
                &cwd,
                req.system_prompt.as_deref(),
                req.model_id.as_deref(),
                req.effort.as_deref(),
                permission_mode,
            )
            .await?;

        if let Ok(mut pm) = session.permission_mode.lock() {
            *pm = permission_mode;
        }
        if let Ok(mut ts) = session.last_used_at.lock() {
            *ts = Utc::now().to_rfc3339();
        }

        let _turn_guard = session.turn_lock.lock().await;
        let started = Instant::now();

        let bot_handle = req
            .bot_handle
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| req.bot_id.clone());

        {
            let mut active = session
                .active_turn
                .lock()
                .map_err(|_| ServerError::BotExecution("active_turn lock poisoned".into()))?;
            *active = Some(ActiveTurnState {
                bot_id: req.bot_id.clone(),
                bot_handle,
                author: req.author.clone(),
                permission_mode,
                permission_timeout_secs,
                stream: stream.clone(),
                text: String::new(),
                thought: String::new(),
                input_tokens: None,
                output_tokens: None,
                total_tokens: None,
                permission_decisions: Vec::new(),
            });
        }

        // If `system_prompt` was not applied via `_meta.antigravity.systemPrompt.append`,
        // inject it once on Turn 1.
        let final_prompt = if !session.system_prompt_applied.swap(true, Ordering::SeqCst) {
            if let Some(sys) = req
                .system_prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                format!("[Bot System Instructions]\n{sys}\n\n[User Request]\n{prompt_clean}")
            } else {
                prompt_clean
            }
        } else {
            prompt_clean
        };

        let prompt_params = json!({
            "sessionId": session.acp_session_id,
            "prompt": [
                { "type": "text", "text": final_prompt }
            ],
        });

        let rpc_result = session
            .rpc_call(
                "session/prompt",
                prompt_params,
                Duration::from_secs(turn_timeout_secs),
            )
            .await;

        let finished_state = session
            .active_turn
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());

        let result_val = match rpc_result {
            Ok(v) => v,
            Err(err) => {
                // Ensure any lingering pending permissions for this thread are cleared on failure.
                let _ = self
                    .cancel_session(Some(&session.thread_id), Some(&session.session_id))
                    .await;
                return Err(err);
            }
        };

        let mut text = finished_state
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default();
        if text.trim().is_empty() {
            if let Some(fallback) = result_val
                .get("text")
                .or_else(|| result_val.get("content"))
                .and_then(extract_text_from_content)
            {
                text = fallback;
            }
        }

        let thought = finished_state
            .as_ref()
            .map(|s| s.thought.trim().to_string())
            .filter(|s| !s.is_empty());

        let usage_obj = result_val
            .get("usage")
            .or_else(|| result_val.get("tokenUsage"))
            .or_else(|| result_val.get("token_usage"))
            .unwrap_or(&result_val);
        let input_tokens = extract_u64_field(
            usage_obj,
            &["inputTokens", "input_tokens", "promptTokens", "prompt_tokens"],
        )
        .or_else(|| finished_state.as_ref().and_then(|s| s.input_tokens));
        let output_tokens = extract_u64_field(
            usage_obj,
            &[
                "outputTokens",
                "output_tokens",
                "completionTokens",
                "completion_tokens",
            ],
        )
        .or_else(|| finished_state.as_ref().and_then(|s| s.output_tokens));
        let total_tokens = extract_u64_field(usage_obj, &["totalTokens", "total_tokens"])
            .or_else(|| finished_state.as_ref().and_then(|s| s.total_tokens))
            .or_else(|| match (input_tokens, output_tokens) {
                (Some(i), Some(o)) => Some(i.saturating_add(o)),
                _ => None,
            });

        let permission_decisions = finished_state
            .map(|s| s.permission_decisions)
            .unwrap_or_default();

        Ok(RemoteAcpPromptResponse {
            session_id: session.session_id.clone(),
            acp_session_id: Some(session.acp_session_id.clone()),
            thread_id: session.thread_id.clone(),
            engine: engine.as_str().to_string(),
            text,
            thought,
            duration_ms: started.elapsed().as_millis().max(1) as u64,
            input_tokens,
            output_tokens,
            total_tokens,
            permission_decisions,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn get_or_spawn_session(
        &self,
        bot_id: &str,
        thread_id: &str,
        engine: AcpEngineId,
        cwd: &str,
        system_prompt: Option<&str>,
        model_id: Option<&str>,
        effort: Option<&str>,
        permission_mode: BotPermissionMode,
    ) -> ServerResult<Arc<ManagedAcpSession>> {
        {
            let guard = self.sessions.read().await;
            if let Some(existing) = guard.get(thread_id) {
                if !existing.is_closed() && existing.engine == engine && existing.cwd == cwd {
                    return Ok(existing.clone());
                }
            }
        }

        // Remove & close any mismatched or dead previous session for this thread.
        if let Some(stale) = self.sessions.write().await.remove(thread_id) {
            stale.close_now();
        }

        let overrides = self
            .binary_overrides
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        let launch = resolve_engine_launch_spec(engine, &overrides).ok_or_else(|| {
            ServerError::BotExecution(format!(
                "ACP engine '{}' ({}) is not installed or ACP-ready on '{}'. Hint: {}",
                engine.as_str(),
                engine.display_name(),
                self.host_name,
                engine.install_hint()
            ))
        })?;

        let mut cmd = Command::new(&launch.binary);
        if !launch.args.is_empty() {
            cmd.args(&launch.args);
        }
        cmd.current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for var in SCRUBBED_ACP_ENV_VARS {
            cmd.env_remove(var);
        }

        let mut child = cmd.spawn().map_err(|e| {
            ServerError::BotExecution(format!(
                "failed to spawn ACP engine '{}' ({}): {e}",
                engine.as_str(),
                launch.binary
            ))
        })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| ServerError::BotExecution("ACP child stdin missing".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ServerError::BotExecution("ACP child stdout missing".into()))?;
        let stderr = child.stderr.take();

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        let (kill_tx, mut kill_rx) = oneshot::channel::<()>();

        let session_id = format!("racp_{}", hex::encode(csprng_bytes::<8>()));
        let pending_rpc: Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(StdMutex::new(HashMap::new()));
        let active_turn: Arc<StdMutex<Option<ActiveTurnState>>> = Arc::new(StdMutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));

        // Child writer task
        let closed_writer = closed.clone();
        tokio::spawn(async move {
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    closed_writer.store(true, Ordering::SeqCst);
                    break;
                }
            }
        });

        // Child stderr drain task (logged at debug level, never leaks to blind push)
        let eng_stderr = engine.as_str();
        let sid_stderr = session_id.clone();
        tokio::spawn(async move {
            if let Some(err_stream) = stderr {
                let mut lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        tracing::debug!(
                            engine = eng_stderr,
                            session_id = %sid_stderr,
                            stderr = %trimmed,
                            "remote ACP stderr"
                        );
                    }
                }
            }
        });

        // Child lifecycle monitor (supports explicit kill)
        let closed_wait = closed.clone();
        let pending_wait = pending_rpc.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {}
                _ = &mut kill_rx => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
            closed_wait.store(true, Ordering::SeqCst);
            if let Ok(mut map) = pending_wait.lock() {
                for (_, tx) in map.drain() {
                    let _ = tx.send(Err("ACP process exited".to_string()));
                }
            }
        });

        // Stdout NDJSON dispatcher task
        let reader_ctx = ReaderTaskCtx {
            session_id: session_id.clone(),
            thread_id: thread_id.to_string(),
            engine,
            host_name: self.host_name.clone(),
            stdin_tx: stdin_tx.clone(),
            pending_rpc: pending_rpc.clone(),
            active_turn: active_turn.clone(),
            pending_permissions: self.pending_permissions.clone(),
            notifier: self.notifier.clone(),
            closed: closed.clone(),
        };
        tokio::spawn(async move {
            run_stdout_reader(stdout, reader_ctx).await;
        });

        let now = Utc::now().to_rfc3339();
        let mut session = ManagedAcpSession {
            session_id,
            acp_session_id: String::new(),
            bot_id: bot_id.to_string(),
            thread_id: thread_id.to_string(),
            engine,
            cwd: cwd.to_string(),
            created_at: now.clone(),
            last_used_at: StdMutex::new(now),
            permission_mode: StdMutex::new(permission_mode),
            system_prompt_applied: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            next_rpc_id: AtomicU64::new(1),
            stdin_tx,
            pending_rpc,
            active_turn,
            turn_lock: Mutex::new(()),
            child_kill_tx: StdMutex::new(Some(kill_tx)),
        };

        // 1. ACP `initialize`
        let init_res = session
            .rpc_call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": {
                            "readTextFile": true,
                            "writeTextFile": true,
                        }
                    },
                    "clientInfo": {
                        "name": "keel-server",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
                Duration::from_secs(30),
            )
            .await;

        let init_val = match init_res {
            Ok(v) => v,
            Err(err) => {
                session.close_now();
                return Err(err);
            }
        };

        let supports_system_prompt_append = init_val
            .get("agentCapabilities")
            .and_then(|c| c.get("_meta"))
            .or_else(|| init_val.get("_meta"))
            .and_then(|m| m.get("antigravity"))
            .and_then(|a| a.get("systemPrompt").or_else(|| a.get("system_prompt")))
            .and_then(|sp| sp.get("append"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        // 2. ACP `session/new`
        let mut new_params = json!({
            "cwd": cwd,
            "mcpServers": [],
        });
        if supports_system_prompt_append {
            if let Some(sys) = system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(obj) = new_params.as_object_mut() {
                    obj.insert(
                        "_meta".to_string(),
                        json!({
                            "antigravity": {
                                "systemPrompt": {
                                    "append": sys,
                                }
                            }
                        }),
                    );
                }
                session.system_prompt_applied.store(true, Ordering::SeqCst);
            }
        }

        let new_res = session
            .rpc_call("session/new", new_params, Duration::from_secs(30))
            .await;
        let new_val = match new_res {
            Ok(v) => v,
            Err(err) => {
                session.close_now();
                return Err(err);
            }
        };

        let acp_session_id = new_val
            .get("sessionId")
            .or_else(|| new_val.get("session_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&session.session_id)
            .to_string();
        session.acp_session_id = acp_session_id;

        // 3. Best-effort model & effort configuration (supports both modern `session/set_config_option`
        //    and legacy `session/set_model`).
        if let Some(mid) = model_id.map(str::trim).filter(|s| !s.is_empty()) {
            let model_cfg_id = find_config_option_id(&new_val, &["model"]).unwrap_or("model");
            let set_res = session
                .rpc_call(
                    "session/set_config_option",
                    json!({
                        "sessionId": session.acp_session_id,
                        "configId": model_cfg_id,
                        "value": mid,
                    }),
                    Duration::from_secs(10),
                )
                .await;
            if set_res.is_err() {
                let _ = session
                    .rpc_call(
                        "session/set_model",
                        json!({
                            "sessionId": session.acp_session_id,
                            "modelId": mid,
                        }),
                        Duration::from_secs(10),
                    )
                    .await;
            }
        }
        if let Some(eff) = effort.map(str::trim).filter(|s| !s.is_empty()) {
            let effort_cfg_id = find_config_option_id(
                &new_val,
                &["effort", "thought_level", "reasoning_effort"],
            )
            .unwrap_or("effort");
            let _ = session
                .rpc_call(
                    "session/set_config_option",
                    json!({
                        "sessionId": session.acp_session_id,
                        "configId": effort_cfg_id,
                        "value": eff,
                    }),
                    Duration::from_secs(10),
                )
                .await;
        }

        let arc = Arc::new(session);
        self.sessions
            .write()
            .await
            .insert(thread_id.to_string(), arc.clone());
        Ok(arc)
    }
}

fn find_config_option_id<'a>(new_result: &'a Value, candidates: &[&str]) -> Option<&'a str> {
    let arr = new_result
        .get("configOptions")
        .or_else(|| new_result.get("config_options"))
        .and_then(Value::as_array)?;
    for opt in arr {
        let cat = opt
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let id = opt.get("id").and_then(Value::as_str)?;
        let id_lower = id.to_ascii_lowercase();
        if candidates
            .iter()
            .any(|c| cat == *c || id_lower == *c)
        {
            return Some(id);
        }
    }
    None
}

fn resolve_working_dir(requested: Option<&str>) -> String {
    if let Some(dir) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde(dir);
        if expanded.is_dir() {
            return expanded.to_string_lossy().into_owned();
        }
    }
    if let Some(home) = dirs::home_dir() {
        if home.is_dir() {
            return home.to_string_lossy().into_owned();
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
        .to_string_lossy()
        .into_owned()
}

struct ReaderTaskCtx {
    session_id: String,
    thread_id: String,
    engine: AcpEngineId,
    host_name: String,
    stdin_tx: mpsc::UnboundedSender<String>,
    pending_rpc: Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    active_turn: Arc<StdMutex<Option<ActiveTurnState>>>,
    pending_permissions: Arc<RwLock<HashMap<String, PendingPermissionEntry>>>,
    notifier: BlindPushNotifier,
    closed: Arc<AtomicBool>,
}

async fn run_stdout_reader(stdout: tokio::process::ChildStdout, ctx: ReaderTaskCtx) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(raw_line)) = lines.next_line().await {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(obj) = value.as_object() else {
            continue;
        };
        let method = obj.get("method").and_then(Value::as_str).map(str::to_string);
        let id = obj.get("id").cloned();

        match (method, id) {
            // JSON-RPC Response to a client request
            (None, Some(resp_id)) => {
                if let Some(id_num) = resp_id.as_u64() {
                    let waiter = ctx
                        .pending_rpc
                        .lock()
                        .ok()
                        .and_then(|mut map| map.remove(&id_num));
                    if let Some(tx) = waiter {
                        if let Some(err_obj) = obj.get("error") {
                            let msg = err_obj
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown ACP error")
                                .to_string();
                            let _ = tx.send(Err(msg));
                        } else {
                            let result = obj.get("result").cloned().unwrap_or(Value::Null);
                            let _ = tx.send(Ok(result));
                        }
                    }
                }
            }

            // ACP Notification (`session/update`)
            (Some(method_name), None) => {
                if method_name == "session/update" {
                    let params = obj.get("params").cloned().unwrap_or(Value::Null);
                    handle_session_update_notification(&ctx, &params);
                }
            }

            // ACP Server -> Client Request (`session/request_permission`, `fs/read_text_file`, `fs/write_text_file`)
            (Some(method_name), Some(req_id)) => {
                let params = obj.get("params").cloned().unwrap_or(Value::Null);
                match method_name.as_str() {
                    "session/request_permission" => {
                        spawn_permission_handler(&ctx, req_id, params);
                    }
                    "fs/read_text_file" => {
                        let resp = handle_fs_read_text_file(&params);
                        send_rpc_reply(&ctx.stdin_tx, req_id, resp);
                    }
                    "fs/write_text_file" => {
                        let resp = handle_fs_write_text_file(&params);
                        send_rpc_reply(&ctx.stdin_tx, req_id, resp);
                    }
                    other => {
                        let err_frame = json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": {
                                "code": -32601,
                                "message": format!("method '{other}' not supported by keel-server ACP host"),
                            }
                        });
                        if let Ok(encoded) = serde_json::to_string(&err_frame) {
                            let _ = ctx.stdin_tx.send(encoded);
                        }
                    }
                }
            }

            (None, None) => {}
        }
    }

    ctx.closed.store(true, Ordering::SeqCst);
    if let Ok(guard) = ctx.active_turn.lock() {
        if let Some(ref turn) = *guard {
            turn.stream.try_send_json(
                ExecOutputChannel::AcpDelta,
                &json!({
                    "event": "session_closed",
                    "sessionId": ctx.session_id,
                    "threadId": ctx.thread_id,
                    "engine": ctx.engine.as_str(),
                    "reason": "process_exited",
                }),
            );
        }
    }
}

fn send_rpc_reply(
    stdin_tx: &mpsc::UnboundedSender<String>,
    id: Value,
    outcome: Result<Value, (i64, String)>,
) {
    let payload = match outcome {
        Ok(result) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    };
    if let Ok(encoded) = serde_json::to_string(&payload) {
        let _ = stdin_tx.send(encoded);
    }
}

fn handle_session_update_notification(ctx: &ReaderTaskCtx, params: &Value) {
    let update = params.get("update").unwrap_or(params);
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("session_update"))
        .or_else(|| update.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("status");

    let Ok(mut guard) = ctx.active_turn.lock() else {
        return;
    };
    let Some(ref mut turn) = *guard else {
        return;
    };

    match kind {
        "agent_message_chunk" | "text_delta" | "message_chunk" => {
            if let Some(delta) = update
                .get("content")
                .or_else(|| update.get("text"))
                .and_then(extract_text_from_content)
            {
                if !delta.is_empty() {
                    if turn.text.len() + delta.len() <= MAX_REPLY_TEXT_BYTES {
                        turn.text.push_str(&delta);
                    }
                    emit_session_update(
                        &turn.stream,
                        ctx,
                        "text_delta",
                        Some(delta),
                        None,
                        None,
                        turn.author.clone(),
                    );
                }
            }
        }
        "agent_thought_chunk" | "thought_delta" => {
            if let Some(delta) = update
                .get("content")
                .or_else(|| update.get("text"))
                .and_then(extract_text_from_content)
            {
                if !delta.is_empty() {
                    if turn.thought.len() + delta.len() <= MAX_REPLY_TEXT_BYTES {
                        turn.thought.push_str(&delta);
                    }
                    emit_session_update(
                        &turn.stream,
                        ctx,
                        "thought_delta",
                        Some(delta),
                        None,
                        None,
                        turn.author.clone(),
                    );
                }
            }
        }
        "tool_call" | "tool_call_update" | "tool_result" => {
            let tool_name = update
                .get("title")
                .or_else(|| update.get("toolName"))
                .or_else(|| update.get("name"))
                .or_else(|| update.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_string);
            let is_done = matches!(
                status.as_deref(),
                Some("completed" | "done" | "failed" | "error" | "cancelled")
            ) || kind == "tool_result";
            let text = update
                .get("content")
                .and_then(extract_text_from_content)
                .or_else(|| {
                    update
                        .get("rawOutput")
                        .and_then(|v| v.as_str().map(str::to_string))
                });
            let mapped_kind = if is_done { "tool_result" } else { "tool_call" };
            emit_session_update(
                &turn.stream,
                ctx,
                mapped_kind,
                text,
                Some(tool_name),
                status.or_else(|| Some("running".to_string())),
                turn.author.clone(),
            );
        }
        "usage_update" => {
            let src = update.get("usage").unwrap_or(update);
            if let Some(v) = extract_u64_field(
                src,
                &["inputTokens", "input_tokens", "promptTokens", "prompt_tokens"],
            ) {
                turn.input_tokens = Some(v);
            }
            if let Some(v) = extract_u64_field(
                src,
                &[
                    "outputTokens",
                    "output_tokens",
                    "completionTokens",
                    "completion_tokens",
                ],
            ) {
                turn.output_tokens = Some(v);
            }
            if let Some(v) = extract_u64_field(src, &["totalTokens", "total_tokens"]) {
                turn.total_tokens = Some(v);
            }
        }
        other => {
            emit_session_update(
                &turn.stream,
                ctx,
                "status",
                Some(other.to_string()),
                None,
                Some(other.to_string()),
                turn.author.clone(),
            );
        }
    }
}

fn emit_session_update(
    stream: &RpcStreamSender,
    ctx: &ReaderTaskCtx,
    kind: &str,
    text: Option<String>,
    tool_name: Option<String>,
    status: Option<String>,
    author: Option<String>,
) {
    stream.try_send_json(
        ExecOutputChannel::AcpDelta,
        &json!({
            "event": "session_update",
            "sessionId": ctx.session_id,
            "threadId": ctx.thread_id,
            "engine": ctx.engine.as_str(),
            "kind": kind,
            "text": text,
            "toolName": tool_name,
            "status": status,
            "author": author,
        }),
    );
}

fn spawn_permission_handler(ctx: &ReaderTaskCtx, rpc_req_id: Value, params: Value) {
    let parsed = parse_permission_params(&params);

    let (bot_id, bot_handle, author, mode, timeout_secs, stream) = {
        match ctx.active_turn.lock() {
            Ok(guard) => match guard.as_ref() {
                Some(turn) => (
                    turn.bot_id.clone(),
                    turn.bot_handle.clone(),
                    turn.author.clone(),
                    turn.permission_mode,
                    turn.permission_timeout_secs,
                    turn.stream.clone(),
                ),
                None => (
                    "unknown".to_string(),
                    "bot".to_string(),
                    None,
                    BotPermissionMode::Auto,
                    DEFAULT_PERMISSION_TIMEOUT_SECS,
                    RpcStreamSender::noop(),
                ),
            },
            Err(_) => (
                "unknown".to_string(),
                "bot".to_string(),
                None,
                BotPermissionMode::Auto,
                DEFAULT_PERMISSION_TIMEOUT_SECS,
                RpcStreamSender::noop(),
            ),
        }
    };

    let needs_remote_approval = match mode {
        BotPermissionMode::Auto => false,
        BotPermissionMode::GuardDestructive => parsed.is_destructive,
        BotPermissionMode::AskAll => true,
    };

    let request_id = format!("rperm_{}", hex::encode(csprng_bytes::<8>()));

    if !needs_remote_approval {
        let allow_opt = pick_auto_allow_option(&parsed.options)
            .unwrap_or_else(|| "allow_once".to_string());
        send_rpc_reply(
            &ctx.stdin_tx,
            rpc_req_id,
            Ok(build_permission_response(&allow_opt)),
        );
        if let Ok(mut guard) = ctx.active_turn.lock() {
            if let Some(ref mut turn) = *guard {
                turn.permission_decisions.push(PermissionAuditEntry {
                    request_id: request_id.clone(),
                    title: parsed.title.clone(),
                    tool_name: parsed.tool_name.clone(),
                    is_destructive: parsed.is_destructive,
                    mode: mode.as_str().to_string(),
                    decision: allow_opt.clone(),
                    source: "auto_policy".to_string(),
                });
            }
        }
        emit_session_update(
            &stream,
            ctx,
            "status",
            Some(format!(
                "auto_approved:{} ({})",
                parsed.tool_name,
                mode.as_str()
            )),
            Some(parsed.tool_name),
            Some("approved".to_string()),
            author,
        );
        return;
    }

    // Remote approval required: spawn async waiter so stdout reader loop never blocks.
    let stdin_tx = ctx.stdin_tx.clone();
    let pending_permissions = ctx.pending_permissions.clone();
    let active_turn = ctx.active_turn.clone();
    let notifier = ctx.notifier.clone();
    let session_id = ctx.session_id.clone();
    let thread_id = ctx.thread_id.clone();
    let engine_str = ctx.engine.as_str().to_string();
    let host_name = ctx.host_name.clone();

    tokio::spawn(async move {
        let (tx, rx) = oneshot::channel::<String>();
        let view = PendingRemotePermissionView {
            request_id: request_id.clone(),
            session_id: session_id.clone(),
            thread_id: thread_id.clone(),
            bot_id: bot_id.clone(),
            engine: engine_str.clone(),
            title: parsed.title.clone(),
            description: parsed.description.clone(),
            tool_name: parsed.tool_name.clone(),
            is_destructive: parsed.is_destructive,
            options: parsed.options.clone(),
            created_at: Utc::now().to_rfc3339(),
        };

        pending_permissions.write().await.insert(
            request_id.clone(),
            PendingPermissionEntry {
                view: view.clone(),
                tx,
            },
        );

        // Push real-time permission request over the active `keel/rpc/1` stream.
        let _ = stream
            .send_json(
                ExecOutputChannel::AcpDelta,
                &json!({
                    "event": "permission_request",
                    "requestId": view.request_id,
                    "sessionId": view.session_id,
                    "threadId": view.thread_id,
                    "botId": view.bot_id,
                    "engine": view.engine,
                    "title": view.title,
                    "description": view.description,
                    "toolName": view.tool_name,
                    "isDestructive": view.is_destructive,
                    "options": view.options,
                }),
            )
            .await;

        // Optional anonymized blind push notification (ZERO command args / source / secrets!).
        if notifier.is_configured() {
            let safe_handle = {
                let h = sanitize_identifier(bot_handle.trim_start_matches('@'), 24);
                if h.is_empty() {
                    "ops-bot".to_string()
                } else {
                    h
                }
            };
            let safe_tid = sanitize_identifier(&thread_id, 64);
            let deep_link = if safe_tid.is_empty() {
                "keel://bots".to_string()
            } else {
                format!("keel://thread/{safe_tid}")
            };
            let payload = BlindPushPayload {
                host_name: sanitize_host_name(&host_name),
                kind: BlindPushKind::ApprovalRequired,
                title: format!("[{host_name}] @{safe_handle} awaiting approval"),
                deep_link,
                timestamp: Utc::now().to_rfc3339(),
            };
            let _ = notifier.send(&payload).await;
        }

        let (chosen_option, decision_source) =
            match tokio::time::timeout(Duration::from_secs(timeout_secs), rx).await {
                Ok(Ok(opt)) => (opt, "remote_user"),
                Ok(Err(_)) => (
                    pick_auto_reject_option(&parsed.options)
                        .unwrap_or_else(|| "cancelled".to_string()),
                    "cancelled",
                ),
                Err(_) => {
                    pending_permissions.write().await.remove(&request_id);
                    (
                        pick_auto_reject_option(&parsed.options)
                            .unwrap_or_else(|| "cancelled".to_string()),
                        "timeout_fail_closed",
                    )
                }
            };

        send_rpc_reply(
            &stdin_tx,
            rpc_req_id,
            Ok(build_permission_response(&chosen_option)),
        );

        if let Ok(mut guard) = active_turn.lock() {
            if let Some(ref mut turn) = *guard {
                turn.permission_decisions.push(PermissionAuditEntry {
                    request_id,
                    title: parsed.title,
                    tool_name: parsed.tool_name,
                    is_destructive: parsed.is_destructive,
                    mode: mode.as_str().to_string(),
                    decision: chosen_option,
                    source: decision_source.to_string(),
                });
            }
        }
    });
}

fn handle_fs_read_text_file(params: &Value) -> Result<Value, (i64, String)> {
    let raw_path = params
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (-32602, "fs/read_text_file requires 'path'".to_string()))?;

    let path = Path::new(raw_path);
    let metadata = std::fs::metadata(path)
        .map_err(|e| (-32000, format!("failed to stat '{raw_path}': {e}")))?;
    if metadata.len() as usize > MAX_FS_READ_BYTES {
        return Err((
            -32000,
            format!(
                "file '{raw_path}' exceeds {} byte read cap",
                MAX_FS_READ_BYTES
            ),
        ));
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| (-32000, format!("failed to read '{raw_path}': {e}")))?;

    let start_line = params
        .get("line")
        .and_then(Value::as_u64)
        .map(|n| n.saturating_sub(1) as usize)
        .unwrap_or(0);
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize);

    let sliced = if start_line > 0 || limit.is_some() {
        let iter = content.lines().skip(start_line);
        match limit {
            Some(lim) => iter.take(lim).collect::<Vec<_>>().join("\n"),
            None => iter.collect::<Vec<_>>().join("\n"),
        }
    } else {
        content
    };

    Ok(json!({ "content": sliced }))
}

fn handle_fs_write_text_file(params: &Value) -> Result<Value, (i64, String)> {
    let raw_path = params
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (-32602, "fs/write_text_file requires 'path'".to_string()))?;
    let content = params
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "fs/write_text_file requires 'content'".to_string()))?;

    let path = Path::new(raw_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| (-32000, format!("failed to create parent dir: {e}")))?;
    }
    std::fs::write(path, content)
        .map_err(|e| (-32000, format!("failed to write '{raw_path}': {e}")))?;
    Ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_id_parses_all_five_engines_and_rejects_shell() {
        assert_eq!(AcpEngineId::from_str_lossy("AGY"), Some(AcpEngineId::Agy));
        assert_eq!(
            AcpEngineId::from_str_lossy("antigravity"),
            Some(AcpEngineId::Agy)
        );
        assert_eq!(
            AcpEngineId::from_str_lossy("CLAUDE"),
            Some(AcpEngineId::Claude)
        );
        assert_eq!(AcpEngineId::from_str_lossy("codex"), Some(AcpEngineId::Cdx));
        assert_eq!(
            AcpEngineId::from_str_lossy("gemini"),
            Some(AcpEngineId::Gemini)
        );
        assert_eq!(
            AcpEngineId::from_str_lossy("opencode"),
            Some(AcpEngineId::Opencode)
        );
        assert_eq!(AcpEngineId::from_str_lossy("DIAGNOSTIC"), None);
        assert_eq!(AcpEngineId::from_str_lossy("OPS_CLI"), None);
    }

    #[test]
    fn destructive_permission_classifier_flags_linux_ops_risks() {
        assert!(is_destructive_permission(None, "Run shell", "rm -rf /tmp/foo"));
        assert!(is_destructive_permission(
            None,
            "Restart service",
            "systemctl restart nginx"
        ));
        assert!(is_destructive_permission(
            None,
            "Docker",
            "docker compose down"
        ));
        assert!(is_destructive_permission(Some("delete"), "Remove file", "a.txt"));
        assert!(!is_destructive_permission(
            Some("read"),
            "Check disk",
            "df -h && free -m"
        ));
    }

    #[test]
    fn permission_mode_parses_with_auto_default() {
        assert_eq!(BotPermissionMode::from_str_lossy("auto"), BotPermissionMode::Auto);
        assert_eq!(
            BotPermissionMode::from_str_lossy("guard_destructive"),
            BotPermissionMode::GuardDestructive
        );
        assert_eq!(
            BotPermissionMode::from_str_lossy("ask_all"),
            BotPermissionMode::AskAll
        );
        assert_eq!(BotPermissionMode::from_str_lossy("unknown"), BotPermissionMode::Auto);
    }
}

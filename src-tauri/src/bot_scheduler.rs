use crate::acp::AcpRouter;
use crate::state::AppState;
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPromptRequest, CreateThreadRequest, EngineId, GlobalAgent, MemoryQueryRequest,
    MeshNodeRecord, RepoWorkspace, SharedBotRecord, StreamItem, UpsertSharedBotRequest,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Default local cron evaluation interval (30 seconds, deduped per local minute).
pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 30;

/// Maximum UTF-8 byte length persisted into `bot_runs.output_summary`.
const MAX_OUTPUT_SUMMARY_BYTES: usize = 2048;

/// Maximum UTF-8 byte length persisted into `shared_bots.last_summary`.
const MAX_BOT_LAST_SUMMARY_BYTES: usize = 320;

/// Maximum UTF-8 byte length read from optional on-disk `SOUL.md` / `MEMORY.md`.
const MAX_MARKDOWN_CONTEXT_BYTES: usize = 8192;

/// Default and hard ceiling for `list_bot_runs` queries.
const DEFAULT_LIST_RUNS_LIMIT: usize = 50;
const MAX_LIST_RUNS_LIMIT: usize = 500;

const ORCA_META_PREFIX: &str = "<!--keel-orca-bot:v1:";
const ORCA_META_SUFFIX: &str = "-->";

/// Persistent history row for a single desktop Shared BOT execution in `keel.db` (`bot_runs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRunRecord {
    pub id: String,
    pub bot_id: String,
    pub bot_name: String,
    pub trigger_kind: String, // "manual" | "cron"
    pub engine: String,
    pub host_node_id: String,
    pub status: String, // "running" | "ok" | "error"
    pub prompt: String,
    pub output_summary: String,
    pub thread_id: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_ms: Option<i64>,
}

/// Live telemetry snapshot for the desktop 30s local cron scheduler daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSchedulerStatus {
    pub running: bool,
    pub poll_interval_secs: u64,
    pub scheduled_bot_count: usize,
    pub active_run_count: usize,
    pub active_bot_ids: Vec<String>,
    pub total_ticks: u64,
    pub total_runs_triggered: u64,
    pub started_at: Option<String>,
    pub last_tick_at: Option<String>,
    pub last_fired_minute: HashMap<String, String>,
}

/* ── 1. Standard 5-Field Cron Matcher ── */

/// Evaluates a standard 5-field cron expression (`min hour dom month dow`) against local time `dt`.
///
/// Supports `*`, `*/n`, exact integers, ranges `a-b`, stepped ranges `a-b/n`, start-step `a/n`,
/// comma lists, and both `0` and `7` for Sunday — matching `crates/keel-server/src/bot_runner.rs`.
pub fn cron_matches(expr: &str, dt: &DateTime<Local>) -> bool {
    cron_matches_tz(expr, dt)
}

/// Timezone-generic 5-field cron matcher used by `cron_matches` and unit tests.
pub fn cron_matches_tz<Tz: chrono::TimeZone>(expr: &str, dt: &DateTime<Tz>) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }

    let minute = dt.minute();
    let hour = dt.hour();
    let dom = dt.day();
    let month = dt.month();
    let dow = dt.weekday().num_days_from_sunday(); // 0=Sun..6=Sat

    cron_field_matches(fields[0], minute, 0, 59)
        && cron_field_matches(fields[1], hour, 0, 23)
        && cron_field_matches(fields[2], dom, 1, 31)
        && cron_field_matches(fields[3], month, 1, 12)
        && cron_dow_matches(fields[4], dow)
}

/// Validates whether `expr` is a syntactically valid 5-field cron expression.
pub fn is_valid_cron(expr: &str) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    cron_field_valid(fields[0], 0, 59)
        && cron_field_valid(fields[1], 0, 23)
        && cron_field_valid(fields[2], 1, 31)
        && cron_field_valid(fields[3], 1, 12)
        && cron_field_valid(fields[4], 0, 7)
}

fn cron_dow_matches(field: &str, dow: u32) -> bool {
    // Allow both 0 and 7 for Sunday while still enforcing full syntax validation.
    cron_field_matches(field, dow, 0, 7) || (dow == 0 && cron_field_matches(field, 7, 0, 7))
}

fn cron_field_valid(field: &str, min: u32, max: u32) -> bool {
    let mut count = 0usize;
    for raw_part in field.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            return false;
        }
        count += 1;
        if parse_cron_part(part, min, max).is_none() {
            return false;
        }
    }
    count > 0
}

fn cron_field_matches(field: &str, value: u32, min: u32, max: u32) -> bool {
    let mut matched = false;
    let mut count = 0usize;
    for raw_part in field.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            return false;
        }
        count += 1;
        let Some((start, end, step)) = parse_cron_part(part, min, max) else {
            return false;
        };
        if value >= start && value <= end && (value - start).is_multiple_of(step) {
            matched = true;
        }
    }
    count > 0 && matched
}

fn parse_cron_part(part: &str, min: u32, max: u32) -> Option<(u32, u32, u32)> {
    let (range_part, step, has_step) = match part.split_once('/') {
        Some((lhs, rhs)) => {
            if rhs.contains('/') {
                return None;
            }
            let step_val = rhs.parse::<u32>().ok()?;
            if step_val == 0 {
                return None;
            }
            (lhs, step_val, true)
        }
        None => (part, 1, false),
    };

    if range_part == "*" {
        return Some((min, max, step));
    }

    if let Some((start_s, end_s)) = range_part.split_once('-') {
        if end_s.contains('-') {
            return None;
        }
        let start = start_s.parse::<u32>().ok()?;
        let end = end_s.parse::<u32>().ok()?;
        if start < min || end > max || start > end {
            return None;
        }
        return Some((start, end, step));
    }

    let exact = range_part.parse::<u32>().ok()?;
    if exact < min || exact > max {
        return None;
    }
    if has_step {
        // Vixie cron `a/n` means `a-max/n`.
        Some((exact, max, step))
    } else {
        Some((exact, exact, 1))
    }
}

/// Formats a local timestamp into a minute-granularity dedup key (`YYYY-MM-DDTHH:MM`).
pub fn local_minute_key(dt: &DateTime<Local>) -> String {
    dt.format("%Y-%m-%dT%H:%M").to_string()
}

/* ── 2. SQLite `bot_runs` Persistence ── */

/// Opens `data_dir/keel.db` with WAL + busy timeout and ensures `bot_runs` exists.
pub fn open_bot_runs_db(data_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create data dir {}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path)
        .with_context(|| format!("open sqlite database {}", db_path.display()))?;
    ensure_bot_runs_table(&conn)?;
    Ok(conn)
}

/// Idempotently creates the `bot_runs` table and indexes on `keel.db`.
pub fn ensure_bot_runs_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS bot_runs (
            id TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            bot_name TEXT NOT NULL,
            trigger_kind TEXT NOT NULL,
            engine TEXT NOT NULL,
            host_node_id TEXT NOT NULL,
            status TEXT NOT NULL,
            prompt TEXT NOT NULL,
            output_summary TEXT NOT NULL DEFAULT '',
            thread_id TEXT,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            duration_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_bot_runs_bot_started
            ON bot_runs(bot_id, started_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bot_runs_started
            ON bot_runs(started_at DESC);
        "#,
    )?;
    Ok(())
}

fn row_to_bot_run(row: &Row<'_>) -> rusqlite::Result<BotRunRecord> {
    Ok(BotRunRecord {
        id: row.get(0)?,
        bot_id: row.get(1)?,
        bot_name: row.get(2)?,
        trigger_kind: row.get(3)?,
        engine: row.get(4)?,
        host_node_id: row.get(5)?,
        status: row.get(6)?,
        prompt: row.get(7)?,
        output_summary: row.get(8)?,
        thread_id: row.get(9)?,
        started_at: row.get(10)?,
        finished_at: row.get(11)?,
        duration_ms: row.get(12)?,
    })
}

pub fn insert_bot_run(data_dir: &Path, run: &BotRunRecord) -> Result<()> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.execute(
        r#"
        INSERT INTO bot_runs (
            id, bot_id, bot_name, trigger_kind, engine, host_node_id,
            status, prompt, output_summary, thread_id, started_at, finished_at, duration_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
        "#,
        params![
            run.id,
            run.bot_id,
            run.bot_name,
            run.trigger_kind,
            run.engine,
            run.host_node_id,
            run.status,
            run.prompt,
            run.output_summary,
            run.thread_id,
            run.started_at,
            run.finished_at,
            run.duration_ms,
        ],
    )?;
    Ok(())
}

pub fn update_bot_run(data_dir: &Path, run: &BotRunRecord) -> Result<()> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.execute(
        r#"
        UPDATE bot_runs
        SET status = ?2,
            output_summary = ?3,
            thread_id = ?4,
            finished_at = ?5,
            duration_ms = ?6
        WHERE id = ?1
        "#,
        params![
            run.id,
            run.status,
            run.output_summary,
            run.thread_id,
            run.finished_at,
            run.duration_ms,
        ],
    )?;
    Ok(())
}

pub fn get_bot_run(data_dir: &Path, run_id: &str) -> Result<Option<BotRunRecord>> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.query_row(
        r#"
        SELECT id, bot_id, bot_name, trigger_kind, engine, host_node_id,
               status, prompt, output_summary, thread_id, started_at, finished_at, duration_ms
        FROM bot_runs
        WHERE id = ?1
        "#,
        params![run_id],
        row_to_bot_run,
    )
    .optional()
    .map_err(Into::into)
}

pub fn list_bot_runs_from_db(
    data_dir: &Path,
    bot_id: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<BotRunRecord>> {
    let conn = open_bot_runs_db(data_dir)?;
    let clamped_limit = limit
        .unwrap_or(DEFAULT_LIST_RUNS_LIMIT)
        .clamp(1, MAX_LIST_RUNS_LIMIT) as i64;
    let filtered_bot = bot_id.map(str::trim).filter(|s| !s.is_empty());

    let mut out = Vec::new();
    if let Some(bid) = filtered_bot {
        let mut stmt = conn.prepare(
            r#"
            SELECT id, bot_id, bot_name, trigger_kind, engine, host_node_id,
                   status, prompt, output_summary, thread_id, started_at, finished_at, duration_ms
            FROM bot_runs
            WHERE bot_id = ?1
            ORDER BY started_at DESC, rowid DESC
            LIMIT ?2
            "#,
        )?;
        let rows = stmt.query_map(params![bid, clamped_limit], row_to_bot_run)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            r#"
            SELECT id, bot_id, bot_name, trigger_kind, engine, host_node_id,
                   status, prompt, output_summary, thread_id, started_at, finished_at, duration_ms
            FROM bot_runs
            ORDER BY started_at DESC, rowid DESC
            LIMIT ?1
            "#,
        )?;
        let rows = stmt.query_map(params![clamped_limit], row_to_bot_run)?;
        for r in rows {
            out.push(r?);
        }
    }
    Ok(out)
}

pub fn delete_bot_runs_for_bot(data_dir: &Path, bot_id: &str) -> Result<usize> {
    let conn = open_bot_runs_db(data_dir)?;
    let affected = conn.execute("DELETE FROM bot_runs WHERE bot_id = ?1", params![bot_id])?;
    Ok(affected)
}

/* ── 3. Bot Metadata Extraction, Workspace Resolution & Prompt Composition ── */

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddedOrcaBotMeta {
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    watches: String,
    #[serde(default)]
    does: String,
    #[serde(default)]
    reports: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    memory_enabled: Option<bool>,
    #[serde(default)]
    memory_scope: Option<String>,
    #[serde(default)]
    bound_repos: Vec<String>,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    mcp_tools: Vec<EmbeddedBotMcpTool>,
    #[serde(default)]
    precheck_cmd: String,
    #[serde(default)]
    permission_mode: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddedBotMcpTool {
    #[serde(default)]
    name: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedBotMetadata {
    pub(crate) purpose: String,
    pub(crate) watches: String,
    pub(crate) does: String,
    pub(crate) reports: String,
    pub(crate) instructions: String,
    pub(crate) memory_enabled: bool,
    pub(crate) memory_scope: String,
    pub(crate) bound_repos: Vec<String>,
    pub(crate) skills: Vec<String>,
    pub(crate) enabled_mcp_tools: Vec<String>,
    pub(crate) precheck_cmd: String,
    pub(crate) permission_mode: String,
}

/// Normalizes a per-Bot ACP permission mode string (`auto` | `guard_destructive` | `ask_all`).
pub fn normalize_bot_permission_mode(raw: Option<&str>) -> String {
    match raw
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "guard_destructive" | "guard-destructive" | "guard" | "destructive" => {
            "guard_destructive".to_string()
        }
        "ask_all" | "ask-all" | "ask" | "strict" | "manual" => "ask_all".to_string(),
        _ => "auto".to_string(),
    }
}

/// Extracts the configured per-Bot permission mode from a `SharedBotRecord`'s embedded metadata.
pub fn extract_bot_permission_mode(description: &str) -> String {
    parse_bot_metadata(description, None).permission_mode
}

pub(crate) fn parse_bot_metadata(
    description: &str,
    matched_agent: Option<&GlobalAgent>,
) -> ParsedBotMetadata {
    let raw = description.trim();
    let plain_prefix = match raw.find(ORCA_META_PREFIX) {
        Some(idx) => raw[..idx].trim().to_string(),
        None => raw.to_string(),
    };

    if let Some(start_idx) = raw.find(ORCA_META_PREFIX) {
        let json_start = start_idx + ORCA_META_PREFIX.len();
        if let Some(rel_end) = raw[json_start..].find(ORCA_META_SUFFIX) {
            let json_str = &raw[json_start..json_start + rel_end];
            if let Ok(parsed) = serde_json::from_str::<EmbeddedOrcaBotMeta>(json_str) {
                let scope = parsed
                    .memory_scope
                    .unwrap_or_else(|| "bot_private".to_string());
                let mem_enabled = parsed.memory_enabled.unwrap_or(scope != "off");
                let mut skills = parsed.skills;
                if skills.is_empty() {
                    if let Some(agent) = matched_agent {
                        skills = agent.skills.clone();
                    }
                }
                let enabled_mcp_tools = parsed
                    .mcp_tools
                    .into_iter()
                    .filter(|t| t.enabled && !t.name.trim().is_empty())
                    .map(|t| {
                        if t.source.trim().is_empty() {
                            t.name.trim().to_string()
                        } else {
                            format!("{} ({})", t.name.trim(), t.source.trim())
                        }
                    })
                    .collect();

                return ParsedBotMetadata {
                    purpose: if !parsed.purpose.trim().is_empty() {
                        parsed.purpose.trim().to_string()
                    } else {
                        plain_prefix
                    },
                    watches: parsed.watches.trim().to_string(),
                    does: parsed.does.trim().to_string(),
                    reports: parsed.reports.trim().to_string(),
                    instructions: parsed.instructions.trim().to_string(),
                    memory_enabled: mem_enabled && scope != "off",
                    memory_scope: scope,
                    bound_repos: parsed
                        .bound_repos
                        .into_iter()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    skills: skills
                        .into_iter()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    enabled_mcp_tools,
                    precheck_cmd: parsed.precheck_cmd.trim().to_string(),
                    permission_mode: normalize_bot_permission_mode(
                        parsed.permission_mode.as_deref(),
                    ),
                };
            }
        }
    }

    let mut out = ParsedBotMetadata {
        purpose: plain_prefix,
        memory_enabled: true,
        memory_scope: "bot_private".to_string(),
        permission_mode: "auto".to_string(),
        ..Default::default()
    };
    if let Some(agent) = matched_agent {
        if out.purpose.is_empty() {
            out.purpose = agent.role.trim().to_string();
        }
        out.instructions = agent.instructions.trim().to_string();
        out.skills = agent.skills.clone();
    }
    out
}

fn sanitize_bot_slug(handle: &str) -> String {
    let cleaned: String = handle
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "bot".to_string()
    } else {
        trimmed
    }
}

fn read_optional_bot_markdown(data_dir: &Path, slug: &str, filename: &str) -> Option<String> {
    if slug.is_empty() || slug.contains("..") || slug.contains('/') || slug.contains('\\') {
        return None;
    }
    let path: PathBuf = data_dir.join("bots").join(slug).join(filename);
    let content = std::fs::read_to_string(path).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_utf8(trimmed, MAX_MARKDOWN_CONTEXT_BYTES))
}

fn match_global_agent_for_bot(
    bot: &SharedBotRecord,
    agents: &[GlobalAgent],
) -> Option<GlobalAgent> {
    let clean_handle = bot
        .handle
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase();
    agents
        .iter()
        .find(|a| {
            a.id == bot.id
                || a.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(&clean_handle)
        })
        .cloned()
}

fn resolve_bound_workspaces(
    meta: &ParsedBotMetadata,
    repos: &[RepoWorkspace],
) -> (Option<String>, Option<String>, Vec<String>) {
    let mut primary_repo_id: Option<String> = None;
    let mut primary_cwd: Option<String> = None;
    let mut summary_lines: Vec<String> = Vec::new();

    for bound in &meta.bound_repos {
        if let Some(repo) = repos
            .iter()
            .find(|r| r.id == *bound || r.name == *bound || r.path == *bound)
        {
            if primary_repo_id.is_none() {
                primary_repo_id = Some(repo.id.clone());
            }
            if primary_cwd.is_none() && !repo.path.trim().is_empty() {
                primary_cwd = Some(repo.path.clone());
            }
            summary_lines.push(format!("- {} ({})", repo.name, repo.path));
        } else {
            let p = Path::new(bound);
            if p.is_absolute() && p.exists() && primary_cwd.is_none() {
                primary_cwd = Some(bound.clone());
            }
            summary_lines.push(format!("- {bound}"));
        }
    }

    (primary_repo_id, primary_cwd, summary_lines)
}

/// Resolved Bot persona, memory policy, and bound workspace context shared between
/// scheduled/manual Bot runs and interactive 1-on-1 standalone Bot conversations.
#[derive(Debug, Clone)]
pub struct BotChatContext {
    pub persona_prompt: String,
    pub memory_enabled: bool,
    pub memory_scope: String,
    pub bound_repo_id: Option<String>,
    pub bound_cwd: Option<String>,
    pub permission_mode: String,
}

/// Builds a concise, SOUL/MEMORY-aware system prompt & workspace binding for interactive
/// 1-on-1 conversations with a `SharedBotRecord`.
pub fn build_bot_chat_context(
    data_dir: Option<&Path>,
    bot: &SharedBotRecord,
    matched_agent: Option<&GlobalAgent>,
    repos: &[RepoWorkspace],
) -> BotChatContext {
    let meta = parse_bot_metadata(&bot.description, matched_agent);
    let clean_slug = sanitize_bot_slug(&bot.handle);
    let soul_md = data_dir.and_then(|d| read_optional_bot_markdown(d, &clean_slug, "SOUL.md"));
    let memory_md = if meta.memory_enabled {
        data_dir.and_then(|d| read_optional_bot_markdown(d, &clean_slug, "MEMORY.md"))
    } else {
        None
    };
    let (bound_repo_id, bound_cwd, workspace_lines) = resolve_bound_workspaces(&meta, repos);

    let mut sections: Vec<String> = Vec::new();
    sections.push(format!(
        "[Keel Bot Standalone Conversation: {} ({})]\nYou are acting directly as the dedicated Bot {} ({}). Reply naturally in 1-on-1 conversation while following your persona, scope, and memory below.",
        bot.name, bot.handle, bot.name, bot.handle
    ));

    let mut soul_parts: Vec<String> = Vec::new();
    if !meta.purpose.is_empty() {
        soul_parts.push(format!("Purpose: {}", meta.purpose));
    }
    if !meta.watches.is_empty() {
        soul_parts.push(format!("Watches: {}", meta.watches));
    }
    if !meta.does.is_empty() {
        soul_parts.push(format!("Does: {}", meta.does));
    }
    if !meta.reports.is_empty() {
        soul_parts.push(format!("Reports: {}", meta.reports));
    }
    if !meta.instructions.is_empty() {
        soul_parts.push(format!("Instructions:\n{}", meta.instructions));
    }
    if let Some(disk_soul) = soul_md.as_deref() {
        if disk_soul != meta.instructions {
            soul_parts.push(format!("SOUL.md:\n{disk_soul}"));
        }
    }
    if !soul_parts.is_empty() {
        sections.push(format!(
            "## Bot Persona & Instructions\n{}",
            soul_parts.join("\n\n")
        ));
    }

    if !workspace_lines.is_empty() || bound_cwd.is_some() {
        let mut ws_block = String::from("## Bound Workspace");
        if let Some(ref cwd) = bound_cwd {
            ws_block.push_str(&format!("\nWorking directory: {cwd}"));
        }
        if !workspace_lines.is_empty() {
            ws_block.push('\n');
            ws_block.push_str(&workspace_lines.join("\n"));
        }
        sections.push(ws_block);
    }

    if !meta.skills.is_empty() || !meta.enabled_mcp_tools.is_empty() {
        let mut cap_lines: Vec<String> = Vec::new();
        if !meta.skills.is_empty() {
            cap_lines.push(format!("Skills: {}", meta.skills.join(", ")));
        }
        if !meta.enabled_mcp_tools.is_empty() {
            cap_lines.push(format!("MCP tools: {}", meta.enabled_mcp_tools.join(", ")));
        }
        sections.push(format!("## Capabilities\n{}", cap_lines.join("\n")));
    }

    if let Some(disk_mem) = memory_md.as_deref() {
        sections.push(format!("## Bot MEMORY.md\n{disk_mem}"));
    }

    if bot.is_supervisor {
        sections.push(
            "## Supervisor Bot (研发主管总控协议)\n\
             你是用户指定的默认「研发主管 Bot」，作为用户跨项目、跨专职 Bot、跨设备的单一总控入口：\n\
             1. **先感知再派发**：在拆分或分发任务前，按需调用 `list_workspaces`（查看所有已登记本地仓库与防火墙状态）、`list_bots`（查看可用专职 Bot）与 `list_active_tasks`（避免重复派发）。\n\
             2. **简单问题直接答**：纯问答、概念讨论或无需改代码的问题直接给出简洁答复，不要过度委派，也不要为简单问答建事项单。\n\
             3. **事项板总单与内联引用**：接到明确的多步任务、跨仓库排查或需要异步跟进的事项时，先调用 `bot_todo(action: \"create\")` 建立 1 张清晰总单（写明标题与完成标准 AC），并在主聊天中内联引用返回的 `[事项标题](keel://todo/<seq>)`；推进和结单时调用 `bot_todo(action: \"update\")`。\n\
             4. **跨仓库编码分发（1 事项 ↔ N 子任务）**：涉及具体代码库修改或排查时，调用 `delegate_task` 传入目标 `repo`、`todo_id`（关联总单，避免裂变碎片单）、`isolation: \"worktree\"`（只读排查传 `\"shared\"`）、`mode: \"async\"`；派发后结束本轮，等待子任务结算时系统后台自动唤醒你汇总。\n\
             5. **专职 Bot 路由**：任务匹配专职 Bot 职责时，在 `delegate_task` 中传 `agent: \"@handle\"` 复用其专属指令、模型与私有记忆。\n\
             6. **侧栏非阻塞拍板**：收到子任务汇报或遇到口径歧义需主人拍板时，先自行核查上下文并提炼 2–4 个清晰选项与推荐项，调用 `ask_user_questions(todo_id: ...)` 将决策卡非阻塞挂载到右侧对应「事项」详情页（绝不抢占主聊天输入框）；主聊天仅留 1 句含 `[事项标题](keel://todo/<seq>)` 的轻提示即可结束本轮。\n\
             7. **防火墙红线**：标有 `firewall: true` 的敏感仓库严禁派发至任何远端 Bot 或远端 Mesh 节点，仅限本机执行。"
                .to_string(),
        );
    } else {
        sections.push(
            "## Bot 事项板与侧栏非阻塞决策协议\n\
             1. **主动建总单**：承接需要多步推进、异步跟进或派发子任务的事项时，调用 `bot_todo(action: \"create\")` 建单（注明完成标准 AC），并在回复中内联引用返回的 `[事项标题](keel://todo/<seq>)`；纯简单问答无需建单。\n\
             2. **子任务联动**：若调用 `delegate_task` 拆分工作，传入 `todo_id` 将子任务挂在同一总单下，子任务全部结算后再核验 AC 并调用 `bot_todo(action: \"update\", status: \"done\")` 结单。\n\
             3. **侧栏非阻塞拍板**：需向主人确认方案或口径时，先整理清晰选项与推荐项，调用 `ask_user_questions(todo_id: ...)` 非阻塞挂入右侧对应「事项」详情页，并在主聊天附 `[事项标题](keel://todo/<seq>)` 轻提示，不阻塞主聊天自由对话。"
                .to_string(),
        );
    }

    BotChatContext {
        persona_prompt: sections.join("\n\n"),
        memory_enabled: meta.memory_enabled,
        memory_scope: meta.memory_scope,
        bound_repo_id,
        bound_cwd,
        permission_mode: meta.permission_mode,
    }
}

struct BotPromptContext<'a> {
    meta: &'a ParsedBotMetadata,
    soul_md: Option<&'a str>,
    memory_md: Option<&'a str>,
    memory_snippets: &'a [String],
    workspace_lines: &'a [String],
    effective_cwd: Option<&'a str>,
    prompt_override: Option<&'a str>,
    trigger_kind: &'a str,
}

fn compose_bot_prompts(bot: &SharedBotRecord, ctx: &BotPromptContext<'_>) -> (String, String) {
    let meta = ctx.meta;
    let task_prompt = ctx
        .prompt_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if !meta.does.is_empty() {
                format!("Run scheduled/routine bot task: {}", meta.does)
            } else if !meta.purpose.is_empty() {
                format!("Run routine bot task: {}", meta.purpose)
            } else {
                format!(
                    "Execute routine check and status report for {} ({}).",
                    bot.name, bot.handle
                )
            }
        });

    let mut sections: Vec<String> = Vec::new();
    sections.push(format!(
        "[Keel Shared Bot Execution]\nBot: {} ({})\nTrigger: {}\nEngine: {}",
        bot.name, bot.handle, ctx.trigger_kind, bot.engine
    ));

    if !ctx.workspace_lines.is_empty() || ctx.effective_cwd.is_some() {
        let mut ws_block = String::from("## Bound Workspace");
        if let Some(cwd) = ctx.effective_cwd {
            ws_block.push_str(&format!("\nWorking directory: {cwd}"));
        }
        if !ctx.workspace_lines.is_empty() {
            ws_block.push('\n');
            ws_block.push_str(&ctx.workspace_lines.join("\n"));
        }
        sections.push(ws_block);
    }

    let mut soul_parts: Vec<String> = Vec::new();
    if !meta.purpose.is_empty() {
        soul_parts.push(format!("Purpose: {}", meta.purpose));
    }
    if !meta.watches.is_empty() {
        soul_parts.push(format!("Watches: {}", meta.watches));
    }
    if !meta.does.is_empty() {
        soul_parts.push(format!("Does: {}", meta.does));
    }
    if !meta.reports.is_empty() {
        soul_parts.push(format!("Reports: {}", meta.reports));
    }
    if !meta.instructions.is_empty() {
        soul_parts.push(format!("Instructions:\n{}", meta.instructions));
    }
    if let Some(disk_soul) = ctx.soul_md {
        if disk_soul != meta.instructions {
            soul_parts.push(format!("SOUL.md:\n{disk_soul}"));
        }
    }
    if !soul_parts.is_empty() {
        sections.push(format!(
            "## Bot Persona & Instructions (SOUL)\n{}",
            soul_parts.join("\n\n")
        ));
    }

    if !meta.skills.is_empty() || !meta.enabled_mcp_tools.is_empty() || !meta.precheck_cmd.is_empty()
    {
        let mut cap_lines: Vec<String> = Vec::new();
        if !meta.skills.is_empty() {
            cap_lines.push(format!("Skills: {}", meta.skills.join(", ")));
        }
        if !meta.enabled_mcp_tools.is_empty() {
            cap_lines.push(format!("MCP tools: {}", meta.enabled_mcp_tools.join(", ")));
        }
        if !meta.precheck_cmd.is_empty() {
            cap_lines.push(format!("Precheck command hint: {}", meta.precheck_cmd));
        }
        sections.push(format!("## Capabilities & Skills\n{}", cap_lines.join("\n")));
    }

    if meta.memory_enabled {
        let mut mem_parts: Vec<String> = Vec::new();
        if let Some(disk_mem) = ctx.memory_md {
            mem_parts.push(format!("MEMORY.md:\n{disk_mem}"));
        }
        if !ctx.memory_snippets.is_empty() {
            mem_parts.push(format!(
                "Persisted memories ({}):\n{}",
                meta.memory_scope,
                ctx.memory_snippets.join("\n")
            ));
        }
        if !mem_parts.is_empty() {
            sections.push(format!("## Bot Memory (MEMORY)\n{}", mem_parts.join("\n\n")));
        }
    }

    sections.push(format!("## Task\n{task_prompt}"));
    (task_prompt, sections.join("\n\n"))
}

fn normalize_trigger_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cron" | "schedule" | "scheduled" => "cron",
        _ => "manual",
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn format_transparent_acp_error(engine: EngineId, err: &anyhow::Error) -> String {
    let raw = err.to_string();
    let lower = raw.to_ascii_lowercase();
    let missing_cli = lower.contains("not found")
        || lower.contains("not installed")
        || lower.contains("no such file")
        || lower.contains("failed to spawn")
        || lower.contains("cannot find")
        || lower.contains("executable")
        || lower.contains("disabled");
    let detail = if missing_cli {
        format!(
            "Engine {} ({}) CLI is not installed or unavailable locally: {}",
            engine.as_str(),
            engine.display_name(),
            raw
        )
    } else {
        format!(
            "Engine {} ({}) ACP execution failed: {}",
            engine.as_str(),
            engine.display_name(),
            raw
        )
    };
    truncate_utf8(&detail, MAX_OUTPUT_SUMMARY_BYTES)
}

/* ── 4. Real Desktop Bot Execution via ACP ── */

/// Executes a Shared BOT using real ACP (`acp_router.send_prompt`), persists a `bot_runs`
/// history entry in `keel.db`, updates `shared_bots`, and emits `"bot:run_completed"`.
///
/// If the chosen CLI engine is not installed locally or ACP execution fails, records a
/// transparent `status = "error"` summary (NEVER faking `status = "ok"`).
pub async fn execute_bot_with_acp(
    store: Arc<Store>,
    acp_router: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
    bot_id: &str,
    prompt_override: Option<String>,
    trigger_kind: &str,
) -> Result<BotRunRecord> {
    let trimmed_id = bot_id.trim();
    if trimmed_id.is_empty() {
        bail!("bot_id cannot be empty");
    }

    let trigger = normalize_trigger_kind(trigger_kind);
    let bots = store.list_shared_bots()?;
    let bot = bots
        .into_iter()
        .find(|b| b.id == trimmed_id)
        .ok_or_else(|| anyhow!("shared bot not found: {trimmed_id}"))?;

    // Reject execution when the bot's assigned mesh host has been revoked.
    let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();
    if let Some(node) = mesh_nodes.iter().find(|n| n.node_id == bot.host_node_id) {
        if node.is_revoked {
            bail!(
                "NODE_REVOKED: shared bot '{}' host node '{}' has been revoked",
                bot.name,
                node.display_name
            );
        }
    }

    let global_agents = store.list_global_agents().unwrap_or_default();
    let matched_agent = match_global_agent_for_bot(&bot, &global_agents);
    let meta = parse_bot_metadata(&bot.description, matched_agent.as_ref());

    let clean_slug = sanitize_bot_slug(&bot.handle);
    let soul_md = read_optional_bot_markdown(store.data_dir(), &clean_slug, "SOUL.md");
    let memory_md = if meta.memory_enabled {
        read_optional_bot_markdown(store.data_dir(), &clean_slug, "MEMORY.md")
    } else {
        None
    };

    let repos = store.list_repos().unwrap_or_default();
    let (bound_repo_id, mut effective_cwd, workspace_lines) =
        resolve_bound_workspaces(&meta, &repos);

    // Ensure or reuse the bot's persistent Home Chat thread.
    let thread_repo = bound_repo_id.clone().unwrap_or_else(|| "global".to_string());
    let thread_id = if let Some(existing_tid) = bot
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(existing_thread) = store.get_thread(existing_tid)? {
            if effective_cwd.is_none() {
                if let Some(wt) = existing_thread
                    .worktree_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    effective_cwd = Some(wt.to_string());
                } else if let Some(repo) = repos
                    .iter()
                    .find(|r| r.id == existing_thread.repo || r.name == existing_thread.repo)
                {
                    if !repo.path.trim().is_empty() {
                        effective_cwd = Some(repo.path.clone());
                    }
                }
            }
            existing_tid.to_string()
        } else {
            let created = store.create_thread(CreateThreadRequest {
                id: Some(existing_tid.to_string()),
                slug: format!("{} ({})", bot.name, bot.handle),
                repo: thread_repo.clone(),
                title_source: Some("user".to_string()),
                thread_source: Some("bot".to_string()),
                delegated_agent_handle: Some(bot.handle.clone()),
            })?;
            created.id
        }
    } else {
        let candidate_id = format!("bot-thread-{}", bot.id);
        if store.get_thread(&candidate_id)?.is_some() {
            candidate_id
        } else {
            let created = store.create_thread(CreateThreadRequest {
                id: Some(candidate_id),
                slug: format!("{} ({})", bot.name, bot.handle),
                repo: thread_repo.clone(),
                title_source: Some("user".to_string()),
                thread_source: Some("bot".to_string()),
                delegated_agent_handle: Some(bot.handle.clone()),
            })?;
            created.id
        }
    };

    // Collect relevant persisted memories when memory injection is enabled for this bot.
    let memory_snippets: Vec<String> = if meta.memory_enabled {
        let query_req = MemoryQueryRequest {
            query: prompt_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            agent_id: matched_agent.as_ref().map(|a| a.id.clone()),
            tier: None,
            repo: bound_repo_id.clone(),
            include_cross_project: Some(meta.memory_scope == "global"),
            limit: Some(8),
        };
        store
            .query_memories(&query_req)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.enabled)
            .take(8)
            .map(|m| format!("- [{}] {}: {}", m.tier.as_str(), m.scope, m.text.trim()))
            .collect()
    } else {
        Vec::new()
    };

    let (display_prompt, composed_prompt) = compose_bot_prompts(
        &bot,
        &BotPromptContext {
            meta: &meta,
            soul_md: soul_md.as_deref(),
            memory_md: memory_md.as_deref(),
            memory_snippets: &memory_snippets,
            workspace_lines: &workspace_lines,
            effective_cwd: effective_cwd.as_deref(),
            prompt_override: prompt_override.as_deref(),
            trigger_kind: trigger,
        },
    );

    let engine_id = EngineId::from_str_lossy(&bot.engine);
    let run_id = format!("botrun-{}", uuid::Uuid::new_v4());
    let started_at = Utc::now().to_rfc3339();
    let started_instant = Instant::now();

    let mut run = BotRunRecord {
        id: run_id,
        bot_id: bot.id.clone(),
        bot_name: bot.name.clone(),
        trigger_kind: trigger.to_string(),
        engine: engine_id.as_str().to_string(),
        host_node_id: bot.host_node_id.clone(),
        status: "running".to_string(),
        prompt: display_prompt.clone(),
        output_summary: String::new(),
        thread_id: Some(thread_id.clone()),
        started_at,
        finished_at: None,
        duration_ms: None,
    };

    // Persist initial "running" row in `bot_runs` and record trigger message in the bot thread.
    insert_bot_run(store.data_dir(), &run)?;
    let _ = store.upsert_shared_bot(UpsertSharedBotRequest {
        id: Some(bot.id.clone()),
        name: bot.name.clone(),
        handle: bot.handle.clone(),
        description: Some(bot.description.clone()),
        host_node_id: Some(bot.host_node_id.clone()),
        host_node_name: Some(bot.host_node_name.clone()),
        engine: bot.engine.clone(),
        model_id: bot.model_id.clone(),
        effort: bot.effort.clone(),
        schedule_cron: bot.schedule_cron.clone(),
        status: Some("running".to_string()),
        scope_summary: Some(bot.scope_summary.clone()),
        thread_id: Some(thread_id.clone()),
        last_run_at: bot.last_run_at.clone(),
        last_summary: bot.last_summary.clone(),
        is_supervisor: None,
    });

    let now_hhmm = Local::now().format("%H:%M").to_string();
    let _ = store.append_stream_item(
        &thread_id,
        StreamItem::User {
            id: format!("u-bot-{}", &uuid::Uuid::new_v4().to_string()[..8]),
            time: now_hhmm.clone(),
            text: display_prompt.clone(),
            mention: Some(bot.handle.clone()),
            attachments: Vec::new(),
        },
    );

    // Real ACP execution (zero simulated success fallbacks).
    let acp_req = AcpPromptRequest {
        thread_id: thread_id.clone(),
        engine: engine_id,
        text: composed_prompt,
        mention: Some(bot.handle.clone()),
        cwd: effective_cwd,
        agent_handle: matched_agent.as_ref().map(|a| a.handle.clone()),
        custom_agent_id: None,
        attachments: Vec::new(),
        model_override: bot
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        effort_override: bot
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        skip_orchestration_hint: true,
    };

    let acp_outcome = acp_router.send_prompt(acp_req).await;
    let duration_ms = started_instant.elapsed().as_millis().max(1) as i64;
    let finished_at = Utc::now().to_rfc3339();

    match acp_outcome {
        Ok(resp) => {
            let reply_text = match &resp.assistant_item {
                StreamItem::Assistant { text, .. } => text.trim().to_string(),
                _ => String::new(),
            };
            run.status = "ok".to_string();
            run.output_summary = if reply_text.is_empty() {
                format!(
                    "{} completed via {} in {}ms (empty assistant reply).",
                    bot.handle,
                    engine_id.as_str(),
                    duration_ms
                )
            } else {
                truncate_utf8(&reply_text, MAX_OUTPUT_SUMMARY_BYTES)
            };
        }
        Err(err) => {
            let err_summary = format_transparent_acp_error(engine_id, &err);
            run.status = "error".to_string();
            run.output_summary = err_summary.clone();

            // Record transparent failure message in the bot thread so ChatUI shows why it failed.
            let _ = store.append_stream_item(
                &thread_id,
                StreamItem::Assistant {
                    id: format!("a-bot-err-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                    engine: engine_id,
                    author: Some(bot.name.clone()),
                    badge: Some("Bot Error".to_string()),
                    time: Local::now().format("%H:%M").to_string(),
                    text: err_summary,
                    thought: None,
                    thought_sec: None,
                    tool_calls: None,
                    artifact_id: None,
                    artifact_ids: None,
                    memory_refs: None,
                    memory_write: None,
                    metrics: None,
                },
            );
        }
    }

    run.finished_at = Some(finished_at.clone());
    run.duration_ms = Some(duration_ms);

    update_bot_run(store.data_dir(), &run)?;

    let next_bot_status = if run.status == "ok" {
        "online"
    } else {
        "error"
    };
    let _ = store.upsert_shared_bot(UpsertSharedBotRequest {
        id: Some(bot.id),
        name: bot.name,
        handle: bot.handle,
        description: Some(bot.description),
        host_node_id: Some(bot.host_node_id),
        host_node_name: Some(bot.host_node_name),
        engine: bot.engine,
        model_id: bot.model_id,
        effort: bot.effort,
        schedule_cron: bot.schedule_cron,
        status: Some(next_bot_status.to_string()),
        scope_summary: Some(bot.scope_summary),
        thread_id: Some(thread_id),
        last_run_at: Some(finished_at),
        last_summary: Some(truncate_utf8(&run.output_summary, MAX_BOT_LAST_SUMMARY_BYTES)),
        is_supervisor: None,
    });

    if let Ok(payload) = serde_json::to_value(&run) {
        events.emit_json("bot:run_completed", payload);
    }

    Ok(run)
}

/* ── 5. 30-Second Local Desktop Cron Scheduler Daemon ── */

struct SchedulerRuntimeState {
    last_fired_minute: HashMap<String, String>,
    in_flight_bots: HashSet<String>,
    started_at: Option<String>,
    last_tick_at: Option<String>,
}

impl SchedulerRuntimeState {
    fn new() -> Self {
        Self {
            last_fired_minute: HashMap::new(),
            in_flight_bots: HashSet::new(),
            started_at: None,
            last_tick_at: None,
        }
    }
}

struct InFlightGuard {
    bot_id: String,
    state: Arc<Mutex<SchedulerRuntimeState>>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.in_flight_bots.remove(&self.bot_id);
        }
    }
}

fn is_bot_enabled_for_cron(bot: &SharedBotRecord) -> bool {
    let status = bot.status.trim().to_ascii_lowercase();
    !matches!(status.as_str(), "paused" | "offline" | "running")
}

fn is_local_bot(bot: &SharedBotRecord, mesh_nodes: &[MeshNodeRecord]) -> bool {
    let host = bot.host_node_id.trim();
    if host.is_empty() || host.eq_ignore_ascii_case("local") {
        return true;
    }
    mesh_nodes
        .iter()
        .find(|n| n.node_id == host)
        .is_some_and(|n| n.is_self && !n.is_revoked)
}

fn count_scheduled_local_bots(store: &Store) -> usize {
    let bots = store.list_shared_bots().unwrap_or_default();
    let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();
    bots.iter()
        .filter(|b| {
            is_bot_enabled_for_cron(b)
                && is_local_bot(b, &mesh_nodes)
                && b.schedule_cron
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|expr| !expr.is_empty() && is_valid_cron(expr))
        })
        .count()
}

enum SchedulerTaskHandle {
    Tokio(tokio::task::JoinHandle<()>),
    Tauri(tauri::async_runtime::JoinHandle<()>),
}

impl SchedulerTaskHandle {
    fn abort(&self) {
        match self {
            Self::Tokio(h) => h.abort(),
            Self::Tauri(h) => h.abort(),
        }
    }
}

/// Background desktop cron scheduler that polls every 30 seconds, evaluates 5-field local cron
/// expressions on enabled local Shared BOTs, deduplicates within each minute via
/// `last_fired_minute`, and dispatches real ACP executions.
pub struct DesktopBotScheduler {
    store: Arc<Store>,
    acp_router: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
    poll_interval: Duration,
    running: Arc<AtomicBool>,
    total_ticks: Arc<AtomicU64>,
    total_runs_triggered: Arc<AtomicU64>,
    runtime: Arc<Mutex<SchedulerRuntimeState>>,
    shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    task_handle: Mutex<Option<SchedulerTaskHandle>>,
}

impl DesktopBotScheduler {
    pub fn new(
        store: Arc<Store>,
        acp_router: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self::with_interval(
            store,
            acp_router,
            events,
            Duration::from_secs(DEFAULT_POLL_INTERVAL_SECS),
        )
    }

    pub fn with_interval(
        store: Arc<Store>,
        acp_router: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            store,
            acp_router,
            events,
            poll_interval: poll_interval.max(Duration::from_millis(50)),
            running: Arc::new(AtomicBool::new(false)),
            total_ticks: Arc::new(AtomicU64::new(0)),
            total_runs_triggered: Arc::new(AtomicU64::new(0)),
            runtime: Arc::new(Mutex::new(SchedulerRuntimeState::new())),
            shutdown_tx: Mutex::new(None),
            task_handle: Mutex::new(None),
        }
    }

    /// Starts the background 30s Tokio polling loop (idempotent if already running).
    pub fn start(&self) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut rt) = self.runtime.lock() {
            rt.started_at = Some(Utc::now().to_rfc3339());
        }

        let (tx, mut rx) = watch::channel(false);
        if let Ok(mut guard) = self.shutdown_tx.lock() {
            *guard = Some(tx);
        }

        let store = self.store.clone();
        let acp_router = self.acp_router.clone();
        let events = self.events.clone();
        let poll_interval = self.poll_interval;
        let running = self.running.clone();
        let total_ticks = self.total_ticks.clone();
        let total_runs_triggered = self.total_runs_triggered.clone();
        let runtime = self.runtime.clone();

        let fut = async move {
            let mut ticker = tokio::time::interval(poll_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        if !running.load(Ordering::SeqCst) {
                            break;
                        }
                        let now = Local::now();
                        let due_bots = claim_due_bots_inner(
                            &store,
                            &runtime,
                            &total_ticks,
                            &total_runs_triggered,
                            &now,
                        );
                        for bot in due_bots {
                            let store_bg = store.clone();
                            let acp_bg = acp_router.clone();
                            let events_bg = events.clone();
                            let guard = InFlightGuard {
                                bot_id: bot.id.clone(),
                                state: runtime.clone(),
                            };
                            tokio::spawn(async move {
                                let _guard = guard;
                                if let Err(err) = execute_bot_with_acp(
                                    store_bg,
                                    acp_bg,
                                    events_bg,
                                    &bot.id,
                                    None,
                                    "cron",
                                )
                                .await
                                {
                                    tracing::warn!(
                                        bot_id = %bot.id,
                                        bot_handle = %bot.handle,
                                        %err,
                                        "scheduled desktop bot execution failed"
                                    );
                                }
                            });
                        }
                    }
                    changed = rx.changed() => {
                        if changed.is_err() || *rx.borrow() {
                            break;
                        }
                    }
                }
            }
            running.store(false, Ordering::SeqCst);
        };

        let handle = if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            SchedulerTaskHandle::Tokio(rt_handle.spawn(fut))
        } else {
            // Works cleanly when invoked from Tauri `.setup(|app| ...)` outside an async block.
            SchedulerTaskHandle::Tauri(tauri::async_runtime::spawn(fut))
        };

        if let Ok(mut guard) = self.task_handle.lock() {
            *guard = Some(handle);
        }
    }

    /// Evaluates enabled local cron bots at `now`, updating `last_fired_minute` and returning
    /// the bots claimed for execution (marking them in-flight).
    pub fn claim_due_bots(&self, now: &DateTime<Local>) -> Vec<SharedBotRecord> {
        claim_due_bots_inner(
            &self.store,
            &self.runtime,
            &self.total_ticks,
            &self.total_runs_triggered,
            now,
        )
    }

    /// Runs a single deterministic scheduler evaluation + execution cycle at timestamp `now`.
    pub async fn tick_at(&self, now: DateTime<Local>) -> Vec<BotRunRecord> {
        let due_bots = self.claim_due_bots(&now);
        let mut results = Vec::with_capacity(due_bots.len());
        for bot in due_bots {
            let _guard = InFlightGuard {
                bot_id: bot.id.clone(),
                state: self.runtime.clone(),
            };
            match execute_bot_with_acp(
                self.store.clone(),
                self.acp_router.clone(),
                self.events.clone(),
                &bot.id,
                None,
                "cron",
            )
            .await
            {
                Ok(run) => results.push(run),
                Err(err) => {
                    tracing::warn!(bot_id = %bot.id, %err, "desktop bot cron tick run failed");
                }
            }
        }
        results
    }

    /// Returns a live status snapshot for UI telemetry and diagnostics.
    pub fn status(&self) -> BotSchedulerStatus {
        let scheduled_bot_count = count_scheduled_local_bots(&self.store);
        let (active_bot_ids, started_at, last_tick_at, last_fired_minute) =
            if let Ok(rt) = self.runtime.lock() {
                let mut active: Vec<String> = rt.in_flight_bots.iter().cloned().collect();
                active.sort();
                (
                    active,
                    rt.started_at.clone(),
                    rt.last_tick_at.clone(),
                    rt.last_fired_minute.clone(),
                )
            } else {
                (Vec::new(), None, None, HashMap::new())
            };

        BotSchedulerStatus {
            running: self.running.load(Ordering::SeqCst),
            poll_interval_secs: self.poll_interval.as_secs(),
            scheduled_bot_count,
            active_run_count: active_bot_ids.len(),
            active_bot_ids,
            total_ticks: self.total_ticks.load(Ordering::SeqCst),
            total_runs_triggered: self.total_runs_triggered.load(Ordering::SeqCst),
            started_at,
            last_tick_at,
            last_fired_minute,
        }
    }

    /// Cleanly stops the background Tokio loop (idempotent).
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Ok(mut tx_guard) = self.shutdown_tx.lock() {
            if let Some(tx) = tx_guard.take() {
                let _ = tx.send(true);
            }
        }
        if let Ok(mut handle_guard) = self.task_handle.lock() {
            if let Some(handle) = handle_guard.take() {
                handle.abort();
            }
        }
    }
}

impl Drop for DesktopBotScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}

fn claim_due_bots_inner(
    store: &Store,
    runtime: &Mutex<SchedulerRuntimeState>,
    total_ticks: &AtomicU64,
    total_runs_triggered: &AtomicU64,
    now: &DateTime<Local>,
) -> Vec<SharedBotRecord> {
    total_ticks.fetch_add(1, Ordering::SeqCst);
    let now_rfc3339 = now.with_timezone(&Utc).to_rfc3339();
    let minute_key = local_minute_key(now);

    let bots = match store.list_shared_bots() {
        Ok(b) => b,
        Err(err) => {
            tracing::warn!(%err, "failed to list shared bots during desktop cron tick");
            if let Ok(mut rt) = runtime.lock() {
                rt.last_tick_at = Some(now_rfc3339);
            }
            return Vec::new();
        }
    };
    let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();

    let mut claimed = Vec::new();
    if let Ok(mut rt) = runtime.lock() {
        rt.last_tick_at = Some(now_rfc3339);

        // Prune `last_fired_minute` entries for deleted bots so the map stays bounded.
        let valid_ids: HashSet<&str> = bots.iter().map(|b| b.id.as_str()).collect();
        rt.last_fired_minute
            .retain(|id, _| valid_ids.contains(id.as_str()));

        for bot in bots {
            if !is_bot_enabled_for_cron(&bot) || !is_local_bot(&bot, &mesh_nodes) {
                continue;
            }
            let Some(expr) = bot
                .schedule_cron
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !cron_matches(expr, now) {
                continue;
            }
            if rt.in_flight_bots.contains(&bot.id) {
                continue;
            }
            if rt
                .last_fired_minute
                .get(&bot.id)
                .is_some_and(|prev| prev == &minute_key)
            {
                continue;
            }

            rt.last_fired_minute
                .insert(bot.id.clone(), minute_key.clone());
            rt.in_flight_bots.insert(bot.id.clone());
            claimed.push(bot);
        }
    }

    if !claimed.is_empty() {
        total_runs_triggered.fetch_add(claimed.len() as u64, Ordering::SeqCst);
    }
    claimed
}

/* ── 6. Global Startup Hook & Tauri Commands ── */

static GLOBAL_SCHEDULER: OnceLock<RwLock<Option<Arc<DesktopBotScheduler>>>> = OnceLock::new();

fn global_scheduler_slot() -> &'static RwLock<Option<Arc<DesktopBotScheduler>>> {
    GLOBAL_SCHEDULER.get_or_init(|| RwLock::new(None))
}

/// Idempotent startup hook intended to be called once from `src-tauri/src/lib.rs` setup.
pub fn start_desktop_bot_scheduler(
    store: Arc<Store>,
    acp_router: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
) -> Arc<DesktopBotScheduler> {
    if let Ok(guard) = global_scheduler_slot().read() {
        if let Some(existing) = guard.as_ref() {
            if existing.status().running {
                return existing.clone();
            }
        }
    }

    let scheduler = Arc::new(DesktopBotScheduler::new(store, acp_router, events));
    scheduler.start();

    if let Ok(mut guard) = global_scheduler_slot().write() {
        if let Some(prev) = guard.take() {
            prev.stop();
        }
        *guard = Some(scheduler.clone());
    }
    scheduler
}

/// Stops the global desktop bot scheduler daemon if active.
pub fn stop_desktop_bot_scheduler() {
    if let Ok(mut guard) = global_scheduler_slot().write() {
        if let Some(scheduler) = guard.take() {
            scheduler.stop();
        }
    }
}

#[tauri::command]
pub async fn bot_scheduler_status(
    state: tauri::State<'_, AppState>,
) -> Result<BotSchedulerStatus, String> {
    if let Ok(guard) = global_scheduler_slot().read() {
        if let Some(scheduler) = guard.as_ref() {
            return Ok(scheduler.status());
        }
    }

    let scheduled_bot_count = count_scheduled_local_bots(&state.store);
    Ok(BotSchedulerStatus {
        running: false,
        poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
        scheduled_bot_count,
        active_run_count: 0,
        active_bot_ids: Vec::new(),
        total_ticks: 0,
        total_runs_triggered: 0,
        started_at: None,
        last_tick_at: None,
        last_fired_minute: HashMap::new(),
    })
}

#[tauri::command]
pub async fn list_bot_runs(
    state: tauri::State<'_, AppState>,
    bot_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<BotRunRecord>, String> {
    let data_dir = state.store.data_dir().to_path_buf();
    tokio::task::spawn_blocking(move || list_bot_runs_from_db(&data_dir, bot_id.as_deref(), limit))
        .await
        .map_err(|e| format!("failed to join bot_runs query task: {e}"))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn execute_shared_bot_live(
    state: tauri::State<'_, AppState>,
    bot_id: String,
    prompt: Option<String>,
) -> Result<BotRunRecord, String> {
    execute_bot_with_acp(
        state.store.clone(),
        state.acp.clone(),
        state.event_bus.clone(),
        &bot_id,
        prompt,
        "manual",
    )
    .await
    .map_err(|e| e.to_string())
}

/* ── 7. Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AcpEngineOverride;
    use chrono::TimeZone;
    use serde_json::Value;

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

    fn local_dt(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, m, d, hh, mm, ss)
            .single()
            .expect("valid local datetime")
    }

    #[test]
    fn cron_matches_standard_and_edge_cases() {
        // 2026-12-11 is a Friday (dow = 5).
        let fri = local_dt(2026, 12, 11, 14, 15, 30);
        assert!(cron_matches("* * * * *", &fri));
        assert!(cron_matches("*/5 * * * *", &fri));
        assert!(cron_matches("*/15 14 11 12 5", &fri));
        assert!(cron_matches("0,15,30 10-16 * * 1-5", &fri));
        assert!(cron_matches("10-20/5 10-18/2 1-31/2 12 1-5/2", &fri));
        assert!(cron_matches("5/10 14 * * *", &fri)); // 5, 15, 25, ...
        assert!(!cron_matches("*/10 * * * *", &fri));
        assert!(!cron_matches("15 14 * * 0", &fri));
        assert!(!cron_matches("15 14 * * 7", &fri));
        assert!(!cron_matches("16 14 11 12 5", &fri));

        // 2026-12-13 is a Sunday (dow = 0, and also matches 7).
        let sun = local_dt(2026, 12, 13, 0, 0, 0);
        assert!(cron_matches("0 0 * * 0", &sun));
        assert!(cron_matches("0 0 * * 7", &sun));
        assert!(cron_matches("0 0 * * 5-7", &sun));
        assert!(cron_matches("0 0 * * 0,3,6", &sun));
        assert!(!cron_matches("0 0 * * 1-6", &sun));

        // Invalid expressions must NEVER match.
        assert!(!cron_matches("", &fri));
        assert!(!cron_matches("* * * *", &fri));
        assert!(!cron_matches("* * * * * *", &fri));
        assert!(!cron_matches("*/0 * * * *", &fri));
        assert!(!cron_matches("60 * * * *", &fri));
        assert!(!cron_matches("* 24 * * *", &fri));
        assert!(!cron_matches("* * 0 * *", &fri));
        assert!(!cron_matches("* * 32 * *", &fri));
        assert!(!cron_matches("* * * 0 *", &fri));
        assert!(!cron_matches("* * * 13 *", &fri));
        assert!(!cron_matches("* * * * 8", &fri));
        assert!(!cron_matches("20-10 * * * *", &fri));
        assert!(!cron_matches("15,99 * * * *", &fri));
        assert!(!cron_matches("15, * * * *", &fri));
        assert!(!cron_matches("*/5/2 * * * *", &fri));
        assert!(!cron_matches("not a valid cron", &fri));

        assert!(is_valid_cron("0,15,30 9-17/2 * * 1-5"));
        assert!(!is_valid_cron("*/0 * * * *"));
    }

    #[test]
    fn bot_runs_sqlite_crud_roundtrip_and_filtering() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path();

        let run1 = BotRunRecord {
            id: "run-1".to_string(),
            bot_id: "bot-ops".to_string(),
            bot_name: "Ops Guardian".to_string(),
            trigger_kind: "manual".to_string(),
            engine: "AGY".to_string(),
            host_node_id: "local".to_string(),
            status: "running".to_string(),
            prompt: "Check disk usage".to_string(),
            output_summary: String::new(),
            thread_id: Some("bot-thread-bot-ops".to_string()),
            started_at: "2026-12-11T10:00:00Z".to_string(),
            finished_at: None,
            duration_ms: None,
        };
        insert_bot_run(data_dir, &run1).unwrap();

        let fetched = get_bot_run(data_dir, "run-1").unwrap().unwrap();
        assert_eq!(fetched, run1);

        let mut updated = run1.clone();
        updated.status = "ok".to_string();
        updated.output_summary = "All volumes healthy (42% used).".to_string();
        updated.finished_at = Some("2026-12-11T10:00:03Z".to_string());
        updated.duration_ms = Some(3012);
        update_bot_run(data_dir, &updated).unwrap();

        let fetched_after = get_bot_run(data_dir, "run-1").unwrap().unwrap();
        assert_eq!(fetched_after.status, "ok");
        assert_eq!(fetched_after.duration_ms, Some(3012));
        assert_eq!(
            fetched_after.output_summary,
            "All volumes healthy (42% used)."
        );

        let run2 = BotRunRecord {
            id: "run-2".to_string(),
            bot_id: "bot-ops".to_string(),
            bot_name: "Ops Guardian".to_string(),
            trigger_kind: "cron".to_string(),
            engine: "AGY".to_string(),
            host_node_id: "local".to_string(),
            status: "error".to_string(),
            prompt: "Nightly audit".to_string(),
            output_summary: "Engine AGY CLI not installed".to_string(),
            thread_id: Some("bot-thread-bot-ops".to_string()),
            started_at: "2026-12-11T11:00:00Z".to_string(),
            finished_at: Some("2026-12-11T11:00:01Z".to_string()),
            duration_ms: Some(120),
        };
        let run3 = BotRunRecord {
            id: "run-3".to_string(),
            bot_id: "bot-review".to_string(),
            bot_name: "PR Reviewer".to_string(),
            trigger_kind: "manual".to_string(),
            engine: "CLAUDE".to_string(),
            host_node_id: "local".to_string(),
            status: "ok".to_string(),
            prompt: "Review latest PR".to_string(),
            output_summary: "LGTM".to_string(),
            thread_id: Some("bot-thread-bot-review".to_string()),
            started_at: "2026-12-11T12:00:00Z".to_string(),
            finished_at: Some("2026-12-11T12:00:02Z".to_string()),
            duration_ms: Some(2000),
        };
        insert_bot_run(data_dir, &run2).unwrap();
        insert_bot_run(data_dir, &run3).unwrap();

        let all = list_bot_runs_from_db(data_dir, None, Some(10)).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, "run-3");
        assert_eq!(all[1].id, "run-2");
        assert_eq!(all[2].id, "run-1");

        let ops_only = list_bot_runs_from_db(data_dir, Some("bot-ops"), Some(10)).unwrap();
        assert_eq!(ops_only.len(), 2);
        assert_eq!(ops_only[0].id, "run-2");
        assert_eq!(ops_only[1].id, "run-1");

        let limited = list_bot_runs_from_db(data_dir, Some("bot-ops"), Some(1)).unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, "run-2");

        let deleted = delete_bot_runs_for_bot(data_dir, "bot-ops").unwrap();
        assert_eq!(deleted, 2);
        assert_eq!(
            list_bot_runs_from_db(data_dir, None, Some(10))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn scheduler_dedupes_same_minute_and_filters_paused_and_remote_bots() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        // Active local cron bot
        let active_bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-local-cron".to_string()),
                name: "Local Cron Bot".to_string(),
                handle: "@local-cron".to_string(),
                description: Some("Runs every 15m".to_string()),
                host_node_id: Some("local".to_string()),
                host_node_name: Some("This Mac".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("*/15 * * * *".to_string()),
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        // Paused local cron bot (must NOT fire)
        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-paused".to_string()),
                name: "Paused Bot".to_string(),
                handle: "@paused-bot".to_string(),
                description: None,
                host_node_id: Some("local".to_string()),
                host_node_name: Some("This Mac".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("* * * * *".to_string()),
                status: Some("paused".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        // Remote node bot (must NOT fire on local desktop scheduler)
        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-remote".to_string()),
                name: "Remote Server Bot".to_string(),
                handle: "@remote-bot".to_string(),
                description: None,
                host_node_id: Some("remote-supernode-123".to_string()),
                host_node_name: Some("SuperNode".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("* * * * *".to_string()),
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let scheduler = DesktopBotScheduler::new(store, acp, sink);
        assert_eq!(scheduler.status().scheduled_bot_count, 1);

        // Tick 1 at 14:15:05 -> claims only `active_bot`.
        let t1 = local_dt(2026, 12, 11, 14, 15, 5);
        let due1 = scheduler.claim_due_bots(&t1);
        assert_eq!(due1.len(), 1);
        assert_eq!(due1[0].id, active_bot.id);

        // Release in-flight status (simulating fast completion within the same minute).
        scheduler
            .runtime
            .lock()
            .unwrap()
            .in_flight_bots
            .remove(&active_bot.id);

        // Tick 2 at 14:15:35 (same minute, 30s later!) -> MUST NOT double-fire!
        let t2 = local_dt(2026, 12, 11, 14, 15, 35);
        let due2 = scheduler.claim_due_bots(&t2);
        assert!(due2.is_empty(), "same-minute tick must be deduplicated");

        // Tick 3 at 14:16:05 (non-matching minute for */15) -> empty.
        let t3 = local_dt(2026, 12, 11, 14, 16, 5);
        assert!(scheduler.claim_due_bots(&t3).is_empty());

        // Tick 4 at 14:30:02 (next matching minute) -> fires cleanly again!
        let t4 = local_dt(2026, 12, 11, 14, 30, 2);
        let due4 = scheduler.claim_due_bots(&t4);
        assert_eq!(due4.len(), 1);
        assert_eq!(due4[0].id, active_bot.id);

        let status = scheduler.status();
        assert_eq!(status.total_ticks, 4);
        assert_eq!(status.total_runs_triggered, 2);
        assert_eq!(
            status.last_fired_minute.get(&active_bot.id).map(String::as_str),
            Some("2026-12-11T14:30")
        );
    }

    #[test]
    fn bot_metadata_and_soul_memory_context_composition() {
        let dir = tempfile::tempdir().unwrap();
        let bot_dir = dir.path().join("bots").join("ops-guard");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::write(bot_dir.join("SOUL.md"), "# Ops Guard\nNever reboot blindly.").unwrap();
        std::fs::write(bot_dir.join("MEMORY.md"), "- Prod DB runs on port 5432.").unwrap();

        let desc = r#"Server health watcher
<!--keel-orca-bot:v1:{"purpose":"Watch prod services","watches":"systemd & disk","does":"Inspect logs and summarize anomalies","reports":"Concise markdown table","instructions":"Always read-only first.","memoryEnabled":true,"memoryScope":"bot_private","boundRepos":["my-repo"],"skills":["ops-audit","log-triage"]}-->"#;
        let bot = SharedBotRecord {
            id: "bot-1".to_string(),
            name: "Ops Guard".to_string(),
            handle: "@ops-guard".to_string(),
            description: desc.to_string(),
            host_node_id: "local".to_string(),
            host_node_name: "Mac".to_string(),
            engine: "AGY".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: Some("*/30 * * * *".to_string()),
            status: "online".to_string(),
            scope_summary: String::new(),
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_native: false,
            is_supervisor: false,
            created_at: String::new(),
            updated_at: String::new(),
        };

        let meta = parse_bot_metadata(&bot.description, None);
        assert_eq!(meta.purpose, "Watch prod services");
        assert_eq!(meta.skills, vec!["ops-audit", "log-triage"]);
        assert_eq!(meta.bound_repos, vec!["my-repo"]);

        let slug = sanitize_bot_slug(&bot.handle);
        let soul = read_optional_bot_markdown(dir.path(), &slug, "SOUL.md");
        let memory = read_optional_bot_markdown(dir.path(), &slug, "MEMORY.md");
        let (display, full) = compose_bot_prompts(
            &bot,
            &BotPromptContext {
                meta: &meta,
                soul_md: soul.as_deref(),
                memory_md: memory.as_deref(),
                memory_snippets: &[],
                workspace_lines: &["- my-repo (/tmp/my-repo)".to_string()],
                effective_cwd: Some("/tmp/my-repo"),
                prompt_override: Some("Check nginx errors"),
                trigger_kind: "manual",
            },
        );

        assert_eq!(display, "Check nginx errors");
        assert!(full.contains("Watch prod services"));
        assert!(full.contains("Never reboot blindly."));
        assert!(full.contains("Prod DB runs on port 5432."));
        assert!(full.contains("ops-audit, log-triage"));
        assert!(full.contains("/tmp/my-repo"));
        assert!(full.contains("Check nginx errors"));
    }

    #[tokio::test]
    async fn execute_bot_with_acp_reports_transparent_error_when_engine_cli_missing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());

        // Override AGY engine command to a definitely nonexistent binary so this test is
        // 100% deterministic regardless of what CLIs are installed on the host machine.
        let mut settings = store.get_settings().unwrap();
        settings.acp_overrides.insert(
            "AGY".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Agy,
                enabled: true,
                binary_path: "/nonexistent-keel-test-binary-xyz-99999".to_string(),
                extra_args: Vec::new(),
                env: HashMap::new(),
            },
        );
        store.update_settings(settings).unwrap();

        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-missing-cli".to_string()),
                name: "Missing CLI Bot".to_string(),
                handle: "@missing-cli".to_string(),
                description: Some("Diagnose missing binary behavior".to_string()),
                host_node_id: Some("local".to_string()),
                host_node_name: Some("Local".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        let run = execute_bot_with_acp(
            store.clone(),
            acp,
            sink.clone(),
            &bot.id,
            Some("Run live health check".to_string()),
            "manual",
        )
        .await
        .unwrap();

        // MUST NOT fake success when the CLI engine is missing or fails to launch!
        assert_eq!(run.status, "error");
        assert_eq!(run.trigger_kind, "manual");
        assert_eq!(run.engine, "AGY");
        assert!(run.finished_at.is_some());
        assert!(run.duration_ms.is_some());
        assert!(run.thread_id.is_some());
        assert!(
            run.output_summary.contains("AGY"),
            "expected transparent engine error summary, got: {}",
            run.output_summary
        );

        // Verify persisted in SQLite `bot_runs`.
        let runs = list_bot_runs_from_db(store.data_dir(), Some(&bot.id), Some(10)).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, run.id);
        assert_eq!(runs[0].status, "error");

        // Verify `bot:run_completed` event emitted with matching payload.
        let emitted = sink.snapshot();
        assert!(emitted.iter().any(|(ev, payload)| {
            ev == "bot:run_completed"
                && payload.get("id").and_then(Value::as_str) == Some(run.id.as_str())
                && payload.get("status").and_then(Value::as_str) == Some("error")
        }));

        // Verify `shared_bots` status updated honestly to "error" with bound `thread_id`.
        let updated_bot = store.get_shared_bot(&bot.id).unwrap().unwrap();
        assert_eq!(updated_bot.status, "error");
        assert_eq!(updated_bot.thread_id, run.thread_id);
        assert!(updated_bot.last_run_at.is_some());
    }

    #[tokio::test]
    async fn scheduler_background_loop_starts_and_stops_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        let scheduler = DesktopBotScheduler::with_interval(
            store,
            acp,
            sink,
            Duration::from_millis(60),
        );
        assert!(!scheduler.status().running);

        scheduler.start();
        assert!(scheduler.status().running);
        tokio::time::sleep(Duration::from_millis(140)).await;
        assert!(scheduler.status().total_ticks >= 1);

        scheduler.stop();
        assert!(!scheduler.status().running);
    }

    #[tokio::test]
    async fn execute_bot_with_acp_succeeds_over_real_acp_stdio_and_reuses_thread() {
        let Ok(python_bin) = which::which("python3") else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("mock_bot_acp.py");
        std::fs::write(
            &script_path,
            r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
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
                "agentCapabilities": {},
                "agentInfo": {"name": "BotMockACP", "version": "1.0"}
            }
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "bot-sess-1"}})
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        has_soul = "Check cluster pods" in text
        has_skill = "k8s-triage" in text
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "bot-sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {
                        "type": "text",
                        "text": f"ACP_OK soul={has_soul} skill={has_skill}"
                    }
                }
            }
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
        )
        .unwrap();

        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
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

        let desc = r#"Cluster watcher
<!--keel-orca-bot:v1:{"purpose":"Check cluster pods","does":"Inspect pod health","instructions":"Be concise","memoryEnabled":false,"memoryScope":"off","boundRepos":[],"skills":["k8s-triage"]}-->"#;
        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-live-acp".to_string()),
                name: "Cluster Watcher".to_string(),
                handle: "@cluster-watcher".to_string(),
                description: Some(desc.to_string()),
                host_node_id: Some("local".to_string()),
                host_node_name: Some("Local Mac".to_string()),
                engine: "CDX".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("*/5 * * * *".to_string()),
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        let run1 = execute_bot_with_acp(
            store.clone(),
            acp.clone(),
            sink.clone(),
            &bot.id,
            Some("Check cluster pods now".to_string()),
            "manual",
        )
        .await
        .unwrap();

        assert_eq!(run1.status, "ok");
        assert!(run1.output_summary.contains("ACP_OK soul=True skill=True"));
        assert!(run1.thread_id.is_some());

        // Second execution triggered via DesktopBotScheduler::tick_at must reuse the exact same thread_id.
        let scheduler = DesktopBotScheduler::new(store.clone(), acp, sink.clone());
        let due_runs = scheduler
            .tick_at(local_dt(2026, 12, 11, 14, 20, 0))
            .await;
        assert_eq!(due_runs.len(), 1);
        assert_eq!(due_runs[0].status, "ok");
        assert_eq!(due_runs[0].trigger_kind, "cron");
        assert_eq!(due_runs[0].thread_id, run1.thread_id);

        let all_runs = list_bot_runs_from_db(store.data_dir(), Some(&bot.id), Some(10)).unwrap();
        assert_eq!(all_runs.len(), 2);

        let completed_events = sink
            .snapshot()
            .into_iter()
            .filter(|(ev, _)| ev == "bot:run_completed")
            .count();
        assert_eq!(completed_events, 2);
    }

    #[test]
    fn test_build_bot_chat_context_injects_soul_memory_and_bound_workspace() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let repo_dir = tmp.path().join("ops-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let store = Store::open_in_dir(data_dir.clone()).unwrap();
        let repo = store
            .add_repo("ops-repo".into(), repo_dir.display().to_string())
            .unwrap();
        let desc = format!(
            "运维巡检助手\n<!--keel-orca-bot:v1:{}-->",
            serde_json::json!({
                "purpose": "负责巡检线上服务与磁盘告警",
                "instructions": "回答保持简洁，先给结论再给排查命令。",
                "boundRepos": [repo.id],
                "skills": ["systemd-triage"],
                "memoryEnabled": true,
                "memoryScope": "global",
            })
        );
        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-ops-chat".into()),
                handle: "@opsbot".into(),
                name: "运维值守助手".into(),
                description: Some(desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("Local Mac".into()),
                engine: "CLAUDE".into(),
                model_id: Some("claude-sonnet-4-5".into()),
                effort: Some("medium".into()),
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("bot-chat-ops".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let bot_dir = data_dir.join("bots").join("opsbot");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::write(bot_dir.join("SOUL.md"), "# 运维原则\n严禁在生产环境执行破坏性命令。").unwrap();
        std::fs::write(bot_dir.join("MEMORY.md"), "- 核心网关运行在 HK-Tyyun 2222 端口").unwrap();

        let repos = store.list_repos().unwrap();
        let ctx = build_bot_chat_context(Some(store.data_dir()), &bot, None, &repos);
        assert!(ctx.memory_enabled);
        assert_eq!(ctx.memory_scope, "global");
        assert_eq!(ctx.bound_repo_id.as_deref(), Some(repo.id.as_str()));
        assert_eq!(ctx.bound_cwd.as_deref(), Some(repo.path.as_str()));
        assert!(ctx.persona_prompt.contains("运维值守助手"));
        assert!(ctx.persona_prompt.contains("严禁在生产环境执行破坏性命令"));
        assert!(ctx.persona_prompt.contains("HK-Tyyun 2222"));
        assert!(ctx.persona_prompt.contains("systemd-triage"));
    }

    #[test]
    fn test_build_bot_chat_context_treats_custom_keel_bot_as_normal_bot() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let store = Store::open_in_dir(data_dir).unwrap();
        let custom_keel = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: None,
                name: "Keel Chief".into(),
                handle: "@keel".into(),
                description: Some("用户自建的 @keel 主管 Bot".into()),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(true),
            })
            .unwrap();
        assert!(!custom_keel.is_native);
        assert!(custom_keel.is_supervisor);

        let repos = store.list_repos().unwrap();
        let ctx = build_bot_chat_context(Some(store.data_dir()), &custom_keel, None, &repos);
        assert!(ctx.persona_prompt.contains("Supervisor Bot"));
        assert!(!ctx.persona_prompt.contains("keel_user_profile_snapshot"));
        assert!(!ctx.persona_prompt.contains("keel_apply_adaptation"));
        assert!(!ctx.persona_prompt.contains("Live Keel User Habit Profile"));
    }
}

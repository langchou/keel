//! Keel Native Pixel Mascot Bot 「Keel (@keel)」 Backend Engine.
//!
//! Provides:
//! 1. Layer 1: Millisecond local `keel.db` User Habit Analytics Engine (`< 50ms`).
//! 2. Layer 2: Default AI provider deep-analysis bridge (`mascot_refresh_ai_insights`)
//!    with SQLite cache (`mascot_insight_cache`) and graceful local fallback.
//! 3. One-click Adaptation Apply + Full Undo Ledger (`mascot_adaptation_history`) —
//!    NEVER silently mutating user settings; every mutation stores its exact prior snapshot.
//! 4. Quick Bot preset creation (`repo_patrol`, `release_guard`, `pr_reviewer`, `habit_digest`).
//! 5. Live compact prompt injection for 1-on-1 chats with `@keel` (`keel-native-mascot`).

use crate::acp::AcpRouter;
use crate::commands::permissions_mcp::{
    delete_permission_rule_in_dir, list_permission_rules_in_dir, load_extended_settings,
    update_extended_settings_in_dir, upsert_permission_rule_in_dir, ExtendedAppSettings,
    PermissionRule, UpsertPermissionRuleRequest,
};
use crate::store::mesh_store::ensure_native_mascot_bot_conn;
pub use crate::store::mesh_store::{
    NATIVE_MASCOT_BOT_ID, NATIVE_MASCOT_DELETE_ERROR, NATIVE_MASCOT_HANDLE, NATIVE_MASCOT_NAME,
};
use crate::store::Store;
use crate::traits::StoreApi;
use crate::types::{
    AcpPromptRequest, EngineId, MemoryTier, MemoryUpsertRequest, PermissionMode, SharedBotRecord,
    StreamItem, TurnMetrics, UpsertSharedBotRequest,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const LONG_CONTEXT_THRESHOLD: u64 = 150_000;
const AI_CACHE_TURN_DELTA_STALE: u64 = 10;
const AI_CACHE_MAX_AGE_HOURS: i64 = 24;
const AI_ANALYSIS_TIMEOUT_SECS: u64 = 60;
const RECENT_HISTORY_LIMIT: usize = 20;

pub const ALLOWED_ACTION_KINDS: &[&str] = &[
    "update_extended_settings",
    "update_permission_mode",
    "add_permission_rule",
    "create_bot",
    "save_memory",
    "set_default_engine_effort",
];

/* =========================================================================
 * 1. Public IPC DTOs (exact camelCase contract shared with frontend)
 * ========================================================================= */

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotRepoStat {
    pub name: String,
    pub turns: u64,
    pub share_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotModelStat {
    pub engine: String,
    pub model: String,
    pub effort: String,
    pub turns: u64,
    pub avg_duration_ms: u64,
    pub avg_ttft_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotFrictionTool {
    pub tool_name: String,
    pub count: u64,
    pub denied_count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserHabitProfile {
    pub total_threads: u64,
    pub total_turns: u64,
    pub active_days_7d: u64,
    pub top_repos: Vec<MascotRepoStat>,
    pub top_models: Vec<MascotModelStat>,
    pub avg_duration_ms: u64,
    pub avg_ttft_ms: u64,
    pub long_context_thread_count: u64,
    pub extra_effort_share_pct: f64,
    pub permission_friction_tools: Vec<MascotFrictionTool>,
    pub bot_count: u64,
    pub memory_count: u64,
    pub headline_insight: String,
    /// `"calm"` | `"tip"` | `"busy"` | `"alert"`
    pub mood: String,
    pub default_engine: String,
    pub permission_mode: String,
    pub proactive_delegation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotSuggestion {
    pub id: String,
    pub category: String,
    pub title: String,
    pub summary: String,
    pub impact_tag: String,
    pub action_kind: String,
    pub action_payload: Value,
    /// `"local"` | `"ai"`
    #[serde(default = "default_source_local")]
    pub source: String,
    #[serde(default)]
    pub applied_history_id: Option<String>,
}

fn default_source_local() -> String {
    "local".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotAiInsight {
    pub summary: String,
    pub engine: String,
    #[serde(default)]
    pub model: Option<String>,
    pub generated_at: String,
    pub turn_count_at_gen: u64,
    pub stale: bool,
    pub from_cache: bool,
    #[serde(default)]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotAdaptationRecord {
    pub id: String,
    #[serde(default)]
    pub suggestion_id: Option<String>,
    pub title: String,
    pub action_kind: String,
    pub applied_payload: Value,
    pub summary: String,
    pub created_at: String,
    pub undone: bool,
    #[serde(default)]
    pub undone_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotBotPreset {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub summary: String,
    #[serde(default)]
    pub schedule_cron: Option<String>,
    #[serde(default)]
    pub default_repo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotDashboard {
    pub native_bot: SharedBotRecord,
    pub pet_visible: bool,
    pub profile: UserHabitProfile,
    #[serde(default)]
    pub ai_insight: Option<MascotAiInsight>,
    pub suggestions: Vec<MascotSuggestion>,
    pub recent_history: Vec<MascotAdaptationRecord>,
    pub bot_presets: Vec<MascotBotPreset>,
    pub computed_in_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotApplyRequest {
    #[serde(default)]
    pub suggestion_id: String,
    pub title: String,
    pub action_kind: String,
    #[serde(default)]
    pub action_payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotApplyResult {
    pub record: MascotAdaptationRecord,
    pub dashboard: MascotDashboard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotUndoResult {
    pub undone_id: String,
    pub dashboard: MascotDashboard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotQuickBotRequest {
    pub preset_id: String,
    #[serde(default)]
    pub repo_name: Option<String>,
    #[serde(default)]
    pub custom_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MascotQuickBotResult {
    pub bot: SharedBotRecord,
    pub history_record: MascotAdaptationRecord,
    pub dashboard: MascotDashboard,
}

/* =========================================================================
 * 2. SQLite Helpers & Table Initialization
 * ========================================================================= */

pub fn open_mascot_db(data_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create data dir {}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path)
        .with_context(|| format!("open sqlite database {}", db_path.display()))?;
    ensure_mascot_tables(&conn)?;
    Ok(conn)
}

pub fn ensure_mascot_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS mascot_insight_cache (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            generated_at TEXT NOT NULL,
            turn_count_at_gen INTEGER NOT NULL DEFAULT 0,
            engine TEXT NOT NULL,
            model TEXT,
            summary TEXT NOT NULL,
            suggestions_json TEXT NOT NULL DEFAULT '[]'
        );

        CREATE TABLE IF NOT EXISTS mascot_adaptation_history (
            id TEXT PRIMARY KEY,
            suggestion_id TEXT,
            title TEXT NOT NULL,
            action_kind TEXT NOT NULL,
            applied_payload_json TEXT NOT NULL DEFAULT '{}',
            prev_snapshot_json TEXT NOT NULL DEFAULT '{}',
            summary TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            undone INTEGER NOT NULL DEFAULT 0,
            undone_at TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_mascot_adaptation_created
            ON mascot_adaptation_history(created_at DESC);
        "#,
    )
    .context("ensure mascot sqlite tables")?;
    Ok(())
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn is_synthetic_ephemeral_thread(thread_id: &str) -> bool {
    thread_id.starts_with("mascot::") || thread_id.starts_with("review::")
}

fn is_free_space_repo(repo: &str) -> bool {
    let t = repo.trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("free")
        || t.eq_ignore_ascii_case("global")
        || t == "自由空间"
}

fn is_extra_effort(effort: &str) -> bool {
    matches!(
        effort.trim().to_ascii_lowercase().as_str(),
        "xhigh" | "extra" | "extra_high" | "extra-high" | "max" | "ultra"
    )
}

fn round_one_decimal(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn sanitize_slug_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed.chars().take(32).collect()
    }
}

/* =========================================================================
 * 3. Layer 1: Millisecond Local `keel.db` Habit Analytics Engine
 * ========================================================================= */

#[derive(Debug, Deserialize)]
struct MinimalStreamItem {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    metrics: Option<TurnMetrics>,
}

#[derive(Default)]
struct ModelAgg {
    turns: u64,
    duration_sum: u64,
    duration_cnt: u64,
    ttft_sum: u64,
    ttft_cnt: u64,
}

#[derive(Debug, Clone)]
struct LocalHabitContext {
    profile: UserHabitProfile,
    ext_settings: ExtendedAppSettings,
    existing_bots: Vec<SharedBotRecord>,
    existing_allow_patterns: HashSet<String>,
    bot_run_count: u64,
}

fn record_active_day_if_recent(ts: &str, cutoff: DateTime<Utc>, active_days: &mut HashSet<String>) {
    let trimmed = ts.trim();
    if trimmed.len() < 10 {
        return;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
        let utc = parsed.with_timezone(&Utc);
        if utc >= cutoff {
            active_days.insert(utc.format("%Y-%m-%d").to_string());
        }
    }
}

fn analyze_local_db(data_dir: &Path) -> Result<LocalHabitContext> {
    let conn = open_mascot_db(data_dir)?;
    let cutoff_7d = Utc::now() - ChronoDuration::days(7);

    // 1. Settings & Extended Settings
    let (default_engine, permission_mode) = if table_exists(&conn, "settings") {
        conn.query_row(
            "SELECT default_engine, permission_mode FROM settings WHERE id = 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
        .unwrap_or_else(|| ("AGY".to_string(), "auto_edits".to_string()))
    } else {
        ("AGY".to_string(), "auto_edits".to_string())
    };
    let ext_settings = load_extended_settings(data_dir).unwrap_or_default();

    // 2. Threads metadata & active days
    let mut thread_repo_map: HashMap<String, String> = HashMap::new();
    let mut legacy_threads: Vec<(String, String, String)> = Vec::new();
    let mut active_days: HashSet<String> = HashSet::new();
    let mut total_threads: u64 = 0;

    if table_exists(&conn, "threads") {
        let mut stmt = conn.prepare(
            "SELECT id, repo, created_at, updated_at, stream_json FROM threads",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for r in rows {
            let (id, repo, created_at, updated_at, stream_json) = r?;
            if is_synthetic_ephemeral_thread(&id) {
                continue;
            }
            total_threads += 1;
            record_active_day_if_recent(&created_at, cutoff_7d, &mut active_days);
            record_active_day_if_recent(&updated_at, cutoff_7d, &mut active_days);
            thread_repo_map.insert(id.clone(), repo.clone());
            let trimmed_stream = stream_json.trim();
            if !trimmed_stream.is_empty() && trimmed_stream != "[]" {
                legacy_threads.push((id, repo, stream_json));
            }
        }
    }

    // 3. Turns & metrics from normalized `thread_messages` + unbackfilled `threads.stream_json`
    let mut total_turns: u64 = 0;
    let mut repo_turns: HashMap<String, u64> = HashMap::new();
    let mut model_aggs: HashMap<(String, String, String), ModelAgg> = HashMap::new();
    let mut duration_sum: u64 = 0;
    let mut duration_cnt: u64 = 0;
    let mut ttft_sum: u64 = 0;
    let mut ttft_cnt: u64 = 0;
    let mut thread_max_ctx: HashMap<String, u64> = HashMap::new();
    let mut extra_effort_turns: u64 = 0;
    let mut effort_observed_turns: u64 = 0;
    let mut threads_seen_in_normalized: HashSet<String> = HashSet::new();

    let mut ingest_assistant = |thread_id: &str,
                                repo: &str,
                                engine_raw: Option<&str>,
                                metrics: Option<&TurnMetrics>| {
        total_turns += 1;
        if !is_free_space_repo(repo) {
            *repo_turns.entry(repo.trim().to_string()).or_insert(0) += 1;
        }
        let engine = engine_raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| EngineId::from_str_lossy(s).as_str().to_string())
            .unwrap_or_else(|| default_engine.clone());
        let model = metrics
            .and_then(|m| m.model.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_string();
        let effort = metrics
            .and_then(|m| m.effort.as_deref())
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        if !effort.is_empty() {
            effort_observed_turns += 1;
            if is_extra_effort(&effort) {
                extra_effort_turns += 1;
            }
        }

        let agg = model_aggs
            .entry((engine, model, effort))
            .or_default();
        agg.turns += 1;

        if let Some(m) = metrics {
            if let Some(d) = m.duration_ms.filter(|&v| v > 0) {
                duration_sum = duration_sum.saturating_add(d);
                duration_cnt += 1;
                agg.duration_sum = agg.duration_sum.saturating_add(d);
                agg.duration_cnt += 1;
            }
            if let Some(t) = m.ttft_ms.filter(|&v| v > 0) {
                ttft_sum = ttft_sum.saturating_add(t);
                ttft_cnt += 1;
                agg.ttft_sum = agg.ttft_sum.saturating_add(t);
                agg.ttft_cnt += 1;
            }
            if let Some(ctx) = m.context_used {
                let entry = thread_max_ctx.entry(thread_id.to_string()).or_insert(0);
                if ctx > *entry {
                    *entry = ctx;
                }
            }
        }
    };

    if table_exists(&conn, "thread_messages") {
        // First collect all thread_ids present in thread_messages so we never double-count legacy JSON.
        {
            let mut tid_stmt = conn.prepare("SELECT DISTINCT thread_id FROM thread_messages")?;
            let tids = tid_stmt.query_map([], |row| row.get::<_, String>(0))?;
            for t in tids {
                threads_seen_in_normalized.insert(t?);
            }
        }

        let mut stmt = conn.prepare(
            "SELECT thread_id, payload_json, created_at
             FROM thread_messages
             WHERE payload_json LIKE '%\"assistant\"%'",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for r in rows {
            let (tid, payload_json, created_at) = r?;
            if is_synthetic_ephemeral_thread(&tid) {
                continue;
            }
            record_active_day_if_recent(&created_at, cutoff_7d, &mut active_days);
            if let Ok(item) = serde_json::from_str::<MinimalStreamItem>(&payload_json) {
                if item.kind == "assistant" {
                    let repo = thread_repo_map.get(&tid).map(String::as_str).unwrap_or("");
                    ingest_assistant(&tid, repo, item.engine.as_deref(), item.metrics.as_ref());
                }
            }
        }
    }

    // Legacy fallback for threads not yet in `thread_messages`
    for (tid, repo, stream_json) in &legacy_threads {
        if threads_seen_in_normalized.contains(tid) {
            continue;
        }
        if let Ok(items) = serde_json::from_str::<Vec<MinimalStreamItem>>(stream_json) {
            for item in items {
                if item.kind == "assistant" {
                    ingest_assistant(tid, repo, item.engine.as_deref(), item.metrics.as_ref());
                }
            }
        }
    }

    // 4. Permission friction from `tool_audit_log`
    let mut permission_friction_tools: Vec<MascotFrictionTool> = Vec::new();
    if table_exists(&conn, "tool_audit_log") {
        let mut stmt = conn.prepare(
            r#"
            SELECT
                tool_name,
                COUNT(*) AS cnt,
                SUM(CASE WHEN decision IN ('denied', 'blocked') THEN 1 ELSE 0 END) AS denied_cnt
            FROM tool_audit_log
            WHERE decision IN ('denied', 'blocked', 'prompted')
               OR decision_source = 'manual'
            GROUP BY tool_name
            ORDER BY denied_cnt DESC, cnt DESC, tool_name ASC
            LIMIT 4
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(MascotFrictionTool {
                tool_name: row.get(0)?,
                count: row.get::<_, i64>(1)?.max(0) as u64,
                denied_count: row.get::<_, i64>(2)?.max(0) as u64,
            })
        })?;
        for r in rows {
            let item = r?;
            if !item.tool_name.trim().is_empty() && item.count > 0 {
                permission_friction_tools.push(item);
            }
        }
    }

    // 5. Existing Bots, Bot Runs, Memories, Permission Rules
    let mut existing_bots: Vec<SharedBotRecord> = Vec::new();
    if table_exists(&conn, "shared_bots") {
        let _ = ensure_native_mascot_bot_conn(&conn);
        let mut stmt = conn.prepare(
            r#"
            SELECT id, name, handle, description, host_node_id, host_node_name, engine,
                   model_id, effort, schedule_cron, status, scope_summary, thread_id,
                   last_run_at, last_summary,
                   COALESCE(is_native, 0), COALESCE(is_supervisor, 0), created_at, updated_at
            FROM shared_bots
            ORDER BY COALESCE(is_native, 0) DESC, COALESCE(is_supervisor, 0) DESC, created_at ASC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let is_native = row.get::<_, i64>(15).unwrap_or(0) != 0 || id == NATIVE_MASCOT_BOT_ID;
            let is_supervisor = !is_native && row.get::<_, i64>(16).unwrap_or(0) != 0;
            Ok(SharedBotRecord {
                id,
                name: row.get(1)?,
                handle: row.get(2)?,
                description: row.get(3)?,
                host_node_id: row.get(4)?,
                host_node_name: row.get(5)?,
                engine: row.get(6)?,
                model_id: row.get(7)?,
                effort: row.get(8)?,
                schedule_cron: row.get(9)?,
                status: row.get(10)?,
                scope_summary: row.get(11)?,
                thread_id: row.get(12)?,
                last_run_at: row.get(13)?,
                last_summary: row.get(14)?,
                is_native,
                is_supervisor,
                created_at: row.get(17)?,
                updated_at: row.get(18)?,
            })
        })?;
        for r in rows {
            existing_bots.push(r?);
        }
    }

    let bot_count = existing_bots
        .iter()
        .filter(|b| !b.is_native && b.id != NATIVE_MASCOT_BOT_ID)
        .count() as u64;

    let bot_run_count: u64 = if table_exists(&conn, "bot_runs") {
        conn.query_row("SELECT COUNT(*) FROM bot_runs", [], |row| row.get::<_, i64>(0))
            .unwrap_or(0)
            .max(0) as u64
    } else {
        0
    };

    let memory_count: u64 = if table_exists(&conn, "memories") {
        conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE enabled != 0",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as u64
    } else {
        0
    };

    let existing_allow_patterns: HashSet<String> = list_permission_rules_in_dir(data_dir, None)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.action == "allow")
        .map(|r| r.pattern.to_ascii_lowercase())
        .collect();

    // 6. Compute Top 4 Repos & Top 4 Models
    let total_repo_turns: u64 = repo_turns.values().copied().sum();
    let mut repo_vec: Vec<(String, u64)> = repo_turns.into_iter().collect();
    repo_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top_repos: Vec<MascotRepoStat> = repo_vec
        .into_iter()
        .take(4)
        .map(|(name, turns)| {
            let share_pct = if total_repo_turns > 0 {
                round_one_decimal((turns as f64) * 100.0 / (total_repo_turns as f64))
            } else {
                0.0
            };
            MascotRepoStat {
                name,
                turns,
                share_pct,
            }
        })
        .collect();

    let mut model_vec: Vec<((String, String, String), ModelAgg)> = model_aggs.into_iter().collect();
    model_vec.sort_by(|a, b| b.1.turns.cmp(&a.1.turns).then_with(|| a.0.cmp(&b.0)));
    let top_models: Vec<MascotModelStat> = model_vec
        .into_iter()
        .take(4)
        .map(|((engine, model, effort), agg)| MascotModelStat {
            engine,
            model,
            effort,
            turns: agg.turns,
            avg_duration_ms: if agg.duration_cnt > 0 {
                agg.duration_sum / agg.duration_cnt
            } else {
                0
            },
            avg_ttft_ms: if agg.ttft_cnt > 0 {
                agg.ttft_sum / agg.ttft_cnt
            } else {
                0
            },
        })
        .collect();

    let avg_duration_ms = if duration_cnt > 0 {
        duration_sum / duration_cnt
    } else {
        0
    };
    let avg_ttft_ms = if ttft_cnt > 0 {
        ttft_sum / ttft_cnt
    } else {
        0
    };
    let long_context_thread_count = thread_max_ctx
        .values()
        .filter(|&&ctx| ctx >= LONG_CONTEXT_THRESHOLD)
        .count() as u64;
    let effort_denom = if effort_observed_turns > 0 {
        effort_observed_turns
    } else {
        total_turns
    };
    let extra_effort_share_pct = if effort_denom > 0 {
        round_one_decimal((extra_effort_turns as f64) * 100.0 / (effort_denom as f64))
    } else {
        0.0
    };

    let active_days_7d = active_days.len() as u64;

    // 7. Headline Insight & Mood
    let (mood, headline_insight) = compute_mood_and_headline(
        total_threads,
        total_turns,
        active_days_7d,
        &top_repos,
        avg_duration_ms,
        long_context_thread_count,
        extra_effort_share_pct,
        &permission_friction_tools,
        bot_count,
        memory_count,
    );

    let profile = UserHabitProfile {
        total_threads,
        total_turns,
        active_days_7d,
        top_repos,
        top_models,
        avg_duration_ms,
        avg_ttft_ms,
        long_context_thread_count,
        extra_effort_share_pct,
        permission_friction_tools,
        bot_count,
        memory_count,
        headline_insight,
        mood,
        default_engine,
        permission_mode,
        proactive_delegation: ext_settings.proactive_delegation.clone(),
    };

    Ok(LocalHabitContext {
        profile,
        ext_settings,
        existing_bots,
        existing_allow_patterns,
        bot_run_count,
    })
}

#[allow(clippy::too_many_arguments)]
fn compute_mood_and_headline(
    total_threads: u64,
    total_turns: u64,
    active_days_7d: u64,
    top_repos: &[MascotRepoStat],
    avg_duration_ms: u64,
    long_context_thread_count: u64,
    extra_effort_share_pct: f64,
    permission_friction_tools: &[MascotFrictionTool],
    bot_count: u64,
    memory_count: u64,
) -> (String, String) {
    if let Some(top_friction) = permission_friction_tools.first() {
        if top_friction.denied_count >= 3 || top_friction.count >= 5 {
            return (
                "alert".to_string(),
                format!(
                    "工具「{}」近期触发 {} 次权限确认/拦截（拦截 {} 次），可一键加入白名单减少打断。",
                    top_friction.tool_name, top_friction.count, top_friction.denied_count
                ),
            );
        }
    }

    if total_turns == 0 {
        return (
            "tip".to_string(),
            "你好，我是 Keel！点下方建议即可一键完成初始偏好、自审与自动化 Bot 配置。"
                .to_string(),
        );
    }

    if extra_effort_share_pct >= 35.0 && avg_duration_ms >= 20_000 {
        let sec = (avg_duration_ms as f64) / 1000.0;
        return (
            "tip".to_string(),
            format!(
                "近期 {:.0}% 轮次开启了超高推理档位，平均耗时 {:.1}s；日常任务设为 medium 可明显提速。",
                extra_effort_share_pct, sec
            ),
        );
    }

    if long_context_thread_count >= 2 {
        return (
            "tip".to_string(),
            format!(
                "累计 {} 个线程上下文超过 150k，建议开启子线程轻量模型分流以稳住响应速度。",
                long_context_thread_count
            ),
        );
    }

    if let Some(repo) = top_repos.first() {
        let sec_part = if avg_duration_ms > 0 {
            format!("，平均耗时 {:.1}s", (avg_duration_ms as f64) / 1000.0)
        } else {
            String::new()
        };
        let suffix = if bot_count == 0 {
            "，可一键配置专属巡检 Bot。"
        } else if memory_count == 0 {
            "，可沉淀一条全局编码偏好记忆。"
        } else {
            "，整体节奏稳健。"
        };
        let mood = if bot_count == 0 || memory_count == 0 {
            "tip"
        } else {
            "calm"
        };
        return (
            mood.to_string(),
            format!(
                "近 7 天活跃 {} 天（{} 线程 / {} 轮），主力仓库 {} 占 {:.0}%{}{}",
                active_days_7d,
                total_threads,
                total_turns,
                repo.name,
                repo.share_pct,
                sec_part,
                suffix
            ),
        );
    }

    let mood = if total_turns == 0 { "calm" } else { "calm" };
    (
        mood.to_string(),
        format!(
            "近 7 天活跃 {} 天，累计 {} 线程 / {} 轮对话，已配置 {} 个 Bot 与 {} 条记忆。",
            active_days_7d, total_threads, total_turns, bot_count, memory_count
        ),
    )
}

/// Canonical semantic deduplication key for a suggestion so AI-generated and local-rule
/// suggestions targeting the same setting/action never appear twice with different IDs.
fn suggestion_semantic_key(s: &MascotSuggestion) -> String {
    let kind = s.action_kind.trim().to_ascii_lowercase();
    let payload = &s.action_payload;
    match kind.as_str() {
        "set_default_engine_effort" => {
            let eng = payload
                .get("engine")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            format!("set_default_engine_effort:{eng}")
        }
        "update_permission_mode" => {
            let mode = payload
                .get("permissionMode")
                .or_else(|| payload.get("permission_mode"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            format!("update_permission_mode:{mode}")
        }
        "add_permission_rule" => {
            let mk = payload
                .get("matchKind")
                .or_else(|| payload.get("match_kind"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let pat = payload
                .get("pattern")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            format!("add_permission_rule:{mk}:{pat}")
        }
        "create_bot" => {
            let preset = payload
                .get("presetId")
                .or_else(|| payload.get("preset_id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let repo = payload
                .get("repoName")
                .or_else(|| payload.get("repo_name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            format!("create_bot:{preset}:{repo}")
        }
        "save_memory" => {
            let tier = payload
                .get("tier")
                .and_then(Value::as_str)
                .unwrap_or("L1")
                .trim()
                .to_ascii_uppercase();
            let scope = payload
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            format!("save_memory:{tier}:{scope}")
        }
        "update_extended_settings" => {
            let mut pairs: Vec<String> = payload
                .as_object()
                .map(|obj| {
                    let mut keys: Vec<&String> = obj.keys().collect();
                    keys.sort();
                    keys.into_iter()
                        .map(|k| format!("{}={}", k, obj.get(k).unwrap_or(&Value::Null)))
                        .collect()
                })
                .unwrap_or_default();
            pairs.sort();
            format!("update_extended_settings:{}", pairs.join(","))
        }
        _ => format!("{kind}:{}", s.id.trim().to_ascii_lowercase()),
    }
}

/// Filter out low-signal / nagging suggestions (such as nagging to downgrade the user's
/// chosen reasoning effort or pushing auto-delegation) and suggestions already satisfied
/// by current settings.
fn is_low_signal_or_already_satisfied(s: &MascotSuggestion, ctx: &LocalHabitContext) -> bool {
    let kind = s.action_kind.trim();
    let payload = &s.action_payload;
    match kind {
        // Users deliberately choose their reasoning effort; never nag them to downgrade it.
        "set_default_engine_effort" => true,
        "update_extended_settings" => {
            // Never nag users to enable unsolicited auto-delegation or switch subagent models.
            if payload
                .get("proactiveDelegation")
                .and_then(Value::as_str)
                .is_some_and(|v| v.eq_ignore_ascii_case("auto"))
                || payload
                    .get("subagentModelPolicy")
                    .and_then(Value::as_str)
                    .is_some_and(|v| v.eq_ignore_ascii_case("fast_preferred"))
            {
                return true;
            }
            false
        }
        "add_permission_rule" => {
            let pat = payload
                .get("pattern")
                .and_then(Value::as_str)
                .map(|v| v.trim().to_ascii_lowercase())
                .unwrap_or_default();
            !pat.is_empty() && ctx.existing_allow_patterns.contains(&pat)
        }
        "update_permission_mode" => payload
            .get("permissionMode")
            .or_else(|| payload.get("permission_mode"))
            .and_then(Value::as_str)
            .is_some_and(|m| m.eq_ignore_ascii_case(&ctx.profile.permission_mode)),
        _ => false,
    }
}

fn generate_local_suggestions(ctx: &LocalHabitContext) -> Vec<MascotSuggestion> {
    let p = &ctx.profile;
    let mut out: Vec<MascotSuggestion> = Vec::new();
    let _ = ctx.bot_run_count;

    // Only emit genuinely high-signal, non-nagging local suggestions (empty list is preferred
    // over low-value filler or telling the user to downgrade their chosen reasoning effort).

    // Rule 1: Real repeated permission friction hotspots (>= 3 prompts/denials) -> 1-click allow rule
    if let Some(tool) = p.permission_friction_tools.first() {
        if tool.count >= 3
            && !ctx
                .existing_allow_patterns
                .contains(&tool.tool_name.to_ascii_lowercase())
        {
            out.push(MascotSuggestion {
                id: format!("local-allow-tool-{}", sanitize_slug_id(&tool.tool_name)),
                category: "permission".to_string(),
                title: format!("放行高频工具「{}」减少弹窗", tool.tool_name),
                summary: format!(
                    "该工具近期触发 {} 次权限确认/拦截，添加全局允许规则后可顺滑执行（随时可撤销）。",
                    tool.count
                ),
                impact_tag: "少弹窗".to_string(),
                action_kind: "add_permission_rule".to_string(),
                action_payload: json!({
                    "scope": "global",
                    "action": "allow",
                    "matchKind": "tool_name",
                    "pattern": tool.tool_name,
                    "note": "由 Keel 根据高频权限摩擦一键创建"
                }),
                source: "local".to_string(),
                applied_history_id: None,
            });
        }
    }

    // Rule 2: Sustained heavy work in one repo (>= 5 turns & >= 40% share) without a dedicated Bot
    if let Some(top_repo) = p.top_repos.first() {
        let repo_lower = top_repo.name.to_ascii_lowercase();
        let has_repo_bot = ctx.existing_bots.iter().any(|b| {
            !b.is_native
                && b.id != NATIVE_MASCOT_BOT_ID
                && (b.description.to_ascii_lowercase().contains(&repo_lower)
                    || b.scope_summary.to_ascii_lowercase().contains(&repo_lower)
                    || b.name.to_ascii_lowercase().contains(&repo_lower))
        });
        if top_repo.turns >= 5 && top_repo.share_pct >= 40.0 && !has_repo_bot {
            out.push(MascotSuggestion {
                id: format!("local-bot-patrol-{}", sanitize_slug_id(&top_repo.name)),
                category: "automation".to_string(),
                title: format!("为 {} 一键创建每日巡检 Bot", top_repo.name),
                summary: format!(
                    "{} 占你 {:.0}% 对话轮次，但尚无专属巡检 Bot；一键配置工作日晨间健康与 Diff 自查。",
                    top_repo.name, top_repo.share_pct
                ),
                impact_tag: "自动化".to_string(),
                action_kind: "create_bot".to_string(),
                action_payload: json!({
                    "presetId": "repo_patrol",
                    "repoName": top_repo.name
                }),
                source: "local".to_string(),
                applied_history_id: None,
            });
        }
    }

    out.truncate(2);
    out
}

/* =========================================================================
 * 4. Bot Presets
 * ========================================================================= */

pub fn build_bot_presets(default_repo: Option<String>) -> Vec<MascotBotPreset> {
    vec![
        MascotBotPreset {
            id: "repo_patrol".to_string(),
            name: "每日仓库巡检".to_string(),
            handle: "@repo-patrol".to_string(),
            summary: "工作日定时检查主力仓库未提交变更、依赖健康与构建状态".to_string(),
            schedule_cron: Some("0 9 * * 1-5".to_string()),
            default_repo: default_repo.clone(),
        },
        MascotBotPreset {
            id: "release_guard".to_string(),
            name: "发版前自审".to_string(),
            handle: "@release-guard".to_string(),
            summary: "发版前一键核对版本号、构建产物、单测通过率与高风险变更".to_string(),
            schedule_cron: None,
            default_repo: default_repo.clone(),
        },
        MascotBotPreset {
            id: "pr_reviewer".to_string(),
            name: "PR 审查助手".to_string(),
            handle: "@pr-reviewer".to_string(),
            summary: "聚焦边界条件、并发安全、IPC 契约一致性与测试缺口的独立审查员".to_string(),
            schedule_cron: None,
            default_repo,
        },
        MascotBotPreset {
            id: "habit_digest".to_string(),
            name: "习惯效率周报".to_string(),
            handle: "@habit-digest".to_string(),
            summary: "每周五自动盘点 Keel 使用习惯、耗时热点与可自动化任务".to_string(),
            schedule_cron: Some("0 18 * * 5".to_string()),
            default_repo: None,
        },
    ]
}

fn build_preset_upsert_request(
    preset_id: &str,
    repo_name: Option<&str>,
    custom_name: Option<&str>,
    default_engine: &str,
    existing_handles: &HashSet<String>,
) -> Result<UpsertSharedBotRequest> {
    let clean_repo = repo_name
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_free_space_repo(s))
        .map(str::to_string);
    let custom = custom_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let (base_name, base_handle, cron, purpose, watches, does, reports, instructions, scope_summary) =
        match preset_id.trim().to_ascii_lowercase().as_str() {
            "repo_patrol" => {
                let target_label = clean_repo
                    .as_deref()
                    .map(|r| format!("{r} 巡检"))
                    .unwrap_or_else(|| "每日仓库巡检".to_string());
                let scope = clean_repo
                    .as_deref()
                    .map(|r| format!("仓库 {r} · 每日巡检"))
                    .unwrap_or_else(|| "全局仓库 · 每日巡检".to_string());
                (
                    target_label,
                    "repo-patrol",
                    Some("0 9 * * 1-5".to_string()),
                    "定期检查代码仓库的健康状况、未清理分支、构建告警与潜在回归。",
                    "git status、最近提交、构建与单测健康状态",
                    "只读巡检仓库状态，列出阻断项与待处理清理建议，不擅自修改代码。",
                    "简洁中文巡检清单（状态绿/黄/红 + 下一步建议）",
                    "默认以只读方式执行仓库健康巡检；如发现构建或测试异常，给出精准定位路径与修复建议。",
                    scope,
                )
            }
            "release_guard" => {
                let target_label = clean_repo
                    .as_deref()
                    .map(|r| format!("{r} 发版自审"))
                    .unwrap_or_else(|| "发版前自审".to_string());
                let scope = clean_repo
                    .as_deref()
                    .map(|r| format!("仓库 {r} · 发版核验"))
                    .unwrap_or_else(|| "发版核验 · 门禁清单".to_string());
                (
                    target_label,
                    "release-guard",
                    None,
                    "在打 tag 或发布新版本前执行端到端发布门禁自审。",
                    "版本号一致性、构建编译、单元测试、未提交脏文件与敏感信息泄露",
                    "核对发版前必检项并运行验证命令，输出清晰 Go / No-Go 结论。",
                    "Markdown 门禁核对表 + 阻断项（如有）",
                    "严格核查构建与测试证据，禁止在验证未完成时给出通过结论；绝不自动执行 git push 或发版推送。",
                    scope,
                )
            }
            "pr_reviewer" => {
                let target_label = clean_repo
                    .as_deref()
                    .map(|r| format!("{r} PR 审查"))
                    .unwrap_or_else(|| "PR 审查助手".to_string());
                let scope = clean_repo
                    .as_deref()
                    .map(|r| format!("仓库 {r} · PR 审查"))
                    .unwrap_or_else(|| "独立代码审查".to_string());
                (
                    target_label,
                    "pr-reviewer",
                    None,
                    "独立审查代码 Diff 与 PR，识别逻辑漏洞、并发隐患、契约不一致与测试缺口。",
                    "git diff、接口契约变更、错误处理与单测覆盖",
                    "按严重程度（P0/P1/P2）输出可执行审查意见及精确文件行号。",
                    "结构化代码评审报告（问题列表 + 修改建议）",
                    "保持客观独立视角，优先指出真正影响正确性、安全性或兼容性的问题，避免冗长风格说教。",
                    scope,
                )
            }
            "habit_digest" => (
                "习惯效率周报".to_string(),
                "habit-digest",
                Some("0 18 * * 5".to_string()),
                "每周自动复盘你的 Keel 使用习惯、耗时热点与工作流优化机会。",
                "用户习惯画像、模型耗时、长上下文线程与高频权限确认",
                "调用 keel_user_profile_snapshot 读取最新画像，提炼本周亮点与下周 2 条可一键应用的优化建议。",
                "简明中文效率周报 + 可点选调优建议",
                "总结简洁友好，给出具体数字与可执行的调优选项；绝不未经用户确认擅自修改配置。",
                "全局 · 习惯画像 · 效率复盘".to_string(),
            ),
            other => bail!("未知的 Bot 预设类型: '{other}'"),
        };

    let final_name = custom.unwrap_or(base_name);
    let unique_handle = allocate_unique_handle(base_handle, existing_handles);
    let bound_repos: Vec<String> = clean_repo.into_iter().collect();

    let meta = json!({
        "purpose": purpose,
        "watches": watches,
        "does": does,
        "reports": reports,
        "instructions": instructions,
        "memoryEnabled": true,
        "memoryScope": "bot_private",
        "boundRepos": bound_repos,
        "skills": [],
        "mcpTools": if preset_id == "habit_digest" {
            json!([{ "name": "keel_user_profile_snapshot", "source": "keel", "enabled": true }])
        } else {
            json!([])
        },
        "precheckCmd": ""
    });
    let description = format!("{purpose}\n<!--keel-orca-bot:v1:{meta}-->");

    Ok(UpsertSharedBotRequest {
        id: None,
        name: final_name,
        handle: unique_handle,
        description: Some(description),
        host_node_id: None,
        host_node_name: None,
        engine: default_engine.to_string(),
        model_id: None,
        effort: None,
        schedule_cron: cron,
        status: Some("online".to_string()),
        scope_summary: Some(scope_summary),
        thread_id: None,
        last_run_at: None,
        last_summary: None,
        is_supervisor: None,
    })
}

fn allocate_unique_handle(base: &str, existing_handles: &HashSet<String>) -> String {
    let clean = base.trim().trim_start_matches('@').to_ascii_lowercase();
    let candidate = format!("@{clean}");
    if !existing_handles.contains(&candidate) {
        return candidate;
    }
    for n in 2..=99 {
        let next = format!("@{clean}-{n}");
        if !existing_handles.contains(&next) {
            return next;
        }
    }
    format!("@{clean}-{}", &uuid::Uuid::new_v4().simple().to_string()[..4])
}

/* =========================================================================
 * 5. Cache & Adaptation Ledger Persistence
 * ========================================================================= */

#[derive(Debug, Clone)]
struct CachedAiRow {
    generated_at: String,
    turn_count_at_gen: u64,
    engine: String,
    model: Option<String>,
    summary: String,
    suggestions: Vec<MascotSuggestion>,
}

fn load_cached_ai_insight(conn: &Connection) -> Result<Option<CachedAiRow>> {
    let row = conn
        .query_row(
            "SELECT generated_at, turn_count_at_gen, engine, model, summary, suggestions_json
             FROM mascot_insight_cache
             WHERE id = 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?;

    let Some((generated_at, turn_count_at_gen, engine, model, summary, suggestions_json)) = row
    else {
        return Ok(None);
    };

    let suggestions: Vec<MascotSuggestion> =
        serde_json::from_str(&suggestions_json).unwrap_or_default();
    Ok(Some(CachedAiRow {
        generated_at,
        turn_count_at_gen: turn_count_at_gen.max(0) as u64,
        engine,
        model,
        summary,
        suggestions,
    }))
}

fn save_cached_ai_insight(conn: &Connection, row: &CachedAiRow) -> Result<()> {
    let suggestions_json = serde_json::to_string(&row.suggestions)?;
    conn.execute(
        r#"
        INSERT INTO mascot_insight_cache
            (id, generated_at, turn_count_at_gen, engine, model, summary, suggestions_json)
        VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
        ON CONFLICT(id) DO UPDATE SET
            generated_at = excluded.generated_at,
            turn_count_at_gen = excluded.turn_count_at_gen,
            engine = excluded.engine,
            model = excluded.model,
            summary = excluded.summary,
            suggestions_json = excluded.suggestions_json
        "#,
        params![
            row.generated_at,
            row.turn_count_at_gen as i64,
            row.engine,
            row.model,
            row.summary,
            suggestions_json,
        ],
    )?;
    Ok(())
}

fn is_cache_stale(cached: &CachedAiRow, current_turns: u64) -> bool {
    if current_turns >= cached.turn_count_at_gen.saturating_add(AI_CACHE_TURN_DELTA_STALE) {
        return true;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(&cached.generated_at) {
        let age = Utc::now() - parsed.with_timezone(&Utc);
        if age >= ChronoDuration::hours(AI_CACHE_MAX_AGE_HOURS) {
            return true;
        }
    }
    false
}

fn load_recent_history(conn: &Connection, limit: usize) -> Result<Vec<MascotAdaptationRecord>> {
    let mut stmt = conn.prepare(
        r#"
        SELECT id, suggestion_id, title, action_kind, applied_payload_json, summary,
               created_at, undone, undone_at
        FROM mascot_adaptation_history
        ORDER BY created_at DESC, rowid DESC
        LIMIT ?1
        "#,
    )?;
    let rows = stmt.query_map(params![limit as i64], |r| {
        let payload_str: String = r.get(4)?;
        let applied_payload: Value =
            serde_json::from_str(&payload_str).unwrap_or_else(|_| json!({}));
        Ok(MascotAdaptationRecord {
            id: r.get(0)?,
            suggestion_id: r.get(1)?,
            title: r.get(2)?,
            action_kind: r.get(3)?,
            applied_payload,
            summary: r.get(5)?,
            created_at: r.get(6)?,
            undone: r.get::<_, i64>(7)? != 0,
            undone_at: r.get(8)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn active_applied_suggestion_map(history: &[MascotAdaptationRecord]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    // history is newest-first; keep the most recent non-undone history id for each suggestionId
    for rec in history {
        if !rec.undone {
            if let Some(ref sid) = rec.suggestion_id {
                let clean = sid.trim();
                if !clean.is_empty() {
                    map.entry(clean.to_string())
                        .or_insert_with(|| rec.id.clone());
                }
            }
        }
    }
    map
}

fn insert_adaptation_record(
    conn: &Connection,
    rec: &MascotAdaptationRecord,
    prev_snapshot: &Value,
) -> Result<()> {
    let applied_json = serde_json::to_string(&rec.applied_payload)?;
    let prev_json = serde_json::to_string(prev_snapshot)?;
    conn.execute(
        r#"
        INSERT INTO mascot_adaptation_history (
            id, suggestion_id, title, action_kind, applied_payload_json,
            prev_snapshot_json, summary, created_at, undone, undone_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, NULL)
        "#,
        params![
            rec.id,
            rec.suggestion_id,
            rec.title,
            rec.action_kind,
            applied_json,
            prev_json,
            rec.summary,
            rec.created_at,
        ],
    )?;
    Ok(())
}

/* =========================================================================
 * 6. Dashboard Assembly
 * ========================================================================= */

pub fn build_dashboard(
    store: &Store,
    fallback_reason: Option<String>,
) -> Result<MascotDashboard> {
    let started = Instant::now();
    let native_bot = store.ensure_native_mascot_bot()?;
    let data_dir = store.data_dir();
    let ctx = analyze_local_db(data_dir)?;
    let conn = open_mascot_db(data_dir)?;

    let recent_history = load_recent_history(&conn, RECENT_HISTORY_LIMIT)?;
    let applied_map = active_applied_suggestion_map(&recent_history);
    let local_suggestions = generate_local_suggestions(&ctx);
    let cached_ai = load_cached_ai_insight(&conn)?;

    let (ai_insight, mut merged_suggestions) = match cached_ai {
        Some(cached) => {
            let stale = is_cache_stale(&cached, ctx.profile.total_turns);
            let insight = MascotAiInsight {
                summary: cached.summary.clone(),
                engine: cached.engine.clone(),
                model: cached.model.clone(),
                generated_at: cached.generated_at.clone(),
                turn_count_at_gen: cached.turn_count_at_gen,
                stale,
                from_cache: true,
                fallback_reason: fallback_reason.clone(),
            };
            let list = if !cached.suggestions.is_empty() {
                merge_ai_and_local_suggestions(cached.suggestions, local_suggestions)
            } else {
                local_suggestions
            };
            (Some(insight), list)
        }
        None => {
            let insight = fallback_reason.map(|reason| MascotAiInsight {
                summary: ctx.profile.headline_insight.clone(),
                engine: ctx.profile.default_engine.clone(),
                model: None,
                generated_at: Utc::now().to_rfc3339(),
                turn_count_at_gen: ctx.profile.total_turns,
                stale: true,
                from_cache: false,
                fallback_reason: Some(reason),
            });
            (insight, local_suggestions)
        }
    };

    for s in &mut merged_suggestions {
        if let Some(hid) = applied_map.get(&s.id) {
            s.applied_history_id = Some(hid.clone());
        } else {
            s.applied_history_id = None;
        }
    }
    // Filter out low-signal/nagging suggestions (including stale cached AI effort-downgrade tips)
    // while keeping any suggestion already applied in history visible for Undo binding.
    merged_suggestions.retain(|s| {
        s.applied_history_id.is_some() || !is_low_signal_or_already_satisfied(s, &ctx)
    });

    let default_repo = ctx.profile.top_repos.first().map(|r| r.name.clone());
    let bot_presets = build_bot_presets(default_repo);

    Ok(MascotDashboard {
        native_bot,
        pet_visible: ctx.ext_settings.show_mascot_pet,
        profile: ctx.profile,
        ai_insight,
        suggestions: merged_suggestions,
        recent_history,
        bot_presets,
        computed_in_ms: started.elapsed().as_millis() as u64,
    })
}

fn merge_ai_and_local_suggestions(
    ai: Vec<MascotSuggestion>,
    local: Vec<MascotSuggestion>,
) -> Vec<MascotSuggestion> {
    let mut out = Vec::with_capacity(4);
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_semantic: HashSet<String> = HashSet::new();
    for mut item in ai {
        if item.source.trim().is_empty() {
            item.source = "ai".to_string();
        }
        let sem = suggestion_semantic_key(&item);
        if seen_ids.insert(item.id.clone()) && seen_semantic.insert(sem) {
            out.push(item);
        }
        if out.len() >= 3 {
            break;
        }
    }
    for item in local {
        if out.len() >= 4 {
            break;
        }
        let sem = suggestion_semantic_key(&item);
        if seen_ids.insert(item.id.clone()) && seen_semantic.insert(sem) {
            out.push(item);
        }
    }
    out
}

/* =========================================================================
 * 7. Layer 2: Default AI Model Deep Analysis + Strict JSON Parser
 * ========================================================================= */

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAiInsight {
    pub summary: String,
    pub suggestions: Vec<MascotSuggestion>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAiInsightPayload {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    suggestions: Vec<RawAiSuggestion>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAiSuggestion {
    #[serde(default)]
    id: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default, alias = "impact_tag")]
    impact_tag: String,
    #[serde(default, alias = "action_kind")]
    action_kind: String,
    #[serde(default, alias = "action_payload")]
    action_payload: Value,
}

/// Extract and strictly validate the AI model's JSON response.
/// Handles raw JSON, markdown fenced ```json blocks, and prose-wrapped JSON objects.
pub fn parse_ai_insight_response(raw_text: &str) -> Result<ParsedAiInsight> {
    let json_slice = extract_json_object_slice(raw_text)
        .ok_or_else(|| anyhow!("AI 响应中未找到有效 JSON 对象"))?;
    let parsed: RawAiInsightPayload =
        serde_json::from_str(json_slice).context("解析 AI 洞察 JSON 失败")?;

    let summary = parsed.summary.trim().to_string();
    if summary.is_empty() {
        bail!("AI 洞察缺少非空 summary 字段");
    }

    let mut suggestions = Vec::new();
    let mut seen_ids = HashSet::new();
    for (idx, item) in parsed.suggestions.into_iter().enumerate() {
        let action_kind = item.action_kind.trim().to_string();
        if !ALLOWED_ACTION_KINDS.contains(&action_kind.as_str()) {
            continue;
        }
        if !item.action_payload.is_object() {
            continue;
        }
        let title = item.title.trim().to_string();
        let item_summary = item.summary.trim().to_string();
        if title.is_empty() || item_summary.is_empty() {
            continue;
        }
        let id = {
            let trimmed = item.id.trim();
            if trimmed.is_empty() {
                format!("ai-suggestion-{}", idx + 1)
            } else {
                sanitize_slug_id(trimmed)
            }
        };
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let category = {
            let c = item.category.trim().to_ascii_lowercase();
            if c.is_empty() {
                "efficiency".to_string()
            } else {
                c
            }
        };
        let impact_tag = {
            let tag = item.impact_tag.trim();
            if tag.is_empty() {
                "AI 建议".to_string()
            } else {
                tag.chars().take(16).collect()
            }
        };

        suggestions.push(MascotSuggestion {
            id,
            category,
            title,
            summary: item_summary,
            impact_tag,
            action_kind,
            action_payload: item.action_payload,
            source: "ai".to_string(),
            applied_history_id: None,
        });

        if suggestions.len() >= 5 {
            break;
        }
    }

    Ok(ParsedAiInsight {
        summary,
        suggestions,
    })
}

fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Prefer fenced ```json ... ``` or ``` ... ``` block if present
    let candidate = if let Some(fence_start) = trimmed.find("```") {
        let after_ticks = &trimmed[fence_start + 3..];
        let after_lang = match after_ticks.find('\n') {
            Some(nl) => &after_ticks[nl + 1..],
            None => after_ticks,
        };
        match after_lang.find("```") {
            Some(end_idx) => after_lang[..end_idx].trim(),
            None => trimmed,
        }
    } else {
        trimmed
    };

    find_first_balanced_object(candidate).or_else(|| find_first_balanced_object(trimmed))
}

fn find_first_balanced_object(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let start = s.find('{')?;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;

    for (rel_idx, &b) in bytes[start..].iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
                continue;
            }
            if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..=start + rel_idx]);
                }
            }
            _ => {}
        }
    }
    None
}

fn build_ai_analysis_prompt(ctx: &LocalHabitContext) -> String {
    let profile_json = serde_json::to_string(&ctx.profile).unwrap_or_else(|_| "{}".to_string());
    let bots_summary: Vec<Value> = ctx
        .existing_bots
        .iter()
        .filter(|b| !b.is_native && b.id != NATIVE_MASCOT_BOT_ID)
        .take(10)
        .map(|b| {
            json!({
                "name": b.name,
                "handle": b.handle,
                "scheduleCron": b.schedule_cron,
                "scopeSummary": b.scope_summary,
            })
        })
        .collect();
    let settings_summary = json!({
        "defaultEngine": ctx.profile.default_engine,
        "permissionMode": ctx.profile.permission_mode,
        "proactiveDelegation": ctx.ext_settings.proactive_delegation,
        "subagentModelPolicy": ctx.ext_settings.subagent_model_policy,
        "autoReviewAfterDiff": ctx.ext_settings.auto_review_after_diff,
        "autoVerifyTests": ctx.ext_settings.auto_verify_tests,
        "enginePreferredEffort": ctx.ext_settings.engine_preferred_effort,
        "enginePreferredModel": ctx.ext_settings.engine_preferred_model,
    });

    format!(
        r#"你是系统原生管家「Keel (@keel)」的后台习惯分析引擎。
请严格根据下方真实的用户画像 JSON、现有 Bots 与 ADE 设置，输出 1 段简洁中文总评和 0~2 条真正高价值的建议。
重要原则：
- 宁缺毋滥：若当前配置已顺手或没有明显痛点，请输出空数组 "suggestions": []，不要为了凑数编造泛泛建议。
- 严禁建议降级用户的推理档位（禁止输出 set_default_engine_effort），严禁建议开启自动委派（proactiveDelegation: "auto"）或自动切换子代理模型。
- 不要输出语义重复的建议。

### 用户习惯画像 (UserHabitProfile)
{profile_json}

### 现有用户 Bots
{}

### 当前 ADE 配置
{}

### 严格输出要求
只输出一个合法 JSON 对象（不要任何多余说明或 Markdown 以外文字），结构如下：
{{
  "summary": "1~2句简洁中文习惯洞察（引用真实数据，不编造）",
  "suggestions": [
    {{
      "id": "ai-kebab-case-id",
      "category": "efficiency | automation | permission | memory | orchestration | onboarding",
      "title": "不超过18字的中文行动标题",
      "summary": "1句中文说明收益与原因",
      "impactTag": "2~6字短标签如 -35%耗时 / 自动化 / 少弹窗",
      "actionKind": "仅限以下6种之一: update_extended_settings | update_permission_mode | add_permission_rule | create_bot | save_memory | set_default_engine_effort",
      "actionPayload": {{}}
    }}
  ]
}}

### 各 actionKind 的 actionPayload 规范
- update_extended_settings: {{"proactiveDelegation"?: "ask"|"auto"|"manual", "subagentModelPolicy"?: "same_as_parent"|"fast_preferred"|"main_agent", "autoReviewAfterDiff"?: bool, "autoVerifyTests"?: bool}}
- update_permission_mode: {{"permissionMode": "supervised"|"auto_edits"|"full_access"}}
- add_permission_rule: {{"scope": "global", "action": "allow", "matchKind": "tool_name"|"command_prefix", "pattern": "...", "note": "..."}}
- create_bot: {{"presetId": "repo_patrol"|"release_guard"|"pr_reviewer"|"habit_digest", "repoName"?: "..."}}
- save_memory: {{"tier": "L1"|"L2", "scope": "...", "text": "...", "tags": ["..."]}}
- set_default_engine_effort: {{"engine": "AGY"|"CDX"|"CLAUDE"|..., "effort": "low"|"medium"|"high"}}"#,
        serde_json::to_string(&bots_summary).unwrap_or_else(|_| "[]".to_string()),
        serde_json::to_string(&settings_summary).unwrap_or_else(|_| "{}".to_string()),
    )
}

pub async fn refresh_ai_insights(
    store: &Arc<Store>,
    acp: &Arc<AcpRouter>,
    force: bool,
) -> Result<MascotDashboard> {
    let data_dir = store.data_dir().clone();

    // Fast cache check when not forced
    if !force {
        let store_check = store.clone();
        let cache_fresh = tokio::task::spawn_blocking(move || -> Result<bool> {
            let ctx = analyze_local_db(store_check.data_dir())?;
            let conn = open_mascot_db(store_check.data_dir())?;
            if let Some(cached) = load_cached_ai_insight(&conn)? {
                return Ok(!is_cache_stale(&cached, ctx.profile.total_turns));
            }
            Ok(false)
        })
        .await
        .map_err(|e| anyhow!("join mascot cache check: {e}"))??;

        if cache_fresh {
            let store_dash = store.clone();
            return tokio::task::spawn_blocking(move || build_dashboard(&store_dash, None))
                .await
                .map_err(|e| anyhow!("join mascot dashboard: {e}"))?;
        }
    }

    // Gather compact prompt inputs synchronously on blocking pool
    let data_dir_for_ctx = data_dir.clone();
    let ctx = tokio::task::spawn_blocking(move || analyze_local_db(&data_dir_for_ctx))
        .await
        .map_err(|e| anyhow!("join mascot analyze_local_db: {e}"))??;

    let settings = store.get_settings().unwrap_or_default();
    let engine = settings.default_engine;
    let engine_key = engine.as_str().to_string();
    let preferred_model = ctx
        .ext_settings
        .engine_preferred_model
        .get(&engine_key)
        .cloned()
        .filter(|s| !s.trim().is_empty());
    let preferred_effort = ctx
        .ext_settings
        .engine_preferred_effort
        .get(&engine_key)
        .cloned()
        .filter(|s| !s.trim().is_empty());

    let prompt = build_ai_analysis_prompt(&ctx);
    let ephemeral_thread_id = format!(
        "mascot::analyze::{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    );
    let cwd = store
        .list_repos()
        .ok()
        .and_then(|repos| repos.into_iter().find(|r| !r.path.trim().is_empty()))
        .map(|r| r.path)
        .or_else(|| dirs::home_dir().map(|p| p.display().to_string()));

    let acp_fut = acp.send_prompt(AcpPromptRequest {
        thread_id: ephemeral_thread_id,
        engine,
        text: prompt,
        mention: None,
        cwd,
        agent_handle: None,
        custom_agent_id: None,
        attachments: Vec::new(),
        model_override: preferred_model.clone(),
        effort_override: preferred_effort,
        skip_orchestration_hint: true,
    });

    let acp_result = tokio::time::timeout(Duration::from_secs(AI_ANALYSIS_TIMEOUT_SECS), acp_fut)
        .await;

    let fallback_reason: Option<String> = match acp_result {
        Err(_) => Some("AI 深度分析超时，已自动回退至本地毫秒画像建议".to_string()),
        Ok(Err(err)) => {
            tracing::warn!("mascot_refresh_ai_insights ACP call failed: {err}");
            Some(format!("AI 模型暂不可用（已使用本地画像）：{err}"))
        }
        Ok(Ok(resp)) => {
            // Always tear down ephemeral session cleanly
            let _ = acp.close_session(&resp.session_id).await;

            if resp.is_simulated {
                Some("当前默认引擎处于离线/模拟模式，已展示本地画像建议".to_string())
            } else {
                let (reply_text, observed_model) = match &resp.assistant_item {
                    StreamItem::Assistant { text, metrics, .. } => (
                        text.as_str(),
                        metrics.as_ref().and_then(|m| m.model.clone()),
                    ),
                    _ => ("", None),
                };

                match parse_ai_insight_response(reply_text) {
                    Ok(parsed) => {
                        let cached_row = CachedAiRow {
                            generated_at: Utc::now().to_rfc3339(),
                            turn_count_at_gen: ctx.profile.total_turns,
                            engine: engine_key.clone(),
                            model: observed_model.or(preferred_model),
                            summary: parsed.summary,
                            suggestions: parsed.suggestions,
                        };
                        let data_dir_save = data_dir.clone();
                        let save_res = tokio::task::spawn_blocking(move || {
                            let conn = open_mascot_db(&data_dir_save)?;
                            save_cached_ai_insight(&conn, &cached_row)
                        })
                        .await;
                        match save_res {
                            Ok(Ok(())) => None,
                            Ok(Err(e)) => Some(format!("写入 AI 洞察缓存失败：{e}")),
                            Err(e) => Some(format!("写入 AI 洞察缓存任务异常：{e}")),
                        }
                    }
                    Err(parse_err) => {
                        tracing::warn!(
                            "mascot_refresh_ai_insights JSON parse fallback: {parse_err}"
                        );
                        Some("AI 返回格式非标准 JSON，已自动保留本地规则建议".to_string())
                    }
                }
            }
        }
    };

    let store_final = store.clone();
    let mut dashboard = tokio::task::spawn_blocking(move || build_dashboard(&store_final, fallback_reason))
        .await
        .map_err(|e| anyhow!("join mascot build_dashboard: {e}"))??;

    // When a fresh AI insight just succeeded, mark from_cache = false for this response
    if let Some(ref mut ai) = dashboard.ai_insight {
        if ai.fallback_reason.is_none() {
            ai.from_cache = false;
        }
    }

    Ok(dashboard)
}

/* =========================================================================
 * 8. One-Click Adaptation Apply + Full Undo Ledger
 * ========================================================================= */

pub fn apply_suggestion(store: &Store, req: MascotApplyRequest) -> Result<MascotApplyResult> {
    let action_kind = req.action_kind.trim().to_string();
    if !ALLOWED_ACTION_KINDS.contains(&action_kind.as_str()) {
        bail!("不支持的调优操作类型: '{action_kind}'");
    }
    let title = {
        let t = req.title.trim();
        if t.is_empty() {
            action_kind.clone()
        } else {
            t.to_string()
        }
    };
    let payload = if req.action_payload.is_null() {
        json!({})
    } else {
        req.action_payload.clone()
    };
    let suggestion_id = {
        let sid = req.suggestion_id.trim();
        if sid.is_empty() {
            None
        } else {
            Some(sid.to_string())
        }
    };

    let data_dir = store.data_dir();
    let (prev_snapshot, applied_payload, summary) = match action_kind.as_str() {
        "update_extended_settings" => apply_extended_settings_patch(data_dir, &payload)?,
        "update_permission_mode" => apply_permission_mode_change(store, &payload)?,
        "add_permission_rule" => apply_add_permission_rule(data_dir, &payload)?,
        "create_bot" => {
            let (_bot, prev, applied, summary) = apply_create_bot(store, &payload)?;
            (prev, applied, summary)
        }
        "save_memory" => apply_save_memory(store, &payload)?,
        "set_default_engine_effort" => apply_engine_effort_change(store, &payload)?,
        _ => bail!("不支持的调优操作类型: '{action_kind}'"),
    };

    let record = MascotAdaptationRecord {
        id: format!("adapt-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        suggestion_id,
        title,
        action_kind,
        applied_payload,
        summary,
        created_at: Utc::now().to_rfc3339(),
        undone: false,
        undone_at: None,
    };

    let conn = open_mascot_db(data_dir)?;
    insert_adaptation_record(&conn, &record, &prev_snapshot)?;
    drop(conn);

    let dashboard = build_dashboard(store, None)?;
    Ok(MascotApplyResult { record, dashboard })
}

fn apply_extended_settings_patch(
    data_dir: &Path,
    payload: &Value,
) -> Result<(Value, Value, String)> {
    let patch_obj = payload
        .as_object()
        .ok_or_else(|| anyhow!("update_extended_settings 需要 JSON 对象 payload"))?;
    if patch_obj.is_empty() {
        bail!("update_extended_settings payload 不能为空");
    }

    let current = load_extended_settings(data_dir).map_err(|e| anyhow!(e))?;
    let current_val = serde_json::to_value(&current)?;
    let current_map = current_val
        .as_object()
        .ok_or_else(|| anyhow!("序列化扩展设置失败"))?;

    let mut prev_values = Map::new();
    let mut changed_keys = Vec::new();
    for k in patch_obj.keys() {
        if let Some(old_v) = current_map.get(k) {
            prev_values.insert(k.clone(), old_v.clone());
            changed_keys.push(k.clone());
        } else {
            bail!("未知的扩展设置字段: '{k}'");
        }
    }

    let _updated =
        update_extended_settings_in_dir(data_dir, payload.clone()).map_err(|e| anyhow!(e))?;

    let prev_snapshot = json!({
        "kind": "extended_settings",
        "prevValues": Value::Object(prev_values),
    });
    let summary = format!("已更新扩展设置字段：{}", changed_keys.join(", "));
    Ok((prev_snapshot, payload.clone(), summary))
}

fn apply_permission_mode_change(store: &Store, payload: &Value) -> Result<(Value, Value, String)> {
    let raw_mode = payload
        .get("permissionMode")
        .or_else(|| payload.get("permission_mode"))
        .or_else(|| payload.get("mode"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("update_permission_mode 需要 permissionMode 字段"))?;

    let next_mode = match raw_mode.to_ascii_lowercase().as_str() {
        "supervised" | "manual" => PermissionMode::Supervised,
        "auto_edits" | "autoedits" => PermissionMode::AutoEdits,
        "full_access" | "fullaccess" | "full" => PermissionMode::FullAccess,
        other => bail!("无效的权限模式: '{other}'"),
    };

    let mut settings = store.get_settings()?;
    let prev_mode = settings.permission_mode.as_str().to_string();
    settings.permission_mode = next_mode;
    store.update_settings(settings)?;

    let prev_snapshot = json!({
        "kind": "permission_mode",
        "prevPermissionMode": prev_mode,
    });
    let applied = json!({ "permissionMode": next_mode.as_str() });
    let summary = format!("权限模式已从 {} 调整为 {}", prev_mode, next_mode.as_str());
    Ok((prev_snapshot, applied, summary))
}

fn apply_add_permission_rule(data_dir: &Path, payload: &Value) -> Result<(Value, Value, String)> {
    let obj = payload
        .as_object()
        .ok_or_else(|| anyhow!("add_permission_rule 需要 JSON 对象 payload"))?;
    let pattern = obj
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("add_permission_rule 需要非空 pattern 字段"))?
        .to_string();

    let scope = obj
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("global")
        .to_string();
    let repo_id = obj
        .get("repoId")
        .or_else(|| obj.get("repo_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("allow")
        .to_string();
    let match_kind = obj
        .get("matchKind")
        .or_else(|| obj.get("match_kind"))
        .and_then(Value::as_str)
        .unwrap_or("tool_name")
        .to_string();
    let note = obj
        .get("note")
        .and_then(Value::as_str)
        .unwrap_or("由 Keel 一键添加")
        .to_string();
    let requested_id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let prev_rule: Option<PermissionRule> = if let Some(ref rid) = requested_id {
        list_permission_rules_in_dir(data_dir, None)
            .unwrap_or_default()
            .into_iter()
            .find(|r| &r.id == rid)
    } else {
        None
    };

    let saved = upsert_permission_rule_in_dir(
        data_dir,
        UpsertPermissionRuleRequest {
            id: requested_id,
            scope,
            repo_id,
            action,
            match_kind,
            pattern: pattern.clone(),
            note,
        },
    )
    .map_err(|e| anyhow!(e))?;

    let prev_snapshot = json!({
        "kind": "permission_rule",
        "ruleId": saved.id,
        "prevRule": prev_rule,
    });
    let applied = serde_json::to_value(&saved)?;
    let summary = format!(
        "已添加权限规则：[{}] {} ({})",
        saved.action, saved.pattern, saved.match_kind
    );
    Ok((prev_snapshot, applied, summary))
}

fn apply_create_bot(
    store: &Store,
    payload: &Value,
) -> Result<(SharedBotRecord, Value, Value, String)> {
    let obj = payload
        .as_object()
        .ok_or_else(|| anyhow!("create_bot 需要 JSON 对象 payload"))?;

    let existing_bots = store.list_shared_bots()?;
    let existing_handles: HashSet<String> = existing_bots
        .iter()
        .map(|b| b.handle.trim().to_ascii_lowercase())
        .collect();
    let default_engine = store
        .get_settings()
        .map(|s| s.default_engine.as_str().to_string())
        .unwrap_or_else(|_| "AGY".to_string());

    let upsert_req = if let Some(preset_id) = obj
        .get("presetId")
        .or_else(|| obj.get("preset_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let repo_name = obj
            .get("repoName")
            .or_else(|| obj.get("repo_name"))
            .and_then(Value::as_str);
        let custom_name = obj
            .get("customName")
            .or_else(|| obj.get("custom_name"))
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str);
        let mut req = build_preset_upsert_request(
            preset_id,
            repo_name,
            custom_name,
            &default_engine,
            &existing_handles,
        )?;
        if let Some(eng) = obj.get("engine").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            req.engine = eng.trim().to_string();
        }
        if let Some(cron) = obj
            .get("scheduleCron")
            .or_else(|| obj.get("schedule_cron"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            req.schedule_cron = Some(cron.trim().to_string());
        }
        req
    } else {
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("create_bot 需要 presetId 或 name 字段"))?
            .to_string();
        let raw_handle = obj
            .get("handle")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| sanitize_slug_id(&name));
        let unique_handle = allocate_unique_handle(&raw_handle, &existing_handles);
        let engine = obj
            .get("engine")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&default_engine)
            .to_string();
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string);
        let model_id = obj
            .get("modelId")
            .or_else(|| obj.get("model_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let effort = obj.get("effort").and_then(Value::as_str).map(str::to_string);
        let schedule_cron = obj
            .get("scheduleCron")
            .or_else(|| obj.get("schedule_cron"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let scope_summary = obj
            .get("scopeSummary")
            .or_else(|| obj.get("scope_summary"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                obj.get("repoName")
                    .and_then(Value::as_str)
                    .map(|r| format!("仓库 {r}"))
            });

        UpsertSharedBotRequest {
            id: None,
            name,
            handle: unique_handle,
            description,
            host_node_id: None,
            host_node_name: None,
            engine,
            model_id,
            effort,
            schedule_cron,
            status: Some("online".to_string()),
            scope_summary,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        }
    };

    let created = store.upsert_shared_bot(upsert_req)?;
    let prev_snapshot = json!({
        "kind": "create_bot",
        "botId": created.id,
    });
    let applied = json!({
        "botId": created.id,
        "name": created.name,
        "handle": created.handle,
        "scheduleCron": created.schedule_cron,
    });
    let summary = format!("已创建 Bot「{} ({})」", created.name, created.handle);
    Ok((created, prev_snapshot, applied, summary))
}

fn apply_save_memory(store: &Store, payload: &Value) -> Result<(Value, Value, String)> {
    let obj = payload
        .as_object()
        .ok_or_else(|| anyhow!("save_memory 需要 JSON 对象 payload"))?;
    let text = obj
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("save_memory 需要非空 text 字段"))?
        .to_string();

    let tier = match obj
        .get("tier")
        .and_then(Value::as_str)
        .unwrap_or("L1")
        .trim()
        .to_ascii_uppercase()
        .as_str()
    {
        "L2" => MemoryTier::L2,
        "L3" => MemoryTier::L3,
        _ => MemoryTier::L1,
    };
    let scope = obj
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("全局开发偏好")
        .to_string();
    let tags: Vec<String> = obj
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_else(|| vec!["mascot".to_string()]);
    let source_repo = obj
        .get("sourceRepo")
        .or_else(|| obj.get("source_repo"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let target_repo = obj
        .get("targetRepo")
        .or_else(|| obj.get("target_repo"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let saved = StoreApi::upsert_memory(
        store,
        &MemoryUpsertRequest {
            id: None,
            agent_id: None,
            tier,
            scope: scope.clone(),
            text: text.clone(),
            tags,
            source_repo,
            target_repo,
            enabled: Some(true),
        },
    )?;

    let prev_snapshot = json!({
        "kind": "save_memory",
        "memoryId": saved.id,
    });
    let applied = json!({
        "memoryId": saved.id,
        "tier": saved.tier.as_str(),
        "scope": saved.scope,
    });
    let summary = format!("已写入 {} 记忆（{}）", saved.tier.as_str(), saved.scope);
    Ok((prev_snapshot, applied, summary))
}

fn apply_engine_effort_change(store: &Store, payload: &Value) -> Result<(Value, Value, String)> {
    let obj = payload
        .as_object()
        .ok_or_else(|| anyhow!("set_default_engine_effort 需要 JSON 对象 payload"))?;

    let mut settings = store.get_settings()?;
    let engine_id = obj
        .get("engine")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(EngineId::from_str_lossy)
        .unwrap_or(settings.default_engine);
    let engine_key = engine_id.as_str().to_string();

    let effort = obj
        .get("effort")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let model = obj
        .get("model")
        .or_else(|| obj.get("modelId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let set_default_engine = obj
        .get("setDefaultEngine")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if effort.is_none() && model.is_none() && !set_default_engine {
        bail!("set_default_engine_effort 至少需要 effort、model 或 setDefaultEngine 之一");
    }

    let data_dir = store.data_dir();
    let current_ext = load_extended_settings(data_dir).map_err(|e| anyhow!(e))?;
    let prev_effort = current_ext.engine_preferred_effort.get(&engine_key).cloned();
    let prev_model = current_ext.engine_preferred_model.get(&engine_key).cloned();
    let prev_default_engine = if set_default_engine {
        Some(settings.default_engine.as_str().to_string())
    } else {
        None
    };

    let mut next_efforts = current_ext.engine_preferred_effort.clone();
    let mut next_models = current_ext.engine_preferred_model.clone();
    let mut parts = Vec::new();

    if let Some(ref eff) = effort {
        next_efforts.insert(engine_key.clone(), eff.clone());
        parts.push(format!("档位={eff}"));
    }
    if let Some(ref mdl) = model {
        next_models.insert(engine_key.clone(), mdl.clone());
        parts.push(format!("模型={mdl}"));
    }
    if set_default_engine {
        settings.default_engine = engine_id;
        store.update_settings(settings)?;
        parts.push(format!("默认引擎={engine_key}"));
    }

    let patch = json!({
        "enginePreferredEffort": next_efforts,
        "enginePreferredModel": next_models,
    });
    let _ = update_extended_settings_in_dir(data_dir, patch).map_err(|e| anyhow!(e))?;

    let prev_snapshot = json!({
        "kind": "engine_effort",
        "engine": engine_key,
        "prevEffort": prev_effort,
        "prevModel": prev_model,
        "prevDefaultEngine": prev_default_engine,
    });
    let applied = json!({
        "engine": engine_key,
        "effort": effort,
        "model": model,
        "setDefaultEngine": set_default_engine,
    });
    let summary = format!("已调优 {} 偏好：{}", engine_key, parts.join(" · "));
    Ok((prev_snapshot, applied, summary))
}

pub fn undo_adaptation(store: &Store, history_id: &str) -> Result<MascotUndoResult> {
    let clean_id = history_id.trim();
    if clean_id.is_empty() {
        bail!("historyId 不能为空");
    }

    let data_dir = store.data_dir();
    let conn = open_mascot_db(data_dir)?;
    let row: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT action_kind, prev_snapshot_json, undone
             FROM mascot_adaptation_history
             WHERE id = ?1",
            params![clean_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let Some((_action_kind, prev_snapshot_str, undone)) = row else {
        bail!("未找到对应的调节记录：{clean_id}");
    };
    if undone != 0 {
        bail!("该调节记录已撤销，无需重复操作");
    }
    drop(conn);

    let prev: Value = serde_json::from_str(&prev_snapshot_str)
        .context("解析调节记录的历史快照失败")?;
    let kind = prev
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("历史快照缺少 kind 字段"))?;

    match kind {
        "extended_settings" => {
            let prev_values = prev
                .get("prevValues")
                .cloned()
                .ok_or_else(|| anyhow!("历史快照缺少 prevValues"))?;
            let _ = update_extended_settings_in_dir(data_dir, prev_values)
                .map_err(|e| anyhow!(e))?;
        }
        "permission_mode" => {
            let prev_mode_str = prev
                .get("prevPermissionMode")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("历史快照缺少 prevPermissionMode"))?;
            let mut settings = store.get_settings()?;
            settings.permission_mode = PermissionMode::from_str_lossy(prev_mode_str);
            store.update_settings(settings)?;
        }
        "permission_rule" => {
            let rule_id = prev
                .get("ruleId")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("历史快照缺少 ruleId"))?;
            if let Some(prev_rule_val) = prev.get("prevRule").filter(|v| !v.is_null()) {
                let prev_rule: PermissionRule = serde_json::from_value(prev_rule_val.clone())?;
                let _ = upsert_permission_rule_in_dir(
                    data_dir,
                    UpsertPermissionRuleRequest {
                        id: Some(prev_rule.id),
                        scope: prev_rule.scope,
                        repo_id: prev_rule.repo_id,
                        action: prev_rule.action,
                        match_kind: prev_rule.match_kind,
                        pattern: prev_rule.pattern,
                        note: prev_rule.note,
                    },
                )
                .map_err(|e| anyhow!(e))?;
            } else {
                let _ = delete_permission_rule_in_dir(data_dir, rule_id)
                    .map_err(|e| anyhow!(e))?;
            }
        }
        "create_bot" => {
            let bot_id = prev
                .get("botId")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("历史快照缺少 botId"))?;
            if bot_id != NATIVE_MASCOT_BOT_ID {
                let _ = store.delete_shared_bot(bot_id)?;
            }
        }
        "save_memory" => {
            let mem_id = prev
                .get("memoryId")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("历史快照缺少 memoryId"))?;
            store.delete_memory(mem_id)?;
        }
        "engine_effort" => {
            let engine_key = prev
                .get("engine")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("历史快照缺少 engine"))?
                .to_string();
            let current_ext = load_extended_settings(data_dir).map_err(|e| anyhow!(e))?;
            let mut next_efforts = current_ext.engine_preferred_effort.clone();
            let mut next_models = current_ext.engine_preferred_model.clone();

            match prev.get("prevEffort").and_then(Value::as_str) {
                Some(old_eff) => {
                    next_efforts.insert(engine_key.clone(), old_eff.to_string());
                }
                None => {
                    next_efforts.remove(&engine_key);
                }
            }
            match prev.get("prevModel").and_then(Value::as_str) {
                Some(old_mdl) => {
                    next_models.insert(engine_key.clone(), old_mdl.to_string());
                }
                None => {
                    next_models.remove(&engine_key);
                }
            }

            let _ = update_extended_settings_in_dir(
                data_dir,
                json!({
                    "enginePreferredEffort": next_efforts,
                    "enginePreferredModel": next_models,
                }),
            )
            .map_err(|e| anyhow!(e))?;

            if let Some(prev_eng) = prev.get("prevDefaultEngine").and_then(Value::as_str) {
                let mut settings = store.get_settings()?;
                settings.default_engine = EngineId::from_str_lossy(prev_eng);
                store.update_settings(settings)?;
            }
        }
        other => bail!("不支持撤销的历史快照类型: '{other}'"),
    }

    let now = Utc::now().to_rfc3339();
    let conn = open_mascot_db(data_dir)?;
    conn.execute(
        "UPDATE mascot_adaptation_history SET undone = 1, undone_at = ?1 WHERE id = ?2",
        params![now, clean_id],
    )?;
    drop(conn);

    let dashboard = build_dashboard(store, None)?;
    Ok(MascotUndoResult {
        undone_id: clean_id.to_string(),
        dashboard,
    })
}

pub fn set_pet_visible(store: &Store, visible: bool) -> Result<bool> {
    let updated = update_extended_settings_in_dir(
        store.data_dir(),
        json!({ "showMascotPet": visible }),
    )
    .map_err(|e| anyhow!(e))?;
    Ok(updated.show_mascot_pet)
}

pub fn quick_create_bot(
    store: &Store,
    req: MascotQuickBotRequest,
) -> Result<MascotQuickBotResult> {
    let payload = json!({
        "presetId": req.preset_id,
        "repoName": req.repo_name,
        "customName": req.custom_name,
    });
    let (bot, prev_snapshot, applied_payload, summary) = apply_create_bot(store, &payload)?;

    let history_record = MascotAdaptationRecord {
        id: format!("adapt-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        suggestion_id: Some(format!("preset-{}", req.preset_id.trim())),
        title: format!("快捷创建 Bot「{}」", bot.name),
        action_kind: "create_bot".to_string(),
        applied_payload,
        summary,
        created_at: Utc::now().to_rfc3339(),
        undone: false,
        undone_at: None,
    };

    let conn = open_mascot_db(store.data_dir())?;
    insert_adaptation_record(&conn, &history_record, &prev_snapshot)?;
    drop(conn);

    let dashboard = build_dashboard(store, None)?;
    Ok(MascotQuickBotResult {
        bot,
        history_record,
        dashboard,
    })
}

/* =========================================================================
 * 9. Compact Live Context Injection for `@keel` 1-on-1 Chat
 * ========================================================================= */

/// Builds a compact live `UserHabitProfile` + adaptation tool guide injected into
/// `build_bot_chat_context` whenever chatting 1-on-1 with `keel-native-mascot` (`@keel`).
pub fn build_mascot_chat_injection(data_dir: &Path) -> Option<String> {
    let ctx = analyze_local_db(data_dir).ok()?;
    let suggestions = generate_local_suggestions(&ctx);
    let compact_suggestions: Vec<Value> = suggestions
        .iter()
        .take(4)
        .map(|s| {
            json!({
                "id": s.id,
                "title": s.title,
                "impactTag": s.impact_tag,
                "actionKind": s.action_kind,
                "actionPayload": s.action_payload,
            })
        })
        .collect();

    let snapshot = json!({
        "totalThreads": ctx.profile.total_threads,
        "totalTurns": ctx.profile.total_turns,
        "activeDays7d": ctx.profile.active_days_7d,
        "topRepos": ctx.profile.top_repos,
        "topModels": ctx.profile.top_models,
        "avgDurationMs": ctx.profile.avg_duration_ms,
        "avgTtftMs": ctx.profile.avg_ttft_ms,
        "longContextThreadCount": ctx.profile.long_context_thread_count,
        "extraEffortSharePct": ctx.profile.extra_effort_share_pct,
        "permissionFrictionTools": ctx.profile.permission_friction_tools,
        "botCount": ctx.profile.bot_count,
        "memoryCount": ctx.profile.memory_count,
        "defaultEngine": ctx.profile.default_engine,
        "permissionMode": ctx.profile.permission_mode,
        "proactiveDelegation": ctx.profile.proactive_delegation,
        "headlineInsight": ctx.profile.headline_insight,
        "recommendedActions": compact_suggestions,
    });

    let snapshot_json = serde_json::to_string(&snapshot).ok()?;
    Some(format!(
        "## Live Keel User Habit Profile & Mascot Adaptation Protocol\n\
         Below is the live millisecond snapshot from local `keel.db`:\n\
         ```json\n{snapshot_json}\n```\n\
         ### Interactive Rules for 「Keel (@keel)」\n\
         1. Keep replies crisp, friendly, and effortless. When the user wants to tune Keel settings, manage permissions, or create a Bot, prefer calling `ask_user_questions` with 2–4 clean clickable options instead of asking long multi-paragraph questions.\n\
         2. NEVER silently mutate user settings. Confirm the user's choice first, then execute it via MCP tools:\n\
            - `keel_user_profile_snapshot` — refresh latest habit metrics, suggestions & recent adaptation history.\n\
            - `keel_apply_adaptation` — apply a setting/permission/memory/bot adaptation with automatic undo snapshot.\n\
            - `keel_undo_adaptation` — roll back any prior adaptation by `history_id`.\n\
            - `keel_create_bot_from_preset` — 1-click create a preset Bot (`repo_patrol` | `release_guard` | `pr_reviewer` | `habit_digest`).\n\
         3. After applying any adaptation, clearly state what changed and remind the user they can undo it in 1 click."
    ))
}

/* =========================================================================
 * 10. Comprehensive Unit Tests
 * ========================================================================= */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{record_tool_audit_event, RecordToolAuditInput};
    use crate::store::messages::append_thread_message_conn;
    use crate::types::{CreateThreadRequest, StreamItem, TurnMetrics};
    use tempfile::TempDir;

    fn open_test_store() -> (TempDir, Store) {
        let tmp = TempDir::new().expect("tempdir");
        let store = Store::open_in_dir(tmp.path().join(".keel")).expect("open store");
        (tmp, store)
    }

    #[test]
    fn test_native_bot_auto_seeded_pinned_and_delete_protected() {
        let (_tmp, store) = open_test_store();
        let bots = store.list_shared_bots().expect("list bots");
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].id, NATIVE_MASCOT_BOT_ID);
        assert_eq!(bots[0].handle, NATIVE_MASCOT_HANDLE);
        assert_eq!(bots[0].name, NATIVE_MASCOT_NAME);
        assert!(bots[0].is_native);

        // Create a user bot and verify @keel remains pinned first
        let user_bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: None,
                name: "Alpha Watcher".into(),
                handle: "@alpha".into(),
                description: Some("custom bot".into()),
                host_node_id: None,
                host_node_name: None,
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .expect("create user bot");
        let bots_after = store.list_shared_bots().expect("list bots after");
        assert_eq!(bots_after.len(), 2);
        assert_eq!(bots_after[0].id, NATIVE_MASCOT_BOT_ID);
        assert!(bots_after[0].is_native);
        assert_eq!(bots_after[1].id, user_bot.id);
        assert!(!bots_after[1].is_native);

        // Delete protection returns clear Chinese error
        let err = store
            .delete_shared_bot(NATIVE_MASCOT_BOT_ID)
            .expect_err("native bot must not be deletable");
        assert!(err.to_string().contains("Keel"));
        assert!(!err.to_string().contains("小龙骨"));
        assert!(err.to_string().contains("不可删除"));
    }

    #[test]
    fn test_legacy_native_bot_name_migrated_to_keel_and_custom_name_preserved() {
        let tmp = TempDir::new().expect("tempdir");
        let data_dir = tmp.path().join(".keel");
        {
            let store = Store::open_in_dir(data_dir.clone()).expect("open initial store");
            store
                .create_thread(CreateThreadRequest {
                    id: Some("bot-chat-legacy".into()),
                    repo: "__global__".into(),
                    slug: "小龙骨 (@keel)".into(),
                    title_source: Some("user".into()),
                    thread_source: Some("bot".into()),
                    delegated_agent_handle: Some("@keel".into()),
                })
                .expect("seed legacy bot thread");
            // Simulate pre-rename database rows
            let conn = Connection::open(data_dir.join("keel.db")).expect("open sqlite");
            conn.execute(
                "UPDATE shared_bots SET name = '小龙骨', description = '你是 Keel 的系统唯一原生像素管家「小龙骨 (@keel)」' WHERE id = ?1",
                params![NATIVE_MASCOT_BOT_ID],
            )
            .expect("seed legacy native bot name");
            conn.execute(
                "INSERT INTO mascot_insight_cache (id, generated_at, turn_count_at_gen, engine, model, summary, suggestions_json)
                 VALUES (1, '2026-01-01T00:00:00Z', 5, 'AGY', NULL, '小龙骨发现你可以提速', '[]')",
                [],
            )
            .expect("seed legacy insight cache");
        }

        // Reopen store to trigger schema migration + ensure_native_mascot_bot
        let reopened = Store::open_in_dir(data_dir.clone()).expect("reopen store");
        let native = reopened
            .get_shared_bot(NATIVE_MASCOT_BOT_ID)
            .expect("get native bot")
            .expect("native bot exists");
        assert_eq!(native.name, "Keel");
        assert!(!native.description.contains("小龙骨"));
        assert!(native.description.contains("Keel (@keel)"));

        let thread = reopened
            .get_thread("bot-chat-legacy")
            .expect("get thread")
            .expect("legacy thread exists");
        assert_eq!(thread.slug, "Keel (@keel)");

        let conn = Connection::open(data_dir.join("keel.db")).expect("reopen sqlite");
        let cached_summary: String = conn
            .query_row("SELECT summary FROM mascot_insight_cache WHERE id = 1", [], |r| r.get(0))
            .expect("query insight cache");
        assert_eq!(cached_summary, "Keel发现你可以提速");

        // User-customized bot name must NOT be overwritten on subsequent opens
        reopened
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some(NATIVE_MASCOT_BOT_ID.to_string()),
                name: "My Custom Bot".into(),
                handle: NATIVE_MASCOT_HANDLE.into(),
                description: Some(native.description.clone()),
                host_node_id: None,
                host_node_name: None,
                engine: native.engine.clone(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .expect("rename native bot");
        let custom_native = reopened.ensure_native_mascot_bot().expect("ensure native bot");
        assert_eq!(custom_native.name, "My Custom Bot");
    }

    #[test]
    fn test_fresh_db_onboarding_dashboard_and_fast_latency() {
        let (_tmp, store) = open_test_store();
        let dash = build_dashboard(&store, None).expect("build fresh dashboard");

        assert_eq!(dash.native_bot.id, NATIVE_MASCOT_BOT_ID);
        assert!(dash.pet_visible);
        assert_eq!(dash.profile.total_threads, 0);
        assert_eq!(dash.profile.total_turns, 0);
        assert_eq!(dash.profile.bot_count, 0);
        assert_eq!(dash.profile.memory_count, 0);
        assert_eq!(dash.profile.mood, "tip");
        assert!(dash.profile.headline_insight.contains("Keel"));
        assert!(!dash.profile.headline_insight.contains("小龙骨"));
        assert!(
            dash.suggestions.len() <= 2,
            "fresh DB should stay calm without filler onboarding nags, got {}",
            dash.suggestions.len()
        );
        assert_eq!(dash.bot_presets.len(), 4);
        assert!(
            dash.computed_in_ms < 500,
            "dashboard computation should be sub-50ms in steady state, got {}ms",
            dash.computed_in_ms
        );
    }

    #[test]
    fn test_keel_db_habit_aggregation_and_local_rules() {
        let (_tmp, store) = open_test_store();

        // Create 2 threads in repo "keel" and 1 thread in repo "docs"
        let t1 = store
            .create_thread(CreateThreadRequest {
                id: None,
                repo: "keel".into(),
                slug: "feat-mascot".into(),
                title_source: None,
                thread_source: None,
                delegated_agent_handle: None,
            })
            .expect("create t1");
        let t2 = store
            .create_thread(CreateThreadRequest {
                id: None,
                repo: "keel".into(),
                slug: "perf-audit".into(),
                title_source: None,
                thread_source: None,
                delegated_agent_handle: None,
            })
            .expect("create t2");
        let t3 = store
            .create_thread(CreateThreadRequest {
                id: None,
                repo: "docs".into(),
                slug: "readme-update".into(),
                title_source: None,
                thread_source: None,
                delegated_agent_handle: None,
            })
            .expect("create t3");

        // Append assistant turns with TurnMetrics into normalized `thread_messages`
        let conn = open_mascot_db(store.data_dir()).expect("open db");
        let make_turn = |id: &str,
                         engine: EngineId,
                         model: &str,
                         effort: &str,
                         duration_ms: u64,
                         ttft_ms: u64,
                         ctx: u64| StreamItem::Assistant {
            id: id.into(),
            engine,
            author: None,
            badge: None,
            time: "12:00".into(),
            text: "done".into(),
            thought: None,
            thought_sec: None,
            artifact_id: None,
            artifact_ids: None,
            memory_refs: None,
            memory_write: None,
            metrics: Some(TurnMetrics {
                ttft_ms: Some(ttft_ms),
                duration_ms: Some(duration_ms),
                model: Some(model.into()),
                effort: Some(effort.into()),
                context_used: Some(ctx),
                ..Default::default()
            }),
        };

        append_thread_message_conn(
            &conn,
            &t1.id,
            &make_turn("a1", EngineId::Agy, "claude-opus-4-6", "xhigh", 32_000, 1_400, 180_000),
        )
        .unwrap();
        append_thread_message_conn(
            &conn,
            &t1.id,
            &make_turn("a2", EngineId::Agy, "claude-opus-4-6", "xhigh", 28_000, 1_200, 195_000),
        )
        .unwrap();
        append_thread_message_conn(
            &conn,
            &t2.id,
            &make_turn("a3", EngineId::Claude, "claude-sonnet-4-5", "medium", 14_000, 900, 80_000),
        )
        .unwrap();
        append_thread_message_conn(
            &conn,
            &t3.id,
            &make_turn("a4", EngineId::Agy, "claude-opus-4-6", "max", 30_000, 1_300, 160_000),
        )
        .unwrap();
        drop(conn);

        // Add permission friction entries into `tool_audit_log`
        for idx in 0..4 {
            let _ = record_tool_audit_event(
                store.data_dir(),
                RecordToolAuditInput {
                    id: None,
                    thread_id: t1.id.clone(),
                    repo_id: "keel".into(),
                    engine: "AGY".into(),
                    tool_name: "run_shell_command".into(),
                    risk_level: "workspace_write".into(),
                    decision: if idx < 3 { "denied" } else { "prompted" }.into(),
                    decision_source: "manual".into(),
                    summary: "cargo test".into(),
                    sandboxed: false,
                    created_at: None,
                },
            )
            .expect("record audit");
        }

        let dash = build_dashboard(&store, None).expect("build dashboard");
        let p = &dash.profile;

        assert_eq!(p.total_threads, 3);
        assert_eq!(p.total_turns, 4);
        assert!(p.active_days_7d >= 1);
        assert_eq!(p.top_repos[0].name, "keel");
        assert_eq!(p.top_repos[0].turns, 3);
        assert_eq!(p.top_repos[0].share_pct, 75.0);
        assert_eq!(p.top_repos[1].name, "docs");
        assert_eq!(p.top_repos[1].turns, 1);

        // 3 of 4 turns used xhigh/max -> 75.0%
        assert_eq!(p.extra_effort_share_pct, 75.0);
        // Average duration = (32000 + 28000 + 14000 + 30000) / 4 = 26000
        assert_eq!(p.avg_duration_ms, 26_000);
        // Average ttft = (1400 + 1200 + 900 + 1300) / 4 = 1200
        assert_eq!(p.avg_ttft_ms, 1_200);
        // t1 (195k) and t3 (160k) exceed 150k -> 2 long-context threads
        assert_eq!(p.long_context_thread_count, 2);

        // Permission friction detected
        assert_eq!(p.permission_friction_tools.len(), 1);
        assert_eq!(p.permission_friction_tools[0].tool_name, "run_shell_command");
        assert_eq!(p.permission_friction_tools[0].count, 4);
        assert_eq!(p.permission_friction_tools[0].denied_count, 3);
        assert_eq!(p.mood, "alert");

        // Only high-signal permission friction should surface (never effort-downgrade or auto-delegation nags)
        let kinds: HashSet<&str> = dash
            .suggestions
            .iter()
            .map(|s| s.action_kind.as_str())
            .collect();
        assert!(kinds.contains("add_permission_rule"));
        assert!(!kinds.contains("set_default_engine_effort"));
        assert!(!kinds.contains("update_extended_settings"));
    }

    #[test]
    fn test_merge_deduplicates_semantic_duplicates_and_filters_stale_effort_nag() {
        let (_tmp, store) = open_test_store();
        let conn = open_mascot_db(store.data_dir()).unwrap();

        // Simulate stale AI cache containing duplicate/noisy suggestions alongside a real rule
        let ai_row = CachedAiRow {
            generated_at: Utc::now().to_rfc3339(),
            turn_count_at_gen: 0,
            engine: "AGY".into(),
            model: Some("claude-sonnet-4-5".into()),
            summary: "测试缓存".into(),
            suggestions: vec![
                MascotSuggestion {
                    id: "ai-effort-1".into(),
                    category: "efficiency".into(),
                    title: "AGY 默认推理设为 medium".into(),
                    summary: "降档位".into(),
                    impact_tag: "-35%耗时".into(),
                    action_kind: "set_default_engine_effort".into(),
                    action_payload: json!({ "engine": "AGY", "effort": "medium" }),
                    source: "ai".into(),
                    applied_history_id: None,
                },
                MascotSuggestion {
                    id: "ai-perm-dup".into(),
                    category: "permission".into(),
                    title: "放行 cargo test".into(),
                    summary: "减少重复确认".into(),
                    impact_tag: "少弹窗".into(),
                    action_kind: "add_permission_rule".into(),
                    action_payload: json!({
                        "scope": "global",
                        "action": "allow",
                        "matchKind": "tool_name",
                        "pattern": "run_shell_command"
                    }),
                    source: "ai".into(),
                    applied_history_id: None,
                },
            ],
        };
        save_cached_ai_insight(&conn, &ai_row).unwrap();
        drop(conn);

        // Verify semantic dedup collapses AI + local suggestions targeting the same permission rule
        let local_dup = vec![MascotSuggestion {
            id: "local-allow-tool-run-shell-command".into(),
            category: "permission".into(),
            title: "放行高频工具「run_shell_command」减少弹窗".into(),
            summary: "重复项".into(),
            impact_tag: "少弹窗".into(),
            action_kind: "add_permission_rule".into(),
            action_payload: json!({
                "scope": "global",
                "action": "allow",
                "matchKind": "tool_name",
                "pattern": "run_shell_command"
            }),
            source: "local".into(),
            applied_history_id: None,
        }];
        let merged = merge_ai_and_local_suggestions(ai_row.suggestions.clone(), local_dup);
        let perm_count = merged
            .iter()
            .filter(|s| s.action_kind == "add_permission_rule")
            .count();
        assert_eq!(perm_count, 1, "semantically identical AI + local suggestions must dedup to 1");

        // Verify build_dashboard strips stale cached effort-downgrade suggestion
        let dash = build_dashboard(&store, None).unwrap();
        assert!(
            !dash
                .suggestions
                .iter()
                .any(|s| s.action_kind == "set_default_engine_effort"),
            "stale effort-downgrade suggestion must be filtered out"
        );
    }

    #[test]
    fn test_ai_json_parser_clean_fenced_wrapped_and_fallback() {
        // 1. Markdown fenced JSON with one invalid actionKind filtered out
        let fenced = r#"
Here is the analysis:
```json
{
  "summary": "主力集中在 keel 仓库，高频使用 xhigh 档位，建议平衡速度与自动化。",
  "suggestions": [
    {
      "id": "ai-opt-1",
      "category": "efficiency",
      "title": "默认档位调整为 medium",
      "summary": "可将日常对话平均等待降低约 35%。",
      "impactTag": "-35% 耗时",
      "actionKind": "set_default_engine_effort",
      "actionPayload": { "engine": "AGY", "effort": "medium" }
    },
    {
      "id": "ai-bad-kind",
      "category": "hack",
      "title": "非法动作",
      "summary": "应该被过滤",
      "impactTag": "bad",
      "actionKind": "rm_rf_everything",
      "actionPayload": {}
    }
  ]
}
```
"#;
        let parsed = parse_ai_insight_response(fenced).expect("parse fenced JSON");
        assert!(parsed.summary.contains("keel"));
        assert_eq!(parsed.suggestions.len(), 1);
        assert_eq!(parsed.suggestions[0].id, "ai-opt-1");
        assert_eq!(parsed.suggestions[0].source, "ai");
        assert_eq!(
            parsed.suggestions[0].action_kind,
            "set_default_engine_effort"
        );

        // 2. Plain JSON wrapped in prose
        let prose = r#"好的，结果如下：{"summary":"配置已经比较均衡","suggestions":[]} 以上。"#;
        let parsed2 = parse_ai_insight_response(prose).expect("parse prose JSON");
        assert_eq!(parsed2.summary, "配置已经比较均衡");
        assert!(parsed2.suggestions.is_empty());

        // 3. Malformed / empty input returns Err (triggers graceful local fallback in caller)
        assert!(parse_ai_insight_response("not json at all").is_err());
        assert!(parse_ai_insight_response(r#"{"summary":"","suggestions":[]}"#).is_err());
    }

    #[test]
    fn test_apply_and_undo_all_six_action_kinds() {
        let (_tmp, store) = open_test_store();

        // 1. update_extended_settings
        let before_ext = load_extended_settings(store.data_dir()).unwrap();
        assert!(!before_ext.auto_review_after_diff);
        let r1 = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "s-ext".into(),
                title: "开启自动自审".into(),
                action_kind: "update_extended_settings".into(),
                action_payload: json!({
                    "autoReviewAfterDiff": true,
                    "proactiveDelegation": "auto"
                }),
            },
        )
        .expect("apply ext settings");
        let after_ext = load_extended_settings(store.data_dir()).unwrap();
        assert!(after_ext.auto_review_after_diff);
        assert_eq!(after_ext.proactive_delegation, "auto");

        let u1 = undo_adaptation(&store, &r1.record.id).expect("undo ext settings");
        assert_eq!(u1.undone_id, r1.record.id);
        let restored_ext = load_extended_settings(store.data_dir()).unwrap();
        assert!(!restored_ext.auto_review_after_diff);
        assert_eq!(
            restored_ext.proactive_delegation,
            before_ext.proactive_delegation
        );

        // Double-undo must fail cleanly
        assert!(undo_adaptation(&store, &r1.record.id).is_err());

        // 2. update_permission_mode
        let before_mode = store.get_settings().unwrap().permission_mode;
        assert_eq!(before_mode, PermissionMode::AutoEdits);
        let r2 = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "s-perm-mode".into(),
                title: "切换为全权模式".into(),
                action_kind: "update_permission_mode".into(),
                action_payload: json!({ "permissionMode": "full_access" }),
            },
        )
        .expect("apply permission mode");
        assert_eq!(
            store.get_settings().unwrap().permission_mode,
            PermissionMode::FullAccess
        );
        undo_adaptation(&store, &r2.record.id).expect("undo permission mode");
        assert_eq!(store.get_settings().unwrap().permission_mode, before_mode);

        // 3. add_permission_rule
        let r3 = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "s-perm-rule".into(),
                title: "允许 cargo check".into(),
                action_kind: "add_permission_rule".into(),
                action_payload: json!({
                    "scope": "global",
                    "action": "allow",
                    "matchKind": "command_prefix",
                    "pattern": "cargo check"
                }),
            },
        )
        .expect("apply permission rule");
        let rules_after = list_permission_rules_in_dir(store.data_dir(), None).unwrap();
        assert_eq!(rules_after.len(), 1);
        assert_eq!(rules_after[0].pattern, "cargo check");
        undo_adaptation(&store, &r3.record.id).expect("undo permission rule");
        let rules_restored = list_permission_rules_in_dir(store.data_dir(), None).unwrap();
        assert!(rules_restored.is_empty());

        // 4. create_bot
        let r4 = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "s-bot".into(),
                title: "创建巡检 Bot".into(),
                action_kind: "create_bot".into(),
                action_payload: json!({
                    "presetId": "repo_patrol",
                    "repoName": "keel"
                }),
            },
        )
        .expect("apply create bot");
        assert_eq!(store.list_shared_bots().unwrap().len(), 2);
        undo_adaptation(&store, &r4.record.id).expect("undo create bot");
        let bots_restored = store.list_shared_bots().unwrap();
        assert_eq!(bots_restored.len(), 1);
        assert_eq!(bots_restored[0].id, NATIVE_MASCOT_BOT_ID);

        // 5. save_memory
        let r5 = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "s-mem".into(),
                title: "保存习惯记忆".into(),
                action_kind: "save_memory".into(),
                action_payload: json!({
                    "tier": "L1",
                    "scope": "编码规范",
                    "text": "提交前始终运行 cargo check",
                    "tags": ["rust", "mascot"]
                }),
            },
        )
        .expect("apply save memory");
        assert_eq!(r5.dashboard.profile.memory_count, 1);
        let u5 = undo_adaptation(&store, &r5.record.id).expect("undo save memory");
        assert_eq!(u5.dashboard.profile.memory_count, 0);

        // 6. set_default_engine_effort
        let r6 = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "s-effort".into(),
                title: "调优默认档位".into(),
                action_kind: "set_default_engine_effort".into(),
                action_payload: json!({
                    "engine": "AGY",
                    "effort": "medium",
                    "model": "claude-sonnet-4-5"
                }),
            },
        )
        .expect("apply engine effort");
        let ext_eff = load_extended_settings(store.data_dir()).unwrap();
        assert_eq!(
            ext_eff.engine_preferred_effort.get("AGY").map(String::as_str),
            Some("medium")
        );
        assert_eq!(
            ext_eff.engine_preferred_model.get("AGY").map(String::as_str),
            Some("claude-sonnet-4-5")
        );
        undo_adaptation(&store, &r6.record.id).expect("undo engine effort");
        let ext_eff_restored = load_extended_settings(store.data_dir()).unwrap();
        assert!(!ext_eff_restored.engine_preferred_effort.contains_key("AGY"));
        assert!(!ext_eff_restored.engine_preferred_model.contains_key("AGY"));
    }

    #[test]
    fn test_quick_create_bot_presets_dedup_pet_toggle_and_chat_injection() {
        let (_tmp, store) = open_test_store();

        // Pet visibility toggle
        assert!(!set_pet_visible(&store, false).expect("hide pet"));
        assert!(!build_dashboard(&store, None).unwrap().pet_visible);
        assert!(set_pet_visible(&store, true).expect("show pet"));
        assert!(build_dashboard(&store, None).unwrap().pet_visible);

        // Quick-create same preset twice -> handle auto-deduplicates cleanly
        let b1 = quick_create_bot(
            &store,
            MascotQuickBotRequest {
                preset_id: "pr_reviewer".into(),
                repo_name: Some("keel".into()),
                custom_name: None,
            },
        )
        .expect("quick create bot 1");
        assert_eq!(b1.bot.handle, "@pr-reviewer");
        assert_eq!(b1.dashboard.profile.bot_count, 1);

        let b2 = quick_create_bot(
            &store,
            MascotQuickBotRequest {
                preset_id: "pr_reviewer".into(),
                repo_name: Some("keel".into()),
                custom_name: Some("二号审查员".into()),
            },
        )
        .expect("quick create bot 2");
        assert_eq!(b2.bot.handle, "@pr-reviewer-2");
        assert_eq!(b2.bot.name, "二号审查员");
        assert_eq!(b2.dashboard.profile.bot_count, 2);

        // Undo b2 removes only b2
        let undone = undo_adaptation(&store, &b2.history_record.id).expect("undo b2");
        assert_eq!(undone.dashboard.profile.bot_count, 1);

        // Chat context injection contains live habit profile and MCP tool guidance
        let injection =
            build_mascot_chat_injection(store.data_dir()).expect("mascot chat injection");
        assert!(injection.contains("UserHabitProfile") || injection.contains("totalTurns"));
        assert!(injection.contains("ask_user_questions"));
        assert!(injection.contains("keel_apply_adaptation"));
        assert!(injection.contains("keel_create_bot_from_preset"));
    }

    #[test]
    fn test_ai_cache_persistence_staleness_and_applied_history_id_binding() {
        let (_tmp, store) = open_test_store();
        let conn = open_mascot_db(store.data_dir()).unwrap();

        let ai_row = CachedAiRow {
            generated_at: Utc::now().to_rfc3339(),
            turn_count_at_gen: 0,
            engine: "AGY".into(),
            model: Some("claude-sonnet-4-5".into()),
            summary: "AI 深度画像：当前环境干净，建议开启自动自审。".into(),
            suggestions: vec![MascotSuggestion {
                id: "ai-auto-review".into(),
                category: "orchestration".into(),
                title: "开启变更后自动自审".into(),
                summary: "每次 diff 后自动复核。".into(),
                impact_tag: "稳质量".into(),
                action_kind: "update_extended_settings".into(),
                action_payload: json!({ "autoReviewAfterDiff": true }),
                source: "ai".into(),
                applied_history_id: None,
            }],
        };
        save_cached_ai_insight(&conn, &ai_row).unwrap();
        assert!(!is_cache_stale(&ai_row, 5));
        assert!(is_cache_stale(&ai_row, 10));
        drop(conn);

        let dash1 = build_dashboard(&store, None).unwrap();
        let ai_info = dash1.ai_insight.as_ref().expect("cached ai insight");
        assert_eq!(ai_info.summary, ai_row.summary);
        assert!(ai_info.from_cache);
        assert!(!ai_info.stale);
        assert_eq!(dash1.suggestions[0].id, "ai-auto-review");
        assert!(dash1.suggestions[0].applied_history_id.is_none());

        // Apply that AI suggestion -> appliedHistoryId populates on dashboard
        let applied = apply_suggestion(
            &store,
            MascotApplyRequest {
                suggestion_id: "ai-auto-review".into(),
                title: "开启变更后自动自审".into(),
                action_kind: "update_extended_settings".into(),
                action_payload: json!({ "autoReviewAfterDiff": true }),
            },
        )
        .unwrap();
        let sug_after = applied
            .dashboard
            .suggestions
            .iter()
            .find(|s| s.id == "ai-auto-review")
            .expect("ai suggestion still visible");
        assert_eq!(
            sug_after.applied_history_id.as_deref(),
            Some(applied.record.id.as_str())
        );

        // Undo clears appliedHistoryId
        let undone = undo_adaptation(&store, &applied.record.id).unwrap();
        let sug_undone = undone
            .dashboard
            .suggestions
            .iter()
            .find(|s| s.id == "ai-auto-review")
            .unwrap();
        assert!(sug_undone.applied_history_id.is_none());
    }

    #[tokio::test]
    async fn test_mascot_mcp_tools_end_to_end() {
        use crate::acp::AcpRouter;
        use crate::mcp_hub::tools::{execute_tool, tools_list_json, TOOL_NAMES};
        use crate::mcp_hub::SwarmRuntime;
        use crate::traits::NoopEventSink;

        let (_tmp, store) = open_test_store();
        let store_arc: Arc<dyn StoreApi> = Arc::new(store);
        let events: Arc<dyn crate::traits::EventSink> = Arc::new(NoopEventSink);
        let acp = Arc::new(AcpRouter::new(store_arc.clone(), events.clone()));
        let swarm = SwarmRuntime::new(store_arc.clone(), acp, events);

        for expected in [
            "keel_user_profile_snapshot",
            "keel_apply_adaptation",
            "keel_undo_adaptation",
            "keel_create_bot_from_preset",
        ] {
            assert!(TOOL_NAMES.contains(&expected), "missing MCP tool {expected}");
        }
        let schema_list = tools_list_json(&store_arc, "");
        let schema_names: HashSet<String> = schema_list
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.get("name").and_then(Value::as_str).map(str::to_string))
            .collect();
        assert!(schema_names.contains("keel_user_profile_snapshot"));
        assert!(schema_names.contains("keel_apply_adaptation"));
        assert!(schema_names.contains("keel_undo_adaptation"));
        assert!(schema_names.contains("keel_create_bot_from_preset"));

        // 1. Snapshot
        let snap = execute_tool("keel_user_profile_snapshot", &json!({}), None, &swarm, None)
            .await
            .expect("snapshot mcp");
        assert_eq!(snap["structuredContent"]["ok"], true);
        assert!(snap["structuredContent"]["profile"]["headlineInsight"].is_string());

        // 2. Apply adaptation via MCP
        let applied = execute_tool(
            "keel_apply_adaptation",
            &json!({
                "title": "MCP 开启自动验证测试",
                "action_kind": "update_extended_settings",
                "action_payload": { "autoVerifyTests": true }
            }),
            None,
            &swarm,
            None,
        )
        .await
        .expect("apply mcp");
        let hid = applied["structuredContent"]["record"]["id"]
            .as_str()
            .expect("history id")
            .to_string();

        // 3. Undo via MCP
        let undone = execute_tool(
            "keel_undo_adaptation",
            &json!({ "history_id": hid }),
            None,
            &swarm,
            None,
        )
        .await
        .expect("undo mcp");
        assert_eq!(undone["structuredContent"]["undoneId"], hid);

        // 4. Create preset bot via MCP
        let created_bot = execute_tool(
            "keel_create_bot_from_preset",
            &json!({
                "preset_id": "release_guard",
                "repo_name": "keel"
            }),
            None,
            &swarm,
            None,
        )
        .await
        .expect("create bot mcp");
        assert_eq!(created_bot["structuredContent"]["ok"], true);
        assert_eq!(created_bot["structuredContent"]["botCount"], 1);
    }
}

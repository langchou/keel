use crate::security::risk_classifier::CommandRiskLevel;
use crate::security::sandbox::SandboxPolicy;
use crate::security::secret_redactor::redact_secrets;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

const DEFAULT_AUDIT_LIMIT: usize = 200;
const MAX_AUDIT_LIMIT: usize = 1000;
const MAX_SUMMARY_CHARS: usize = 4096;

fn default_true() -> bool {
    true
}

/// Row persisted in SQLite table `tool_audit_log`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolAuditEntry {
    pub id: String,
    pub thread_id: String,
    pub repo_id: String,
    pub engine: String,
    pub tool_name: String,
    /// `"read_only"` | `"workspace_write"` | `"network_or_install"` | `"destructive_or_privilege"`
    pub risk_level: String,
    /// `"allowed"` | `"denied"` | `"blocked"` | `"prompted"`
    pub decision: String,
    /// `"manual"` | `"rule"` | `"sandbox"` | `"auto"` | `"hard_guard"`
    pub decision_source: String,
    pub redacted_summary: String,
    pub sandboxed: bool,
    pub created_at: String,
}

/// Input payload for [`record_tool_audit_event`].
/// `summary` is ALWAYS passed through [`redact_secrets`] before writing to SQLite.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordToolAuditInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub repo_id: String,
    #[serde(default)]
    pub engine: String,
    pub tool_name: String,
    pub risk_level: String,
    pub decision: String,
    pub decision_source: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub sandboxed: bool,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// Request payload for upserting a repository's OS sandbox & guard policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSandboxPolicyRequest {
    pub repo_id: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub allow_network: bool,
    #[serde(default)]
    pub extra_writable_dirs: Vec<String>,
    #[serde(default = "default_true")]
    pub hard_block_destructive_in_full_access: bool,
}

pub(crate) fn open_security_db(data_dir: &Path) -> Result<Connection, String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("failed to create data dir {}: {e}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path)
        .map_err(|e| format!("failed to open SQLite database {}: {e}", db_path.display()))?;
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS tool_audit_log (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL DEFAULT '',
            repo_id TEXT NOT NULL DEFAULT '',
            engine TEXT NOT NULL DEFAULT '',
            tool_name TEXT NOT NULL,
            risk_level TEXT NOT NULL,
            decision TEXT NOT NULL,
            decision_source TEXT NOT NULL,
            redacted_summary TEXT NOT NULL DEFAULT '',
            sandboxed INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_tool_audit_log_created_at
            ON tool_audit_log(created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_tool_audit_log_thread_id
            ON tool_audit_log(thread_id);
        CREATE INDEX IF NOT EXISTS idx_tool_audit_log_repo_id
            ON tool_audit_log(repo_id);
        CREATE INDEX IF NOT EXISTS idx_tool_audit_log_risk_level
            ON tool_audit_log(risk_level);

        CREATE TABLE IF NOT EXISTS sandbox_policies (
            repo_id TEXT PRIMARY KEY,
            enabled INTEGER NOT NULL DEFAULT 0,
            allow_network INTEGER NOT NULL DEFAULT 0,
            extra_writable_dirs_json TEXT NOT NULL DEFAULT '[]',
            hard_block_destructive_in_full_access INTEGER NOT NULL DEFAULT 1,
            updated_at TEXT NOT NULL
        );
        "#,
    )
    .map_err(|e| format!("failed to initialize security audit/sandbox tables: {e}"))?;
    Ok(conn)
}

/// Idempotently creates the `tool_audit_log` and `sandbox_policies` tables and indexes on `keel.db`.
pub fn init_security_tables(data_dir: &Path) -> Result<(), String> {
    let _ = open_security_db(data_dir)?;
    Ok(())
}

fn truncate_utf8_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn normalize_risk_level(raw: &str) -> String {
    if let Some(parsed) = CommandRiskLevel::from_str_lossy(raw) {
        parsed.as_str().to_string()
    } else {
        let trimmed = raw.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            CommandRiskLevel::WorkspaceWrite.as_str().to_string()
        } else {
            trimmed
        }
    }
}

fn sanitize_extra_dirs(raw_dirs: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for dir in raw_dirs {
        let trimmed = dir.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn map_sandbox_policy_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SandboxPolicy> {
    let dirs_json: String = row.get(3)?;
    let extra_writable_dirs: Vec<String> = serde_json::from_str(&dirs_json).unwrap_or_default();
    Ok(SandboxPolicy {
        repo_id: row.get(0)?,
        enabled: row.get::<_, i64>(1)? != 0,
        allow_network: row.get::<_, i64>(2)? != 0,
        extra_writable_dirs,
        hard_block_destructive_in_full_access: row.get::<_, i64>(4)? != 0,
        updated_at: row.get(5)?,
    })
}

fn map_audit_entry_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ToolAuditEntry> {
    Ok(ToolAuditEntry {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        repo_id: row.get(2)?,
        engine: row.get(3)?,
        tool_name: row.get(4)?,
        risk_level: row.get(5)?,
        decision: row.get(6)?,
        decision_source: row.get(7)?,
        redacted_summary: row.get(8)?,
        sandboxed: row.get::<_, i64>(9)? != 0,
        created_at: row.get(10)?,
    })
}

/* =========================================================================
 * Sandbox Policy CRUD
 * ========================================================================= */

/// Retrieves the persisted [`SandboxPolicy`] for `repo_id`, or returns a safe default policy
/// (`enabled = false`, `hard_block_destructive_in_full_access = true`) when none exists yet.
pub fn get_sandbox_policy(data_dir: &Path, repo_id: &str) -> Result<SandboxPolicy, String> {
    let trimmed = repo_id.trim();
    if trimmed.is_empty() {
        return Err("repo_id cannot be empty".to_string());
    }
    let conn = open_security_db(data_dir)?;
    let found = conn
        .query_row(
            "SELECT repo_id, enabled, allow_network, extra_writable_dirs_json, hard_block_destructive_in_full_access, updated_at
             FROM sandbox_policies
             WHERE repo_id = ?1",
            params![trimmed],
            map_sandbox_policy_row,
        )
        .optional()
        .map_err(|e| format!("failed to query sandbox policy: {e}"))?;

    Ok(found.unwrap_or_else(|| SandboxPolicy::default_for_repo(trimmed)))
}

/// Lists all persisted repository sandbox policies ordered by `repo_id`.
pub fn list_sandbox_policies(data_dir: &Path) -> Result<Vec<SandboxPolicy>, String> {
    let conn = open_security_db(data_dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT repo_id, enabled, allow_network, extra_writable_dirs_json, hard_block_destructive_in_full_access, updated_at
             FROM sandbox_policies
             ORDER BY repo_id ASC",
        )
        .map_err(|e| format!("failed to prepare sandbox_policies query: {e}"))?;
    let rows = stmt
        .query_map([], map_sandbox_policy_row)
        .map_err(|e| format!("failed to read sandbox_policies: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// Inserts or updates a repository's [`SandboxPolicy`] in SQLite.
pub fn upsert_sandbox_policy(
    data_dir: &Path,
    req: UpsertSandboxPolicyRequest,
) -> Result<SandboxPolicy, String> {
    let repo_id = req.repo_id.trim().to_string();
    if repo_id.is_empty() {
        return Err("repo_id cannot be empty".to_string());
    }

    let extra_writable_dirs = sanitize_extra_dirs(&req.extra_writable_dirs);
    let dirs_json = serde_json::to_string(&extra_writable_dirs)
        .map_err(|e| format!("failed to serialize extra_writable_dirs: {e}"))?;
    let updated_at = chrono::Utc::now().to_rfc3339();

    let conn = open_security_db(data_dir)?;
    conn.execute(
        r#"
        INSERT INTO sandbox_policies (
            repo_id,
            enabled,
            allow_network,
            extra_writable_dirs_json,
            hard_block_destructive_in_full_access,
            updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        ON CONFLICT(repo_id) DO UPDATE SET
            enabled = excluded.enabled,
            allow_network = excluded.allow_network,
            extra_writable_dirs_json = excluded.extra_writable_dirs_json,
            hard_block_destructive_in_full_access = excluded.hard_block_destructive_in_full_access,
            updated_at = excluded.updated_at
        "#,
        params![
            &repo_id,
            i64::from(req.enabled),
            i64::from(req.allow_network),
            &dirs_json,
            i64::from(req.hard_block_destructive_in_full_access),
            &updated_at,
        ],
    )
    .map_err(|e| format!("failed to persist sandbox policy: {e}"))?;

    crate::acp::policy_cache::invalidate_sandbox_policies(data_dir);

    Ok(SandboxPolicy {
        repo_id,
        enabled: req.enabled,
        allow_network: req.allow_network,
        extra_writable_dirs,
        hard_block_destructive_in_full_access: req.hard_block_destructive_in_full_access,
        updated_at,
    })
}

/// Deletes a repository's persisted [`SandboxPolicy`]. Returns true if a row was removed.
pub fn delete_sandbox_policy(data_dir: &Path, repo_id: &str) -> Result<bool, String> {
    let trimmed = repo_id.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let conn = open_security_db(data_dir)?;
    let affected = conn
        .execute(
            "DELETE FROM sandbox_policies WHERE repo_id = ?1",
            params![trimmed],
        )
        .map_err(|e| format!("failed to delete sandbox policy: {e}"))?;
    crate::acp::policy_cache::invalidate_sandbox_policies(data_dir);
    Ok(affected > 0)
}

/* =========================================================================
 * Tool Audit Log CRUD (with Mandatory Secret Redaction)
 * ========================================================================= */

/// Records a tool/command execution audit event in `tool_audit_log`.
///
/// Automatically passes `input.summary` through [`redact_secrets`] BEFORE persistence so
/// raw API keys, private keys, JWTs, or database credentials NEVER hit SQLite.
pub fn record_tool_audit_event(
    data_dir: &Path,
    input: RecordToolAuditInput,
) -> Result<ToolAuditEntry, String> {
    let conn = open_security_db(data_dir)?;
    insert_tool_audit_event_conn(&conn, input)
}

/// Inserts a redacted tool audit event using an already-open WAL [`Connection`].
pub(crate) fn insert_tool_audit_event_conn(
    conn: &Connection,
    input: RecordToolAuditInput,
) -> Result<ToolAuditEntry, String> {
    let tool_name = input.tool_name.trim().to_string();
    if tool_name.is_empty() {
        return Err("tool_name cannot be empty".to_string());
    }

    let id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("audit-{}", uuid::Uuid::new_v4()));
    let thread_id = input.thread_id.trim().to_string();
    let repo_id = input.repo_id.trim().to_string();
    let engine = input.engine.trim().to_string();
    let risk_level = normalize_risk_level(&input.risk_level);
    let decision = {
        let d = input.decision.trim().to_ascii_lowercase();
        if d.is_empty() {
            "allowed".to_string()
        } else {
            d
        }
    };
    let decision_source = {
        let s = input.decision_source.trim().to_ascii_lowercase();
        if s.is_empty() {
            "manual".to_string()
        } else {
            s
        }
    };

    // Mandatory redaction prior to storage (and bounded safely on UTF-8 char boundary).
    let redaction = redact_secrets(&input.summary);
    let redacted_summary = truncate_utf8_chars(&redaction.redacted_text, MAX_SUMMARY_CHARS);

    let created_at = input
        .created_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());

    conn.execute(
        r#"
        INSERT INTO tool_audit_log (
            id,
            thread_id,
            repo_id,
            engine,
            tool_name,
            risk_level,
            decision,
            decision_source,
            redacted_summary,
            sandboxed,
            created_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
        "#,
        params![
            &id,
            &thread_id,
            &repo_id,
            &engine,
            &tool_name,
            &risk_level,
            &decision,
            &decision_source,
            &redacted_summary,
            i64::from(input.sandboxed),
            &created_at,
        ],
    )
    .map_err(|e| format!("failed to insert tool_audit_log entry: {e}"))?;

    Ok(ToolAuditEntry {
        id,
        thread_id,
        repo_id,
        engine,
        tool_name,
        risk_level,
        decision,
        decision_source,
        redacted_summary,
        sandboxed: input.sandboxed,
        created_at,
    })
}

/// Lists entries from `tool_audit_log` newest-first with optional filters.
pub fn list_tool_audit_log(
    data_dir: &Path,
    thread_id: Option<&str>,
    repo_id: Option<&str>,
    risk_level: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<ToolAuditEntry>, String> {
    crate::acp::policy_cache::flush_audit_queue(Some(data_dir));
    let conn = open_security_db(data_dir)?;

    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();

    if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push(format!("thread_id = ?{}", values.len() + 1));
        values.push(SqlValue::Text(tid.to_string()));
    }
    if let Some(rid) = repo_id.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push(format!("repo_id = ?{}", values.len() + 1));
        values.push(SqlValue::Text(rid.to_string()));
    }
    if let Some(rl) = risk_level
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        let normalized = normalize_risk_level(rl);
        clauses.push(format!("risk_level = ?{}", values.len() + 1));
        values.push(SqlValue::Text(normalized));
    }

    let capped_limit = limit.unwrap_or(DEFAULT_AUDIT_LIMIT).clamp(1, MAX_AUDIT_LIMIT) as i64;
    let limit_idx = values.len() + 1;
    values.push(SqlValue::Integer(capped_limit));

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT id, thread_id, repo_id, engine, tool_name, risk_level, decision, decision_source, redacted_summary, sandboxed, created_at
         FROM tool_audit_log
         {where_sql}
         ORDER BY created_at DESC, rowid DESC
         LIMIT ?{limit_idx}"
    );

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("failed to prepare tool_audit_log query: {e}"))?;
    let rows = stmt
        .query_map(params_from_iter(values), map_audit_entry_row)
        .map_err(|e| format!("failed to query tool_audit_log: {e}"))?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// Clears `tool_audit_log` rows (all rows if `before_iso` is `None`/empty, or rows older
/// than `before_iso` otherwise). Returns the number of deleted rows.
pub fn clear_tool_audit_log(data_dir: &Path, before_iso: Option<&str>) -> Result<u64, String> {
    crate::acp::policy_cache::flush_audit_queue(Some(data_dir));
    let conn = open_security_db(data_dir)?;
    let deleted = if let Some(cutoff) = before_iso.map(str::trim).filter(|s| !s.is_empty()) {
        conn.execute(
            "DELETE FROM tool_audit_log WHERE created_at < ?1",
            params![cutoff],
        )
        .map_err(|e| format!("failed to clear tool_audit_log before {cutoff}: {e}"))?
    } else {
        conn.execute("DELETE FROM tool_audit_log", [])
            .map_err(|e| format!("failed to clear tool_audit_log: {e}"))?
    };
    Ok(deleted as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_sandbox_policy_crud() {
        let tmp = TempDir::new().expect("tempdir");
        let dir = tmp.path();

        // Default when missing
        let def = get_sandbox_policy(dir, "repo-alpha").expect("default policy");
        assert_eq!(def.repo_id, "repo-alpha");
        assert!(!def.enabled);
        assert!(!def.allow_network);
        assert!(def.hard_block_destructive_in_full_access);
        assert!(def.extra_writable_dirs.is_empty());

        // Upsert
        let saved = upsert_sandbox_policy(
            dir,
            UpsertSandboxPolicyRequest {
                repo_id: "repo-alpha".to_string(),
                enabled: true,
                allow_network: true,
                extra_writable_dirs: vec![
                    " /tmp/cache ".to_string(),
                    "/tmp/cache".to_string(),
                    "".to_string(),
                    "~/.cargo".to_string(),
                ],
                hard_block_destructive_in_full_access: true,
            },
        )
        .expect("upsert");
        assert!(saved.enabled);
        assert!(saved.allow_network);
        assert_eq!(saved.extra_writable_dirs, vec!["/tmp/cache", "~/.cargo"]);
        assert!(!saved.updated_at.is_empty());

        // Read back
        let loaded = get_sandbox_policy(dir, "repo-alpha").expect("reload");
        assert_eq!(loaded, saved);

        // List & delete
        let all = list_sandbox_policies(dir).expect("list");
        assert_eq!(all.len(), 1);
        assert!(delete_sandbox_policy(dir, "repo-alpha").expect("delete"));
        assert!(!delete_sandbox_policy(dir, "repo-alpha").expect("delete again"));
    }

    #[test]
    fn test_audit_log_auto_redaction_filtering_and_clear() {
        let tmp = TempDir::new().expect("tempdir");
        let dir = tmp.path();

        let fake_gh = format!("{}abcdefghijklmnopqrstuvwxyz0123456789", "ghp_");
        let fake_aws = format!("{}IOSFODNN7EXAMPLE", "AKIA");

        let e1 = record_tool_audit_event(
            dir,
            RecordToolAuditInput {
                id: None,
                thread_id: "thread-1".to_string(),
                repo_id: "repo-a".to_string(),
                engine: "CLAUDE".to_string(),
                tool_name: "run_command".to_string(),
                risk_level: "network_or_install".to_string(),
                decision: "allowed".to_string(),
                decision_source: "sandbox".to_string(),
                summary: format!(
                    "curl -H 'Authorization: token {fake_gh}' && AWS_KEY={fake_aws} DATABASE_URL=postgres://admin:supersecret@db:5432/prod"
                ),
                sandboxed: true,
                created_at: Some("2026-12-10T10:00:00Z".to_string()),
            },
        )
        .expect("record e1");

        // Verify raw secrets NEVER appear in returned entry OR raw SQLite database bytes!
        assert!(!e1.redacted_summary.contains(&fake_gh));
        assert!(!e1.redacted_summary.contains(&fake_aws));
        assert!(!e1.redacted_summary.contains("supersecret"));
        assert!(e1.redacted_summary.contains("[REDACTED:github_token]"));
        assert!(e1.redacted_summary.contains("[REDACTED:aws_access_key]"));
        assert!(e1.redacted_summary.contains("DATABASE_URL=[REDACTED:database_url]"));

        // Verify directly via SQL query that raw secrets are absent in DB
        let conn = open_security_db(dir).expect("open db");
        let stored: String = conn
            .query_row(
                "SELECT redacted_summary FROM tool_audit_log WHERE id = ?1",
                params![&e1.id],
                |r| r.get(0),
            )
            .expect("select stored");
        assert!(!stored.contains(&fake_gh));
        assert!(!stored.contains("supersecret"));
        drop(conn);

        // Insert a second entry for filtering/clear testing
        let _e2 = record_tool_audit_event(
            dir,
            RecordToolAuditInput {
                id: None,
                thread_id: "thread-2".to_string(),
                repo_id: "repo-b".to_string(),
                engine: "AGY".to_string(),
                tool_name: "run_command".to_string(),
                risk_level: "destructive_or_privilege".to_string(),
                decision: "blocked".to_string(),
                decision_source: "hard_guard".to_string(),
                summary: "rm -rf /".to_string(),
                sandboxed: false,
                created_at: Some("2026-12-11T12:00:00Z".to_string()),
            },
        )
        .expect("record e2");

        let all = list_tool_audit_log(dir, None, None, None, None).expect("list all");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].thread_id, "thread-2"); // newest first

        let by_risk =
            list_tool_audit_log(dir, None, None, Some("destructive_or_privilege"), None)
                .expect("filter risk");
        assert_eq!(by_risk.len(), 1);
        assert_eq!(by_risk[0].decision, "blocked");

        let by_repo = list_tool_audit_log(dir, None, Some("repo-a"), None, Some(10))
            .expect("filter repo");
        assert_eq!(by_repo.len(), 1);
        assert_eq!(by_repo[0].id, e1.id);

        // Clear entries older than 2026-12-11
        let removed_old =
            clear_tool_audit_log(dir, Some("2026-12-11T00:00:00Z")).expect("clear old");
        assert_eq!(removed_old, 1);

        let remaining = list_tool_audit_log(dir, None, None, None, None).expect("remaining");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].thread_id, "thread-2");

        // Clear all remaining
        let removed_all = clear_tool_audit_log(dir, None).expect("clear all");
        assert_eq!(removed_all, 1);
        assert!(list_tool_audit_log(dir, None, None, None, None)
            .expect("empty")
            .is_empty());
    }
}

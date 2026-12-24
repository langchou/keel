use crate::types::StreamItem;
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub const DEFAULT_STREAM_PAGE_LIMIT: usize = 60;
pub const MAX_STREAM_PAGE_LIMIT: usize = 500;

/// Paginated slice of normalized messages for a single thread (`camelCase` IPC DTO).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStreamPage {
    pub thread_id: String,
    pub items: Vec<StreamItem>,
    pub total_count: usize,
    pub has_more: bool,
    pub oldest_seq: Option<i64>,
}

/// Lightweight per-thread message count summary for sidebar/bootstrap without loading `stream_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMessageCount {
    pub thread_id: String,
    pub message_count: usize,
    pub last_seq: i64,
    pub backfilled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// Runtime storage & concurrency performance diagnostics snapshot (`camelCase` IPC DTO).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfDiagnostics {
    pub db_path: String,
    pub db_size_bytes: u64,
    pub wal_size_bytes: u64,
    pub journal_mode: String,
    pub total_threads: usize,
    pub backfilled_threads: usize,
    pub total_messages: usize,
    pub active_acp_sessions: usize,
    pub active_ptys: usize,
    pub page_count: u64,
    pub page_size: u64,
    pub freelist_count: u64,
    pub collected_at: String,
}

/// Idempotently ensure normalized `thread_messages` and `thread_messages_meta` tables & indexes
/// exist without mutating connection PRAGMAs (safe to call inside an active SQLite transaction).
pub fn ensure_thread_messages_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS thread_messages (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            payload_json TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_thread_messages_thread_seq
            ON thread_messages(thread_id, seq);

        CREATE TABLE IF NOT EXISTS thread_messages_meta (
            thread_id TEXT PRIMARY KEY,
            backfilled_from_legacy INTEGER NOT NULL DEFAULT 1,
            last_seq INTEGER NOT NULL DEFAULT 0
        );
        "#,
    )
    .context("ensure thread_messages tables")?;
    Ok(())
}

/// Ensure normalized `thread_messages` and `thread_messages_meta` tables & indexes exist.
/// Safe to invoke idempotently on any `keel.db` connection outside an active transaction.
pub fn init_thread_messages_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA busy_timeout = 5000;
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;
        "#,
    )
    .context("initialize thread_messages pragmas")?;
    ensure_thread_messages_tables(conn)
}

/// Open `<data_dir>/keel.db` with WAL mode + 5s `busy_timeout` and ensure normalized tables exist.
pub fn open_messages_db(data_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create data dir {}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path)
        .with_context(|| format!("open sqlite database {}", db_path.display()))?;
    init_thread_messages_schema(&conn)?;
    Ok(conn)
}

fn threads_table_exists(conn: &Connection) -> Result<bool> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'threads'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

fn stream_item_id(item: &StreamItem) -> &str {
    match item {
        StreamItem::User { id, .. }
        | StreamItem::Assistant { id, .. }
        | StreamItem::PlanProposal { id, .. }
        | StreamItem::AutoSummary { id, .. }
        | StreamItem::Deliverable { id, .. }
        | StreamItem::ProductDecision { id, .. }
        | StreamItem::DelegationCard { id, .. } => id.as_str(),
    }
}

/// Deterministic globally-unique row PK for `thread_messages`, preventing collisions across
/// forked threads or legacy streams that reuse short IDs like `"m1"`.
fn make_message_row_id(thread_id: &str, seq: i64, raw_item_id: &str) -> String {
    let cleaned = raw_item_id.trim();
    if cleaned.is_empty() {
        format!("{thread_id}#{seq}:{}", &uuid::Uuid::new_v4().to_string()[..8])
    } else {
        format!("{thread_id}#{seq}:{cleaned}")
    }
}

fn parse_legacy_stream_items(stream_json: &str) -> Vec<StreamItem> {
    let trimmed = stream_json.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return Vec::new();
    }
    if let Ok(items) = serde_json::from_str::<Vec<StreamItem>>(trimmed) {
        return items;
    }
    // Graceful per-element fallback if a legacy row contains an unknown or malformed entry.
    let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(trimmed) else {
        return Vec::new();
    };
    values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<StreamItem>(v).ok())
        .collect()
}

/// If `thread_messages` has no rows for `thread_id` and legacy `threads.stream_json` has items,
/// backfill them cleanly in order exactly once (guarded by `thread_messages_meta`).
///
/// Returns the number of legacy items backfilled on this call (`0` if already backfilled or empty).
pub fn ensure_thread_backfilled(conn: &Connection, thread_id: &str) -> Result<usize> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(0);
    }

    // Fast path: already marked backfilled in metadata table.
    let meta_backfilled: Option<i64> = conn
        .query_row(
            "SELECT backfilled_from_legacy FROM thread_messages_meta WHERE thread_id = ?1",
            params![tid],
            |row| row.get(0),
        )
        .optional()?;
    if meta_backfilled.unwrap_or(0) != 0 {
        return Ok(0);
    }

    // If rows already exist in `thread_messages` without a meta entry, record meta and skip backfill.
    let (existing_count, existing_max_seq): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(seq), 0) FROM thread_messages WHERE thread_id = ?1",
        params![tid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if existing_count > 0 {
        conn.execute(
            r#"
            INSERT INTO thread_messages_meta (thread_id, backfilled_from_legacy, last_seq)
            VALUES (?1, 1, ?2)
            ON CONFLICT(thread_id) DO UPDATE SET
                backfilled_from_legacy = 1,
                last_seq = MAX(thread_messages_meta.last_seq, excluded.last_seq)
            "#,
            params![tid, existing_max_seq],
        )?;
        return Ok(0);
    }

    if !threads_table_exists(conn)? {
        return Ok(0);
    }

    let legacy_row: Option<(String, String)> = conn
        .query_row(
            "SELECT stream_json, created_at FROM threads WHERE id = ?1",
            params![tid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    let Some((stream_json, created_at)) = legacy_row else {
        return Ok(0);
    };

    let items = parse_legacy_stream_items(&stream_json);
    let fallback_ts = if created_at.trim().is_empty() {
        chrono::Utc::now().to_rfc3339()
    } else {
        created_at
    };

    // Use a SAVEPOINT so this works safely both inside and outside an active transaction.
    conn.execute_batch("SAVEPOINT keel_backfill_thread_messages")?;
    let result = (|| -> Result<usize> {
        let mut inserted = 0usize;
        let mut last_seq = 0i64;
        {
            let mut stmt = conn.prepare_cached(
                r#"
                INSERT INTO thread_messages (id, thread_id, seq, payload_json, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
            )?;
            for (idx, item) in items.iter().enumerate() {
                let seq = (idx as i64) + 1;
                let row_id = make_message_row_id(tid, seq, stream_item_id(item));
                let payload_json = serde_json::to_string(item)?;
                stmt.execute(params![row_id, tid, seq, payload_json, &fallback_ts])?;
                last_seq = seq;
                inserted += 1;
            }
        }

        conn.execute(
            r#"
            INSERT INTO thread_messages_meta (thread_id, backfilled_from_legacy, last_seq)
            VALUES (?1, 1, ?2)
            ON CONFLICT(thread_id) DO UPDATE SET
                backfilled_from_legacy = 1,
                last_seq = MAX(thread_messages_meta.last_seq, excluded.last_seq)
            "#,
            params![tid, last_seq],
        )?;

        Ok(inserted)
    })();

    match result {
        Ok(n) => {
            conn.execute_batch("RELEASE SAVEPOINT keel_backfill_thread_messages")?;
            Ok(n)
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT keel_backfill_thread_messages; RELEASE SAVEPOINT keel_backfill_thread_messages;",
            );
            Err(err)
        }
    }
}

/// O(1) incremental insert of a single `StreamItem` on an existing SQLite connection/transaction
/// (never rewrites `threads.stream_json`). Returns the monotonically assigned `seq`.
pub fn append_thread_message_conn(
    conn: &Connection,
    thread_id: &str,
    item: &StreamItem,
) -> Result<i64> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        bail!("thread_id must not be empty");
    }

    ensure_thread_messages_tables(conn)?;
    conn.execute_batch("SAVEPOINT keel_append_thread_message")?;

    let result = (|| -> Result<i64> {
        // Ensure legacy messages (if any) occupy 1..=N before appending N+1.
        ensure_thread_backfilled(conn, tid)?;

        let meta_last_seq: i64 = conn
            .query_row(
                "SELECT last_seq FROM thread_messages_meta WHERE thread_id = ?1",
                params![tid],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);

        let table_max_seq: i64 = conn
            .query_row(
                "SELECT seq FROM thread_messages WHERE thread_id = ?1 ORDER BY seq DESC LIMIT 1",
                params![tid],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);

        let next_seq = meta_last_seq.max(table_max_seq) + 1;
        let row_id = make_message_row_id(tid, next_seq, stream_item_id(item));
        let payload_json = serde_json::to_string(item)?;
        let now = chrono::Utc::now().to_rfc3339();

        conn.execute(
            r#"
            INSERT INTO thread_messages (id, thread_id, seq, payload_json, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            "#,
            params![row_id, tid, next_seq, payload_json, now],
        )?;

        conn.execute(
            r#"
            INSERT INTO thread_messages_meta (thread_id, backfilled_from_legacy, last_seq)
            VALUES (?1, 1, ?2)
            ON CONFLICT(thread_id) DO UPDATE SET
                backfilled_from_legacy = 1,
                last_seq = excluded.last_seq
            "#,
            params![tid, next_seq],
        )?;

        Ok(next_seq)
    })();

    match result {
        Ok(seq) => {
            conn.execute_batch("RELEASE SAVEPOINT keel_append_thread_message")?;
            Ok(seq)
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT keel_append_thread_message; RELEASE SAVEPOINT keel_append_thread_message;",
            );
            Err(err)
        }
    }
}

/// O(1) incremental insert of a single `StreamItem` into `thread_messages` (never rewrites
/// `threads.stream_json`). Returns the monotonically assigned `seq` for this thread.
pub fn append_thread_message(data_dir: &Path, thread_id: &str, item: &StreamItem) -> Result<i64> {
    let mut conn = open_messages_db(data_dir)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let next_seq = append_thread_message_conn(&tx, thread_id, item)?;
    tx.commit()?;
    Ok(next_seq)
}

/// Efficient incremental snapshot synchronization on an existing SQLite connection.
pub fn sync_thread_messages_snapshot_conn(
    conn: &Connection,
    thread_id: &str,
    items: &[StreamItem],
) -> Result<usize> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        bail!("thread_id must not be empty");
    }

    ensure_thread_messages_tables(conn)?;
    conn.execute_batch("SAVEPOINT keel_sync_thread_messages")?;

    let result = (|| -> Result<usize> {
        let mut existing: Vec<(String, i64, String)> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, seq, payload_json FROM thread_messages WHERE thread_id = ?1 ORDER BY seq ASC",
            )?;
            let rows =
                stmt.query_map(params![tid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            for r in rows {
                existing.push(r?);
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let shared_len = existing.len().min(items.len());

        {
            let mut update_stmt =
                conn.prepare_cached("UPDATE thread_messages SET payload_json = ?1 WHERE id = ?2")?;
            for idx in 0..shared_len {
                let new_json = serde_json::to_string(&items[idx])?;
                if existing[idx].2 != new_json {
                    update_stmt.execute(params![new_json, &existing[idx].0])?;
                }
            }
        }

        let mut last_seq: i64 = existing
            .get(shared_len.saturating_sub(1))
            .map(|(_, seq, _)| *seq)
            .unwrap_or(0);

        if items.len() > existing.len() {
            let meta_last_seq: i64 = conn
                .query_row(
                    "SELECT last_seq FROM thread_messages_meta WHERE thread_id = ?1",
                    params![tid],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(0);
            let mut next_seq = last_seq.max(meta_last_seq);

            let mut insert_stmt = conn.prepare_cached(
                r#"
                INSERT INTO thread_messages (id, thread_id, seq, payload_json, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
            )?;
            for item in &items[existing.len()..] {
                next_seq += 1;
                let row_id = make_message_row_id(tid, next_seq, stream_item_id(item));
                let payload_json = serde_json::to_string(item)?;
                insert_stmt.execute(params![row_id, tid, next_seq, payload_json, &now])?;
                last_seq = next_seq;
            }
        } else if items.len() < existing.len() {
            if items.is_empty() {
                conn.execute(
                    "DELETE FROM thread_messages WHERE thread_id = ?1",
                    params![tid],
                )?;
                last_seq = 0;
            } else {
                conn.execute(
                    "DELETE FROM thread_messages WHERE thread_id = ?1 AND seq > ?2",
                    params![tid, last_seq],
                )?;
            }
        }

        conn.execute(
            r#"
            INSERT INTO thread_messages_meta (thread_id, backfilled_from_legacy, last_seq)
            VALUES (?1, 1, ?2)
            ON CONFLICT(thread_id) DO UPDATE SET
                backfilled_from_legacy = 1,
                last_seq = excluded.last_seq
            "#,
            params![tid, last_seq],
        )?;

        Ok(items.len())
    })();

    match result {
        Ok(count) => {
            conn.execute_batch("RELEASE SAVEPOINT keel_sync_thread_messages")?;
            Ok(count)
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT keel_sync_thread_messages; RELEASE SAVEPOINT keel_sync_thread_messages;",
            );
            Err(err)
        }
    }
}

/// Efficient incremental snapshot synchronization for full thread saves (`save_thread`).
/// Only updates rows whose serialized payload changed, inserts newly appended tail items,
/// and trims excess rows if the stream shrank — avoiding full-table delete/reinsert churn.
///
/// Returns the total number of synchronized messages for `thread_id`.
pub fn sync_thread_messages_snapshot(
    data_dir: &Path,
    thread_id: &str,
    items: &[StreamItem],
) -> Result<usize> {
    let mut conn = open_messages_db(data_dir)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let count = sync_thread_messages_snapshot_conn(&tx, thread_id, items)?;
    tx.commit()?;
    Ok(count)
}

/// Remove all normalized message rows and metadata for a deleted thread on an existing connection.
pub fn delete_thread_messages_conn(conn: &Connection, thread_id: &str) -> Result<usize> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(0);
    }
    ensure_thread_messages_tables(conn)?;
    let deleted = conn.execute(
        "DELETE FROM thread_messages WHERE thread_id = ?1",
        params![tid],
    )?;
    conn.execute(
        "DELETE FROM thread_messages_meta WHERE thread_id = ?1",
        params![tid],
    )?;
    Ok(deleted)
}

/// Remove all normalized message rows and metadata for a deleted thread.
pub fn delete_thread_messages(data_dir: &Path, thread_id: &str) -> Result<usize> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(0);
    }
    let mut conn = open_messages_db(data_dir)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let deleted = delete_thread_messages_conn(&tx, tid)?;
    tx.commit()?;
    Ok(deleted)
}

/// Read-only check returning `true` when `thread_id` has not yet been backfilled into
/// `thread_messages_meta` AND has legacy rows in `threads.stream_json` (or existing unindexed
/// `thread_messages` rows). Safe to run on a `query_only = 1` read-pool connection.
pub fn thread_needs_legacy_backfill_conn(conn: &Connection, thread_id: &str) -> Result<bool> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(false);
    }

    let meta_backfilled: Option<i64> = conn
        .prepare_cached(
            "SELECT backfilled_from_legacy FROM thread_messages_meta WHERE thread_id = ?1",
        )?
        .query_row(params![tid], |row| row.get(0))
        .optional()?;
    if meta_backfilled.unwrap_or(0) != 0 {
        return Ok(false);
    }

    let has_norm_rows: i64 = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM thread_messages WHERE thread_id = ?1)")?
        .query_row(params![tid], |row| row.get(0))?;
    if has_norm_rows != 0 {
        return Ok(false);
    }

    if !threads_table_exists(conn)? {
        return Ok(false);
    }

    let has_legacy_payload: i64 = conn
        .prepare_cached(
            "SELECT EXISTS(\
                SELECT 1 FROM threads \
                WHERE id = ?1 AND LENGTH(TRIM(stream_json)) > 2\
             )",
        )?
        .query_row(params![tid], |row| row.get(0))?;
    Ok(has_legacy_payload != 0)
}

/// Pure read-only cursor-paginated query on an existing pooled reader connection.
/// Caller should run `ensure_thread_backfilled` on the writer connection beforehand only when
/// `thread_needs_legacy_backfill_conn` returned `true`.
pub fn load_thread_messages_page_read_conn(
    conn: &Connection,
    thread_id: &str,
    limit: usize,
    before_seq: Option<i64>,
) -> Result<ThreadStreamPage> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        bail!("thread_id must not be empty");
    }

    let page_limit = limit.clamp(1, MAX_STREAM_PAGE_LIMIT);
    let fetch_limit = (page_limit + 1) as i64;

    let total_count: usize = conn
        .prepare_cached("SELECT COUNT(*) FROM thread_messages WHERE thread_id = ?1")?
        .query_row(params![tid], |row| row.get::<_, i64>(0))?
        .max(0) as usize;

    let mut fetched: Vec<(i64, String)> = Vec::with_capacity(page_limit + 1);
    if let Some(cursor_seq) = before_seq {
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT seq, payload_json
            FROM thread_messages
            WHERE thread_id = ?1 AND seq < ?2
            ORDER BY seq DESC
            LIMIT ?3
            "#,
        )?;
        let rows = stmt.query_map(params![tid, cursor_seq, fetch_limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for r in rows {
            fetched.push(r?);
        }
    } else {
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT seq, payload_json
            FROM thread_messages
            WHERE thread_id = ?1
            ORDER BY seq DESC
            LIMIT ?2
            "#,
        )?;
        let rows = stmt.query_map(params![tid, fetch_limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for r in rows {
            fetched.push(r?);
        }
    }

    let has_more = fetched.len() > page_limit;
    if has_more {
        fetched.truncate(page_limit);
    }

    // Reverse from DESC fetch order back to chronological ASC order for rendering.
    fetched.reverse();
    let oldest_seq = fetched.first().map(|(seq, _)| *seq);

    let mut items = Vec::with_capacity(fetched.len());
    for (seq, payload_json) in fetched {
        match serde_json::from_str::<StreamItem>(&payload_json) {
            Ok(item) => items.push(item),
            Err(err) => {
                tracing::warn!(
                    "skipping malformed thread_messages payload (thread_id={tid}, seq={seq}): {err}"
                );
            }
        }
    }

    Ok(ThreadStreamPage {
        thread_id: tid.to_string(),
        items,
        total_count,
        has_more,
        oldest_seq,
    })
}

/// Pure read-only message count for a single thread on an existing pooled reader connection.
/// Uses `thread_messages` when present/backfilled and falls back to SQLite `json_array_length`
/// without pulling `threads.stream_json` into Rust memory.
pub fn count_thread_messages_conn(conn: &Connection, thread_id: &str) -> Result<usize> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Ok(0);
    }

    let norm_cnt: i64 = conn
        .prepare_cached("SELECT COUNT(*) FROM thread_messages WHERE thread_id = ?1")?
        .query_row(params![tid], |row| row.get(0))?;
    if norm_cnt > 0 {
        return Ok(norm_cnt as usize);
    }

    let backfilled: Option<i64> = conn
        .prepare_cached(
            "SELECT backfilled_from_legacy FROM thread_messages_meta WHERE thread_id = ?1",
        )?
        .query_row(params![tid], |row| row.get(0))
        .optional()?;
    if backfilled.unwrap_or(0) != 0 {
        return Ok(0);
    }

    if !threads_table_exists(conn)? {
        return Ok(0);
    }

    let legacy_cnt: Option<i64> = conn
        .prepare_cached(
            r#"
            SELECT CASE
                WHEN json_valid(stream_json) AND json_type(stream_json) = 'array'
                THEN json_array_length(stream_json)
                ELSE 0
            END
            FROM threads
            WHERE id = ?1
            "#,
        )?
        .query_row(params![tid], |row| row.get(0))
        .optional()?;
    Ok(legacy_cnt.unwrap_or(0).max(0) as usize)
}

/// Load a cursor-paginated slice of messages for `thread_id` in chronological order (`seq ASC`).
///
/// - When `before_seq` is `None`, returns the latest `limit` messages.
/// - When `before_seq` is `Some(seq)`, returns up to `limit` messages strictly older (`< seq`).
/// - Automatically runs one-time legacy backfill from `threads.stream_json` if needed.
pub fn load_thread_messages_page(
    data_dir: &Path,
    thread_id: &str,
    limit: usize,
    before_seq: Option<i64>,
) -> Result<ThreadStreamPage> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        bail!("thread_id must not be empty");
    }

    let conn = open_messages_db(data_dir)?;
    ensure_thread_backfilled(&conn, tid)?;
    load_thread_messages_page_read_conn(&conn, tid, limit, before_seq)
}

/// Return lightweight per-thread message counts on an existing pooled reader connection without
/// reading `threads.stream_json` blobs into Rust memory.
pub fn list_threads_lightweight_summary_conn(conn: &Connection) -> Result<Vec<ThreadMessageCount>> {
    let mut results = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if threads_table_exists(conn)? {
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT
                t.id,
                t.slug,
                t.repo,
                t.updated_at,
                COALESCE(m.cnt, 0) AS norm_cnt,
                COALESCE(m.max_seq, COALESCE(meta.last_seq, 0)) AS norm_last_seq,
                COALESCE(meta.backfilled_from_legacy, 0) AS is_backfilled,
                CASE
                    WHEN COALESCE(meta.backfilled_from_legacy, 0) != 0 OR COALESCE(m.cnt, 0) > 0 THEN 0
                    WHEN json_valid(t.stream_json) AND json_type(t.stream_json) = 'array' THEN json_array_length(t.stream_json)
                    ELSE 0
                END AS legacy_cnt
            FROM threads t
            LEFT JOIN (
                SELECT thread_id, COUNT(*) AS cnt, COALESCE(MAX(seq), 0) AS max_seq
                FROM thread_messages
                GROUP BY thread_id
            ) m ON m.thread_id = t.id
            LEFT JOIN thread_messages_meta meta ON meta.thread_id = t.id
            ORDER BY t.sort_order ASC, t.updated_at DESC
            "#,
        )?;

        let rows = stmt.query_map([], |row| {
            let thread_id: String = row.get(0)?;
            let slug: Option<String> = row.get(1)?;
            let repo: Option<String> = row.get(2)?;
            let updated_at: Option<String> = row.get(3)?;
            let norm_cnt: i64 = row.get(4)?;
            let norm_last_seq: i64 = row.get(5)?;
            let is_backfilled: i64 = row.get(6)?;
            let legacy_cnt: i64 = row.get(7)?;

            let backfilled = is_backfilled != 0 || norm_cnt > 0;
            let message_count = if backfilled {
                norm_cnt.max(0) as usize
            } else {
                legacy_cnt.max(0) as usize
            };

            Ok(ThreadMessageCount {
                thread_id,
                message_count,
                last_seq: norm_last_seq.max(0),
                backfilled,
                slug,
                repo,
                updated_at,
            })
        })?;

        for r in rows {
            let entry = r?;
            seen.insert(entry.thread_id.clone());
            results.push(entry);
        }
    }

    // Also surface any normalized threads that do not have a parent row in `threads`.
    let mut orphan_stmt = conn.prepare_cached(
        r#"
        SELECT
            m.thread_id,
            COUNT(*) AS cnt,
            COALESCE(MAX(m.seq), 0) AS max_seq,
            COALESCE(meta.backfilled_from_legacy, 1) AS is_backfilled
        FROM thread_messages m
        LEFT JOIN thread_messages_meta meta ON meta.thread_id = m.thread_id
        GROUP BY m.thread_id
        ORDER BY m.thread_id ASC
        "#,
    )?;
    let orphan_rows = orphan_stmt.query_map([], |row| {
        Ok(ThreadMessageCount {
            thread_id: row.get(0)?,
            message_count: row.get::<_, i64>(1)?.max(0) as usize,
            last_seq: row.get::<_, i64>(2)?.max(0),
            backfilled: row.get::<_, i64>(3)? != 0,
            slug: None,
            repo: None,
            updated_at: None,
        })
    })?;
    for r in orphan_rows {
        let entry = r?;
        if seen.insert(entry.thread_id.clone()) {
            results.push(entry);
        }
    }

    Ok(results)
}

/// Return lightweight per-thread message counts without reading `threads.stream_json` blobs into
/// Rust memory (computes legacy array length inside SQLite via `json_array_length` when not yet
/// backfilled).
pub fn list_threads_lightweight_summary(data_dir: &Path) -> Result<Vec<ThreadMessageCount>> {
    let conn = open_messages_db(data_dir)?;
    list_threads_lightweight_summary_conn(&conn)
}

/// Collect SQLite storage & active session performance diagnostics using an existing pooled reader.
pub fn collect_perf_diagnostics_conn(
    conn: &Connection,
    data_dir: &Path,
    active_acp_sessions: usize,
    active_ptys: usize,
) -> Result<PerfDiagnostics> {
    let db_path = data_dir.join("keel.db");
    let wal_path = data_dir.join("keel.db-wal");

    let db_size_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    let wal_size_bytes = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);

    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap_or_else(|_| "unknown".to_string());
    let page_count: u64 = conn
        .query_row("PRAGMA page_count", [], |row| row.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64;
    let page_size: u64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64;
    let freelist_count: u64 = conn
        .query_row("PRAGMA freelist_count", [], |row| row.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as u64;

    let total_threads: usize = if threads_table_exists(conn)? {
        conn.prepare_cached("SELECT COUNT(*) FROM threads")?
            .query_row([], |row| row.get::<_, i64>(0))?
            .max(0) as usize
    } else {
        conn.prepare_cached("SELECT COUNT(DISTINCT thread_id) FROM thread_messages")?
            .query_row([], |row| row.get::<_, i64>(0))?
            .max(0) as usize
    };

    let backfilled_threads: usize = conn
        .prepare_cached(
            "SELECT COUNT(*) FROM thread_messages_meta WHERE backfilled_from_legacy != 0",
        )?
        .query_row([], |row| row.get::<_, i64>(0))?
        .max(0) as usize;

    let total_messages: usize = conn
        .prepare_cached("SELECT COUNT(*) FROM thread_messages")?
        .query_row([], |row| row.get::<_, i64>(0))?
        .max(0) as usize;

    Ok(PerfDiagnostics {
        db_path: db_path.display().to_string(),
        db_size_bytes,
        wal_size_bytes,
        journal_mode,
        total_threads,
        backfilled_threads,
        total_messages,
        active_acp_sessions,
        active_ptys,
        page_count,
        page_size,
        freelist_count,
        collected_at: chrono::Utc::now().to_rfc3339(),
    })
}

/// Collect SQLite storage & active session performance diagnostics for `keel.db`.
pub fn collect_perf_diagnostics(
    data_dir: &Path,
    active_acp_sessions: usize,
    active_ptys: usize,
) -> Result<PerfDiagnostics> {
    let conn = open_messages_db(data_dir)?;
    collect_perf_diagnostics_conn(&conn, data_dir, active_acp_sessions, active_ptys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::traits::StoreApi;
    use crate::types::{CreateThreadRequest, EngineId};
    use tempfile::TempDir;

    fn make_user_item(id: &str, text: &str) -> StreamItem {
        StreamItem::User {
            id: id.to_string(),
            time: "12:00".to_string(),
            text: text.to_string(),
            mention: None,
            attachments: Vec::new(),
        }
    }

    fn make_assistant_item(id: &str, text: &str) -> StreamItem {
        StreamItem::Assistant {
            id: id.to_string(),
            engine: EngineId::Agy,
            author: Some("Antigravity".to_string()),
            badge: None,
            time: "12:01".to_string(),
            text: text.to_string(),
            thought: None,
            thought_sec: None,
            tool_calls: None,
            artifact_id: None,
            artifact_ids: None,
            memory_refs: None,
            memory_write: None,
            metrics: None,
        }
    }

    fn item_text(item: &StreamItem) -> &str {
        match item {
            StreamItem::User { text, .. } | StreamItem::Assistant { text, .. } => text.as_str(),
            _ => "",
        }
    }

    #[test]
    fn test_legacy_backfill_once_and_o1_append_without_rewriting_stream_json() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().to_path_buf();
        let store = Store::open_in_dir(data_dir.clone())?;

        let thread = store.create_thread(CreateThreadRequest {
            id: Some("thr-legacy".into()),
            slug: "Legacy Chat".into(),
            repo: "demo".into(),
            ..Default::default()
        })?;
        store.append_stream_item(&thread.id, make_user_item("m1", "first legacy"))?;
        store.append_stream_item(&thread.id, make_assistant_item("m2", "second legacy"))?;

        // Verify live dual-write populated normalized thread_messages cleanly without duplicates
        let live_page = load_thread_messages_page(&data_dir, &thread.id, 10, None)?;
        assert_eq!(live_page.total_count, 2);
        assert_eq!(
            live_page.items.iter().map(item_text).collect::<Vec<_>>(),
            vec!["first legacy", "second legacy"]
        );

        // Simulate a pre-migration v0.3.0 legacy DB where only threads.stream_json existed
        delete_thread_messages(&data_dir, &thread.id)?;

        // Snapshot legacy stream_json length before normalized operations
        let legacy_json_before: String = {
            let conn = open_messages_db(&data_dir)?;
            conn.query_row(
                "SELECT stream_json FROM threads WHERE id = ?1",
                params![&thread.id],
                |r| r.get(0),
            )?
        };

        // Lightweight summary sees legacy count (2) BEFORE backfill without reading blob into Rust
        let pre_summary = list_threads_lightweight_summary(&data_dir)?;
        let thr_sum = pre_summary
            .iter()
            .find(|s| s.thread_id == "thr-legacy")
            .expect("legacy thread in summary");
        assert_eq!(thr_sum.message_count, 2);
        assert!(!thr_sum.backfilled);

        // First backfill copies 2 legacy items in order; second call is an idempotent no-op
        {
            let conn = open_messages_db(&data_dir)?;
            assert_eq!(ensure_thread_backfilled(&conn, &thread.id)?, 2);
            assert_eq!(ensure_thread_backfilled(&conn, &thread.id)?, 0);
        }

        // O(1) incremental append assigns seq = 3 and does NOT rewrite threads.stream_json
        let seq3 = append_thread_message(
            &data_dir,
            &thread.id,
            &make_user_item("m3", "third incremental"),
        )?;
        assert_eq!(seq3, 3);

        let seq4 = append_thread_message(
            &data_dir,
            &thread.id,
            &make_assistant_item("m4", "fourth incremental"),
        )?;
        assert_eq!(seq4, 4);

        let legacy_json_after: String = {
            let conn = open_messages_db(&data_dir)?;
            conn.query_row(
                "SELECT stream_json FROM threads WHERE id = ?1",
                params![&thread.id],
                |r| r.get(0),
            )?
        };
        assert_eq!(
            legacy_json_before, legacy_json_after,
            "O(1) append_thread_message must never rewrite legacy threads.stream_json"
        );

        let page = load_thread_messages_page(&data_dir, &thread.id, 10, None)?;
        assert_eq!(page.total_count, 4);
        assert!(!page.has_more);
        assert_eq!(page.oldest_seq, Some(1));
        let texts: Vec<&str> = page.items.iter().map(item_text).collect();
        assert_eq!(
            texts,
            vec![
                "first legacy",
                "second legacy",
                "third incremental",
                "fourth incremental"
            ]
        );

        let post_summary = list_threads_lightweight_summary(&data_dir)?;
        let thr_post = post_summary
            .iter()
            .find(|s| s.thread_id == "thr-legacy")
            .unwrap();
        assert_eq!(thr_post.message_count, 4);
        assert_eq!(thr_post.last_seq, 4);
        assert!(thr_post.backfilled);

        Ok(())
    }

    #[test]
    fn test_cursor_pagination_and_snapshot_sync_and_diagnostics() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().to_path_buf();
        let _store = Store::open_in_dir(data_dir.clone())?;

        // Insert 12 messages sequentially via O(1) append
        for i in 1..=12 {
            let item = if i % 2 == 1 {
                make_user_item(&format!("u-{i}"), &format!("msg-{i}"))
            } else {
                make_assistant_item(&format!("a-{i}"), &format!("msg-{i}"))
            };
            let seq = append_thread_message(&data_dir, "thr-paged", &item)?;
            assert_eq!(seq, i as i64);
        }

        // Page 1: newest 5 messages -> 8..=12
        let p1 = load_thread_messages_page(&data_dir, "thr-paged", 5, None)?;
        assert_eq!(p1.total_count, 12);
        assert!(p1.has_more);
        assert_eq!(p1.oldest_seq, Some(8));
        assert_eq!(
            p1.items.iter().map(item_text).collect::<Vec<_>>(),
            vec!["msg-8", "msg-9", "msg-10", "msg-11", "msg-12"]
        );

        // Page 2: before seq 8 -> 3..=7
        let p2 = load_thread_messages_page(&data_dir, "thr-paged", 5, p1.oldest_seq)?;
        assert_eq!(p2.total_count, 12);
        assert!(p2.has_more);
        assert_eq!(p2.oldest_seq, Some(3));
        assert_eq!(
            p2.items.iter().map(item_text).collect::<Vec<_>>(),
            vec!["msg-3", "msg-4", "msg-5", "msg-6", "msg-7"]
        );

        // Page 3: before seq 3 -> 1..=2, has_more = false
        let p3 = load_thread_messages_page(&data_dir, "thr-paged", 5, p2.oldest_seq)?;
        assert_eq!(p3.total_count, 12);
        assert!(!p3.has_more);
        assert_eq!(p3.oldest_seq, Some(1));
        assert_eq!(
            p3.items.iter().map(item_text).collect::<Vec<_>>(),
            vec!["msg-1", "msg-2"]
        );

        // Snapshot sync: update item 0, shrink to 3 items, then grow to 4 items
        let synced = sync_thread_messages_snapshot(
            &data_dir,
            "thr-paged",
            &[
                make_user_item("u-1", "msg-1-edited"),
                make_assistant_item("a-2", "msg-2"),
                make_user_item("u-3", "msg-3"),
            ],
        )?;
        assert_eq!(synced, 3);
        let after_shrink = load_thread_messages_page(&data_dir, "thr-paged", 10, None)?;
        assert_eq!(after_shrink.total_count, 3);
        assert_eq!(
            after_shrink.items.iter().map(item_text).collect::<Vec<_>>(),
            vec!["msg-1-edited", "msg-2", "msg-3"]
        );

        let synced2 = sync_thread_messages_snapshot(
            &data_dir,
            "thr-paged",
            &[
                make_user_item("u-1", "msg-1-edited"),
                make_assistant_item("a-2", "msg-2"),
                make_user_item("u-3", "msg-3"),
                make_assistant_item("a-4", "msg-4-appended"),
            ],
        )?;
        assert_eq!(synced2, 4);
        let after_grow = load_thread_messages_page(&data_dir, "thr-paged", 10, None)?;
        assert_eq!(
            after_grow.items.iter().map(item_text).collect::<Vec<_>>(),
            vec!["msg-1-edited", "msg-2", "msg-3", "msg-4-appended"]
        );

        // Diagnostics check
        let diag = collect_perf_diagnostics(&data_dir, 3, 2)?;
        assert_eq!(diag.journal_mode.to_ascii_lowercase(), "wal");
        assert!(diag.db_size_bytes > 0);
        assert_eq!(diag.total_messages, 4);
        assert_eq!(diag.backfilled_threads, 1);
        assert_eq!(diag.active_acp_sessions, 3);
        assert_eq!(diag.active_ptys, 2);

        // Delete cleanup
        assert_eq!(delete_thread_messages(&data_dir, "thr-paged")?, 4);
        let empty = load_thread_messages_page(&data_dir, "thr-paged", 10, None)?;
        assert_eq!(empty.total_count, 0);
        assert!(empty.items.is_empty());
        assert_eq!(empty.oldest_seq, None);

        Ok(())
    }

    #[test]
    fn test_duplicate_stream_item_ids_across_threads_do_not_collide() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path();

        let s1 = append_thread_message(data_dir, "thr-a", &make_user_item("same-id", "from A"))?;
        let s2 = append_thread_message(data_dir, "thr-b", &make_user_item("same-id", "from B"))?;
        assert_eq!(s1, 1);
        assert_eq!(s2, 1);

        let pa = load_thread_messages_page(data_dir, "thr-a", 10, None)?;
        let pb = load_thread_messages_page(data_dir, "thr-b", 10, None)?;
        assert_eq!(item_text(&pa.items[0]), "from A");
        assert_eq!(item_text(&pb.items[0]), "from B");
        Ok(())
    }
}

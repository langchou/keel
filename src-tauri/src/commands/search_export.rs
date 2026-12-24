#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
use crate::store::build_safe_fts_query;
use crate::types::{DiffFile, LivingArtifact, StreamItem};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;
#[cfg(feature = "desktop-gui")]
use tauri::State;

const DEFAULT_SEARCH_LIMIT: usize = 50;
const MAX_SEARCH_LIMIT: usize = 200;

fn open_db(data_dir: &Path) -> Result<Connection, String> {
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

        CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
            thread_id UNINDEXED,
            thread_slug,
            repo_id UNINDEXED,
            msg_index UNINDEXED,
            role UNINDEXED,
            content,
            tokenize = 'unicode61'
        );

        CREATE TABLE IF NOT EXISTS messages_fts_meta (
            thread_id TEXT PRIMARY KEY,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS thread_flags (
            thread_id TEXT PRIMARY KEY,
            pinned INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_thread_flags_pinned_archived
            ON thread_flags(pinned, archived);
        "#,
    )
    .map_err(|e| format!("failed to initialize search/export tables: {e}"))?;
    Ok(conn)
}

fn threads_table_exists(conn: &Connection) -> Result<bool, String> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'threads'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(found.is_some())
}

/* =========================================================================
 * 1. SQLite FTS5 Global Message Search (`messages_fts`)
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebuildSearchIndexResult {
    pub threads_indexed: usize,
    pub messages_indexed: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSearchHit {
    pub thread_id: String,
    pub slug: String,
    pub repo: String,
    pub role: String,
    pub msg_index: usize,
    pub snippet: String,
    pub score: f64,
}

struct ExtractedStreamMessage {
    msg_index: usize,
    role: String,
    content: String,
}

fn extract_stream_messages(stream_json: &str) -> Vec<ExtractedStreamMessage> {
    let Ok(raw_items) = serde_json::from_str::<Vec<Value>>(stream_json) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(raw_items.len());

    for (idx, val) in raw_items.into_iter().enumerate() {
        if let Ok(item) = serde_json::from_value::<StreamItem>(val.clone()) {
            let (role, content) = match item {
                StreamItem::User {
                    text,
                    mention,
                    attachments,
                    ..
                } => {
                    let mut parts = Vec::new();
                    if let Some(m) = mention.filter(|s| !s.trim().is_empty()) {
                        parts.push(format!("@{m}"));
                    }
                    if !text.trim().is_empty() {
                        parts.push(text);
                    }
                    if !attachments.is_empty() {
                        let names: Vec<String> =
                            attachments.into_iter().map(|a| a.name).collect();
                        parts.push(format!("[attachments: {}]", names.join(", ")));
                    }
                    ("user".to_string(), parts.join("\n"))
                }
                StreamItem::Assistant {
                    text,
                    thought,
                    tool_calls,
                    ..
                } => {
                    let clean_text = crate::acp::sanitize::sanitize_assistant_text(&text);
                    let body = if !clean_text.trim().is_empty() {
                        clean_text
                    } else if let Some(th) = thought.filter(|s| !s.trim().is_empty()) {
                        th
                    } else if let Some(calls) = tool_calls.filter(|v| !v.is_empty()) {
                        calls
                            .into_iter()
                            .map(|c| {
                                let mut line = c.tool_name;
                                if let Some(t) = c.target.filter(|s| !s.trim().is_empty()) {
                                    line.push(' ');
                                    line.push_str(&t);
                                }
                                line
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        String::new()
                    };
                    ("assistant".to_string(), body)
                }
                StreamItem::PlanProposal { title, summary, .. } => {
                    ("plan".to_string(), format!("{title}\n{summary}"))
                }
                StreamItem::AutoSummary {
                    headline, steps, ..
                } => {
                    let mut lines = vec![headline];
                    for s in steps {
                        if !s.summary.trim().is_empty() {
                            lines.push(format!("[{}] {}", s.tag, s.summary));
                        }
                    }
                    ("summary".to_string(), lines.join("\n"))
                }
                StreamItem::Deliverable {
                    text,
                    tests_summary,
                    ..
                } => {
                    let body = if tests_summary.trim().is_empty() || tests_summary == "—" {
                        text
                    } else {
                        format!("{text}\nTests: {tests_summary}")
                    };
                    ("deliverable".to_string(), body)
                }
                StreamItem::ProductDecision { title, options, .. } => {
                    let opt_labels: Vec<String> =
                        options.into_iter().map(|o| o.label).collect();
                    (
                        "decision".to_string(),
                        format!("{title}\n{}", opt_labels.join(" | ")),
                    )
                }
                StreamItem::DelegationCard {
                    role,
                    slug,
                    summary,
                    question,
                    ..
                } => {
                    let mut body = format!("{slug} ({role}): {summary}");
                    if let Some(q) = question.filter(|s| !s.trim().is_empty()) {
                        body.push('\n');
                        body.push_str(&q);
                    }
                    ("delegation".to_string(), body)
                }
            };
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                out.push(ExtractedStreamMessage {
                    msg_index: idx,
                    role,
                    content: trimmed.to_string(),
                });
            }
        } else if let Some(obj) = val.as_object() {
            // Graceful fallback for unknown future stream item variants.
            let role = obj
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("message")
                .to_string();
            let text = obj
                .get("text")
                .or_else(|| obj.get("summary"))
                .or_else(|| obj.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if !text.is_empty() {
                out.push(ExtractedStreamMessage {
                    msg_index: idx,
                    role,
                    content: text,
                });
            }
        }
    }

    out
}

fn index_thread_rows_in_tx(
    tx: &rusqlite::Transaction<'_>,
    thread_id: &str,
    slug: &str,
    repo: &str,
    stream_json: &str,
    updated_at: &str,
) -> Result<usize, String> {
    tx.execute(
        "DELETE FROM messages_fts WHERE thread_id = ?1",
        params![thread_id],
    )
    .map_err(|e| format!("failed clearing FTS rows for thread '{thread_id}': {e}"))?;

    let messages = extract_stream_messages(stream_json);
    let mut inserted = 0usize;
    {
        let mut insert_stmt = tx
            .prepare_cached(
                "INSERT INTO messages_fts (thread_id, thread_slug, repo_id, msg_index, role, content)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|e| format!("failed preparing messages_fts insert: {e}"))?;

        for msg in messages {
            insert_stmt
                .execute(params![
                    thread_id,
                    slug,
                    repo,
                    msg.msg_index as i64,
                    msg.role,
                    msg.content
                ])
                .map_err(|e| format!("failed inserting message into messages_fts: {e}"))?;
            inserted += 1;
        }
    }

    tx.execute(
        r#"
        INSERT INTO messages_fts_meta (thread_id, updated_at)
        VALUES (?1, ?2)
        ON CONFLICT(thread_id) DO UPDATE SET updated_at = excluded.updated_at
        "#,
        params![thread_id, updated_at],
    )
    .map_err(|e| format!("failed updating messages_fts_meta: {e}"))?;

    Ok(inserted)
}

/// Incrementally synchronizes any newly added, updated, or deleted threads into `messages_fts`.
fn sync_changed_threads(conn: &mut Connection) -> Result<(), String> {
    if !threads_table_exists(conn)? {
        return Ok(());
    }

    let mut current_threads: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, updated_at FROM threads")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (id, upd) = r.map_err(|e| e.to_string())?;
            current_threads.insert(id, upd);
        }
    }

    let mut indexed_meta: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT thread_id, updated_at FROM messages_fts_meta")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (id, upd) = r.map_err(|e| e.to_string())?;
            indexed_meta.insert(id, upd);
        }
    }

    let removed: Vec<String> = indexed_meta
        .keys()
        .filter(|id| !current_threads.contains_key(*id))
        .cloned()
        .collect();

    let mut dirty_set: std::collections::HashSet<String> = current_threads
        .iter()
        .filter(|(id, upd)| indexed_meta.get(*id) != Some(*upd))
        .map(|(id, _)| id.clone())
        .collect();

    // Self-heal legacy FTS5 rows that indexed the deprecated empty-turn placeholder copy
    // even when `threads.updated_at` has not changed since upgrading.
    // Uses FTS5 `MATCH` inverted index first (O(1) dictionary miss in steady state) followed by
    // exact equality filtering so normal prose discussing the phrase is never re-indexed.
    {
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT thread_id FROM messages_fts WHERE messages_fts MATCH 'content:\"本轮未返回文本内容\"' AND role = 'assistant' AND content IN (?1, ?2)",
            )
            .map_err(|e| e.to_string())?;
        let legacy_rows = stmt
            .query_map(
                params![
                    crate::acp::sanitize::LEGACY_EMPTY_TURN_PLACEHOLDER_FULL,
                    crate::acp::sanitize::LEGACY_EMPTY_TURN_PLACEHOLDER_ASCII
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| e.to_string())?;
        for r in legacy_rows {
            let tid = r.map_err(|e| e.to_string())?;
            if current_threads.contains_key(&tid) {
                dirty_set.insert(tid);
            }
        }
    }
    let dirty: Vec<String> = dirty_set.into_iter().collect();

    if removed.is_empty() && dirty.is_empty() {
        return Ok(());
    }

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for id in removed {
        tx.execute("DELETE FROM messages_fts WHERE thread_id = ?1", params![&id])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM messages_fts_meta WHERE thread_id = ?1",
            params![&id],
        )
        .map_err(|e| e.to_string())?;
    }

    for id in dirty {
        let row: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT slug, repo, stream_json, updated_at FROM threads WHERE id = ?1",
                params![&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some((slug, repo, stream_json, updated_at)) = row {
            index_thread_rows_in_tx(&tx, &id, &slug, &repo, &stream_json, &updated_at)?;
        }
    }

    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Public helper allowing `store` or commands to incrementally re-index a single thread.
pub fn index_thread_messages(data_dir: &Path, thread_id: &str) -> Result<usize, String> {
    let mut conn = open_db(data_dir)?;
    if !threads_table_exists(&conn)? {
        return Ok(0);
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let row: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT slug, repo, stream_json, updated_at FROM threads WHERE id = ?1",
            params![thread_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let count = if let Some((slug, repo, stream_json, updated_at)) = row {
        index_thread_rows_in_tx(&tx, thread_id, &slug, &repo, &stream_json, &updated_at)?
    } else {
        tx.execute(
            "DELETE FROM messages_fts WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM messages_fts_meta WHERE thread_id = ?1",
            params![thread_id],
        )
        .map_err(|e| e.to_string())?;
        0
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(count)
}

pub fn rebuild_message_search_index_in_dir(
    data_dir: &Path,
) -> Result<RebuildSearchIndexResult, String> {
    let started = Instant::now();
    let mut conn = open_db(data_dir)?;
    if !threads_table_exists(&conn)? {
        return Ok(RebuildSearchIndexResult {
            threads_indexed: 0,
            messages_indexed: 0,
            duration_ms: started.elapsed().as_millis() as u64,
        });
    }

    let mut thread_rows: Vec<(String, String, String, String, String)> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, slug, repo, stream_json, updated_at FROM threads")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            thread_rows.push(r.map_err(|e| e.to_string())?);
        }
    }

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM messages_fts", [])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM messages_fts_meta", [])
        .map_err(|e| e.to_string())?;

    let mut messages_indexed = 0usize;
    let threads_indexed = thread_rows.len();
    for (id, slug, repo, stream_json, updated_at) in thread_rows {
        messages_indexed +=
            index_thread_rows_in_tx(&tx, &id, &slug, &repo, &stream_json, &updated_at)?;
    }

    tx.commit().map_err(|e| e.to_string())?;
    Ok(RebuildSearchIndexResult {
        threads_indexed,
        messages_indexed,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

fn escape_like_term(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn build_highlighted_snippet(content: &str, needle: &str) -> String {
    let clean = content.replace(['\r', '\n'], " ");
    let lower_clean = clean.to_lowercase();
    let lower_needle = needle.to_lowercase();

    if let Some(byte_pos) = lower_clean.find(&lower_needle) {
        // Compute character boundaries safely for Unicode/CJK text.
        let prefix_chars = lower_clean[..byte_pos].chars().count();
        let needle_chars = needle.chars().count();
        let chars: Vec<char> = clean.chars().collect();
        let start = prefix_chars.saturating_sub(36);
        let end = (prefix_chars + needle_chars + 64).min(chars.len());
        let match_end = (prefix_chars + needle_chars).min(chars.len());

        let mut snippet = String::new();
        if start > 0 {
            snippet.push('…');
        }
        snippet.extend(&chars[start..prefix_chars.min(chars.len())]);
        snippet.push_str("<mark>");
        snippet.extend(&chars[prefix_chars.min(chars.len())..match_end]);
        snippet.push_str("</mark>");
        snippet.extend(&chars[match_end..end]);
        if end < chars.len() {
            snippet.push('…');
        }
        snippet
    } else {
        let truncated: String = clean.chars().take(120).collect();
        if clean.chars().count() > 120 {
            format!("{truncated}…")
        } else {
            truncated
        }
    }
}

fn run_fts_query(
    conn: &Connection,
    fts_expr: &str,
    repo_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<MessageSearchHit>, String> {
    let mut hits = Vec::new();
    let map_hit = |row: &rusqlite::Row<'_>| -> rusqlite::Result<MessageSearchHit> {
        let msg_idx: i64 = row.get(3)?;
        let raw_bm25: f64 = row.get(6)?;
        // SQLite FTS5 `bm25()` returns more negative numbers for stronger matches.
        let score = if raw_bm25.is_finite() {
            (-raw_bm25).max(0.0001)
        } else {
            0.0001
        };
        Ok(MessageSearchHit {
            thread_id: row.get(0)?,
            slug: row.get(1)?,
            repo: row.get(2)?,
            msg_index: msg_idx.max(0) as usize,
            role: row.get(4)?,
            snippet: row.get(5)?,
            score,
        })
    };

    if let Some(repo) = repo_filter {
        let mut stmt = conn
            .prepare(
                "SELECT
                    thread_id,
                    thread_slug,
                    repo_id,
                    CAST(msg_index AS INTEGER) AS msg_idx,
                    role,
                    snippet(messages_fts, 5, '<mark>', '</mark>', '…', 20) AS snip,
                    bm25(messages_fts, 0.0, 1.5, 0.0, 0.0, 0.0, 1.0) AS rank
                 FROM messages_fts
                 WHERE messages_fts MATCH ?1 AND repo_id = ?2
                 ORDER BY rank ASC
                 LIMIT ?3",
            )
            .map_err(|e| format!("failed preparing FTS5 repo search: {e}"))?;
        let rows = stmt
            .query_map(params![fts_expr, repo, limit as i64], map_hit)
            .map_err(|e| format!("FTS5 search failed: {e}"))?;
        for r in rows {
            hits.push(r.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT
                    thread_id,
                    thread_slug,
                    repo_id,
                    CAST(msg_index AS INTEGER) AS msg_idx,
                    role,
                    snippet(messages_fts, 5, '<mark>', '</mark>', '…', 20) AS snip,
                    bm25(messages_fts, 0.0, 1.5, 0.0, 0.0, 0.0, 1.0) AS rank
                 FROM messages_fts
                 WHERE messages_fts MATCH ?1
                 ORDER BY rank ASC
                 LIMIT ?2",
            )
            .map_err(|e| format!("failed preparing FTS5 search: {e}"))?;
        let rows = stmt
            .query_map(params![fts_expr, limit as i64], map_hit)
            .map_err(|e| format!("FTS5 search failed: {e}"))?;
        for r in rows {
            hits.push(r.map_err(|e| e.to_string())?);
        }
    }
    Ok(hits)
}

pub fn search_all_messages_in_dir(
    data_dir: &Path,
    query: &str,
    repo: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<MessageSearchHit>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let max_hits = limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);
    let repo_filter = repo
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

    let mut conn = open_db(data_dir)?;
    sync_changed_threads(&mut conn)?;

    let mut hits: Vec<MessageSearchHit> = Vec::new();
    let mut seen: HashSet<(String, usize)> = HashSet::new();

    if let Some(strict_expr) = build_safe_fts_query(trimmed, false) {
        for hit in run_fts_query(&conn, &strict_expr, repo_filter, max_hits)? {
            if seen.insert((hit.thread_id.clone(), hit.msg_index)) {
                hits.push(hit);
            }
        }
    }

    if hits.is_empty() {
        if let Some(relaxed_expr) = build_safe_fts_query(trimmed, true) {
            for hit in run_fts_query(&conn, &relaxed_expr, repo_filter, max_hits)? {
                if seen.insert((hit.thread_id.clone(), hit.msg_index)) {
                    hits.push(hit);
                }
            }
        }
    }

    // Substring fallback handles mid-token CJK substrings and punctuation symbols (e.g. `::`, `->`).
    let has_non_ascii_or_symbol = trimmed
        .chars()
        .any(|c| !c.is_ascii_alphanumeric() && !c.is_whitespace());
    if hits.len() < max_hits && (hits.is_empty() || has_non_ascii_or_symbol) {
        let like_pattern = format!("%{}%", escape_like_term(trimmed));
        let remaining = max_hits - hits.len();

        let fallback_rows: Vec<(String, String, String, i64, String, String)> =
            if let Some(r_filter) = repo_filter {
                let mut stmt = conn
                    .prepare(
                        "SELECT thread_id, thread_slug, repo_id, CAST(msg_index AS INTEGER), role, content
                         FROM messages_fts
                         WHERE repo_id = ?1
                           AND (content LIKE ?2 ESCAPE '\\' OR thread_slug LIKE ?2 ESCAPE '\\')
                         LIMIT ?3",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(
                        params![r_filter, &like_pattern, (remaining + seen.len()) as i64],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .map_err(|e| e.to_string())?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            } else {
                let mut stmt = conn
                    .prepare(
                        "SELECT thread_id, thread_slug, repo_id, CAST(msg_index AS INTEGER), role, content
                         FROM messages_fts
                         WHERE content LIKE ?1 ESCAPE '\\' OR thread_slug LIKE ?1 ESCAPE '\\'
                         LIMIT ?2",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(
                        params![&like_pattern, (remaining + seen.len()) as i64],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .map_err(|e| e.to_string())?;
                rows.collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            };

        for (thread_id, slug, repo_id, msg_idx, role, content) in fallback_rows {
            if hits.len() >= max_hits {
                break;
            }
            let idx = msg_idx.max(0) as usize;
            if seen.insert((thread_id.clone(), idx)) {
                hits.push(MessageSearchHit {
                    thread_id,
                    slug,
                    repo: repo_id,
                    role,
                    msg_index: idx,
                    snippet: build_highlighted_snippet(&content, trimmed),
                    score: 0.00005,
                });
            }
        }
    }

    Ok(hits)
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn rebuild_message_search_index(
    state: State<'_, AppState>,
) -> Result<RebuildSearchIndexResult, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || rebuild_message_search_index_in_dir(&data_dir))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn search_all_messages(
    state: State<'_, AppState>,
    query: String,
    repo: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<MessageSearchHit>, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        search_all_messages_in_dir(&data_dir, &query, repo.as_deref(), limit)
    })
    .await
    .map_err(|e| e.to_string())?
}

/* =========================================================================
 * 2. Thread Pin / Archive Flags (`thread_flags`)
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadFlagsRecord {
    pub thread_id: String,
    pub pinned: bool,
    pub archived: bool,
    pub updated_at: String,
}

pub fn set_thread_flags_in_dir(
    data_dir: &Path,
    thread_id: &str,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Result<ThreadFlagsRecord, String> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Err("thread_id must not be empty".to_string());
    }

    let conn = open_db(data_dir)?;
    let existing: Option<(bool, bool)> = conn
        .query_row(
            "SELECT pinned, archived FROM thread_flags WHERE thread_id = ?1",
            params![tid],
            |row| Ok((row.get::<_, i64>(0)? != 0, row.get::<_, i64>(1)? != 0)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let (cur_pinned, cur_archived) = existing.unwrap_or((false, false));
    let next_pinned = pinned.unwrap_or(cur_pinned);
    let next_archived = archived.unwrap_or(cur_archived);
    let updated_at = chrono::Utc::now().to_rfc3339();

    conn.execute(
        r#"
        INSERT INTO thread_flags (thread_id, pinned, archived, updated_at)
        VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(thread_id) DO UPDATE SET
            pinned = excluded.pinned,
            archived = excluded.archived,
            updated_at = excluded.updated_at
        "#,
        params![
            tid,
            if next_pinned { 1i64 } else { 0i64 },
            if next_archived { 1i64 } else { 0i64 },
            &updated_at,
        ],
    )
    .map_err(|e| format!("failed to persist thread flags: {e}"))?;

    Ok(ThreadFlagsRecord {
        thread_id: tid.to_string(),
        pinned: next_pinned,
        archived: next_archived,
        updated_at,
    })
}

pub fn list_thread_flags_in_dir(data_dir: &Path) -> Result<Vec<ThreadFlagsRecord>, String> {
    let conn = open_db(data_dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT thread_id, pinned, archived, updated_at
             FROM thread_flags
             ORDER BY pinned DESC, updated_at DESC, thread_id ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ThreadFlagsRecord {
                thread_id: row.get(0)?,
                pinned: row.get::<_, i64>(1)? != 0,
                archived: row.get::<_, i64>(2)? != 0,
                updated_at: row.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn set_thread_flags(
    state: State<'_, AppState>,
    thread_id: String,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Result<ThreadFlagsRecord, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        set_thread_flags_in_dir(&data_dir, &thread_id, pinned, archived)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn list_thread_flags(
    state: State<'_, AppState>,
) -> Result<Vec<ThreadFlagsRecord>, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || list_thread_flags_in_dir(&data_dir))
        .await
        .map_err(|e| e.to_string())?
}

/* =========================================================================
 * 3. Conversation Document Export (`markdown` | `json`)
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedThreadDocument {
    pub thread_id: String,
    pub slug: String,
    pub repo: String,
    /// `"markdown"` | `"json"`
    pub format: String,
    pub filename: String,
    pub mime_type: String,
    pub content: String,
    pub message_count: usize,
    pub exported_at: String,
}

struct ThreadExportRow {
    id: String,
    slug: String,
    repo: String,
    project_state: String,
    branch_name: Option<String>,
    worktree_path: Option<String>,
    acp_engine: Option<String>,
    pr_number: Option<i64>,
    pr_url: Option<String>,
    swarm_goal: Option<String>,
    swarm_board_json: String,
    artifacts_json: String,
    files_json: String,
    notes_json: String,
    stream_json: String,
    created_at: String,
    updated_at: String,
}

fn sanitize_filename_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "thread".to_string()
    } else {
        trimmed.chars().take(60).collect()
    }
}

fn render_markdown_export(
    thread: &ThreadExportRow,
    pinned: bool,
    archived: bool,
    exported_at: &str,
) -> (String, usize) {
    let mut md = String::new();
    md.push_str(&format!("# {}\n\n", thread.slug));

    md.push_str("## Metadata\n\n");
    md.push_str(&format!("- **Thread ID**: `{}`\n", thread.id));
    md.push_str(&format!("- **Repository**: `{}`\n", thread.repo));
    md.push_str(&format!("- **State**: `{}`\n", thread.project_state));
    if let Some(engine) = thread.acp_engine.as_deref().filter(|s| !s.is_empty()) {
        md.push_str(&format!("- **Engine**: `{engine}`\n"));
    }
    if let Some(branch) = thread.branch_name.as_deref().filter(|s| !s.is_empty()) {
        md.push_str(&format!("- **Branch**: `{branch}`\n"));
    }
    if let Some(pr_num) = thread.pr_number {
        if let Some(pr_url) = thread.pr_url.as_deref().filter(|s| !s.is_empty()) {
            md.push_str(&format!("- **Pull Request**: [#{pr_num}]({pr_url})\n"));
        } else {
            md.push_str(&format!("- **Pull Request**: #{pr_num}\n"));
        }
    }
    if pinned || archived {
        let mut flags = Vec::new();
        if pinned {
            flags.push("pinned");
        }
        if archived {
            flags.push("archived");
        }
        md.push_str(&format!("- **Flags**: {}\n", flags.join(", ")));
    }
    md.push_str(&format!("- **Created**: {}\n", thread.created_at));
    md.push_str(&format!("- **Updated**: {}\n", thread.updated_at));
    md.push_str(&format!("- **Exported**: {exported_at}\n\n"));

    if let Some(goal) = thread.swarm_goal.as_deref().filter(|s| !s.trim().is_empty()) {
        md.push_str("## Swarm Goal\n\n");
        md.push_str(goal.trim());
        md.push_str("\n\n");
    }

    md.push_str("## Conversation\n\n");
    let raw_items: Vec<Value> = serde_json::from_str(&thread.stream_json).unwrap_or_default();

    let mut visible_idx = 0usize;
    for val in raw_items {
        if let Ok(item) = serde_json::from_value::<StreamItem>(val.clone()) {
            match item {
                StreamItem::User {
                    time,
                    text,
                    mention,
                    attachments,
                    ..
                } => {
                    visible_idx += 1;
                    md.push_str(&format!("### {}. User ({})\n\n", visible_idx, time));
                    if let Some(m) = mention.filter(|s| !s.trim().is_empty()) {
                        md.push_str(&format!("> Mention: `@{m}`\n\n"));
                    }
                    md.push_str(text.trim());
                    md.push_str("\n\n");
                    if !attachments.is_empty() {
                        md.push_str("**Attachments:**\n");
                        for att in attachments {
                            md.push_str(&format!("- `{}` ({})\n", att.name, att.kind));
                        }
                        md.push('\n');
                    }
                }
                StreamItem::Assistant {
                    engine,
                    author,
                    badge,
                    time,
                    text,
                    thought,
                    thought_sec,
                    tool_calls,
                    metrics,
                    ..
                } => {
                    let clean_text = crate::acp::sanitize::sanitize_assistant_text(&text);
                    let trimmed_text = clean_text.trim();
                    let clean_thought = thought
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let clean_tools = tool_calls.as_deref().filter(|v| !v.is_empty());
                    if trimmed_text.is_empty() && clean_thought.is_none() && clean_tools.is_none() {
                        continue;
                    }
                    visible_idx += 1;
                    let who = author
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| engine.display_name());
                    let badge_suffix = badge
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(|b| format!(" [{b}]"))
                        .unwrap_or_default();
                    md.push_str(&format!(
                        "### {}. Assistant — {}{} ({})\n\n",
                        visible_idx,
                        who,
                        badge_suffix,
                        time
                    ));
                    if let Some(th) = clean_thought {
                        let label = match thought_sec {
                            Some(sec) => format!("Thinking ({sec}s)"),
                            None => "Thinking".to_string(),
                        };
                        md.push_str(&format!(
                            "<details>\n<summary>{label}</summary>\n\n{}\n\n</details>\n\n",
                            th
                        ));
                    }
                    if let Some(calls) = clean_tools {
                        md.push_str("**Tools:**\n");
                        for tc in calls {
                            let target = tc
                                .target
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| format!(" `{s}`"))
                                .unwrap_or_default();
                            let summary = tc
                                .summary
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| format!(" — {s}"))
                                .unwrap_or_default();
                            md.push_str(&format!(
                                "- `{}`{} ({}){}\n",
                                tc.tool_name, target, tc.status, summary
                            ));
                        }
                        md.push('\n');
                    }
                    if !trimmed_text.is_empty() {
                        md.push_str(trimmed_text);
                        md.push_str("\n\n");
                    }
                    if let Some(m) = metrics {
                        let mut parts = Vec::new();
                        if let Some(model) = m.model.as_deref().filter(|s| !s.is_empty()) {
                            parts.push(format!("model={model}"));
                        }
                        if let Some(tok) = m.total_tokens {
                            parts.push(format!("tokens={tok}"));
                        }
                        if let Some(ttft) = m.ttft_ms {
                            parts.push(format!("ttft={ttft}ms"));
                        }
                        if let Some(tps) = m.tps {
                            parts.push(format!("tps={tps:.1}"));
                        }
                        if !parts.is_empty() {
                            md.push_str(&format!("_Metrics: {}_\n\n", parts.join(" · ")));
                        }
                    }
                }
                StreamItem::PlanProposal {
                    title,
                    summary,
                    suggested_slug,
                    launched,
                    ..
                } => {
                    visible_idx += 1;
                    let status = if launched { "launched" } else { "proposed" };
                    md.push_str(&format!(
                        "### {}. Plan Proposal — {} ({})\n\n",
                        visible_idx,
                        title,
                        status
                    ));
                    md.push_str(&format!("Suggested slug: `{suggested_slug}`\n\n"));
                    md.push_str(summary.trim());
                    md.push_str("\n\n");
                }
                StreamItem::AutoSummary {
                    headline,
                    duration,
                    steps,
                    ..
                } => {
                    visible_idx += 1;
                    md.push_str(&format!(
                        "### {}. Auto Summary — {} ({})\n\n",
                        visible_idx,
                        headline,
                        duration
                    ));
                    for step in steps {
                        md.push_str(&format!(
                            "- `[{}]` {} ({})\n",
                            step.tag, step.summary, step.time
                        ));
                    }
                    md.push('\n');
                }
                StreamItem::Deliverable {
                    time,
                    text,
                    files_count,
                    add,
                    del,
                    tests_summary,
                    ..
                } => {
                    visible_idx += 1;
                    md.push_str(&format!("### {}. Deliverable ({})\n\n", visible_idx, time));
                    md.push_str(text.trim());
                    md.push_str(&format!(
                        "\n\n> Files: {files_count} · +{add} / -{del} · Tests: {tests_summary}\n\n"
                    ));
                }
                StreamItem::ProductDecision {
                    title,
                    options,
                    resolved,
                    ..
                } => {
                    visible_idx += 1;
                    md.push_str(&format!("### {}. Decision — {}\n\n", visible_idx, title));
                    for opt in options {
                        let mark = if resolved.as_deref() == Some(opt.id.as_str()) {
                            "[x]"
                        } else {
                            "[ ]"
                        };
                        md.push_str(&format!("- {mark} {}\n", opt.label));
                    }
                    md.push('\n');
                }
                StreamItem::DelegationCard {
                    role,
                    slug,
                    engine,
                    status,
                    summary,
                    question,
                    time,
                    ..
                } => {
                    visible_idx += 1;
                    md.push_str(&format!(
                        "### {}. Subagent Delegation — {} ({}, {}, {}) [{}]\n\n",
                        visible_idx,
                        slug,
                        role,
                        engine.display_name(),
                        status,
                        time
                    ));
                    if !summary.trim().is_empty() {
                        md.push_str(summary.trim());
                        md.push_str("\n\n");
                    }
                    if let Some(q) = question.filter(|s| !s.trim().is_empty()) {
                        md.push_str(&format!("> Pending Question: {q}\n\n"));
                    }
                }
            }
        } else if let Some(obj) = val.as_object() {
            visible_idx += 1;
            let kind = obj
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("message");
            let text = obj
                .get("text")
                .or_else(|| obj.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("");
            md.push_str(&format!(
                "### {}. {}\n\n{}\n\n",
                visible_idx,
                kind,
                text.trim()
            ));
        }
    }

    if visible_idx == 0 {
        md.push_str("_No messages in this thread._\n\n");
    }

    let artifacts: Vec<LivingArtifact> =
        serde_json::from_str(&thread.artifacts_json).unwrap_or_default();
    if !artifacts.is_empty() {
        md.push_str("## Artifacts\n\n");
        for art in artifacts {
            md.push_str(&format!(
                "- **{}** (`{}`, v{}) — {}\n",
                art.title, art.kind, art.version, art.badge
            ));
        }
        md.push('\n');
    }

    let files: Vec<DiffFile> = serde_json::from_str(&thread.files_json).unwrap_or_default();
    if !files.is_empty() {
        md.push_str("## Changed Files\n\n");
        for f in files {
            md.push_str(&format!("- `{}` (+{} / -{})\n", f.path, f.add, f.del));
        }
        md.push('\n');
    }

    (md, visible_idx)
}

pub fn export_thread_document_in_dir(
    data_dir: &Path,
    thread_id: &str,
    format: &str,
) -> Result<ExportedThreadDocument, String> {
    let tid = thread_id.trim();
    if tid.is_empty() {
        return Err("thread_id must not be empty".to_string());
    }

    let canonical_format = match format.trim().to_ascii_lowercase().as_str() {
        "markdown" | "md" => "markdown",
        "json" => "json",
        other => {
            return Err(format!(
                "unsupported export format '{other}': expected 'markdown' or 'json'"
            ));
        }
    };

    let conn = open_db(data_dir)?;
    if !threads_table_exists(&conn)? {
        return Err(format!("thread '{tid}' not found"));
    }

    let thread = conn
        .query_row(
            r#"
            SELECT id, slug, repo, project_state, branch_name, worktree_path, acp_engine,
                   pr_number, pr_url, swarm_goal, swarm_board_json, artifacts_json,
                   files_json, notes_json, stream_json, created_at, updated_at
            FROM threads
            WHERE id = ?1
            "#,
            params![tid],
            |row| {
                Ok(ThreadExportRow {
                    id: row.get(0)?,
                    slug: row.get(1)?,
                    repo: row.get(2)?,
                    project_state: row.get(3)?,
                    branch_name: row.get(4)?,
                    worktree_path: row.get(5)?,
                    acp_engine: row.get(6)?,
                    pr_number: row.get(7)?,
                    pr_url: row.get(8)?,
                    swarm_goal: row.get(9)?,
                    swarm_board_json: row.get(10)?,
                    artifacts_json: row.get(11)?,
                    files_json: row.get(12)?,
                    notes_json: row.get(13)?,
                    stream_json: row.get(14)?,
                    created_at: row.get(15)?,
                    updated_at: row.get(16)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("failed to query thread '{tid}': {e}"))?
        .ok_or_else(|| format!("thread '{tid}' not found"))?;

    let (pinned, archived) = conn
        .query_row(
            "SELECT pinned, archived FROM thread_flags WHERE thread_id = ?1",
            params![tid],
            |row| Ok((row.get::<_, i64>(0)? != 0, row.get::<_, i64>(1)? != 0)),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or((false, false));

    let now = chrono::Utc::now();
    let exported_at = now.to_rfc3339();
    let date_stamp = now.format("%Y%m%d");
    let safe_slug = sanitize_filename_segment(&thread.slug);

    if canonical_format == "markdown" {
        let (content, message_count) =
            render_markdown_export(&thread, pinned, archived, &exported_at);
        Ok(ExportedThreadDocument {
            thread_id: thread.id,
            slug: thread.slug,
            repo: thread.repo,
            format: "markdown".to_string(),
            filename: format!("keel-{safe_slug}-{date_stamp}.md"),
            mime_type: "text/markdown; charset=utf-8".to_string(),
            content,
            message_count,
            exported_at,
        })
    } else {
        let raw_messages: Vec<Value> =
            serde_json::from_str(&thread.stream_json).unwrap_or_default();
        let mut clean_messages: Vec<Value> = Vec::with_capacity(raw_messages.len());
        for val in raw_messages {
            if let Ok(mut item) = serde_json::from_value::<StreamItem>(val.clone()) {
                if let StreamItem::Assistant {
                    ref mut text,
                    ref thought,
                    ref tool_calls,
                    ref artifact_id,
                    ref artifact_ids,
                    ref memory_refs,
                    ref memory_write,
                    ..
                } = item
                {
                    *text = crate::acp::sanitize::sanitize_assistant_text(text);
                    let is_empty_ghost = text.trim().is_empty()
                        && thought.as_deref().is_none_or(|s| s.trim().is_empty())
                        && tool_calls.as_ref().is_none_or(Vec::is_empty)
                        && artifact_id.as_deref().is_none_or(|s| s.trim().is_empty())
                        && artifact_ids.as_ref().is_none_or(Vec::is_empty)
                        && memory_refs.as_ref().is_none_or(Vec::is_empty)
                        && memory_write.as_ref().is_none_or(|m| m.undone);
                    if is_empty_ghost {
                        continue;
                    }
                    if let Ok(serialized) = serde_json::to_value(&item) {
                        clean_messages.push(serialized);
                        continue;
                    }
                }
            }
            clean_messages.push(val);
        }
        let message_count = clean_messages.len();
        let messages = Value::Array(clean_messages);
        let artifacts: Value =
            serde_json::from_str(&thread.artifacts_json).unwrap_or_else(|_| json!([]));
        let files: Value = serde_json::from_str(&thread.files_json).unwrap_or_else(|_| json!([]));
        let notes: Value = serde_json::from_str(&thread.notes_json).unwrap_or_else(|_| json!([]));
        let swarm_board: Value =
            serde_json::from_str(&thread.swarm_board_json).unwrap_or_else(|_| json!([]));

        let doc = json!({
            "schemaVersion": 1,
            "exportedAt": exported_at,
            "thread": {
                "id": thread.id,
                "slug": thread.slug,
                "repo": thread.repo,
                "projectState": thread.project_state,
                "engine": thread.acp_engine,
                "branchName": thread.branch_name,
                "worktreePath": thread.worktree_path,
                "prNumber": thread.pr_number,
                "prUrl": thread.pr_url,
                "swarmGoal": thread.swarm_goal,
                "pinned": pinned,
                "archived": archived,
                "createdAt": thread.created_at,
                "updatedAt": thread.updated_at,
            },
            "messages": messages,
            "artifacts": artifacts,
            "files": files,
            "notes": notes,
            "swarmBoard": swarm_board,
        });

        let content = serde_json::to_string_pretty(&doc)
            .map_err(|e| format!("failed serializing JSON export: {e}"))?;

        Ok(ExportedThreadDocument {
            thread_id: thread.id,
            slug: thread.slug,
            repo: thread.repo,
            format: "json".to_string(),
            filename: format!("keel-{safe_slug}-{date_stamp}.json"),
            mime_type: "application/json; charset=utf-8".to_string(),
            content,
            message_count,
            exported_at,
        })
    }
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn export_thread_document(
    state: State<'_, AppState>,
    thread_id: String,
    format: String,
) -> Result<ExportedThreadDocument, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        export_thread_document_in_dir(&data_dir, &thread_id, &format)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{EngineId, TurnMetrics};
    use tempfile::TempDir;

    fn seed_test_threads(dir: &Path) {
        let db_path = dir.join("keel.db");
        let conn = Connection::open(&db_path).expect("open db");
        crate::store::schema::init_schema(&conn).expect("init schema");

        let stream_a = serde_json::to_string(&vec![
            StreamItem::User {
                id: "m1".to_string(),
                time: "10:00".to_string(),
                text: "Investigate tokio mutex contention in SQLite WAL checkpoint".to_string(),
                mention: None,
                attachments: vec![],
            },
            StreamItem::Assistant {
                id: "m2".to_string(),
                engine: EngineId::Claude,
                author: Some("Claude Code".to_string()),
                badge: Some("backend".to_string()),
                time: "10:01".to_string(),
                text: "Tokio async tasks should offload blocking SQLite WAL queries via spawn_blocking. Tokio runtime stalls disappear when WAL busy_timeout is set alongside tokio spawn_blocking.".to_string(),
                thought: Some("Checked WAL pragma and tokio runtime behavior.".to_string()),
                thought_sec: Some(3),
                tool_calls: None,
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: Some(TurnMetrics {
                    ttft_ms: Some(420),
                    duration_ms: Some(1800),
                    tps: Some(55.4),
                    total_tokens: Some(1240),
                    model: Some("claude-sonnet-4".to_string()),
                    ..Default::default()
                }),
            },
        ])
        .unwrap();

        let stream_b = serde_json::to_string(&vec![
            StreamItem::User {
                id: "b1".to_string(),
                time: "11:00".to_string(),
                text: "Minor mention of tokio version bump in Cargo.toml".to_string(),
                mention: None,
                attachments: vec![],
            },
            StreamItem::Assistant {
                id: "b2".to_string(),
                engine: EngineId::Agy,
                author: None,
                badge: None,
                time: "11:02".to_string(),
                text: "已排查数据库连接超时问题并修复重试策略。".to_string(),
                thought: None,
                thought_sec: None,
                tool_calls: None,
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: None,
            },
        ])
        .unwrap();

        let stream_c = serde_json::to_string(&vec![StreamItem::User {
            id: "c1".to_string(),
            time: "12:00".to_string(),
            text: "Design Geist light theme tokens and sidebar spacing".to_string(),
            mention: None,
            attachments: vec![],
        }])
        .unwrap();

        for (id, slug, repo, stream, upd) in [
            (
                "thread-wal",
                "fix-tokio-wal-contention",
                "keel",
                stream_a,
                "2026-12-11T10:05:00Z",
            ),
            (
                "thread-deps",
                "bump-dependencies",
                "other-repo",
                stream_b,
                "2026-12-11T11:05:00Z",
            ),
            (
                "thread-ui",
                "geist-theme-polish",
                "keel",
                stream_c,
                "2026-12-11T12:05:00Z",
            ),
        ] {
            conn.execute(
                r#"
                INSERT INTO threads (
                    id, slug, repo, project_state, ambient, acp_engine, branch_name,
                    stream_json, created_at, updated_at
                )
                VALUES (?1, ?2, ?3, 'chat', 'emerald', 'CLAUDE', 'feat/wal-fix', ?4, ?5, ?5)
                "#,
                params![id, slug, repo, stream, upd],
            )
            .expect("insert thread");
        }
    }

    #[test]
    fn test_fts5_rebuild_ranking_repo_filter_and_cjk_search() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();
        seed_test_threads(dir);

        let rebuild = rebuild_message_search_index_in_dir(dir).expect("rebuild FTS5 index");
        assert_eq!(rebuild.threads_indexed, 3);
        assert_eq!(rebuild.messages_indexed, 5);

        // BM25 ranking: `thread-wal` (slug + repeated tokio hits) must rank above `thread-deps`
        let hits = search_all_messages_in_dir(dir, "tokio", None, Some(10)).expect("search tokio");
        assert!(hits.len() >= 2);
        assert_eq!(hits[0].thread_id, "thread-wal");
        assert!(hits[0].snippet.contains("<mark>"));
        assert!(hits[0].score >= hits.last().unwrap().score);

        // Repo filter restricts hits to only matching repo
        let keel_only =
            search_all_messages_in_dir(dir, "tokio", Some("keel"), Some(10)).expect("repo search");
        assert!(!keel_only.is_empty());
        assert!(keel_only.iter().all(|h| h.repo == "keel"));

        // CJK mid-sentence substring query works cleanly
        let cjk_hits =
            search_all_messages_in_dir(dir, "连接超时", None, Some(10)).expect("cjk search");
        assert_eq!(cjk_hits.len(), 1);
        assert_eq!(cjk_hits[0].thread_id, "thread-deps");
        assert_eq!(cjk_hits[0].msg_index, 1);
        assert!(cjk_hits[0].snippet.contains("<mark>连接超时</mark>"));

        // Special FTS5 syntax characters never trigger SQLite errors
        let safe = search_all_messages_in_dir(dir, "\"tokio\": (WAL) OR -foo*", None, Some(10))
            .expect("safe FTS5 query");
        assert!(!safe.is_empty());
    }

    #[test]
    fn test_thread_flags_and_markdown_json_export() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();
        seed_test_threads(dir);

        // Pin thread, then archive without losing pin state
        let f1 = set_thread_flags_in_dir(dir, "thread-wal", Some(true), None).expect("pin thread");
        assert!(f1.pinned);
        assert!(!f1.archived);

        let f2 =
            set_thread_flags_in_dir(dir, "thread-wal", None, Some(true)).expect("archive thread");
        assert!(f2.pinned);
        assert!(f2.archived);

        let flags = list_thread_flags_in_dir(dir).expect("list flags");
        assert_eq!(flags.len(), 1);
        assert_eq!(flags[0].thread_id, "thread-wal");

        // Markdown export
        let md_doc =
            export_thread_document_in_dir(dir, "thread-wal", "markdown").expect("export md");
        assert_eq!(md_doc.format, "markdown");
        assert_eq!(md_doc.message_count, 2);
        assert!(md_doc.filename.ends_with(".md"));
        assert!(md_doc.content.contains("# fix-tokio-wal-contention"));
        assert!(md_doc.content.contains("Claude Code"));
        assert!(md_doc.content.contains("<summary>Thinking (3s)</summary>"));
        assert!(md_doc.content.contains("model=claude-sonnet-4"));
        assert!(md_doc.content.contains("pinned, archived"));

        // JSON export
        let json_doc =
            export_thread_document_in_dir(dir, "thread-wal", "json").expect("export json");
        assert_eq!(json_doc.format, "json");
        assert!(json_doc.filename.ends_with(".json"));
        let parsed: Value = serde_json::from_str(&json_doc.content).expect("valid export JSON");
        assert_eq!(parsed["schemaVersion"], 1);
        assert_eq!(parsed["thread"]["id"], "thread-wal");
        assert_eq!(parsed["thread"]["pinned"], true);
        assert_eq!(parsed["thread"]["archived"], true);
        assert_eq!(parsed["messages"].as_array().unwrap().len(), 2);

        // Invalid format rejected
        assert!(export_thread_document_in_dir(dir, "thread-wal", "pdf").is_err());
    }

    #[test]
    fn test_legacy_empty_turn_placeholder_stripped_in_export_and_fts5() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();
        let db_path = dir.join("keel.db");
        let conn = Connection::open(&db_path).expect("open db");
        crate::store::schema::init_schema(&conn).expect("init schema");

        let stream = serde_json::to_string(&vec![
            StreamItem::User {
                id: "u1".to_string(),
                time: "10:40".to_string(),
                text: "另外，把原生keel砍了。".to_string(),
                mention: None,
                attachments: vec![],
            },
            StreamItem::Assistant {
                id: "a-tool-legacy".to_string(),
                engine: EngineId::Agy,
                author: Some("研发主管".to_string()),
                badge: None,
                time: "10:41".to_string(),
                text: "（本轮未返回文本内容）".to_string(),
                thought: Some("先派发子任务并等待结果".to_string()),
                thought_sec: Some(20),
                tool_calls: Some(vec![crate::types::ToolCallSummary {
                    id: "tc-1".to_string(),
                    tool_name: "delegate_task".to_string(),
                    target: Some("@release".to_string()),
                    status: "done".to_string(),
                    summary: Some("dispatched".to_string()),
                    duration_ms: None,
                    time: Some("10:41:00".to_string()),
                }]),
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: None,
            },
            StreamItem::Assistant {
                id: "a-ghost-legacy".to_string(),
                engine: EngineId::Agy,
                author: Some("研发主管".to_string()),
                badge: None,
                time: "10:42".to_string(),
                text: "（本轮未返回文本内容）".to_string(),
                thought: None,
                thought_sec: None,
                tool_calls: None,
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: None,
            },
            StreamItem::Assistant {
                id: "a-prose".to_string(),
                engine: EngineId::Agy,
                author: Some("研发主管".to_string()),
                badge: None,
                time: "10:43".to_string(),
                text: "已移除「（本轮未返回文本内容）」占位文案。".to_string(),
                thought: None,
                thought_sec: None,
                tool_calls: None,
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: None,
            },
        ])
        .unwrap();

        conn.execute(
            "INSERT INTO threads (id, slug, repo, project_state, ambient, selected_worker_id, active_file_idx, tests_label, tests_log, stream_json, artifacts_json, workers_json, files_json, notes_json, created_at, updated_at)
             VALUES (?1, 'empty-turn-export', 'keel', 'chat', 'emerald', '', 0, '—', '', ?2, '[]', '[]', '[]', '[]', '2026-12-22T10:40:00Z', '2026-12-22T10:43:00Z')",
            params!["thread-empty-turn", stream],
        )
        .unwrap();
        drop(conn);

        // Markdown export omits legacy placeholder & ghost turn, preserves tools/thought and prose
        let md_doc =
            export_thread_document_in_dir(dir, "thread-empty-turn", "markdown").expect("export md");
        assert_eq!(md_doc.message_count, 3, "message_count must reflect visible exported turns");
        assert!(md_doc.content.contains("### 1. User"));
        assert!(md_doc.content.contains("### 2. Assistant"));
        assert!(md_doc.content.contains("<summary>Thinking (20s)</summary>"));
        assert!(md_doc.content.contains("`delegate_task` `@release` (done)"));
        assert!(md_doc.content.contains("### 3. Assistant"));
        assert!(!md_doc.content.contains("### 4."));
        assert!(md_doc.content.contains("已移除「（本轮未返回文本内容）」占位文案。"));
        assert!(
            !md_doc.content.contains("\n（本轮未返回文本内容）\n"),
            "legacy placeholder line must not appear in markdown export: {}",
            md_doc.content
        );

        // JSON export also strips legacy placeholder and drops ghost assistant row
        let json_doc =
            export_thread_document_in_dir(dir, "thread-empty-turn", "json").expect("export json");
        assert_eq!(json_doc.message_count, 3);
        let parsed: Value = serde_json::from_str(&json_doc.content).expect("valid json");
        let msgs = parsed["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[1]["id"], "a-tool-legacy");
        assert_eq!(msgs[1]["text"], "");
        assert_eq!(msgs[2]["id"], "a-prose");

        // Simulate pre-upgrade stale FTS5 index with unchanged updated_at -> auto self-heal on search!
        {
            let c = open_db(dir).expect("open db");
            c.execute(
                "INSERT INTO messages_fts (thread_id, thread_slug, repo_id, msg_index, role, content) VALUES ('thread-empty-turn', 'empty-turn-export', 'keel', '1', 'assistant', '（本轮未返回文本内容）')",
                [],
            )
            .unwrap();
            c.execute(
                "INSERT INTO messages_fts_meta (thread_id, updated_at) VALUES ('thread-empty-turn', '2026-12-22T10:43:00Z')",
                [],
            )
            .unwrap();
        }

        // Incremental search self-heals stale legacy placeholder rows automatically
        let hits = search_all_messages_in_dir(dir, "本轮未返回文本内容", None, Some(10))
            .expect("search placeholder phrase");
        assert_eq!(hits.len(), 1, "only real prose turn should match after FTS5 self-heal");
        assert_eq!(hits[0].msg_index, 3);
        let thought_hits = search_all_messages_in_dir(dir, "派发子任务", None, Some(10))
            .expect("search thought fallback");
        assert_eq!(thought_hits.len(), 1);
        assert_eq!(thought_hits[0].msg_index, 1);
    }
}

use crate::commands::plan_qa::{
    StructuredQuestionAnswer, StructuredQuestionItem, StructuredQuestionSet,
};
use crate::store::Store;
use crate::types::{
    AddBotTodoActivityParams, BotTodoActivity, BotTodoCreateOutcome, BotTodoDeliverableLink,
    BotTodoDeliverablePayload, BotTodoDetail, BotTodoRecord, CreateBotTodoParams,
    DeleteBotTodoResponse, EngineId, LinkedSubtaskBrief, ListBotTodosParams,
    MarkBotTodoDeliverableReadResponse, UpdateBotTodoParams,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{Duration, SecondsFormat, Utc};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const META_BOT_TODO_LAST_SEQ: &str = "bot_todo_last_seq";
const MAX_TITLE_CHARS: usize = 200;
const MAX_AC_CHARS: usize = 8000;
const MAX_BODY_CHARS: usize = 8000;
const DEFAULT_LIST_LIMIT: usize = 50;
const MAX_LIST_LIMIT: usize = 200;
const DETAIL_ACTIVITY_LIMIT: usize = 100;
const DEDUP_WINDOW_SECS: i64 = 60;

#[derive(Debug, Clone)]
enum TodoRef {
    Seq(i64),
    Id(String),
}

fn now_utc_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

/// Strip leading `#123` prefixes (and following whitespace/punctuation separators) so titles
/// never double-render `#7 #7 ...`. Mid-string `#123` references (e.g. `PR #7`) are preserved.
pub fn normalize_todo_title(raw: &str) -> Result<String> {
    let mut s = raw.trim();
    loop {
        if let Some(rest) = s.strip_prefix('#') {
            let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_len > 0 {
                let after_digits = &rest[digits_len..];
                let trimmed_sep = after_digits.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, ':' | '：' | '.' | '-' | '—' | '·')
                });
                s = trimmed_sep;
                continue;
            }
        }
        break;
    }
    let clean = truncate_chars(s, MAX_TITLE_CHARS);
    if clean.is_empty() {
        bail!("事项标题不能为空");
    }
    Ok(clean)
}

pub fn normalize_todo_status(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "todo" | "pending" | "open" => Ok("todo"),
        "in_progress" | "in-progress" | "working" | "running" => Ok("in_progress"),
        "waiting" | "blocked" | "waiting_reply" => Ok("waiting"),
        "done" | "completed" | "closed" => Ok("done"),
        "cancelled" | "canceled" => Ok("cancelled"),
        other => bail!(
            "不支持的事项状态 `{other}`（可选：todo / in_progress / waiting / done / cancelled）"
        ),
    }
}

pub fn normalize_todo_priority(raw: Option<&str>) -> Result<Option<String>> {
    let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match val.to_ascii_uppercase().as_str() {
        "P0" => Ok(Some("P0".to_string())),
        "P1" => Ok(Some("P1".to_string())),
        "P2" => Ok(Some("P2".to_string())),
        "P3" => Ok(Some("P3".to_string())),
        other => bail!("不支持的优先级 `{other}`（可选：P0 / P1 / P2 / P3）"),
    }
}

fn normalize_actor_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "user" => "user",
        "system" => "system",
        _ => "bot",
    }
}

fn normalize_activity_kind(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "created" => Ok("created"),
        "status_changed" => Ok("status_changed"),
        "delegated" => Ok("delegated"),
        "subtask_settled" => Ok("subtask_settled"),
        "question_asked" => Ok("question_asked"),
        "question_answered" => Ok("question_answered"),
        "comment" => Ok("comment"),
        "reassigned" => Ok("reassigned"),
        other => bail!("不支持的活动类型 `{other}`"),
    }
}

fn is_closed_status(status: &str) -> bool {
    matches!(status, "done" | "cancelled")
}

fn parse_todo_ref(raw: &str) -> Result<TodoRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("todo_ref 不能为空");
    }
    let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
    if !stripped.is_empty() && stripped.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(seq) = stripped.parse::<i64>() {
            if seq > 0 {
                return Ok(TodoRef::Seq(seq));
            }
        }
    }
    Ok(TodoRef::Id(trimmed.to_string()))
}

const MAX_DELIVERABLE_LINKS: usize = 8;
const MAX_WAITING_NOTE_CHARS: usize = 200;

fn row_to_todo_base(row: &rusqlite::Row<'_>) -> rusqlite::Result<BotTodoRecord> {
    let deliverable_json: Option<String> = row.get(20).ok().flatten();
    let deliverable: Option<BotTodoDeliverablePayload> = deliverable_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    Ok(BotTodoRecord {
        id: row.get(0)?,
        seq: row.get(1)?,
        bot_id: row.get(2)?,
        bot_handle: row.get(3)?,
        bot_name: row.get(4)?,
        thread_id: row.get(5)?,
        thread_title: None,
        repo_id: row.get(6)?,
        child_thread_id: row.get(7)?,
        linked_subtasks: Vec::new(),
        question_set_id: row.get(8)?,
        has_pending_decision: false,
        title: row.get(9)?,
        acceptance_criteria: row.get(10)?,
        status: row.get(11)?,
        priority: row.get(12)?,
        resolution_summary: row.get(13)?,
        created_by: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        closed_at: row.get(17)?,
        firewall_tainted: row.get::<_, i64>(18).unwrap_or(0) != 0,
        deliverable_unread: row.get::<_, i64>(19).unwrap_or(0) != 0,
        deliverable,
        version: row.get::<_, i64>(21).unwrap_or(1).max(1),
        dedup_key: row.get(22).ok().flatten(),
        waiting_note: row.get(23).ok().flatten(),
        closed_by: row.get(24).ok().flatten(),
        activity_count: None,
    })
}

const TODO_SELECT_COLUMNS: &str = "id, seq, bot_id, bot_handle, bot_name, thread_id, repo_id, \
    child_thread_id, question_set_id, title, acceptance_criteria, \
    status, priority, resolution_summary, created_by, \
    created_at, updated_at, closed_at, COALESCE(firewall_tainted, 0), \
    COALESCE(deliverable_unread, 0), deliverable_json, COALESCE(version, 1), \
    dedup_key, waiting_note, closed_by";

fn trim_link_token_edges(raw: &str) -> &str {
    raw.trim().trim_matches(|c: char| {
        matches!(
            c,
            '`' | '\''
                | '"'
                | '('
                | ')'
                | '['
                | ']'
                | '<'
                | '>'
                | ','
                | ';'
                | '，'
                | '。'
                | '；'
                | '）'
                | '（'
                | '】'
                | '【'
        )
    })
}

fn classify_local_path_kind(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".md")
        && (lower.contains("/specs/")
            || lower.contains("spec")
            || lower.contains("prd")
            || lower.contains("plan")
            || lower.contains("report")
            || lower.contains("review"))
    {
        "spec"
    } else {
        "file"
    }
}

fn basename_label(target: &str) -> String {
    let cleaned = target.split('#').next().unwrap_or(target);
    cleaned
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(cleaned)
        .to_string()
}

fn looks_like_extractable_file_path(token: &str) -> bool {
    let base = token.split('#').next().unwrap_or(token);
    let starts_valid = base.starts_with("~/")
        || base.starts_with("/Users/")
        || base.starts_with("/home/")
        || base.starts_with("/tmp/")
        || base.starts_with("/private/tmp/")
        || base.starts_with("/opt/")
        || base.starts_with("/var/");
    if !starts_valid || base.len() < 6 || base.contains("..") {
        return false;
    }
    const EXTS: &[&str] = &[
        ".md", ".rs", ".ts", ".tsx", ".js", ".mjs", ".css", ".json", ".toml", ".yaml", ".yml",
        ".txt", ".log", ".patch", ".diff", ".pdf", ".html", ".py", ".sh", ".sql",
    ];
    let lower = base.to_ascii_lowercase();
    EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn expand_tilde_for_target(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    path.to_string()
}

fn is_hex_commit_token(tok: &str) -> bool {
    (7..=40).contains(&tok.len())
        && tok.bytes().all(|b| b.is_ascii_hexdigit())
        && tok.bytes().any(|b| b.is_ascii_digit())
        && tok.bytes().any(|b| matches!(b, b'a'..=b'f' | b'A'..=b'F'))
}

/// Zero-burden automatic deliverable link extractor: merges explicit `deliverable_links`,
/// extracts Spec/file/URL/commit/release references from `summary` markdown, and attaches
/// Diff links for linked child subtasks with file modifications (capped at 8 links).
fn build_deliverable_links(
    conn: &Connection,
    todo_id: &str,
    summary: &str,
    explicit: Option<&[BotTodoDeliverableLink]>,
) -> Vec<BotTodoDeliverableLink> {
    let mut links: Vec<BotTodoDeliverableLink> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();

    fn push_deliverable_link(
        links: &mut Vec<BotTodoDeliverableLink>,
        seen: &mut HashSet<(String, String)>,
        kind: &str,
        label: String,
        target: String,
    ) {
        if links.len() >= MAX_DELIVERABLE_LINKS {
            return;
        }
        let clean_target = target.trim().to_string();
        if clean_target.is_empty() {
            return;
        }
        let clean_label = if label.trim().is_empty() {
            basename_label(&clean_target)
        } else {
            truncate_chars(&label, 64)
        };
        if seen.insert((kind.to_string(), clean_target.clone())) {
            links.push(BotTodoDeliverableLink {
                kind: kind.to_string(),
                label: clean_label,
                target: clean_target,
            });
        }
    }

    // 1. Explicit links first (strictly validate local path traversal & URL schemes)
    if let Some(items) = explicit {
        for item in items {
            let kind = match item.kind.trim().to_ascii_lowercase().as_str() {
                "spec" => "spec",
                "file" => "file",
                "diff" => "diff",
                "commit" => "commit",
                "release" => "release",
                "chat_anchor" => "chat_anchor",
                _ => "url",
            };
            let clean_target = item.target.trim();
            if clean_target.is_empty() || clean_target.contains('\0') {
                continue;
            }
            let safe = match kind {
                "spec" | "file" => {
                    let normalized = clean_target.replace('\\', "/");
                    !normalized.split('/').any(|seg| seg == "..")
                }
                "url" | "release" => {
                    clean_target.starts_with("https://") || clean_target.starts_with("http://")
                }
                "commit" => {
                    clean_target.starts_with("https://")
                        || clean_target.starts_with("http://")
                        || (clean_target.len() >= 7
                            && clean_target.len() <= 40
                            && clean_target.bytes().all(|b| b.is_ascii_hexdigit()))
                }
                _ => true,
            };
            if safe {
                push_deliverable_link(
                    &mut links,
                    &mut seen,
                    kind,
                    item.label.clone(),
                    clean_target.to_string(),
                );
            }
        }
    }

    // 2. Scan Markdown / plaintext summary for file://, local paths, URLs, commits & releases
    let tokens: Vec<&str> = summary.split_whitespace().collect();
    for (idx, raw_tok) in tokens.iter().enumerate() {
        if links.len() >= MAX_DELIVERABLE_LINKS {
            break;
        }
        // Handle Markdown link syntax `[label](target)` cleanly
        let candidate_inner = if let Some(paren_start) = raw_tok.find("](") {
            let after = &raw_tok[paren_start + 2..];
            after.split(')').next().unwrap_or(after)
        } else {
            raw_tok
        };
        let cleaned = trim_link_token_edges(candidate_inner);
        if cleaned.is_empty() {
            continue;
        }
        if let Some(rest) = cleaned.strip_prefix("file://") {
            let local_path = rest.split('#').next().unwrap_or(rest);
            if !local_path.is_empty() && !local_path.contains("..") {
                let kind = classify_local_path_kind(local_path);
                push_deliverable_link(&mut links, &mut seen, kind, basename_label(local_path), local_path.to_string());
            }
            continue;
        }
        if cleaned.starts_with("https://") || cleaned.starts_with("http://") {
            let lower = cleaned.to_ascii_lowercase();
            let kind = if lower.contains("/releases/") || lower.contains("/release/") {
                "release"
            } else if lower.contains("/commit/") {
                "commit"
            } else {
                "url"
            };
            let label = if kind == "release" {
                format!("Release · {}", basename_label(cleaned))
            } else if kind == "commit" {
                let sha = basename_label(cleaned);
                let short_sha: String = sha.chars().take(7).collect();
                format!("Commit {short_sha}")
            } else {
                cleaned
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .chars()
                    .take(40)
                    .collect()
            };
            push_deliverable_link(&mut links, &mut seen, kind, label, cleaned.to_string());
            continue;
        }
        if looks_like_extractable_file_path(cleaned) {
            let bare = cleaned.split('#').next().unwrap_or(cleaned);
            let expanded = expand_tilde_for_target(bare);
            let kind = classify_local_path_kind(&expanded);
            push_deliverable_link(&mut links, &mut seen, kind, basename_label(&expanded), expanded);
            continue;
        }
        // Detect explicit commit SHA references preceded by "commit" / "提交" / "sha"
        if is_hex_commit_token(cleaned) {
            let prev_hint = idx
                .checked_sub(1)
                .and_then(|p| tokens.get(p))
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if prev_hint.contains("commit")
                || prev_hint.contains("sha")
                || prev_hint.contains("提交")
                || prev_hint.contains("哈希")
            {
                let short = &cleaned[..cleaned.len().min(7)];
                push_deliverable_link(&mut links, &mut seen, "commit", format!("Commit {short}"), cleaned.to_string());
            }
        }
    }

    // 3. Extract Diff links from linked child subtasks that touched files
    if links.len() < MAX_DELIVERABLE_LINKS {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, slug, files_json FROM threads WHERE linked_todo_id = ?1 ORDER BY updated_at DESC",
        ) {
            if let Ok(rows) = stmt.query_map(params![todo_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    if links.len() >= MAX_DELIVERABLE_LINKS {
                        break;
                    }
                    let (cid, slug, files_json) = row;
                    if let Ok(files) = serde_json::from_str::<Vec<Value>>(&files_json) {
                        if !files.is_empty() {
                            let mut add_sum = 0i64;
                            let mut del_sum = 0i64;
                            for f in &files {
                                add_sum += f.get("add").and_then(Value::as_i64).unwrap_or(0);
                                del_sum += f.get("del").and_then(Value::as_i64).unwrap_or(0);
                            }
                            let label = if add_sum > 0 || del_sum > 0 {
                                format!("Diff · @{} (+{} -{})", slug.trim_start_matches('@'), add_sum, del_sum)
                            } else {
                                format!("Diff · @{} ({} 文件)", slug.trim_start_matches('@'), files.len())
                            };
                            push_deliverable_link(&mut links, &mut seen, "diff", label, cid);
                        }
                    }
                }
            }
        }
    }

    links
}

fn row_to_activity(row: &rusqlite::Row<'_>) -> rusqlite::Result<BotTodoActivity> {
    let meta_json: String = row.get(12)?;
    let meta: Value = serde_json::from_str(&meta_json).unwrap_or_else(|_| json!({}));
    Ok(BotTodoActivity {
        id: row.get(0)?,
        todo_id: row.get(1)?,
        actor_kind: row.get(2)?,
        actor_id: row.get(3)?,
        actor_name: row.get(4)?,
        actor_handle: row.get(5)?,
        kind: row.get(6)?,
        from_status: row.get(7)?,
        to_status: row.get(8)?,
        body: row.get(9)?,
        thread_id: row.get(10)?,
        child_thread_id: row.get(11)?,
        question_set_id: row.get(13)?,
        meta,
        created_at: row.get(14)?,
    })
}

fn is_missing_sqs_error(err: &rusqlite::Error) -> bool {
    let msg = err.to_string();
    msg.contains("no such table") || msg.contains("no such column")
}

fn load_question_set_for_todo_conn(
    conn: &Connection,
    todo_id: &str,
    question_set_id: Option<&str>,
) -> Result<Option<StructuredQuestionSet>> {
    const SELECT_COLS: &str = "SELECT id, thread_id, title, context_markdown, questions_json, answers_json, \
         status, created_at, answered_at, todo_id, surface FROM structured_question_sets";

    let decode_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<StructuredQuestionSet> {
        let questions_json: String = row.get(4)?;
        let answers_json: Option<String> = row.get(5)?;
        let questions: Vec<StructuredQuestionItem> =
            serde_json::from_str(&questions_json).unwrap_or_default();
        let answers: Option<Vec<StructuredQuestionAnswer>> = answers_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok());
        Ok(StructuredQuestionSet {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            title: row.get(2)?,
            context_markdown: row.get(3)?,
            questions,
            answers,
            status: row.get(6)?,
            created_at: row.get(7)?,
            answered_at: row.get(8)?,
            delivered_in_turn: None,
            todo_id: row.get(9)?,
            surface: row.get(10)?,
        })
    };

    // 1. Prefer any currently `pending` decision linked directly to this todo (indexed via `idx_structured_question_sets_todo`).
    match conn
        .query_row(
            &format!("{SELECT_COLS} WHERE todo_id = ?1 AND status = 'pending' ORDER BY created_at DESC LIMIT 1"),
            params![todo_id],
            decode_row,
        )
        .optional()
    {
        Ok(Some(found)) => return Ok(Some(found)),
        Ok(None) => {}
        Err(err) if is_missing_sqs_error(&err) => return Ok(None),
        Err(err) => return Err(err.into()),
    }

    // 2. Fall back to the explicit `question_set_id` recorded on the todo (pending or answered).
    if let Some(qsid) = question_set_id.map(str::trim).filter(|s| !s.is_empty()) {
        match conn
            .query_row(
                &format!("{SELECT_COLS} WHERE id = ?1 LIMIT 1"),
                params![qsid],
                decode_row,
            )
            .optional()
        {
            Ok(Some(found)) => return Ok(Some(found)),
            Ok(None) => {}
            Err(err) if is_missing_sqs_error(&err) => return Ok(None),
            Err(err) => return Err(err.into()),
        }
    }

    // 3. Fall back to the most recent question set linked by `todo_id`.
    match conn
        .query_row(
            &format!("{SELECT_COLS} WHERE todo_id = ?1 ORDER BY created_at DESC LIMIT 1"),
            params![todo_id],
            decode_row,
        )
        .optional()
    {
        Ok(found) => Ok(found),
        Err(err) if is_missing_sqs_error(&err) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn find_todo_base_conn(conn: &Connection, todo_ref: &str) -> Result<Option<BotTodoRecord>> {
    let parsed = parse_todo_ref(todo_ref)?;
    let row = match parsed {
        TodoRef::Seq(seq) => conn
            .query_row(
                &format!("SELECT {TODO_SELECT_COLUMNS} FROM bot_todos WHERE seq = ?1"),
                params![seq],
                row_to_todo_base,
            )
            .optional()?,
        TodoRef::Id(id) => conn
            .query_row(
                &format!("SELECT {TODO_SELECT_COLUMNS} FROM bot_todos WHERE id = ?1"),
                params![id],
                row_to_todo_base,
            )
            .optional()?,
    };
    Ok(row)
}

fn make_placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Bulk-hydrate `thread_title`, `activity_count`, `linked_subtasks`, and `has_pending_decision`
/// for a batch of todos in O(1) SQL queries (zero N+1 queries).
fn hydrate_todo_records_conn(conn: &Connection, records: &mut [BotTodoRecord]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }

    let todo_ids: Vec<String> = records.iter().map(|r| r.id.clone()).collect();
    let thread_ids: Vec<String> = records
        .iter()
        .map(|r| r.thread_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let child_ids_fallback: Vec<String> = records
        .iter()
        .filter_map(|r| r.child_thread_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    // 1. Thread titles
    let mut thread_titles: HashMap<String, String> = HashMap::new();
    if !thread_ids.is_empty() {
        let ph = make_placeholders(thread_ids.len());
        let sql = format!("SELECT id, slug FROM threads WHERE id IN ({ph})");
        let params: Vec<SqlValue> = thread_ids.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (tid, slug) = row?;
            thread_titles.insert(tid, slug);
        }
    }

    // 2. Activity counts
    let mut activity_counts: HashMap<String, i64> = HashMap::new();
    {
        let ph = make_placeholders(todo_ids.len());
        let sql = format!(
            "SELECT todo_id, COUNT(*) FROM bot_todo_activities WHERE todo_id IN ({ph}) GROUP BY todo_id"
        );
        let params: Vec<SqlValue> = todo_ids.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (tid, cnt) = row?;
            activity_counts.insert(tid, cnt);
        }
    }

    // 3. Linked subtasks (1 todo <-> N child threads via `threads.linked_todo_id`)
    let mut subtasks_by_todo: HashMap<String, Vec<LinkedSubtaskBrief>> = HashMap::new();
    {
        let ph = make_placeholders(todo_ids.len());
        let sql = format!(
            "SELECT id, slug, delegated_role, delegated_status, delegated_engine, acp_engine, linked_todo_id \
             FROM threads \
             WHERE linked_todo_id IN ({ph}) \
             ORDER BY created_at ASC, id ASC"
        );
        let params: Vec<SqlValue> = todo_ids.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| {
            let id: String = r.get(0)?;
            let slug: String = r.get(1)?;
            let role: Option<String> = r.get(2)?;
            let status: Option<String> = r.get(3)?;
            let del_eng: Option<String> = r.get(4)?;
            let acp_eng: Option<String> = r.get(5)?;
            let linked_todo_id: String = r.get(6)?;
            let engine = del_eng
                .or(acp_eng)
                .as_deref()
                .map(EngineId::from_str_lossy);
            Ok((
                linked_todo_id,
                LinkedSubtaskBrief {
                    child_thread_id: id,
                    role: role.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| slug.clone()),
                    slug,
                    status: status.unwrap_or_else(|| "running".to_string()),
                    engine,
                },
            ))
        })?;
        for row in rows {
            let (todo_id, brief) = row?;
            subtasks_by_todo.entry(todo_id).or_default().push(brief);
        }
    }

    // Include legacy/direct `child_thread_id` if not already covered by `threads.linked_todo_id`
    if !child_ids_fallback.is_empty() {
        let ph = make_placeholders(child_ids_fallback.len());
        let sql = format!(
            "SELECT id, slug, delegated_role, delegated_status, delegated_engine, acp_engine \
             FROM threads WHERE id IN ({ph})"
        );
        let params: Vec<SqlValue> = child_ids_fallback
            .iter()
            .cloned()
            .map(SqlValue::Text)
            .collect();
        let mut stmt = conn.prepare(&sql)?;
        let mut by_child_id: HashMap<String, LinkedSubtaskBrief> = HashMap::new();
        let rows = stmt.query_map(params_from_iter(params), |r| {
            let id: String = r.get(0)?;
            let slug: String = r.get(1)?;
            let role: Option<String> = r.get(2)?;
            let status: Option<String> = r.get(3)?;
            let del_eng: Option<String> = r.get(4)?;
            let acp_eng: Option<String> = r.get(5)?;
            let engine = del_eng
                .or(acp_eng)
                .as_deref()
                .map(EngineId::from_str_lossy);
            Ok(LinkedSubtaskBrief {
                child_thread_id: id,
                role: role.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| slug.clone()),
                slug,
                status: status.unwrap_or_else(|| "running".to_string()),
                engine,
            })
        })?;
        for row in rows {
            let brief = row?;
            by_child_id.insert(brief.child_thread_id.clone(), brief);
        }
        for rec in records.iter() {
            if let Some(ref cid) = rec.child_thread_id {
                let entry = subtasks_by_todo.entry(rec.id.clone()).or_default();
                if !entry.iter().any(|b| b.child_thread_id == *cid) {
                    if let Some(brief) = by_child_id.get(cid) {
                        entry.push(brief.clone());
                    }
                }
            }
        }
    }

    // 4. Pending decisions (structured_question_sets) — direct indexed queries, zero catalog pragma overhead.
    let mut pending_todo_ids: HashSet<String> = HashSet::new();
    let mut pending_qset_ids: HashSet<String> = HashSet::new();
    {
        let ph = make_placeholders(todo_ids.len());
        let sql = format!(
            "SELECT DISTINCT todo_id FROM structured_question_sets \
             WHERE status = 'pending' AND todo_id IN ({ph})"
        );
        let params: Vec<SqlValue> = todo_ids.iter().cloned().map(SqlValue::Text).collect();
        match conn.prepare(&sql) {
            Ok(mut stmt) => {
                let rows = stmt.query_map(params_from_iter(params), |r| r.get::<_, String>(0))?;
                for row in rows {
                    pending_todo_ids.insert(row?);
                }
            }
            Err(err) if is_missing_sqs_error(&err) => {}
            Err(err) => return Err(err.into()),
        }

        let qset_ids: Vec<String> = records
            .iter()
            .filter_map(|r| r.question_set_id.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if !qset_ids.is_empty() {
            let ph = make_placeholders(qset_ids.len());
            let sql = format!(
                "SELECT id FROM structured_question_sets WHERE status = 'pending' AND id IN ({ph})"
            );
            let params: Vec<SqlValue> = qset_ids.iter().cloned().map(SqlValue::Text).collect();
            match conn.prepare(&sql) {
                Ok(mut stmt) => {
                    let rows =
                        stmt.query_map(params_from_iter(params), |r| r.get::<_, String>(0))?;
                    for row in rows {
                        pending_qset_ids.insert(row?);
                    }
                }
                Err(err) if is_missing_sqs_error(&err) => {}
                Err(err) => return Err(err.into()),
            }
        }
    }

    for rec in records.iter_mut() {
        rec.thread_title = thread_titles.get(&rec.thread_id).cloned();
        rec.activity_count = Some(activity_counts.get(&rec.id).copied().unwrap_or(0));
        rec.linked_subtasks = subtasks_by_todo.remove(&rec.id).unwrap_or_default();
        rec.has_pending_decision = pending_todo_ids.contains(&rec.id)
            || rec
                .question_set_id
                .as_deref()
                .is_some_and(|qid| pending_qset_ids.contains(qid));
    }

    Ok(())
}

fn load_todo_detail_conn(conn: &Connection, todo_id: &str) -> Result<Option<BotTodoDetail>> {
    let Some(mut todo) = find_todo_base_conn(conn, todo_id)? else {
        return Ok(None);
    };
    hydrate_todo_records_conn(conn, std::slice::from_mut(&mut todo))?;

    let mut stmt = conn.prepare_cached(
        r#"
        SELECT id, todo_id, actor_kind, actor_id, actor_name, actor_handle, kind,
               from_status, to_status, body, thread_id, child_thread_id, meta_json,
               question_set_id, created_at
        FROM (
            SELECT id, todo_id, actor_kind, actor_id, actor_name, actor_handle, kind,
                   from_status, to_status, body, thread_id, child_thread_id, meta_json,
                   question_set_id, created_at, rowid AS rid
            FROM bot_todo_activities
            WHERE todo_id = ?1
            ORDER BY created_at DESC, rowid DESC
            LIMIT ?2
        )
        ORDER BY created_at ASC, rid ASC
        "#,
    )?;
    let rows = stmt.query_map(params![todo.id, DETAIL_ACTIVITY_LIMIT as i64], row_to_activity)?;
    let mut activities = Vec::new();
    for r in rows {
        activities.push(r?);
    }

    let active_question_set =
        load_question_set_for_todo_conn(conn, &todo.id, todo.question_set_id.as_deref())?;

    Ok(Some(BotTodoDetail {
        todo,
        activities,
        active_question_set,
    }))
}

fn insert_activity_conn(
    conn: &Connection,
    todo_id: &str,
    actor_kind: &str,
    actor_id: Option<&str>,
    actor_name: &str,
    actor_handle: Option<&str>,
    kind: &str,
    from_status: Option<&str>,
    to_status: Option<&str>,
    body: &str,
    thread_id: Option<&str>,
    child_thread_id: Option<&str>,
    question_set_id: Option<&str>,
    meta: &Value,
    created_at: &str,
) -> Result<String> {
    let act_id = format!("act_{}", uuid::Uuid::new_v4());
    let clean_body = truncate_chars(body, MAX_BODY_CHARS);
    let meta_json = serde_json::to_string(meta).unwrap_or_else(|_| "{}".to_string());
    conn.execute(
        r#"
        INSERT INTO bot_todo_activities (
            id, todo_id, actor_kind, actor_id, actor_name, actor_handle, kind,
            from_status, to_status, body, thread_id, child_thread_id,
            question_set_id, meta_json, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
        "#,
        params![
            act_id,
            todo_id,
            actor_kind,
            actor_id,
            actor_name,
            actor_handle,
            kind,
            from_status,
            to_status,
            clean_body,
            thread_id,
            child_thread_id,
            question_set_id,
            meta_json,
            created_at,
        ],
    )?;
    Ok(act_id)
}

fn allocate_next_seq_tx(conn: &Connection) -> Result<i64> {
    let meta_seq: i64 = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![META_BOT_TODO_LAST_SEQ],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);

    let max_table_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM bot_todos",
        [],
        |r| r.get(0),
    )?;

    let next_seq = meta_seq.max(max_table_seq) + 1;
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![META_BOT_TODO_LAST_SEQ, next_seq.to_string()],
    )?;
    Ok(next_seq)
}

fn count_active_linked_subtasks_conn(
    conn: &Connection,
    todo_id: &str,
    exclude_child_id: Option<&str>,
) -> Result<i64> {
    let count: i64 = if let Some(ex) = exclude_child_id {
        conn.query_row(
            "SELECT COUNT(*) FROM threads \
             WHERE linked_todo_id = ?1 \
               AND id != ?2 \
               AND COALESCE(delegated_status, '') IN ('running', 'waiting_reply')",
            params![todo_id, ex],
            |r| r.get(0),
        )?
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM threads \
             WHERE linked_todo_id = ?1 \
               AND COALESCE(delegated_status, '') IN ('running', 'waiting_reply')",
            params![todo_id],
            |r| r.get(0),
        )?
    };
    Ok(count)
}

fn count_pending_decisions_for_todo_conn(
    conn: &Connection,
    todo_id: &str,
    exclude_qset_id: Option<&str>,
) -> Result<i64> {
    let res = if let Some(ex) = exclude_qset_id {
        conn.query_row(
            "SELECT COUNT(*) FROM structured_question_sets \
             WHERE todo_id = ?1 AND status = 'pending' AND id != ?2",
            params![todo_id, ex],
            |r| r.get(0),
        )
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM structured_question_sets \
             WHERE todo_id = ?1 AND status = 'pending'",
            params![todo_id],
            |r| r.get(0),
        )
    };
    match res {
        Ok(count) => Ok(count),
        Err(err) if is_missing_sqs_error(&err) => Ok(0),
        Err(err) => Err(err.into()),
    }
}

impl Store {
    /// Atomically create a new Bot Todo in a `BEGIN IMMEDIATE` transaction.
    /// - Strips leading `#\d+` prefixes from `title`.
    /// - Deduplicates identical `(thread_id, title)` created within 60 seconds without consuming a new `#seq`.
    /// - Allocates globally monotonic `#seq` via `meta('bot_todo_last_seq')` (deleted todos never reuse numbers).
    pub fn bot_todo_create(&self, req: CreateBotTodoParams) -> Result<BotTodoCreateOutcome> {
        let title = normalize_todo_title(&req.title)?;
        let ac = truncate_chars(&req.acceptance_criteria, MAX_AC_CHARS);
        let status = match req.status.as_deref() {
            Some(s) if !s.trim().is_empty() => normalize_todo_status(s)?,
            _ => "todo",
        };
        let priority = normalize_todo_priority(req.priority.as_deref())?;
        let created_by = normalize_actor_kind(req.created_by.as_deref().unwrap_or("bot"));

        let bot_id = req.bot_id.trim();
        let thread_id = req.thread_id.trim();
        if bot_id.is_empty() {
            bail!("bot_id 不能为空");
        }
        if thread_id.is_empty() {
            bail!("thread_id 不能为空");
        }
        let bot_handle = if req.bot_handle.trim().is_empty() {
            format!("@{bot_id}")
        } else {
            req.bot_handle.trim().to_string()
        };
        let bot_name = if req.bot_name.trim().is_empty() {
            bot_handle.clone()
        } else {
            req.bot_name.trim().to_string()
        };

        let actor_name = req
            .actor_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| if created_by == "user" { "你" } else { &bot_name })
            .to_string();
        let actor_handle = req
            .actor_handle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| (created_by == "bot").then(|| bot_handle.clone()));

        let raw_op_id = req
            .client_op_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (client_op_id, dedup_key) = match raw_op_id {
            Some(ref raw) if raw.starts_with("dedup:") => {
                let dk = raw
                    .strip_prefix("dedup:")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                (None, dk)
            }
            other => (other, None),
        };

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_create tx")?;

        if let Some(ref dk) = dedup_key {
            let existing_open: Option<String> = tx
                .query_row(
                    "SELECT id FROM bot_todos \
                     WHERE bot_id = ?1 AND dedup_key = ?2 \
                       AND status NOT IN ('done', 'cancelled') \
                     LIMIT 1",
                    params![bot_id, dk],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(dup_id) = existing_open {
                let now = now_utc_iso();
                if req.firewall_tainted {
                    tx.execute(
                        "UPDATE bot_todos SET firewall_tainted = 1, updated_at = ?2 WHERE id = ?1",
                        params![&dup_id, &now],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE bot_todos SET updated_at = ?2 WHERE id = ?1",
                        params![&dup_id, &now],
                    )?;
                }
                if let Some(body) = req
                    .initial_body
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let _ = insert_activity_conn(
                        &tx,
                        &dup_id,
                        created_by,
                        req.actor_id.as_deref(),
                        &actor_name,
                        actor_handle.as_deref(),
                        "comment",
                        None,
                        None,
                        body,
                        Some(thread_id),
                        req.child_thread_id.as_deref(),
                        req.question_set_id.as_deref(),
                        &json!({ "dedupKey": dk }),
                        &now,
                    );
                }
                let detail = load_todo_detail_conn(&tx, &dup_id)?
                    .ok_or_else(|| anyhow!("failed to reload deduped bot_todo `{dup_id}`"))?;
                tx.commit()?;
                if req.firewall_tainted {
                    self.bump_firewall_epoch();
                }
                return Ok(BotTodoCreateOutcome {
                    detail,
                    deduped: true,
                });
            }
        } else if let Some(ref op_id) = client_op_id {
            let existing_by_op: Option<String> = tx
                .query_row(
                    "SELECT id FROM bot_todos WHERE client_op_id = ?1 LIMIT 1",
                    params![op_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(dup_id) = existing_by_op {
                if req.firewall_tainted {
                    tx.execute(
                        "UPDATE bot_todos SET firewall_tainted = 1 WHERE id = ?1 AND firewall_tainted = 0",
                        params![&dup_id],
                    )?;
                }
                let detail = load_todo_detail_conn(&tx, &dup_id)?
                    .ok_or_else(|| anyhow!("failed to reload deduped bot_todo `{dup_id}`"))?;
                tx.commit()?;
                if req.firewall_tainted {
                    self.bump_firewall_epoch();
                }
                return Ok(BotTodoCreateOutcome {
                    detail,
                    deduped: true,
                });
            }
        } else {
            let cutoff = (Utc::now() - Duration::seconds(DEDUP_WINDOW_SECS))
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            let existing_id: Option<String> = tx
                .query_row(
                    r#"
                    SELECT id FROM bot_todos
                    WHERE thread_id = ?1
                      AND LOWER(TRIM(title)) = LOWER(TRIM(?2))
                      AND status != 'cancelled'
                      AND created_at >= ?3
                    ORDER BY created_at DESC, seq DESC
                    LIMIT 1
                    "#,
                    params![thread_id, title, cutoff],
                    |r| r.get(0),
                )
                .optional()?;

            if let Some(dup_id) = existing_id {
                if req.firewall_tainted {
                    tx.execute(
                        "UPDATE bot_todos SET firewall_tainted = 1 WHERE id = ?1 AND firewall_tainted = 0",
                        params![&dup_id],
                    )?;
                }
                let detail = load_todo_detail_conn(&tx, &dup_id)?
                    .ok_or_else(|| anyhow!("failed to reload deduped bot_todo `{dup_id}`"))?;
                tx.commit()?;
                if req.firewall_tainted {
                    self.bump_firewall_epoch();
                }
                return Ok(BotTodoCreateOutcome {
                    detail,
                    deduped: true,
                });
            }
        }

        let seq = allocate_next_seq_tx(&tx)?;
        let todo_id = format!("todo_{}", uuid::Uuid::new_v4());
        let now = now_utc_iso();
        let closed_at = is_closed_status(status).then(|| now.clone());
        let repo_id = req
            .repo_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let child_thread_id = req
            .child_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let question_set_id = req
            .question_set_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let firewall_tainted_int: i64 = if req.firewall_tainted { 1 } else { 0 };

        tx.execute(
            r#"
            INSERT INTO bot_todos (
                id, seq, bot_id, bot_handle, bot_name, thread_id, repo_id,
                child_thread_id, question_set_id, title, acceptance_criteria,
                status, priority, resolution_summary, created_by,
                created_at, updated_at, closed_at, client_op_id, firewall_tainted,
                deliverable_unread, deliverable_json, version, dedup_key, waiting_note, closed_by
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11,
                ?12, ?13, NULL, ?14,
                ?15, ?15, ?16, ?17, ?18,
                0, NULL, 1, ?19, NULL, ?20
            )
            "#,
            params![
                todo_id,
                seq,
                bot_id,
                bot_handle,
                bot_name,
                thread_id,
                repo_id,
                child_thread_id,
                question_set_id,
                title,
                ac,
                status,
                priority,
                created_by,
                now,
                closed_at,
                client_op_id,
                firewall_tainted_int,
                dedup_key,
                is_closed_status(status).then_some(created_by),
            ],
        )?;

        if let Some(ref cid) = child_thread_id {
            let _ = tx.execute(
                "UPDATE threads SET linked_todo_id = ?1 WHERE id = ?2",
                params![todo_id, cid],
            );
        }

        let resolved_actor_id = req
            .actor_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| (created_by == "bot").then_some(bot_id));

        insert_activity_conn(
            &tx,
            &todo_id,
            created_by,
            resolved_actor_id,
            &actor_name,
            actor_handle.as_deref(),
            "created",
            None,
            Some(status),
            req.initial_body.as_deref().unwrap_or(""),
            Some(thread_id),
            child_thread_id.as_deref(),
            question_set_id.as_deref(),
            &json!({ "seq": seq }),
            &now,
        )?;

        let detail = load_todo_detail_conn(&tx, &todo_id)?
            .ok_or_else(|| anyhow!("failed to load newly created bot_todo `{todo_id}`"))?;
        tx.commit()?;
        self.bump_firewall_epoch();
        Ok(BotTodoCreateOutcome {
            detail,
            deduped: false,
        })
    }

    pub fn bot_todo_update(&self, req: UpdateBotTodoParams) -> Result<BotTodoDetail> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_update tx")?;

        let existing = find_todo_base_conn(&tx, &req.todo_ref)?
            .ok_or_else(|| anyhow!("未找到事项 `{}`", req.todo_ref))?;

        // 1. Optimistic concurrency lock (`expected_version`)
        if let Some(expected) = req.expected_version {
            if existing.version != expected {
                bail!(
                    "CONFLICT_VERSION_MISMATCH: 事项 #{} 当前版本为 {}，传入期望版本为 {}，请重新读取最新状态后再更新。",
                    existing.seq,
                    existing.version,
                    expected
                );
            }
        }

        let actor_kind = normalize_actor_kind(req.actor_kind.as_deref().unwrap_or("bot"));
        let now = now_utc_iso();
        let next_title = match req.title.as_deref() {
            Some(t) if !t.trim().is_empty() => normalize_todo_title(t)?,
            _ => existing.title.clone(),
        };
        let next_ac = match req.acceptance_criteria.as_deref() {
            Some(ac) => truncate_chars(ac, MAX_AC_CHARS),
            None => existing.acceptance_criteria.clone(),
        };
        let next_status = match req.status.as_deref() {
            Some(s) if !s.trim().is_empty() => normalize_todo_status(s)?.to_string(),
            _ => existing.status.clone(),
        };

        // 2. Prevent Bots from unilaterally reopening or completing a Todo that the user explicitly cancelled.
        if existing.status == "cancelled"
            && existing.closed_by.as_deref() == Some("user")
            && actor_kind == "bot"
            && next_status != "cancelled"
        {
            bail!(
                "USER_CANCELLED_LOCKED: 事项 #{} 已由主人手动取消，Bot 不可擅自重开或改判完成。",
                existing.seq
            );
        }

        // 3. Hard Close Guard: block closing (`done` / `cancelled`) while any linked subtask
        //    is active or any decision is pending, unless an explicit `force_reason` is supplied.
        let force_reason = req
            .force_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if is_closed_status(&next_status) && !is_closed_status(&existing.status) {
            let active_subtasks = count_active_linked_subtasks_conn(&tx, &existing.id, None)?;
            let pending_decisions = count_pending_decisions_for_todo_conn(&tx, &existing.id, None)?;
            if (active_subtasks > 0 || pending_decisions > 0) && force_reason.is_none() {
                let mut blocking_parts: Vec<String> = Vec::new();
                if active_subtasks > 0 {
                    let mut stmt = tx.prepare(
                        "SELECT slug, COALESCE(delegated_status, 'running') FROM threads \
                         WHERE linked_todo_id = ?1 \
                           AND COALESCE(delegated_status, '') IN ('running', 'waiting_reply')",
                    )?;
                    let slugs: Vec<String> = stmt
                        .query_map(params![&existing.id], |r| {
                            Ok(format!(
                                "@{} ({})",
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?
                            ))
                        })?
                        .filter_map(|r| r.ok())
                        .collect();
                    blocking_parts.push(format!(
                        "{active_subtasks} 个活跃子任务 [{}]",
                        slugs.join(", ")
                    ));
                }
                if pending_decisions > 0 {
                    blocking_parts.push(format!("{pending_decisions} 个待拍板决策"));
                }
                bail!(
                    "CLOSE_GUARD_BLOCKED: 事项 #{} 仍有未结阻塞项（{}），拒绝假结单；请先等待子任务与拍板收敛，或显式传入 force_reason 强制关单。",
                    existing.seq,
                    blocking_parts.join("、")
                );
            }
        }

        let next_priority = match req.priority.as_deref() {
            Some(p) => normalize_todo_priority(Some(p))?,
            None => existing.priority.clone(),
        };
        let body_text = req.body.as_deref().unwrap_or("").trim();
        let mut next_resolution = match req.resolution_summary.as_deref() {
            Some(r) => {
                let c = truncate_chars(r, MAX_BODY_CHARS);
                if c.is_empty() {
                    None
                } else {
                    Some(c)
                }
            }
            None => existing.resolution_summary.clone(),
        };
        if next_status == "done" && next_resolution.is_none() && !body_text.is_empty() {
            next_resolution = Some(truncate_chars(body_text, MAX_BODY_CHARS));
        }

        let next_waiting_note = match req.waiting_note.as_deref() {
            Some(n) => {
                let clean = truncate_chars(n, MAX_WAITING_NOTE_CHARS);
                if clean.is_empty() {
                    None
                } else {
                    Some(clean)
                }
            }
            None => {
                if next_status == "waiting" {
                    existing.waiting_note.clone()
                } else {
                    None
                }
            }
        };

        let next_bot_id = req
            .assignee_bot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| existing.bot_id.clone());
        let next_bot_handle = req
            .assignee_bot_handle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| existing.bot_handle.clone());
        let next_bot_name = req
            .assignee_bot_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| existing.bot_name.clone());
        let next_child_thread_id = req
            .child_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| existing.child_thread_id.clone());
        let next_question_set_id = req
            .question_set_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| existing.question_set_id.clone());

        let status_changed = next_status != existing.status;
        let reassigned = next_bot_id != existing.bot_id;
        let next_closed_at = if is_closed_status(&next_status) {
            existing.closed_at.clone().or_else(|| Some(now.clone()))
        } else {
            None
        };
        let next_closed_by = if is_closed_status(&next_status) {
            if status_changed || existing.closed_by.is_none() {
                Some(actor_kind.to_string())
            } else {
                existing.closed_by.clone()
            }
        } else {
            None
        };

        // 4. Deliverable Inbox payload & unread flag (Spec 2B M3):
        //    - Only `actor_kind == "bot"` closing to `done` (or updating deliverable on `done`)
        //      sets `deliverable_unread = 1`, completely isolated from chat `seenSessions`.
        //    - Automatically extracts Spec/File/Diff/Commit/Release/URL links when omitted.
        let deliverable_updated_by_req = req.resolution_summary.is_some()
            || req.deliverable_links.is_some()
            || req.anchor_stream_item_id.is_some();
        let (next_deliverable_unread, next_deliverable_json): (i64, Option<String>) =
            if next_status == "done" {
                let summary_md = next_resolution
                    .clone()
                    .or_else(|| {
                        existing
                            .deliverable
                            .as_ref()
                            .map(|d| d.summary_markdown.clone())
                    })
                    .unwrap_or_default();
                let links = build_deliverable_links(
                    &tx,
                    &existing.id,
                    &summary_md,
                    req.deliverable_links.as_deref().or_else(|| {
                        existing.deliverable.as_ref().map(|d| d.links.as_slice())
                    }),
                );
                let anchor_id = req
                    .anchor_stream_item_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        existing
                            .deliverable
                            .as_ref()
                            .and_then(|d| d.anchor_stream_item_id.clone())
                    });
                let delivered_at = if status_changed || deliverable_updated_by_req {
                    now.clone()
                } else {
                    existing
                        .deliverable
                        .as_ref()
                        .map(|d| d.delivered_at.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| now.clone())
                };
                let payload = BotTodoDeliverablePayload {
                    summary_markdown: summary_md,
                    links,
                    delivered_at,
                    anchor_stream_item_id: anchor_id,
                };
                let encoded = serde_json::to_string(&payload).ok();
                let unread_flag = if req.mark_deliverable_read == Some(true) {
                    0
                } else if actor_kind == "bot" && (status_changed || deliverable_updated_by_req) {
                    1
                } else if actor_kind == "user" && status_changed {
                    0
                } else if existing.deliverable_unread {
                    1
                } else {
                    0
                };
                (unread_flag, encoded)
            } else {
                let preserved = existing
                    .deliverable
                    .as_ref()
                    .and_then(|d| serde_json::to_string(d).ok());
                (0, preserved)
            };

        let next_version = existing.version.saturating_add(1);

        tx.execute(
            r#"
            UPDATE bot_todos
            SET title = ?1,
                acceptance_criteria = ?2,
                status = ?3,
                priority = ?4,
                resolution_summary = ?5,
                bot_id = ?6,
                bot_handle = ?7,
                bot_name = ?8,
                child_thread_id = ?9,
                question_set_id = ?10,
                updated_at = ?11,
                closed_at = ?12,
                deliverable_unread = ?13,
                deliverable_json = ?14,
                version = ?15,
                waiting_note = ?16,
                closed_by = ?17
            WHERE id = ?18
            "#,
            params![
                next_title,
                next_ac,
                next_status,
                next_priority,
                next_resolution,
                next_bot_id,
                next_bot_handle,
                next_bot_name,
                next_child_thread_id,
                next_question_set_id,
                now,
                next_closed_at,
                next_deliverable_unread,
                next_deliverable_json,
                next_version,
                next_waiting_note,
                next_closed_by,
                existing.id,
            ],
        )?;

        if let Some(ref cid) = req
            .child_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = tx.execute(
                "UPDATE threads SET linked_todo_id = ?1 WHERE id = ?2",
                params![existing.id, cid],
            );
        }

        let actor_name = req
            .actor_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if actor_kind == "user" {
                    "你"
                } else {
                    &next_bot_name
                }
            })
            .to_string();
        let actor_handle = req
            .actor_handle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| (actor_kind == "bot").then(|| next_bot_handle.clone()));
        let actor_id = req
            .actor_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| (actor_kind == "bot").then_some(next_bot_id.as_str()));

        if status_changed {
            let meta_val = if let Some(ref fr) = force_reason {
                json!({ "forceReason": fr })
            } else {
                json!({})
            };
            insert_activity_conn(
                &tx,
                &existing.id,
                actor_kind,
                actor_id,
                &actor_name,
                actor_handle.as_deref(),
                "status_changed",
                Some(&existing.status),
                Some(&next_status),
                body_text,
                Some(&existing.thread_id),
                req.child_thread_id.as_deref(),
                req.question_set_id.as_deref(),
                &meta_val,
                &now,
            )?;
        }
        if reassigned {
            let reassign_body = if status_changed || body_text.is_empty() {
                format!("负责人调整为 {next_bot_name} ({next_bot_handle})")
            } else {
                body_text.to_string()
            };
            insert_activity_conn(
                &tx,
                &existing.id,
                actor_kind,
                actor_id,
                &actor_name,
                actor_handle.as_deref(),
                "reassigned",
                None,
                None,
                &reassign_body,
                Some(&existing.thread_id),
                None,
                None,
                &json!({
                    "fromBotId": existing.bot_id,
                    "toBotId": next_bot_id,
                    "toBotHandle": next_bot_handle,
                }),
                &now,
            )?;
        }
        if !status_changed && !reassigned && !body_text.is_empty() {
            insert_activity_conn(
                &tx,
                &existing.id,
                actor_kind,
                actor_id,
                &actor_name,
                actor_handle.as_deref(),
                "comment",
                None,
                None,
                body_text,
                Some(&existing.thread_id),
                req.child_thread_id.as_deref(),
                req.question_set_id.as_deref(),
                &json!({}),
                &now,
            )?;
        }

        let detail = load_todo_detail_conn(&tx, &existing.id)?
            .ok_or_else(|| anyhow!("failed to reload updated bot_todo `{}`", existing.id))?;
        tx.commit()?;
        self.bump_firewall_epoch();
        Ok(detail)
    }

    pub fn bot_todo_add_activity(&self, req: AddBotTodoActivityParams) -> Result<BotTodoDetail> {
        let kind = normalize_activity_kind(&req.kind)?;
        let actor_kind = normalize_actor_kind(&req.actor_kind);
        let body_clean = truncate_chars(&req.body, MAX_BODY_CHARS);
        if kind == "comment" && body_clean.is_empty() {
            bail!("评论内容不能为空");
        }

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_add_activity tx")?;

        let existing = find_todo_base_conn(&tx, &req.todo_ref)?
            .ok_or_else(|| anyhow!("未找到事项 `{}`", req.todo_ref))?;
        let now = now_utc_iso();

        let actor_name = if req.actor_name.trim().is_empty() {
            if actor_kind == "user" {
                "你".to_string()
            } else {
                existing.bot_name.clone()
            }
        } else {
            req.actor_name.trim().to_string()
        };

        insert_activity_conn(
            &tx,
            &existing.id,
            actor_kind,
            req.actor_id.as_deref(),
            &actor_name,
            req.actor_handle.as_deref(),
            kind,
            req.from_status.as_deref(),
            req.to_status.as_deref(),
            &body_clean,
            req.thread_id.as_deref().or(Some(&existing.thread_id)),
            req.child_thread_id.as_deref(),
            req.question_set_id.as_deref(),
            &req.meta,
            &now,
        )?;

        tx.execute(
            "UPDATE bot_todos SET updated_at = ?1 WHERE id = ?2",
            params![now, existing.id],
        )?;

        let detail = load_todo_detail_conn(&tx, &existing.id)?
            .ok_or_else(|| anyhow!("failed to reload bot_todo `{}`", existing.id))?;
        tx.commit()?;
        Ok(detail)
    }

    pub fn bot_todo_list(&self, req: ListBotTodosParams) -> Result<Vec<BotTodoRecord>> {
        let conn = self.read_conn()?;
        let limit = req
            .limit
            .unwrap_or(DEFAULT_LIST_LIMIT)
            .clamp(1, MAX_LIST_LIMIT) as i64;

        let mut conditions: Vec<String> = Vec::new();
        let mut bind_params: Vec<SqlValue> = Vec::new();

        if let Some(bot_id) = req.bot_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            conditions.push("bot_id = ?".to_string());
            bind_params.push(SqlValue::Text(bot_id.to_string()));
        }
        if let Some(thread_id) = req
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            conditions.push("thread_id = ?".to_string());
            bind_params.push(SqlValue::Text(thread_id.to_string()));
        }

        let status_filter = req
            .status_filter
            .as_deref()
            .map(str::trim)
            .unwrap_or("all")
            .to_ascii_lowercase();
        match status_filter.as_str() {
            "active" | "open" => {
                conditions.push("status IN ('todo', 'in_progress', 'waiting')".to_string());
            }
            "closed" => {
                conditions.push("status IN ('done', 'cancelled')".to_string());
            }
            _ => {}
        }

        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };

        let sql = format!(
            "SELECT {TODO_SELECT_COLUMNS} \
             FROM bot_todos \
             {where_clause} \
             ORDER BY \
               CASE \
                 WHEN status = 'done' AND COALESCE(deliverable_unread, 0) != 0 THEN 0 \
                 WHEN status = 'waiting' THEN 1 \
                 WHEN status = 'in_progress' THEN 2 \
                 WHEN status = 'todo' THEN 3 \
                 WHEN status = 'done' THEN 4 \
                 ELSE 5 \
               END ASC, \
               updated_at DESC, \
               seq DESC \
             LIMIT ?"
        );
        bind_params.push(SqlValue::Integer(limit));

        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind_params), row_to_todo_base)?;
        let mut records = Vec::new();
        for row in rows {
            records.push(row?);
        }

        hydrate_todo_records_conn(&conn, &mut records)?;
        Ok(records)
    }

    pub fn bot_todo_get_detail(
        &self,
        todo_ref: &str,
        _bot_id_hint: Option<&str>,
    ) -> Result<Option<BotTodoDetail>> {
        let conn = self.read_conn()?;
        load_todo_detail_conn(&conn, todo_ref)
    }

    pub fn bot_todo_delete(&self, todo_ref: &str) -> Result<DeleteBotTodoResponse> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_delete tx")?;

        let existing = find_todo_base_conn(&tx, todo_ref)?
            .ok_or_else(|| anyhow!("未找到事项 `{todo_ref}`"))?;

        tx.execute(
            "UPDATE threads SET linked_todo_id = NULL WHERE linked_todo_id = ?1",
            params![existing.id],
        )?;
        // Cancel any orphaned pending sidebar decisions and detach `todo_id` cleanly.
        let _ = tx.execute(
            "UPDATE structured_question_sets \
             SET status = CASE WHEN status = 'pending' THEN 'cancelled' ELSE status END, \
                 todo_id = NULL \
             WHERE todo_id = ?1",
            params![existing.id],
        );
        // Note: intentionally NEVER decrement `meta('bot_todo_last_seq')` so deleted `#seq` is never reused.
        tx.execute("DELETE FROM bot_todos WHERE id = ?1", params![existing.id])?;

        tx.commit()?;
        self.bump_firewall_epoch();
        Ok(DeleteBotTodoResponse {
            deleted_id: existing.id,
            seq: existing.seq,
        })
    }

    /// Marks one (`todo_ref`) or all (`"all"`, optionally filtered by `bot_id`) unread Bot
    /// deliverables as read (`deliverable_unread = 0`), permanently preserving `deliverable_json`
    /// and `resolution_summary` for future inspection.
    pub fn bot_todo_mark_deliverable_read(
        &self,
        todo_ref: &str,
        bot_id: Option<&str>,
    ) -> Result<MarkBotTodoDeliverableReadResponse> {
        let clean_ref = todo_ref.trim();
        if clean_ref.is_empty() {
            bail!("todo_ref 不能为空");
        }
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_mark_deliverable_read tx")?;

        let mut updated_todos: Vec<BotTodoRecord> = if clean_ref.eq_ignore_ascii_case("all") {
            let rows = if let Some(bid) = bot_id.map(str::trim).filter(|s| !s.is_empty()) {
                let mut stmt = tx.prepare(&format!(
                    "SELECT {TODO_SELECT_COLUMNS} FROM bot_todos WHERE deliverable_unread != 0 AND bot_id = ?1"
                ))?;
                let list: Vec<BotTodoRecord> = stmt
                    .query_map(params![bid], row_to_todo_base)?
                    .filter_map(|r| r.ok())
                    .collect();
                tx.execute(
                    "UPDATE bot_todos SET deliverable_unread = 0 WHERE deliverable_unread != 0 AND bot_id = ?1",
                    params![bid],
                )?;
                list
            } else {
                let mut stmt = tx.prepare(&format!(
                    "SELECT {TODO_SELECT_COLUMNS} FROM bot_todos WHERE deliverable_unread != 0"
                ))?;
                let list: Vec<BotTodoRecord> = stmt
                    .query_map([], row_to_todo_base)?
                    .filter_map(|r| r.ok())
                    .collect();
                tx.execute(
                    "UPDATE bot_todos SET deliverable_unread = 0 WHERE deliverable_unread != 0",
                    [],
                )?;
                list
            };
            rows.into_iter()
                .map(|mut rec| {
                    rec.deliverable_unread = false;
                    rec
                })
                .collect()
        } else {
            let Some(mut existing) = find_todo_base_conn(&tx, clean_ref)? else {
                bail!("未找到事项 `{clean_ref}`");
            };
            if !existing.deliverable_unread {
                Vec::new()
            } else {
                tx.execute(
                    "UPDATE bot_todos SET deliverable_unread = 0 WHERE id = ?1 AND deliverable_unread != 0",
                    params![&existing.id],
                )?;
                existing.deliverable_unread = false;
                vec![existing]
            }
        };
        if !updated_todos.is_empty() {
            hydrate_todo_records_conn(&tx, &mut updated_todos)?;
        }
        tx.commit()?;
        Ok(MarkBotTodoDeliverableReadResponse {
            updated_count: updated_todos.len(),
            updated_todos,
        })
    }

    /// Find the unique most-recent active (non-closed) Todo in `thread_id` updated within
    /// `max_age_secs` (used as fallback binding when a Shared Bot calls `ask_user_questions`
    /// without specifying `todo_id`).
    pub fn bot_todo_find_recent_active_for_thread(
        &self,
        thread_id: &str,
        max_age_secs: i64,
    ) -> Result<Option<BotTodoRecord>> {
        let clean = thread_id.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        let conn = self.read_conn()?;
        let cutoff = (Utc::now() - Duration::seconds(max_age_secs.max(1)))
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut stmt = conn.prepare(&format!(
            "SELECT {TODO_SELECT_COLUMNS} \
             FROM bot_todos \
             WHERE thread_id = ?1 \
               AND status IN ('todo', 'in_progress', 'waiting') \
               AND updated_at >= ?2 \
             ORDER BY updated_at DESC, seq DESC \
             LIMIT 2"
        ))?;
        let rows = stmt.query_map(params![clean, cutoff], row_to_todo_base)?;
        let mut found = Vec::new();
        for r in rows {
            found.push(r?);
        }
        // Only auto-bind when there is a single unambiguous active todo in this thread window.
        if found.len() != 1 {
            return Ok(None);
        }
        hydrate_todo_records_conn(&conn, &mut found)?;
        Ok(found.into_iter().next())
    }

    /// Link a delegated child thread to an existing Todo (`1 todo <-> N child threads`),
    /// advancing `todo` -> `in_progress` (NEVER mis-flipping active work into `waiting`)
    /// and appending a `delegated` activity.
    pub fn bot_todo_link_subtask(
        &self,
        todo_ref: &str,
        child_thread_id: &str,
        actor_name: &str,
        actor_handle: Option<&str>,
        body: &str,
    ) -> Result<Option<BotTodoDetail>> {
        let cid = child_thread_id.trim();
        if cid.is_empty() {
            return Ok(None);
        }
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_link_subtask tx")?;

        let Some(existing) = find_todo_base_conn(&tx, todo_ref)? else {
            tx.commit()?;
            return Ok(None);
        };

        let now = now_utc_iso();
        // Own dispatched subtasks represent active work (`in_progress`), NOT external `waiting`.
        let next_status = if existing.status == "todo" {
            "in_progress"
        } else {
            existing.status.as_str()
        };
        let status_changed = next_status != existing.status;

        let child_repo: Option<String> = tx
            .query_row(
                "SELECT repo FROM threads WHERE id = ?1",
                params![cid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty() && r != "global" && r != "global-space");

        let child_repo_is_firewalled = child_repo.as_deref().is_some_and(|r| {
            tx.query_row(
                "SELECT firewall FROM repos WHERE id = ?1 OR name = ?1 LIMIT 1",
                params![r],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .is_some_and(|f| f != 0)
        });
        let next_repo_id = if child_repo_is_firewalled {
            child_repo.or_else(|| existing.repo_id.clone())
        } else {
            existing.repo_id.clone().or(child_repo)
        };

        let child_tainted = tx
            .query_row(
                "SELECT CASE WHEN COALESCE(firewall_tainted, 0) != 0 OR COALESCE(active_turn_firewall_tainted, 0) != 0 THEN 1 ELSE 0 END FROM threads WHERE id = ?1",
                params![cid],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
            != 0;
        let propagate_taint: i64 = if child_tainted || child_repo_is_firewalled { 1 } else { 0 };

        tx.execute(
            "UPDATE threads SET linked_todo_id = ?1 WHERE id = ?2",
            params![existing.id, cid],
        )?;
        tx.execute(
            "UPDATE bot_todos SET child_thread_id = ?1, status = ?2, repo_id = ?3, firewall_tainted = CASE WHEN ?4 != 0 THEN 1 ELSE firewall_tainted END, updated_at = ?5 WHERE id = ?6",
            params![cid, next_status, next_repo_id, propagate_taint, now, existing.id],
        )?;

        insert_activity_conn(
            &tx,
            &existing.id,
            "bot",
            Some(&existing.bot_id),
            if actor_name.trim().is_empty() {
                &existing.bot_name
            } else {
                actor_name.trim()
            },
            actor_handle.or(Some(&existing.bot_handle)),
            "delegated",
            status_changed.then_some(existing.status.as_str()),
            status_changed.then_some(next_status),
            body,
            Some(&existing.thread_id),
            Some(cid),
            None,
            &json!({ "childThreadId": cid }),
            &now,
        )?;

        let detail = load_todo_detail_conn(&tx, &existing.id)?;
        tx.commit()?;
        self.bump_firewall_epoch();
        Ok(detail)
    }

    /// Record child subtask settlement on its linked Todo.
    /// Per AC-5: if ANY sibling subtask is still active (`running` / `waiting_reply`) or a pending
    /// decision remains, keep status `waiting`; once ALL subtasks settle, transition `waiting` ->
    /// `in_progress` (NEVER auto-close as `done`) so the parent Bot verifies AC before closing.
    pub fn bot_todo_on_subtask_settled(
        &self,
        child_thread_id: &str,
        outcome_status: &str,
        actor_name: &str,
        actor_handle: Option<&str>,
        summary: &str,
    ) -> Result<Option<BotTodoDetail>> {
        let cid = child_thread_id.trim();
        if cid.is_empty() {
            return Ok(None);
        }
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_on_subtask_settled tx")?;

        let linked_todo_id: Option<String> = tx
            .query_row(
                "SELECT linked_todo_id FROM threads WHERE id = ?1",
                params![cid],
                |r| r.get(0),
            )
            .optional()?
            .flatten()
            .or_else(|| {
                tx.query_row(
                    "SELECT id FROM bot_todos WHERE child_thread_id = ?1 ORDER BY updated_at DESC LIMIT 1",
                    params![cid],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten()
            });

        let Some(todo_id) = linked_todo_id else {
            tx.commit()?;
            return Ok(None);
        };
        let Some(existing) = find_todo_base_conn(&tx, &todo_id)? else {
            tx.commit()?;
            return Ok(None);
        };

        let now = now_utc_iso();
        let remaining_active = count_active_linked_subtasks_conn(&tx, &existing.id, Some(cid))?;
        let pending_decisions = count_pending_decisions_for_todo_conn(&tx, &existing.id, None)?;

        let should_resume = existing.status == "waiting"
            && remaining_active == 0
            && pending_decisions == 0;
        let next_status = if should_resume {
            "in_progress"
        } else {
            existing.status.as_str()
        };

        let child_tainted: i64 = tx
            .query_row(
                "SELECT CASE WHEN COALESCE(firewall_tainted, 0) != 0 OR COALESCE(active_turn_firewall_tainted, 0) != 0 THEN 1 ELSE 0 END FROM threads WHERE id = ?1",
                params![cid],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);

        tx.execute(
            "UPDATE bot_todos SET status = ?1, firewall_tainted = CASE WHEN ?2 != 0 THEN 1 ELSE firewall_tainted END, updated_at = ?3 WHERE id = ?4",
            params![next_status, child_tainted, now, existing.id],
        )?;

        insert_activity_conn(
            &tx,
            &existing.id,
            "system",
            None,
            if actor_name.trim().is_empty() {
                "子任务"
            } else {
                actor_name.trim()
            },
            actor_handle,
            "subtask_settled",
            should_resume.then_some("waiting"),
            should_resume.then_some("in_progress"),
            summary,
            Some(&existing.thread_id),
            Some(cid),
            None,
            &json!({
                "outcome": outcome_status,
                "remainingActiveSubtasks": remaining_active,
            }),
            &now,
        )?;

        let detail = load_todo_detail_conn(&tx, &existing.id)?;
        tx.commit()?;
        self.bump_firewall_epoch();
        Ok(detail)
    }

    /// Mount a non-blocking `todo_sidebar` StructuredQuestionSet onto a Todo.
    pub fn bot_todo_attach_question_set(
        &self,
        todo_ref: &str,
        question_set_id: &str,
        question_count: usize,
        title: &str,
        actor_name: &str,
        actor_handle: Option<&str>,
    ) -> Result<Option<BotTodoDetail>> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_attach_question_set tx")?;

        let Some(existing) = find_todo_base_conn(&tx, todo_ref)? else {
            tx.commit()?;
            return Ok(None);
        };
        let now = now_utc_iso();
        let next_status = if is_closed_status(&existing.status) {
            existing.status.as_str()
        } else {
            "waiting"
        };
        let status_changed = next_status != existing.status;

        tx.execute(
            "UPDATE bot_todos SET question_set_id = ?1, status = ?2, updated_at = ?3 WHERE id = ?4",
            params![question_set_id, next_status, now, existing.id],
        )?;

        let clean_title = title.trim();
        let body = if clean_title.is_empty() {
            format!("待拍板 0/{question_count}")
        } else {
            format!("待拍板 0/{question_count}：{clean_title}")
        };

        insert_activity_conn(
            &tx,
            &existing.id,
            "bot",
            Some(&existing.bot_id),
            if actor_name.trim().is_empty() {
                &existing.bot_name
            } else {
                actor_name.trim()
            },
            actor_handle.or(Some(&existing.bot_handle)),
            "question_asked",
            status_changed.then_some(existing.status.as_str()),
            status_changed.then_some(next_status),
            &body,
            Some(&existing.thread_id),
            None,
            Some(question_set_id),
            &json!({
                "total": question_count,
                "answered": 0,
                "title": clean_title,
            }),
            &now,
        )?;

        let detail = load_todo_detail_conn(&tx, &existing.id)?;
        tx.commit()?;
        Ok(detail)
    }

    /// Record user answers submitted on a `todo_sidebar` decision card:
    /// 1. Updates the corresponding `question_asked` activity to `已回答 M/N`.
    /// 2. Appends a `user` (`你`) `question_answered` activity card with `meta.promptQuote` + answers.
    /// 3. If the todo was `waiting` and has no remaining active subtasks / pending decisions, moves it
    ///    to `in_progress`.
    pub fn bot_todo_record_question_answered(
        &self,
        todo_id: &str,
        question_set_id: &str,
        total_questions: usize,
        answered_count: usize,
        prompt_quote: Option<&str>,
        answers_body: &str,
    ) -> Result<Option<BotTodoDetail>> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("begin immediate bot_todo_record_question_answered tx")?;

        let Some(existing) = find_todo_base_conn(&tx, todo_id)? else {
            tx.commit()?;
            return Ok(None);
        };
        let now = now_utc_iso();

        let existing_qa_title: Option<String> = tx
            .query_row(
                r#"
                SELECT meta_json FROM bot_todo_activities
                WHERE todo_id = ?1
                  AND question_set_id = ?2
                  AND kind = 'question_asked'
                ORDER BY created_at DESC, rowid DESC
                LIMIT 1
                "#,
                params![existing.id, question_set_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| {
                v.get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });

        let answered_label = match existing_qa_title.as_deref() {
            Some(t) => format!("已回答 {answered_count}/{total_questions}：{t}"),
            None => format!("已回答 {answered_count}/{total_questions}"),
        };
        let updated_meta = json!({
            "total": total_questions,
            "answered": answered_count,
            "title": existing_qa_title,
        });
        tx.execute(
            r#"
            UPDATE bot_todo_activities
            SET body = ?1, meta_json = ?2
            WHERE todo_id = ?3
              AND question_set_id = ?4
              AND kind = 'question_asked'
            "#,
            params![
                answered_label,
                updated_meta.to_string(),
                existing.id,
                question_set_id,
            ],
        )?;

        let remaining_active = count_active_linked_subtasks_conn(&tx, &existing.id, None)?;
        let other_pending_decisions =
            count_pending_decisions_for_todo_conn(&tx, &existing.id, Some(question_set_id))?;
        let should_resume = existing.status == "waiting"
            && remaining_active == 0
            && other_pending_decisions == 0;
        let next_status = if should_resume {
            "in_progress"
        } else {
            existing.status.as_str()
        };

        tx.execute(
            "UPDATE bot_todos SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![next_status, now, existing.id],
        )?;

        insert_activity_conn(
            &tx,
            &existing.id,
            "user",
            None,
            "你",
            None,
            "question_answered",
            should_resume.then_some("waiting"),
            should_resume.then_some("in_progress"),
            answers_body,
            Some(&existing.thread_id),
            None,
            Some(question_set_id),
            &json!({
                "promptQuote": prompt_quote.map(str::trim).filter(|s| !s.is_empty()),
                "total": total_questions,
                "answered": answered_count,
            }),
            &now,
        )?;

        let detail = load_todo_detail_conn(&tx, &existing.id)?;
        tx.commit()?;
        Ok(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::plan_qa::{
        create_structured_question_set_with_surface, StructuredQuestionItem,
        StructuredQuestionOption,
    };
    use crate::traits::StoreApi;
    use crate::types::CreateThreadRequest;
    use tempfile::TempDir;

    fn sample_create_params(title: &str) -> CreateBotTodoParams {
        CreateBotTodoParams {
            bot_id: "bot-chief".to_string(),
            bot_handle: "@chief".to_string(),
            bot_name: "总管".to_string(),
            thread_id: "thr-chief-main".to_string(),
            repo_id: Some("repo-keel".to_string()),
            title: title.to_string(),
            acceptance_criteria: "输出清晰根因与修改建议".to_string(),
            status: Some("in_progress".to_string()),
            priority: Some("P1".to_string()),
            created_by: Some("bot".to_string()),
            actor_id: None,
            actor_name: None,
            actor_handle: None,
            initial_body: None,
            child_thread_id: None,
            question_set_id: None,
            client_op_id: None,
            firewall_tainted: false,
        }
    }

    #[test]
    fn test_normalize_title_strips_leading_seq_only() -> Result<()> {
        assert_eq!(normalize_todo_title("#7 排查 OpenAPI 字段")?, "排查 OpenAPI 字段");
        assert_eq!(normalize_todo_title("#12: 修复登录态")?, "修复登录态");
        assert_eq!(normalize_todo_title("#3：#4 核对接口")?, "核对接口");
        assert_eq!(normalize_todo_title("PR #7 评审记录")?, "PR #7 评审记录");
        assert!(normalize_todo_title("#7").is_err());
        Ok(())
    }

    #[test]
    fn test_monotonic_seq_never_reused_after_delete_and_60s_dedup() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;

        let r1 = store.bot_todo_create(sample_create_params("#1 第一项"))?;
        assert!(!r1.deduped);
        assert_eq!(r1.detail.todo.seq, 1);
        assert_eq!(r1.detail.todo.title, "第一项");

        // 60s idempotent dedup on identical thread + title must NOT burn seq #2
        let dup = store.bot_todo_create(sample_create_params("第一项"))?;
        assert!(dup.deduped);
        assert_eq!(dup.detail.todo.id, r1.detail.todo.id);
        assert_eq!(dup.detail.todo.seq, 1);

        let r2 = store.bot_todo_create(sample_create_params("第二项"))?;
        assert_eq!(r2.detail.todo.seq, 2);

        let r3 = store.bot_todo_create(sample_create_params("第三项"))?;
        assert_eq!(r3.detail.todo.seq, 3);

        // Delete #3 -> next created todo MUST be #4, never #3
        let del = store.bot_todo_delete("#3")?;
        assert_eq!(del.seq, 3);
        assert!(store.bot_todo_get_detail("#3", None)?.is_none());

        let r4 = store.bot_todo_create(sample_create_params("第四项"))?;
        assert_eq!(r4.detail.todo.seq, 4);
        Ok(())
    }

    #[test]
    fn test_multi_subtask_settlement_keeps_waiting_until_all_done_and_never_auto_closes() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;

        let parent = store.create_thread(CreateThreadRequest {
            id: Some("thr-chief-main".into()),
            slug: "总管主聊天".into(),
            repo: "global".into(),
            ..Default::default()
        })?;
        let mut c1 = store.create_thread(CreateThreadRequest {
            id: Some("child-1".into()),
            slug: "fe-audit".into(),
            repo: "global".into(),
            ..Default::default()
        })?;
        c1.parent_thread_id = Some(parent.id.clone());
        c1.thread_source = Some("subagent".into());
        c1.delegated_role = Some("前端排查".into());
        c1.delegated_status = Some("running".into());
        store.save_thread(&c1)?;

        let mut c2 = store.create_thread(CreateThreadRequest {
            id: Some("child-2".into()),
            slug: "be-audit".into(),
            repo: "global".into(),
            ..Default::default()
        })?;
        c2.parent_thread_id = Some(parent.id.clone());
        c2.thread_source = Some("subagent".into());
        c2.delegated_role = Some("后端排查".into());
        c2.delegated_status = Some("running".into());
        store.save_thread(&c2)?;

        let created = store.bot_todo_create(sample_create_params("双路排查根因"))?;
        let todo_ref = format!("#{}", created.detail.todo.seq);

        let linked1 = store
            .bot_todo_link_subtask(&todo_ref, &c1.id, "总管", Some("@chief"), "派发前端排查")?
            .expect("linked c1");
        assert_eq!(linked1.todo.status, "in_progress");

        let linked2 = store
            .bot_todo_link_subtask(&todo_ref, &c2.id, "总管", Some("@chief"), "派发后端排查")?
            .expect("linked c2");
        assert_eq!(linked2.todo.linked_subtasks.len(), 2);
        assert_eq!(linked2.todo.status, "in_progress");

        // Close guard must reject premature close while c1/c2 are running
        let premature = store.bot_todo_update(UpdateBotTodoParams {
            todo_ref: todo_ref.clone(),
            status: Some("done".into()),
            ..Default::default()
        });
        assert!(
            premature
                .as_ref()
                .is_err_and(|e| e.to_string().contains("CLOSE_GUARD_BLOCKED")),
            "must block closing while subtasks are running: {premature:?}"
        );

        // First subtask settles while c2 is still running -> stays `in_progress`
        c1.delegated_status = Some("done".into());
        store.save_thread(&c1)?;
        let after_c1 = store
            .bot_todo_on_subtask_settled(&c1.id, "done", "前端排查", None, "前端完成")?
            .expect("settled c1");
        assert_eq!(after_c1.todo.status, "in_progress");

        // Second subtask settles -> ALL settled -> stays `in_progress`, NEVER auto-closes to `done`
        c2.delegated_status = Some("done".into());
        store.save_thread(&c2)?;
        let after_c2 = store
            .bot_todo_on_subtask_settled(&c2.id, "done", "后端排查", None, "后端完成")?
            .expect("settled c2");
        assert_eq!(after_c2.todo.status, "in_progress");

        // Verify `linked_todo_seq` hydrated on child thread reads
        let reloaded_c1 = store.get_thread(&c1.id)?.expect("c1 exists");
        assert_eq!(reloaded_c1.linked_todo_id.as_deref(), Some(created.detail.todo.id.as_str()));
        assert_eq!(reloaded_c1.linked_todo_seq, Some(created.detail.todo.seq));
        Ok(())
    }

    #[test]
    fn test_sidebar_question_exempt_from_queue_blocking_while_chat_dock_blocks() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;
        let tid = "thr-bot-qa";

        let created = store.bot_todo_create(CreateBotTodoParams {
            thread_id: tid.to_string(),
            ..sample_create_params("拍板事项")
        })?;

        let sample_q = vec![StructuredQuestionItem {
            id: "q1".into(),
            question: "是否同步补齐接口字段？".into(),
            description: None,
            multi_select: false,
            allow_free_text: true,
            required: true,
            options: vec![
                StructuredQuestionOption {
                    id: "opt-1".into(),
                    label: "立即修改".into(),
                    description: None,
                    recommended: true,
                },
                StructuredQuestionOption {
                    id: "opt-2".into(),
                    label: "暂不修改".into(),
                    description: None,
                    recommended: false,
                },
            ],
        }];

        // Mount sidebar decision -> queue MUST NOT be blocked
        let sidebar_qs = create_structured_question_set_with_surface(
            tmp.path(),
            tid,
            "接口范围拍板",
            None,
            sample_q.clone(),
            Some(&created.detail.todo.id),
            "todo_sidebar",
        )?;
        assert_eq!(sidebar_qs.surface.as_deref(), Some("todo_sidebar"));
        assert!(!store.queue_has_pending_questions(tid)?);

        let attached = store
            .bot_todo_attach_question_set(
                &created.detail.todo.id,
                &sidebar_qs.id,
                1,
                "接口范围拍板",
                "总管",
                Some("@chief"),
            )?
            .expect("attached");
        assert!(attached.todo.has_pending_decision);
        assert_eq!(attached.todo.status, "waiting");
        assert_eq!(
            attached.active_question_set.as_ref().map(|q| q.id.as_str()),
            Some(sidebar_qs.id.as_str())
        );

        // Normal `chat_dock` question on another thread MUST still block queue!
        let _dock_qs = create_structured_question_set_with_surface(
            tmp.path(),
            "thr-normal-chat",
            "普通澄清",
            None,
            sample_q,
            None,
            "chat_dock",
        )?;
        assert!(store.queue_has_pending_questions("thr-normal-chat")?);

        // Recording answer preserves decision title in `question_asked` activity
        let answered = store
            .bot_todo_record_question_answered(
                &created.detail.todo.id,
                &sidebar_qs.id,
                1,
                1,
                Some("是否同步补齐接口字段？"),
                "是否同步补齐接口字段？ → 立即修改",
            )?
            .expect("answered");
        let qa_act = answered
            .activities
            .iter()
            .find(|a| a.kind == "question_asked")
            .expect("question_asked activity");
        assert!(qa_act.body.contains("已回答 1/1：接口范围拍板"));

        // Deleting a todo with a pending sidebar decision cancels the orphaned question set
        let created2 = store.bot_todo_create(CreateBotTodoParams {
            thread_id: tid.to_string(),
            ..sample_create_params("待删拍板事项")
        })?;
        let orphan_qs = create_structured_question_set_with_surface(
            tmp.path(),
            tid,
            "孤立拍板",
            None,
            vec![StructuredQuestionItem {
                id: "q2".into(),
                question: "继续吗？".into(),
                description: None,
                multi_select: false,
                allow_free_text: false,
                required: true,
                options: vec![StructuredQuestionOption {
                    id: "o1".into(),
                    label: "是".into(),
                    description: None,
                    recommended: true,
                }],
            }],
            Some(&created2.detail.todo.id),
            "todo_sidebar",
        )?;
        store.bot_todo_delete(&created2.detail.todo.id)?;
        let listed = crate::commands::plan_qa::list_structured_questions_in_dir(tmp.path(), tid)?;
        let orphan_after = listed.iter().find(|q| q.id == orphan_qs.id).expect("qs row exists");
        assert_eq!(orphan_after.status, "cancelled");
        assert!(orphan_after.todo_id.is_none());
        Ok(())
    }

    #[test]
    fn test_link_subtask_inherits_firewalled_repo_onto_global_todo() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;
        let fw_repo = store.add_repo(
            "secret-core".to_string(),
            "/tmp/secret-core".to_string(),
        )?;
        store.set_repo_firewall(&fw_repo.id, true)?;

        let mut child = store.create_thread(CreateThreadRequest {
            id: Some("sub-fw-1".into()),
            slug: "fw-child".into(),
            repo: fw_repo.id.clone(),
            ..Default::default()
        })?;
        child.thread_source = Some("subagent".into());
        child.delegated_status = Some("running".into());
        store.save_thread(&child)?;

        let mut params = sample_create_params("跨仓安全审计");
        params.repo_id = None;
        let created = store.bot_todo_create(params)?;
        assert!(created.detail.todo.repo_id.is_none());

        let linked = store
            .bot_todo_link_subtask(&created.detail.todo.id, &child.id, "总管", Some("@chief"), "派发审计")?
            .expect("linked");
        assert_eq!(linked.todo.repo_id.as_deref(), Some(fw_repo.id.as_str()));
        // Linking an active subtask must transition `todo` -> `in_progress`, never mis-flipping to `waiting`
        assert_eq!(linked.todo.status, "in_progress");
        Ok(())
    }

    fn base_update_params(todo_ref: &str) -> UpdateBotTodoParams {
        UpdateBotTodoParams {
            todo_ref: todo_ref.to_string(),
            bot_id_hint: None,
            status: None,
            title: None,
            acceptance_criteria: None,
            priority: None,
            resolution_summary: None,
            assignee_bot_id: None,
            assignee_bot_handle: None,
            assignee_bot_name: None,
            child_thread_id: None,
            question_set_id: None,
            body: None,
            actor_kind: Some("bot".into()),
            actor_id: Some("bot-chief".into()),
            actor_name: Some("总管".into()),
            actor_handle: Some("@chief".into()),
            expected_version: None,
            force_reason: None,
            waiting_note: None,
            deliverable_links: None,
            anchor_stream_item_id: None,
            mark_deliverable_read: None,
        }
    }

    #[test]
    fn test_close_guard_optimistic_lock_user_cancel_lock_and_dedup() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;

        // 1. Open dedup_key deduplication via `dedup:` client_op_id
        let mut p1 = sample_create_params("实现未读交付收件箱");
        p1.client_op_id = Some("dedup:deliverable-inbox-v1".into());
        let first = store.bot_todo_create(p1)?;
        assert!(!first.deduped);

        let mut p2 = sample_create_params("实现未读交付收件箱（重复调用）");
        p2.client_op_id = Some("dedup:deliverable-inbox-v1".into());
        let dup = store.bot_todo_create(p2)?;
        assert!(dup.deduped);
        assert_eq!(dup.detail.todo.id, first.detail.todo.id);

        // 2. Attach running subtask -> Close Guard rejects bot_todo_update(status="done") without force_reason
        let mut child = store.create_thread(CreateThreadRequest {
            id: Some("sub-guard-1".into()),
            slug: "worker-guard".into(),
            repo: "global-space".into(),
            ..Default::default()
        })?;
        child.thread_source = Some("subagent".into());
        child.delegated_status = Some("running".into());
        store.save_thread(&child)?;
        store.bot_todo_link_subtask(&first.detail.todo.id, &child.id, "总管", Some("@chief"), "派发")?;

        let mut close_req = base_update_params(&first.detail.todo.id);
        close_req.status = Some("done".into());
        close_req.resolution_summary = Some("提前收口".into());
        let blocked = store.bot_todo_update(close_req);
        assert!(blocked.is_err());
        assert!(blocked.unwrap_err().to_string().contains("CLOSE_GUARD_BLOCKED"));

        // 3. Optimistic lock rejects stale expected_version
        let mut stale_req = base_update_params(&first.detail.todo.id);
        stale_req.title = Some("新标题".into());
        stale_req.expected_version = Some(999);
        let stale = store.bot_todo_update(stale_req);
        assert!(stale.is_err());
        assert!(stale.unwrap_err().to_string().contains("CONFLICT_VERSION_MISMATCH"));

        // 4. Explicit force_reason overrides Close Guard cleanly
        let mut force_req = base_update_params(&first.detail.todo.id);
        force_req.status = Some("done".into());
        force_req.resolution_summary = Some("强制完成".into());
        force_req.force_reason = Some("验收已独立完成".into());
        let forced = store.bot_todo_update(force_req)?;
        assert_eq!(forced.todo.status, "done");

        // 5. User-cancelled todo cannot be reopened by a Bot (USER_CANCELLED_LOCKED)
        let second = store.bot_todo_create(sample_create_params("主人取消测试"))?;
        let mut cancel_req = base_update_params(&second.detail.todo.id);
        cancel_req.status = Some("cancelled".into());
        cancel_req.actor_kind = Some("user".into());
        cancel_req.actor_id = None;
        cancel_req.actor_name = Some("你".into());
        cancel_req.actor_handle = None;
        store.bot_todo_update(cancel_req)?;

        let mut reopen_req = base_update_params(&second.detail.todo.id);
        reopen_req.status = Some("in_progress".into());
        let bot_reopen = store.bot_todo_update(reopen_req);
        assert!(bot_reopen.is_err());
        assert!(bot_reopen.unwrap_err().to_string().contains("USER_CANCELLED_LOCKED"));
        Ok(())
    }

    #[test]
    fn test_deliverable_unread_auto_link_extraction_and_mark_read_preserves_payload() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;

        let created = store.bot_todo_create(sample_create_params("专题 3 全栈交付"))?;
        let mut child = store.create_thread(CreateThreadRequest {
            id: Some("sub-diff-1".into()),
            slug: "orca-worker".into(),
            repo: "global-space".into(),
            ..Default::default()
        })?;
        child.thread_source = Some("subagent".into());
        child.delegated_status = Some("done".into());
        child.files = vec![crate::types::DiffFile {
            path: "src-tauri/src/bot_scheduler.rs".into(),
            short: "bot_scheduler.rs".into(),
            summary: "scheduler update".into(),
            worker_id: "w1".into(),
            add: 42,
            del: 5,
            lines: Vec::new(),
        }];
        store.save_thread(&child)?;
        store.bot_todo_link_subtask(&created.detail.todo.id, &child.id, "总管", Some("@chief"), "派发")?;

        // Bot closes todo with resolution_summary -> deliverable_unread = true & links extracted automatically
        let summary = "已完成实施，参见 [Spec](file:///Users/example/.keel/specs/bench-3-orca-bot-details.md) 、commit a1b2c3d4 与 https://github.com/example/keel/releases/tag/v0.4.26";
        let mut done_req = base_update_params(&created.detail.todo.id);
        done_req.status = Some("done".into());
        done_req.resolution_summary = Some(summary.into());
        let done = store.bot_todo_update(done_req)?;
        assert!(done.todo.deliverable_unread);
        let deliv = done.todo.deliverable.as_ref().expect("deliverable payload");
        assert!(deliv.summary_markdown.contains("已完成实施"));
        let kinds: Vec<&str> = deliv.links.iter().map(|l| l.kind.as_str()).collect();
        assert!(kinds.contains(&"spec"), "expected spec link, got {kinds:?}");
        assert!(kinds.contains(&"commit"), "expected commit link, got {kinds:?}");
        assert!(kinds.contains(&"release"), "expected release link, got {kinds:?}");
        assert!(kinds.contains(&"diff"), "expected subtask diff link, got {kinds:?}");

        // User-closed todo does NOT trigger deliverable_unread
        let user_todo = store.bot_todo_create(sample_create_params("主人手动结单"))?;
        let mut user_req = base_update_params(&user_todo.detail.todo.id);
        user_req.status = Some("done".into());
        user_req.resolution_summary = Some("手动关闭".into());
        user_req.actor_kind = Some("user".into());
        user_req.actor_id = None;
        user_req.actor_name = Some("你".into());
        user_req.actor_handle = None;
        let user_done = store.bot_todo_update(user_req)?;
        assert!(!user_done.todo.deliverable_unread);

        // Marking deliverable read clears unread bit while permanently retaining deliverable payload
        let read_resp = store.bot_todo_mark_deliverable_read(&created.detail.todo.id, None)?;
        assert_eq!(read_resp.updated_count, 1);
        let after = store.bot_todo_get_detail(&created.detail.todo.id, None)?.unwrap();
        assert!(!after.todo.deliverable_unread);
        assert!(after.todo.deliverable.is_some());
        assert_eq!(after.todo.deliverable.as_ref().unwrap().links.len(), deliv.links.len());

        // P2-2: Calling mark_deliverable_read a second time is an idempotent no-op (updated_count == 0)
        let second_read = store.bot_todo_mark_deliverable_read(&created.detail.todo.id, None)?;
        assert_eq!(second_read.updated_count, 0);
        assert!(second_read.updated_todos.is_empty());
        Ok(())
    }

    #[test]
    fn test_round1_regressions_user_cancel_blocks_done_unsafe_links_and_utf8_commit() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;

        // P1-3: Bot trying to flip user-cancelled todo to `done` MUST be blocked by USER_CANCELLED_LOCKED
        let cancelled = store.bot_todo_create(sample_create_params("主人取消禁止改完成"))?;
        let mut user_cancel = base_update_params(&cancelled.detail.todo.id);
        user_cancel.status = Some("cancelled".into());
        user_cancel.actor_kind = Some("user".into());
        user_cancel.actor_id = None;
        user_cancel.actor_name = Some("你".into());
        user_cancel.actor_handle = None;
        store.bot_todo_update(user_cancel)?;

        let mut bot_done = base_update_params(&cancelled.detail.todo.id);
        bot_done.status = Some("done".into());
        bot_done.resolution_summary = Some("尝试强行结单".into());
        let err = store.bot_todo_update(bot_done).unwrap_err();
        assert!(
            err.to_string().contains("USER_CANCELLED_LOCKED"),
            "expected USER_CANCELLED_LOCKED, got: {err}"
        );

        // P1-2: Non-ASCII commit URL never panics & unsafe explicit deliverable_links are sanitized out
        let safe_todo = store.bot_todo_create(sample_create_params("链接安全校验"))?;
        let mut req = base_update_params(&safe_todo.detail.todo.id);
        req.status = Some("done".into());
        req.resolution_summary = Some(
            "检查非 ASCII URL https://github.com/org/repo/commit/中文哈希字符测试 与正常提交 https://github.com/org/repo/commit/abcdef1234567".into(),
        );
        req.deliverable_links = Some(vec![
            crate::types::BotTodoDeliverableLink {
                kind: "file".into(),
                label: "bad traversal".into(),
                target: "/tmp/../etc/passwd".into(),
            },
            crate::types::BotTodoDeliverableLink {
                kind: "url".into(),
                label: "bad js".into(),
                target: "javascript:alert(1)".into(),
            },
            crate::types::BotTodoDeliverableLink {
                kind: "spec".into(),
                label: "good spec".into(),
                target: "/Users/example/.keel/specs/bench-3-orca-bot-details.md".into(),
            },
        ]);
        let done = store.bot_todo_update(req)?;
        let links = &done.todo.deliverable.as_ref().unwrap().links;
        assert!(links.iter().all(|l| !l.target.contains("..")));
        assert!(links.iter().all(|l| !l.target.starts_with("javascript:")));
        assert!(links.iter().any(|l| l.target.ends_with("bench-3-orca-bot-details.md")));
        assert!(links.iter().any(|l| l.kind == "commit" && l.label.contains("abcdef1")));
        Ok(())
    }
}

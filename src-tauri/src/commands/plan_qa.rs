use crate::state::AppState;
use crate::traits::{EventSink, StoreApi};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tauri::State;

/// Default context lines included around each hunk in artifact revision diffs.
const DEFAULT_DIFF_CONTEXT_LINES: usize = 3;

/// DP cell cap for exact LCS diff before falling back to prefix/suffix block diff.
const MAX_LCS_DP_CELLS: usize = 2_000_000;

fn default_true() -> bool {
    true
}

/* =========================================================================
 * Public DTOs (camelCase JSON)
 * ========================================================================= */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentAnnotation {
    pub id: String,
    pub thread_id: String,
    /// `"plan" | "artifact" | "diff"`
    pub target_type: String,
    pub target_id: String,
    pub block_id: String,
    pub quote: String,
    pub note: String,
    pub resolved: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddDocumentAnnotationRequest {
    pub thread_id: String,
    /// `"plan" | "artifact" | "diff"`
    pub target_type: String,
    pub target_id: String,
    pub block_id: String,
    #[serde(default)]
    pub quote: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactRevision {
    pub id: String,
    pub thread_id: String,
    pub artifact_id: String,
    pub version: i64,
    pub title: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_from_prev: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredQuestionOption {
    #[serde(default)]
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, alias = "isRecommended")]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredQuestionItem {
    #[serde(default)]
    pub id: String,
    #[serde(alias = "prompt")]
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, alias = "isMultiSelect")]
    pub multi_select: bool,
    #[serde(default = "default_true", alias = "allowOther")]
    pub allow_free_text: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<StructuredQuestionOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredQuestionAnswer {
    pub question_id: String,
    #[serde(default, alias = "selectedOptionIds")]
    pub selected_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "otherText")]
    pub free_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuredQuestionSet {
    pub id: String,
    pub thread_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_markdown: Option<String>,
    pub questions: Vec<StructuredQuestionItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Vec<StructuredQuestionAnswer>>,
    /// `"pending" | "answered" | "cancelled"`
    pub status: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
    /// True when the submitted answers were delivered directly to a live in-turn
    /// `ask_user_questions` MCP waiter (so the UI does not need to enqueue a separate chat message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_in_turn: Option<bool>,
    /// Optional linked Bot Todo ID when mounted non-blockingly in the right-panel Todo detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    /// Presentation surface: `"chat_dock"` (default blocking dock) or `"todo_sidebar"` (non-blocking).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateStructuredQuestionsRequest {
    pub thread_id: String,
    pub title: String,
    #[serde(default)]
    pub context_markdown: Option<String>,
    pub questions: Vec<StructuredQuestionItem>,
}

/* =========================================================================
 * SQLite Persistence (`keel.db`)
 * ========================================================================= */

fn open_db(data_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("failed to create data dir {}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let conn = Connection::open(&db_path)
        .with_context(|| format!("failed to open SQLite database {}", db_path.display()))?;
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS document_annotations (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            target_type TEXT NOT NULL CHECK (target_type IN ('plan', 'artifact', 'diff')),
            target_id TEXT NOT NULL,
            block_id TEXT NOT NULL,
            quote TEXT NOT NULL DEFAULT '',
            note TEXT NOT NULL,
            resolved INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_document_annotations_lookup
            ON document_annotations(thread_id, target_type, target_id, created_at);

        CREATE TABLE IF NOT EXISTS artifact_revisions (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            artifact_id TEXT NOT NULL,
            version INTEGER NOT NULL,
            title TEXT NOT NULL,
            content TEXT NOT NULL,
            diff_from_prev TEXT,
            created_at TEXT NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_artifact_revisions_unique_ver
            ON artifact_revisions(thread_id, artifact_id, version);
        CREATE INDEX IF NOT EXISTS idx_artifact_revisions_lookup
            ON artifact_revisions(thread_id, artifact_id, version DESC);

        CREATE TABLE IF NOT EXISTS structured_question_sets (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            title TEXT NOT NULL,
            context_markdown TEXT,
            questions_json TEXT NOT NULL,
            answers_json TEXT,
            status TEXT NOT NULL CHECK (status IN ('pending', 'answered', 'cancelled')),
            created_at TEXT NOT NULL,
            answered_at TEXT,
            todo_id TEXT,
            surface TEXT NOT NULL DEFAULT 'chat_dock'
        );
        CREATE INDEX IF NOT EXISTS idx_structured_question_sets_thread
            ON structured_question_sets(thread_id, created_at DESC);
        "#,
    )
    .context("failed to initialize plan_qa tables")?;

    ensure_plan_qa_column(&conn, "structured_question_sets", "todo_id", "TEXT")?;
    ensure_plan_qa_column(
        &conn,
        "structured_question_sets",
        "surface",
        "TEXT NOT NULL DEFAULT 'chat_dock'",
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_structured_question_sets_todo \
         ON structured_question_sets(todo_id, created_at DESC) WHERE todo_id IS NOT NULL",
        [],
    )
    .context("failed to create idx_structured_question_sets_todo")?;
    Ok(conn)
}

fn ensure_plan_qa_column(
    conn: &Connection,
    table: &str,
    column: &str,
    sql_type: &str,
) -> Result<()> {
    let exists: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE LOWER(name) = LOWER(?1)"
        ),
        params![column],
        |r| r.get(0),
    )?;
    if exists == 0 {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {sql_type}"),
            [],
        )?;
    }
    Ok(())
}

fn normalize_target_type(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "plan" => Ok("plan"),
        "artifact" => Ok("artifact"),
        "diff" => Ok("diff"),
        other => bail!(
            "unsupported annotation target_type `{other}` (expected \"plan\", \"artifact\", or \"diff\")"
        ),
    }
}

/* =========================================================================
 * 1. Line-Level Unified Diff Engine (Zero Extra Crates)
 * ========================================================================= */

#[derive(Debug, Clone, Copy)]
enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

/// Computes a clean unified line-level diff (`@@ -a,b +c,d @@`) from `old_text` to `new_text`.
/// Returns `None` if the two texts have identical line sequences.
pub fn compute_unified_line_diff(
    old_text: &str,
    new_text: &str,
    context_lines: usize,
) -> Option<String> {
    let old_lines: Vec<&str> = old_text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let new_lines: Vec<&str> = new_text.lines().map(|l| l.trim_end_matches('\r')).collect();

    if old_lines == new_lines {
        return None;
    }

    // 1. Trim common prefix & suffix to keep the DP subproblem compact.
    let mut prefix = 0usize;
    let min_len = old_lines.len().min(new_lines.len());
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    let max_suffix = (old_lines.len() - prefix).min(new_lines.len() - prefix);
    while suffix < max_suffix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];

    // 2. Build full edit script.
    let mut ops: Vec<DiffOp<'_>> = Vec::with_capacity(old_lines.len() + new_lines.len());
    for &l in &old_lines[..prefix] {
        ops.push(DiffOp::Equal(l));
    }

    let m = old_mid.len();
    let n = new_mid.len();
    if m == 0 {
        for &l in new_mid {
            ops.push(DiffOp::Insert(l));
        }
    } else if n == 0 {
        for &l in old_mid {
            ops.push(DiffOp::Delete(l));
        }
    } else if m.saturating_mul(n) <= MAX_LCS_DP_CELLS {
        // Exact bottom-up LCS DP table (flat row-major u32 array).
        let cols = n + 1;
        let mut dp = vec![0u32; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * cols + j] = if old_mid[i] == new_mid[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let mut i = 0usize;
        let mut j = 0usize;
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                ops.push(DiffOp::Equal(old_mid[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(old_mid[i]));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(new_mid[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(old_mid[i]));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(new_mid[j]));
            j += 1;
        }
    } else {
        // Bounded fallback for gigantic divergent artifacts to prevent OOM.
        for &l in old_mid {
            ops.push(DiffOp::Delete(l));
        }
        for &l in new_mid {
            ops.push(DiffOp::Insert(l));
        }
    }

    for &l in &old_lines[old_lines.len() - suffix..] {
        ops.push(DiffOp::Equal(l));
    }

    // 3. Assign 1-based line coordinates before each op and locate changed positions.
    let mut coords: Vec<(usize, usize)> = Vec::with_capacity(ops.len());
    let mut changed_indices: Vec<usize> = Vec::new();
    let mut old_ln = 1usize;
    let mut new_ln = 1usize;
    for (idx, op) in ops.iter().enumerate() {
        coords.push((old_ln, new_ln));
        match op {
            DiffOp::Equal(_) => {
                old_ln += 1;
                new_ln += 1;
            }
            DiffOp::Delete(_) => {
                changed_indices.push(idx);
                old_ln += 1;
            }
            DiffOp::Insert(_) => {
                changed_indices.push(idx);
                new_ln += 1;
            }
        }
    }

    if changed_indices.is_empty() {
        return None;
    }

    // 4. Merge changed spans expanded by `context_lines` into unified hunks.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for ch_idx in changed_indices {
        let start = ch_idx.saturating_sub(context_lines);
        let end = (ch_idx + context_lines).min(ops.len() - 1);
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 + 1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        ranges.push((start, end));
    }

    let mut out = String::new();
    for (start, end) in ranges {
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        for op in &ops[start..=end] {
            match op {
                DiffOp::Equal(_) => {
                    old_count += 1;
                    new_count += 1;
                }
                DiffOp::Delete(_) => old_count += 1,
                DiffOp::Insert(_) => new_count += 1,
            }
        }
        let (base_old, base_new) = coords[start];
        let old_start = if old_count == 0 {
            base_old.saturating_sub(1)
        } else {
            base_old
        };
        let new_start = if new_count == 0 {
            base_new.saturating_sub(1)
        } else {
            base_new
        };

        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for op in &ops[start..=end] {
            match op {
                DiffOp::Equal(l) => {
                    out.push(' ');
                    out.push_str(l);
                    out.push('\n');
                }
                DiffOp::Delete(l) => {
                    out.push('-');
                    out.push_str(l);
                    out.push('\n');
                }
                DiffOp::Insert(l) => {
                    out.push('+');
                    out.push_str(l);
                    out.push('\n');
                }
            }
        }
    }

    Some(out)
}

/* =========================================================================
 * 2. Public Rust Wiring Helpers (for `store_workspace` & `mcp_hub`)
 * ========================================================================= */

/// Records a new immutable revision of an artifact in `keel.db` (`artifact_revisions`),
/// automatically incrementing `version` and computing a clean line-level unified diff
/// (`diff_from_prev`) against the immediately preceding revision.
///
/// Designed for direct integration from `store_workspace::publish_artifact` and `mcp_hub`.
pub fn record_artifact_revision(
    data_dir: &Path,
    thread_id: &str,
    artifact_id: &str,
    title: &str,
    content: &str,
) -> Result<ArtifactRevision> {
    let clean_thread = thread_id.trim();
    let clean_artifact = artifact_id.trim();
    if clean_thread.is_empty() {
        bail!("thread_id cannot be empty");
    }
    if clean_artifact.is_empty() {
        bail!("artifact_id cannot be empty");
    }

    let mut conn = open_db(data_dir)?;
    let tx = conn.transaction().context("start artifact_revision tx")?;

    let prev: Option<(i64, String)> = tx
        .query_row(
            r#"
            SELECT version, content
            FROM artifact_revisions
            WHERE thread_id = ?1 AND artifact_id = ?2
            ORDER BY version DESC
            LIMIT 1
            "#,
            params![clean_thread, clean_artifact],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .context("query latest artifact revision")?;

    let (next_version, diff_from_prev) = match prev {
        Some((prev_ver, prev_content)) => (
            prev_ver + 1,
            compute_unified_line_diff(&prev_content, content, DEFAULT_DIFF_CONTEXT_LINES),
        ),
        None => (1, None),
    };

    let revision = ArtifactRevision {
        id: format!("arev-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        thread_id: clean_thread.to_string(),
        artifact_id: clean_artifact.to_string(),
        version: next_version,
        title: title.trim().to_string(),
        content: content.to_string(),
        diff_from_prev,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };

    tx.execute(
        r#"
        INSERT INTO artifact_revisions
            (id, thread_id, artifact_id, version, title, content, diff_from_prev, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        "#,
        params![
            revision.id,
            revision.thread_id,
            revision.artifact_id,
            revision.version,
            revision.title,
            revision.content,
            revision.diff_from_prev,
            revision.created_at,
        ],
    )
    .context("insert artifact_revision")?;

    tx.commit().context("commit artifact_revision tx")?;
    Ok(revision)
}

/// Creates and persists a structured clarification question set (`ask_user_questions`)
/// in `keel.db` (`structured_question_sets`).
///
/// Designed for direct integration from `mcp_hub` (`ask_user_questions` MCP tool) as well
/// as the Tauri command `create_structured_questions`.
pub fn create_structured_question_set(
    data_dir: &Path,
    thread_id: &str,
    title: &str,
    context_markdown: Option<&str>,
    questions: Vec<StructuredQuestionItem>,
) -> Result<StructuredQuestionSet> {
    create_structured_question_set_with_surface(
        data_dir,
        thread_id,
        title,
        context_markdown,
        questions,
        None,
        "chat_dock",
    )
}

/// Creates and persists a structured clarification question set with an explicit presentation
/// surface (`"chat_dock"` or `"todo_sidebar"`) and optional linked `todo_id`.
pub fn create_structured_question_set_with_surface(
    data_dir: &Path,
    thread_id: &str,
    title: &str,
    context_markdown: Option<&str>,
    questions: Vec<StructuredQuestionItem>,
    todo_id: Option<&str>,
    surface: &str,
) -> Result<StructuredQuestionSet> {
    let clean_thread = thread_id.trim();
    if clean_thread.is_empty() {
        bail!("thread_id cannot be empty");
    }
    if questions.is_empty() {
        bail!("structured question set must contain at least one question");
    }

    let clean_title = title.trim();
    let final_title = if clean_title.is_empty() {
        "需要确认的问题".to_string()
    } else {
        clean_title.to_string()
    };

    let clean_surface = match surface.trim().to_ascii_lowercase().as_str() {
        "todo_sidebar" => "todo_sidebar",
        _ => "chat_dock",
    };
    let clean_todo_id = todo_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // Normalize question & option IDs so callers omitting explicit IDs still get stable keys.
    let mut normalized_questions = Vec::with_capacity(questions.len());
    let mut used_q_ids: HashSet<String> = HashSet::new();
    for (q_idx, mut q) in questions.into_iter().enumerate() {
        q.question = q.question.trim().to_string();
        if q.question.is_empty() {
            bail!("question at index {q_idx} has empty text");
        }
        let mut qid = q.id.trim().to_string();
        if qid.is_empty() || !used_q_ids.insert(qid.clone()) {
            qid = format!("q-{}", q_idx + 1);
            used_q_ids.insert(qid.clone());
        }
        q.id = qid;

        let mut used_opt_ids: HashSet<String> = HashSet::new();
        for (o_idx, opt) in q.options.iter_mut().enumerate() {
            opt.label = opt.label.trim().to_string();
            let mut oid = opt.id.trim().to_string();
            if oid.is_empty() || !used_opt_ids.insert(oid.clone()) {
                oid = format!("opt-{}", o_idx + 1);
                used_opt_ids.insert(oid.clone());
            }
            opt.id = oid;
        }
        normalized_questions.push(q);
    }

    let clean_ctx = context_markdown
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let set = StructuredQuestionSet {
        id: format!("sqs-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        thread_id: clean_thread.to_string(),
        title: final_title,
        context_markdown: clean_ctx,
        questions: normalized_questions,
        answers: None,
        status: "pending".to_string(),
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        answered_at: None,
        delivered_in_turn: None,
        todo_id: clean_todo_id,
        surface: Some(clean_surface.to_string()),
    };

    let questions_json =
        serde_json::to_string(&set.questions).context("serialize structured questions")?;

    let conn = open_db(data_dir)?;
    conn.execute(
        r#"
        INSERT INTO structured_question_sets
            (id, thread_id, title, context_markdown, questions_json, answers_json, status, created_at, answered_at, todo_id, surface)
        VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, NULL, ?8, ?9)
        "#,
        params![
            set.id,
            set.thread_id,
            set.title,
            set.context_markdown,
            questions_json,
            set.status,
            set.created_at,
            set.todo_id,
            clean_surface,
        ],
    )
    .context("insert structured_question_set")?;

    Ok(set)
}

/// Formats an answered [`StructuredQuestionSet`] into a concise Markdown summary suitable for
/// injecting back into an Agent turn or MCP tool response.
pub fn format_structured_answers_summary(set: &StructuredQuestionSet) -> String {
    let mut lines = Vec::new();
    lines.push(format!("### 澄清问题已回复：{}", set.title));
    let answers = set.answers.as_deref().unwrap_or(&[]);

    for (idx, q) in set.questions.iter().enumerate() {
        let ans = answers.iter().find(|a| a.question_id == q.id);
        let mut chosen: Vec<String> = Vec::new();
        if let Some(a) = ans {
            for oid in &a.selected_options {
                if let Some(opt) = q.options.iter().find(|o| o.id == *oid || o.label == *oid) {
                    chosen.push(opt.label.clone());
                } else {
                    chosen.push(oid.clone());
                }
            }
            if let Some(other) = a.free_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                chosen.push(format!("补充说明：{other}"));
            }
        }
        let val = if chosen.is_empty() {
            "（未作答）".to_string()
        } else {
            chosen.join("；")
        };
        lines.push(format!("{}. **{}** → {}", idx + 1, q.question, val));
    }

    lines.join("\n")
}

/* =========================================================================
 * 3. Core Testable Data-Dir Operations
 * ========================================================================= */

pub fn list_document_annotations_in_dir(
    data_dir: &Path,
    thread_id: &str,
    target_type: Option<&str>,
    target_id: Option<&str>,
) -> Result<Vec<DocumentAnnotation>> {
    let clean_thread = thread_id.trim();
    if clean_thread.is_empty() {
        return Ok(Vec::new());
    }
    let clean_type = match target_type.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => Some(normalize_target_type(t)?),
        None => None,
    };
    let clean_target = target_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let conn = open_db(data_dir)?;
    let mut stmt = conn.prepare(
        r#"
        SELECT id, thread_id, target_type, target_id, block_id, quote, note, resolved, created_at
        FROM document_annotations
        WHERE thread_id = ?1
          AND (?2 IS NULL OR target_type = ?2)
          AND (?3 IS NULL OR target_id = ?3)
        ORDER BY created_at ASC
        "#,
    )?;

    let rows = stmt.query_map(params![clean_thread, clean_type, clean_target], |row| {
        let resolved_int: i64 = row.get(7)?;
        Ok(DocumentAnnotation {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            target_type: row.get(2)?,
            target_id: row.get(3)?,
            block_id: row.get(4)?,
            quote: row.get(5)?,
            note: row.get(6)?,
            resolved: resolved_int != 0,
            created_at: row.get(8)?,
        })
    })?;

    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

pub fn add_document_annotation_in_dir(
    data_dir: &Path,
    req: AddDocumentAnnotationRequest,
) -> Result<DocumentAnnotation> {
    let clean_thread = req.thread_id.trim();
    if clean_thread.is_empty() {
        bail!("thread_id cannot be empty");
    }
    let clean_type = normalize_target_type(&req.target_type)?;
    let clean_target = req.target_id.trim();
    if clean_target.is_empty() {
        bail!("target_id cannot be empty");
    }
    let clean_block = req.block_id.trim();
    if clean_block.is_empty() {
        bail!("block_id cannot be empty");
    }
    let clean_note = req.note.trim();
    if clean_note.is_empty() {
        bail!("annotation note cannot be empty");
    }

    let ann = DocumentAnnotation {
        id: format!("ann-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
        thread_id: clean_thread.to_string(),
        target_type: clean_type.to_string(),
        target_id: clean_target.to_string(),
        block_id: clean_block.to_string(),
        quote: req.quote.trim().to_string(),
        note: clean_note.to_string(),
        resolved: false,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };

    let conn = open_db(data_dir)?;
    conn.execute(
        r#"
        INSERT INTO document_annotations
            (id, thread_id, target_type, target_id, block_id, quote, note, resolved, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)
        "#,
        params![
            ann.id,
            ann.thread_id,
            ann.target_type,
            ann.target_id,
            ann.block_id,
            ann.quote,
            ann.note,
            ann.created_at,
        ],
    )?;

    Ok(ann)
}

pub fn resolve_document_annotation_in_dir(
    data_dir: &Path,
    id: &str,
    resolved: bool,
) -> Result<bool> {
    let clean_id = id.trim();
    if clean_id.is_empty() {
        bail!("annotation id cannot be empty");
    }
    let conn = open_db(data_dir)?;
    let affected = conn.execute(
        "UPDATE document_annotations SET resolved = ?1 WHERE id = ?2",
        params![if resolved { 1i64 } else { 0i64 }, clean_id],
    )?;
    Ok(affected > 0)
}

pub fn delete_document_annotation_in_dir(data_dir: &Path, id: &str) -> Result<bool> {
    let clean_id = id.trim();
    if clean_id.is_empty() {
        bail!("annotation id cannot be empty");
    }
    let conn = open_db(data_dir)?;
    let affected = conn.execute(
        "DELETE FROM document_annotations WHERE id = ?1",
        params![clean_id],
    )?;
    Ok(affected > 0)
}

pub fn build_annotation_revision_prompt_in_dir(
    data_dir: &Path,
    thread_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<String> {
    let clean_type = normalize_target_type(target_type)?;
    let annotations = list_document_annotations_in_dir(
        data_dir,
        thread_id,
        Some(clean_type),
        Some(target_id),
    )?;
    let unresolved: Vec<DocumentAnnotation> =
        annotations.into_iter().filter(|a| !a.resolved).collect();

    if unresolved.is_empty() {
        return Ok(String::new());
    }

    let kind_label = match clean_type {
        "plan" => "执行方案（Plan）",
        "artifact" => "文档产物（Artifact）",
        "diff" => "代码变更（Diff）",
        _ => "文档",
    };

    let mut prompt = format!(
        "请根据以下 {} 条行内批注，修订{kind_label}（目标 `{}`），逐条回应并更新对应内容：\n",
        unresolved.len(),
        target_id.trim()
    );

    for (idx, ann) in unresolved.iter().enumerate() {
        prompt.push_str(&format!("\n{}. 定位区块：`{}`\n", idx + 1, ann.block_id));
        if !ann.quote.is_empty() {
            let quoted = ann
                .quote
                .lines()
                .map(|l| format!("   > {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            prompt.push_str(&format!("   原文摘录：\n{quoted}\n"));
        }
        prompt.push_str(&format!("   修订意见：{}\n", ann.note));
    }

    prompt.push_str("\n请在保持未提及部分稳定的前提下完成修订，并简要总结每条批注的改动位置。");
    Ok(prompt)
}

pub fn list_artifact_revisions_in_dir(
    data_dir: &Path,
    thread_id: &str,
    artifact_id: &str,
) -> Result<Vec<ArtifactRevision>> {
    let clean_thread = thread_id.trim();
    let clean_artifact = artifact_id.trim();
    if clean_thread.is_empty() || clean_artifact.is_empty() {
        return Ok(Vec::new());
    }

    let conn = open_db(data_dir)?;
    let mut stmt = conn.prepare(
        r#"
        SELECT id, thread_id, artifact_id, version, title, content, diff_from_prev, created_at
        FROM artifact_revisions
        WHERE thread_id = ?1 AND artifact_id = ?2
        ORDER BY version DESC
        "#,
    )?;

    let rows = stmt.query_map(params![clean_thread, clean_artifact], |row| {
        Ok(ArtifactRevision {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            artifact_id: row.get(2)?,
            version: row.get(3)?,
            title: row.get(4)?,
            content: row.get(5)?,
            diff_from_prev: row.get(6)?,
            created_at: row.get(7)?,
        })
    })?;

    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn decode_question_set_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StructuredQuestionSet> {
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
        todo_id: row.get(9).unwrap_or(None),
        surface: row.get(10).unwrap_or_else(|_| Some("chat_dock".to_string())),
    })
}

pub fn list_structured_questions_in_dir(
    data_dir: &Path,
    thread_id: &str,
) -> Result<Vec<StructuredQuestionSet>> {
    let clean_thread = thread_id.trim();
    if clean_thread.is_empty() {
        return Ok(Vec::new());
    }

    let conn = open_db(data_dir)?;
    let mut stmt = conn.prepare(
        r#"
        SELECT id, thread_id, title, context_markdown, questions_json, answers_json,
               status, created_at, answered_at, todo_id, surface
        FROM structured_question_sets
        WHERE thread_id = ?1
        ORDER BY created_at DESC
        "#,
    )?;

    let rows = stmt.query_map(params![clean_thread], decode_question_set_row)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

pub fn list_pending_structured_questions_in_dir(
    data_dir: &Path,
) -> Result<Vec<StructuredQuestionSet>> {
    let conn = open_db(data_dir)?;
    let mut stmt = conn.prepare(
        r#"
        SELECT id, thread_id, title, context_markdown, questions_json, answers_json,
               status, created_at, answered_at, todo_id, surface
        FROM structured_question_sets
        WHERE status = 'pending'
        ORDER BY created_at DESC
        LIMIT 100
        "#,
    )?;

    let rows = stmt.query_map([], decode_question_set_row)?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

/// Atomically persists submitted answers for a pending question set.
/// Returns `(set, newly_answered)`: if the question set was ALREADY `answered`, returns
/// `(existing_set, false)` idempotently so rapid double-clicks / retries never append duplicate
/// Todo activities or enqueue duplicate `AgentWake` turns.
pub fn submit_structured_question_answers_in_dir_with_status(
    data_dir: &Path,
    question_set_id: &str,
    answers: Vec<StructuredQuestionAnswer>,
) -> Result<(StructuredQuestionSet, bool)> {
    let clean_id = question_set_id.trim();
    if clean_id.is_empty() {
        bail!("question_set_id cannot be empty");
    }

    let mut conn = open_db(data_dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .context("start submit answers tx")?;

    let mut set: StructuredQuestionSet = tx
        .query_row(
            r#"
            SELECT id, thread_id, title, context_markdown, questions_json, answers_json,
                   status, created_at, answered_at, todo_id, surface
            FROM structured_question_sets
            WHERE id = ?1
            "#,
            params![clean_id],
            decode_question_set_row,
        )
        .optional()?
        .ok_or_else(|| anyhow!("structured question set `{clean_id}` not found"))?;

    if set.status == "answered" {
        tx.commit().context("commit idempotent submit answers tx")?;
        return Ok((set, false));
    }
    if set.status == "cancelled" {
        bail!("structured question set `{clean_id}` has been cancelled");
    }

    // Normalize answers and validate single-select + required constraints.
    let mut normalized_answers = Vec::with_capacity(answers.len());
    for mut ans in answers {
        ans.question_id = ans.question_id.trim().to_string();
        ans.selected_options = ans
            .selected_options
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        ans.free_text = ans
            .free_text
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        normalized_answers.push(ans);
    }

    for q in &set.questions {
        let matched = normalized_answers.iter().find(|a| a.question_id == q.id);
        let selected_count = matched.map(|a| a.selected_options.len()).unwrap_or(0);
        let has_other = matched.and_then(|a| a.free_text.as_ref()).is_some();

        if !q.multi_select && selected_count > 1 {
            bail!(
                "question `{}` is single-select but received {} selected options",
                q.id,
                selected_count
            );
        }
        if q.required && selected_count == 0 && !has_other {
            bail!("required question `{}` must be answered", q.question);
        }
    }

    let answers_json =
        serde_json::to_string(&normalized_answers).context("serialize structured answers")?;
    let answered_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    let updated_rows = tx.execute(
        r#"
        UPDATE structured_question_sets
        SET answers_json = ?1, status = 'answered', answered_at = ?2
        WHERE id = ?3 AND status = 'pending'
        "#,
        params![answers_json, answered_at, clean_id],
    )?;
    tx.commit().context("commit submit answers tx")?;

    if updated_rows == 0 {
        return Ok((set, false));
    }

    set.answers = Some(normalized_answers);
    set.status = "answered".to_string();
    set.answered_at = Some(answered_at);
    Ok((set, true))
}

pub fn submit_structured_question_answers_in_dir(
    data_dir: &Path,
    question_set_id: &str,
    answers: Vec<StructuredQuestionAnswer>,
) -> Result<StructuredQuestionSet> {
    let (set, _) =
        submit_structured_question_answers_in_dir_with_status(data_dir, question_set_id, answers)?;
    Ok(set)
}

/* =========================================================================
 * 4. Tauri Commands (Track R: Plan/Artifact Annotations, Revisions & Q&A)
 * ========================================================================= */

#[tauri::command]
pub async fn list_document_annotations(
    state: State<'_, AppState>,
    thread_id: String,
    target_type: Option<String>,
    target_id: Option<String>,
) -> Result<Vec<DocumentAnnotation>, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || {
        list_document_annotations_in_dir(
            &data_dir,
            &thread_id,
            target_type.as_deref(),
            target_id.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_document_annotation(
    state: State<'_, AppState>,
    req: AddDocumentAnnotationRequest,
) -> Result<DocumentAnnotation, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || add_document_annotation_in_dir(&data_dir, req))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn resolve_document_annotation(
    state: State<'_, AppState>,
    id: String,
    resolved: bool,
) -> Result<bool, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || resolve_document_annotation_in_dir(&data_dir, &id, resolved))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_document_annotation(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || delete_document_annotation_in_dir(&data_dir, &id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn build_annotation_revision_prompt(
    state: State<'_, AppState>,
    thread_id: String,
    target_type: String,
    target_id: String,
) -> Result<String, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || {
        build_annotation_revision_prompt_in_dir(&data_dir, &thread_id, &target_type, &target_id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_artifact_revisions(
    state: State<'_, AppState>,
    thread_id: String,
    artifact_id: String,
) -> Result<Vec<ArtifactRevision>, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || {
        list_artifact_revisions_in_dir(&data_dir, &thread_id, &artifact_id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_structured_questions(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<Vec<StructuredQuestionSet>, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || list_structured_questions_in_dir(&data_dir, &thread_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_pending_structured_questions(
    state: State<'_, AppState>,
) -> Result<Vec<StructuredQuestionSet>, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || list_pending_structured_questions_in_dir(&data_dir))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_structured_questions(
    state: State<'_, AppState>,
    req: CreateStructuredQuestionsRequest,
) -> Result<StructuredQuestionSet, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || {
        create_structured_question_set(
            &data_dir,
            &req.thread_id,
            &req.title,
            req.context_markdown.as_deref(),
            req.questions,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/* =========================================================================
 * 3b. In-Turn Blocking Waiter Registry for MCP `ask_user_questions`
 * ========================================================================= */

struct PendingQuestionWaiter {
    thread_id: String,
    tx: tokio::sync::oneshot::Sender<StructuredQuestionSet>,
}

static QUESTION_WAITERS: OnceLock<Mutex<HashMap<String, PendingQuestionWaiter>>> = OnceLock::new();

fn question_waiters() -> &'static Mutex<HashMap<String, PendingQuestionWaiter>> {
    QUESTION_WAITERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// RAII guard that removes the waiter entry if the waiting MCP request times out,
/// is cancelled, or drops on client disconnect — ensuring subsequent user submissions
/// cleanly fall back to sending a follow-up message.
pub struct StructuredQuestionWaitGuard {
    question_set_id: String,
}

impl Drop for StructuredQuestionWaitGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = question_waiters().lock() {
            map.remove(&self.question_set_id);
        }
    }
}

/// Registers an in-turn waiter for `question_set_id` and returns `(receiver, guard)`.
pub fn register_structured_question_waiter(
    question_set_id: &str,
    thread_id: &str,
) -> (
    tokio::sync::oneshot::Receiver<StructuredQuestionSet>,
    StructuredQuestionWaitGuard,
) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if let Ok(mut map) = question_waiters().lock() {
        map.insert(
            question_set_id.to_string(),
            PendingQuestionWaiter {
                thread_id: thread_id.to_string(),
                tx,
            },
        );
    }
    (
        rx,
        StructuredQuestionWaitGuard {
            question_set_id: question_set_id.to_string(),
        },
    )
}

/// Delivers submitted answers directly to a waiting in-turn `ask_user_questions` MCP call.
/// Returns `true` if a live waiter accepted the answers; `false` otherwise.
pub fn deliver_structured_question_answers(answered: &StructuredQuestionSet) -> bool {
    let waiter = match question_waiters().lock() {
        Ok(mut map) => map.remove(&answered.id),
        Err(_) => None,
    };
    match waiter {
        Some(w) => w.tx.send(answered.clone()).is_ok(),
        None => false,
    }
}

/// Cancels all waiting in-turn `ask_user_questions` calls for `thread_id`
/// (e.g., when the user clicks Stop or the ACP session closes).
pub fn cancel_structured_question_waiters_for_thread(thread_id: &str) -> usize {
    let clean = thread_id.trim();
    if clean.is_empty() {
        return 0;
    }
    let Ok(mut map) = question_waiters().lock() else {
        return 0;
    };
    let keys: Vec<String> = map
        .iter()
        .filter(|(_, w)| w.thread_id == clean)
        .map(|(k, _)| k.clone())
        .collect();
    let count = keys.len();
    for key in keys {
        map.remove(&key);
    }
    count
}

#[tauri::command]
pub async fn submit_structured_question_answers(
    state: State<'_, AppState>,
    question_set_id: String,
    answers: Vec<StructuredQuestionAnswer>,
) -> Result<StructuredQuestionSet, String> {
    let data_dir = state.store.data_dir().clone();
    let (mut result, newly_answered) = tokio::task::spawn_blocking(move || {
        submit_structured_question_answers_in_dir_with_status(&data_dir, &question_set_id, answers)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    if !newly_answered {
        // Idempotent replay on already-answered set: do NOT duplicate timeline cards or Bot wakes.
        result.delivered_in_turn = Some(false);
        return Ok(result);
    }

    let delivered_in_turn = deliver_structured_question_answers(&result);
    result.delivered_in_turn = Some(delivered_in_turn);

    // Non-blocking right-stage Todo decision flow (`surface = "todo_sidebar"`):
    // 1. Update Todo activity timeline (`已回答 M/N` + user answer card) and transition waiting -> in_progress.
    // 2. Enqueue an invisible `AgentWake` onto the owning Bot's thread so it acts on the decision without
    //    rendering any raw system/user bubble in the main conversation stream.
    if let Some(ref linked_todo_id) = result.todo_id.clone() {
        let answers_slice = result.answers.as_deref().unwrap_or(&[]);
        let mut answer_lines: Vec<String> = Vec::with_capacity(result.questions.len());
        let mut answered_count = 0usize;
        for q in &result.questions {
            let ans = answers_slice.iter().find(|a| a.question_id == q.id);
            let mut chosen: Vec<String> = Vec::new();
            if let Some(a) = ans {
                for oid in &a.selected_options {
                    if let Some(opt) = q.options.iter().find(|o| o.id == *oid || o.label == *oid) {
                        chosen.push(opt.label.clone());
                    } else {
                        chosen.push(oid.clone());
                    }
                }
                if let Some(other) = a
                    .free_text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    chosen.push(other.to_string());
                }
            }
            if !chosen.is_empty() {
                answered_count += 1;
            }
            let val = if chosen.is_empty() {
                "（未作答）".to_string()
            } else {
                chosen.join("；")
            };
            answer_lines.push(format!("{} → {}", q.question, val));
        }
        let answers_body = answer_lines.join("\n");
        let prompt_quote = result
            .questions
            .last()
            .or_else(|| result.questions.first())
            .map(|q| q.question.clone());
        let total_questions = result.questions.len();

        let store_for_todo = state.store.clone();
        let todo_id_clone = linked_todo_id.clone();
        let qset_id_clone = result.id.clone();
        let answers_body_clone = answers_body.clone();
        let prompt_quote_clone = prompt_quote.clone();

        let updated_detail = tokio::task::spawn_blocking(move || {
            store_for_todo.bot_todo_record_question_answered(
                &todo_id_clone,
                &qset_id_clone,
                total_questions,
                answered_count,
                prompt_quote_clone.as_deref(),
                &answers_body_clone,
            )
        })
        .await
        .ok()
        .and_then(|r| r.ok())
        .flatten();

        if let Some(detail) = updated_detail {
            crate::commands::bot_todos::emit_todo_updated(state.events.as_ref(), &detail);

            if !delivered_in_turn {
                let target_thread_id = if detail.todo.thread_id.trim().is_empty() {
                    result.thread_id.clone()
                } else {
                    detail.todo.thread_id.clone()
                };
                if !target_thread_id.starts_with("bot-board:") {
                    let store_wake = state.store.clone();
                    let tid_for_lookup = target_thread_id.clone();
                    let bot_id_for_lookup = detail.todo.bot_id.clone();
                    let todo_repo_for_lookup = detail.todo.repo_id.clone();
                    let (engine, cwd, model_override, effort_override) =
                        tokio::task::spawn_blocking(move || {
                            let thread = store_wake.get_thread(&tid_for_lookup).ok().flatten();
                            let bots = store_wake.list_shared_bots().unwrap_or_default();
                            let bot = bots.iter().find(|b| b.id == bot_id_for_lookup);
                            let default_engine = store_wake
                                .get_settings()
                                .map(|s| s.default_engine)
                                .unwrap_or(crate::types::EngineId::Agy);
                            let engine = thread
                                .as_ref()
                                .and_then(|t| t.acp_engine)
                                .or_else(|| {
                                    bot.map(|b| crate::types::EngineId::from_str_lossy(&b.engine))
                                })
                                .unwrap_or(default_engine);
                            let cwd = thread
                                .as_ref()
                                .and_then(|t| t.worktree_path.clone())
                                .or_else(|| {
                                    let repo_key = thread
                                        .as_ref()
                                        .map(|t| t.repo.as_str())
                                        .or(todo_repo_for_lookup.as_deref())?;
                                    store_wake
                                        .list_repos()
                                        .ok()?
                                        .into_iter()
                                        .find(|r| r.id == repo_key || r.name == repo_key)
                                        .map(|r| r.path)
                                });
                            (
                                engine,
                                cwd,
                                bot.and_then(|b| b.model_id.clone()),
                                bot.and_then(|b| b.effort.clone()),
                            )
                        })
                        .await
                        .map_err(|e| e.to_string())?;

                    let wake_text = format!(
                        "[系统唤醒 · 事项拍板回执]\n主人在右侧事项 #{}（{}）完成了决策拍板（{}/{}）：\n{}\n\n请根据主人的拍板结论继续推进任务，或调用 `bot_todo(update)` 更新/关闭该事项，并在主聊天给出简短汇报（可附内联链接 [{}](keel://todo/{})）。",
                        detail.todo.seq,
                        detail.todo.title,
                        answered_count,
                        total_questions,
                        answers_body,
                        detail.todo.title,
                        detail.todo.seq
                    );

                    if let Err(err) = state
                        .queue
                        .enqueue_prompt(crate::types::EnqueueThreadPromptRequest {
                            thread_id: target_thread_id.clone(),
                            engine,
                            text: wake_text,
                            client_operation_id: None,
                            source: crate::types::QueuedMessageSource::AgentWake,
                            delivery: crate::types::PromptDeliveryPreference::Auto,
                            mention: None,
                            cwd,
                            agent_handle: Some(detail.todo.bot_handle.clone()),
                            custom_agent_id: None,
                            attachments: Vec::new(),
                            model_override,
                            effort_override,
                            skip_orchestration_hint: true,
                            steer_into_turn_id: None,
                            firewall_tainted: detail.todo.firewall_tainted,
                        })
                        .await
                    {
                        tracing::warn!(
                            todo_id = %detail.todo.id,
                            thread_id = %target_thread_id,
                            "Failed to enqueue invisible AgentWake for sidebar decision answer: {err}"
                        );
                    }
                }
            }
        }
    }

    state.events.emit_json(
        "qa:questions_answered",
        serde_json::json!({
            "threadId": result.thread_id,
            "questionSet": result,
            "deliveredInTurn": delivered_in_turn,
        }),
    );

    // Wake any queued messages on this thread that were blocked by pending structured questions.
    // When delivered_in_turn is true, the active turn is still running so schedule_drain keeps
    // other queued messages safely waiting until this turn finishes.
    state.queue.schedule_drain(result.thread_id.clone());
    Ok(result)
}

/* =========================================================================
 * Unit Tests
 * ========================================================================= */

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_tauri_generate_handler_compiles_for_all_plan_qa_commands() {
        let _builder = tauri::Builder::default().invoke_handler(tauri::generate_handler![
            list_document_annotations,
            add_document_annotation,
            resolve_document_annotation,
            delete_document_annotation,
            build_annotation_revision_prompt,
            list_artifact_revisions,
            list_structured_questions,
            list_pending_structured_questions,
            create_structured_questions,
            submit_structured_question_answers,
        ]);
    }

    #[test]
    fn test_document_annotation_crud_and_revision_prompt_builder() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path();

        let a1 = add_document_annotation_in_dir(
            data_dir,
            AddDocumentAnnotationRequest {
                thread_id: "thr-plan".into(),
                target_type: "plan".into(),
                target_id: "plan-v1".into(),
                block_id: "blk-2".into(),
                quote: "使用轮询检测状态变更".into(),
                note: "改成事件驱动，避免轮询浪费资源".into(),
            },
        )?;
        let a2 = add_document_annotation_in_dir(
            data_dir,
            AddDocumentAnnotationRequest {
                thread_id: "thr-plan".into(),
                target_type: "plan".into(),
                target_id: "plan-v1".into(),
                block_id: "blk-5".into(),
                quote: "直接删除旧表".into(),
                note: "先做双写备份再迁移".into(),
            },
        )?;
        // Different target type shouldn't mix into plan prompt
        let _a3 = add_document_annotation_in_dir(
            data_dir,
            AddDocumentAnnotationRequest {
                thread_id: "thr-plan".into(),
                target_type: "artifact".into(),
                target_id: "art-1".into(),
                block_id: "blk-1".into(),
                quote: "old".into(),
                note: "artifact note".into(),
            },
        )?;

        let plan_anns =
            list_document_annotations_in_dir(data_dir, "thr-plan", Some("plan"), Some("plan-v1"))?;
        assert_eq!(plan_anns.len(), 2);

        // Build prompt includes both unresolved plan annotations
        let prompt =
            build_annotation_revision_prompt_in_dir(data_dir, "thr-plan", "plan", "plan-v1")?;
        assert!(prompt.contains("2 条行内批注"));
        assert!(prompt.contains("blk-2"));
        assert!(prompt.contains("改成事件驱动"));
        assert!(prompt.contains("blk-5"));
        assert!(!prompt.contains("artifact note"));

        // Resolve a1 -> only a2 remains in revision prompt
        assert!(resolve_document_annotation_in_dir(data_dir, &a1.id, true)?);
        let prompt_after_resolve =
            build_annotation_revision_prompt_in_dir(data_dir, "thr-plan", "plan", "plan-v1")?;
        assert!(prompt_after_resolve.contains("1 条行内批注"));
        assert!(!prompt_after_resolve.contains("blk-2"));
        assert!(prompt_after_resolve.contains("blk-5"));

        // Delete a2 -> prompt becomes empty string
        assert!(delete_document_annotation_in_dir(data_dir, &a2.id)?);
        let empty_prompt =
            build_annotation_revision_prompt_in_dir(data_dir, "thr-plan", "plan", "plan-v1")?;
        assert!(empty_prompt.is_empty());

        // Reject invalid target_type
        assert!(add_document_annotation_in_dir(
            data_dir,
            AddDocumentAnnotationRequest {
                thread_id: "thr-plan".into(),
                target_type: "invalid".into(),
                target_id: "x".into(),
                block_id: "b1".into(),
                quote: String::new(),
                note: "note".into(),
            },
        )
        .is_err());

        Ok(())
    }

    #[test]
    fn test_artifact_revision_versioning_and_unified_line_diff() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path();

        let v1 = record_artifact_revision(
            data_dir,
            "thr-art",
            "art-spec",
            "Architecture Spec",
            "# Spec\n\nline 1\nline 2\nline 3\n",
        )?;
        assert_eq!(v1.version, 1);
        assert!(v1.diff_from_prev.is_none());

        let v2 = record_artifact_revision(
            data_dir,
            "thr-art",
            "art-spec",
            "Architecture Spec v2",
            "# Spec\n\nline 1\nline 2 updated\nline 3\nline 4 added\n",
        )?;
        assert_eq!(v2.version, 2);
        let diff_v2 = v2
            .diff_from_prev
            .as_deref()
            .expect("v2 must have unified diff from v1");
        assert!(diff_v2.contains("@@ -"));
        assert!(diff_v2.contains("-line 2\n"));
        assert!(diff_v2.contains("+line 2 updated\n"));
        assert!(diff_v2.contains("+line 4 added\n"));

        // Identical content produces None diff_from_prev cleanly
        let v3 = record_artifact_revision(
            data_dir,
            "thr-art",
            "art-spec",
            "Architecture Spec v3",
            "# Spec\n\nline 1\nline 2 updated\nline 3\nline 4 added\n",
        )?;
        assert_eq!(v3.version, 3);
        assert!(v3.diff_from_prev.is_none());

        // List returns newest-first (v3, v2, v1)
        let revisions = list_artifact_revisions_in_dir(data_dir, "thr-art", "art-spec")?;
        assert_eq!(revisions.len(), 3);
        assert_eq!(revisions[0].version, 3);
        assert_eq!(revisions[1].version, 2);
        assert_eq!(revisions[2].version, 1);

        // Edge cases of unified line diff (pure insert, pure delete, identical, multi-hunk)
        let pure_insert = compute_unified_line_diff("", "alpha\nbeta\n", 3).unwrap();
        assert!(pure_insert.starts_with("@@ -0,0 +1,2 @@\n+alpha\n+beta\n"));
        let pure_delete = compute_unified_line_diff("alpha\nbeta\n", "", 3).unwrap();
        assert!(pure_delete.starts_with("@@ -1,2 +0,0 @@\n-alpha\n-beta\n"));
        assert!(compute_unified_line_diff("same\n", "same\n", 3).is_none());

        let old_multi = (1..=15)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let new_multi = (1..=15)
            .map(|n| {
                if n == 2 {
                    "line 2 changed".to_string()
                } else if n == 14 {
                    "line 14 changed".to_string()
                } else {
                    format!("line {n}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let multi_diff = compute_unified_line_diff(&old_multi, &new_multi, 2).unwrap();
        assert_eq!(
            multi_diff.matches("@@ -").count(),
            2,
            "far-apart edits should emit 2 distinct hunks:\n{multi_diff}"
        );
        assert!(multi_diff.contains("-line 2\n+line 2 changed\n"));
        assert!(multi_diff.contains("-line 14\n+line 14 changed\n"));

        Ok(())
    }

    #[test]
    fn test_structured_questions_create_validate_and_submit_lifecycle() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path();

        let created = create_structured_question_set(
            data_dir,
            "thr-qa",
            "存储方案确认",
            Some("在开始实现前请确认以下两项设计决策："),
            vec![
                StructuredQuestionItem {
                    id: String::new(), // auto-assigned q-1
                    question: "默认持久化引擎选型？".into(),
                    description: Some("将影响多进程并发与备份体验".into()),
                    multi_select: false,
                    allow_free_text: true,
                    required: true,
                    options: vec![
                        StructuredQuestionOption {
                            id: String::new(), // auto-assigned opt-1
                            label: "SQLite WAL（推荐）".into(),
                            description: Some("零依赖、单文件、支持并发读".into()),
                            recommended: true,
                        },
                        StructuredQuestionOption {
                            id: "opt-json".into(),
                            label: "纯 JSON 文件".into(),
                            description: None,
                            recommended: false,
                        },
                    ],
                },
                StructuredQuestionItem {
                    id: "q-features".into(),
                    question: "需要同时开启哪些附加能力？".into(),
                    description: None,
                    multi_select: true,
                    allow_free_text: true,
                    required: false,
                    options: vec![
                        StructuredQuestionOption {
                            id: "diff".into(),
                            label: "行级版本 Diff".into(),
                            description: None,
                            recommended: true,
                        },
                        StructuredQuestionOption {
                            id: "prompt".into(),
                            label: "批注一键修订提示词".into(),
                            description: None,
                            recommended: true,
                        },
                    ],
                },
            ],
        )?;

        assert_eq!(created.status, "pending");
        assert_eq!(created.questions[0].id, "q-1");
        assert_eq!(created.questions[0].options[0].id, "opt-1");
        assert!(created.answers.is_none());

        // Reject missing required question
        assert!(submit_structured_question_answers_in_dir(data_dir, &created.id, vec![]).is_err());

        // Reject multiple options on a single-select question
        assert!(submit_structured_question_answers_in_dir(
            data_dir,
            &created.id,
            vec![StructuredQuestionAnswer {
                question_id: "q-1".into(),
                selected_options: vec!["opt-1".into(), "opt-json".into()],
                free_text: None,
            }],
        )
        .is_err());

        // Valid submission + idempotent duplicate submission guard
        let (submitted, newly_answered) = submit_structured_question_answers_in_dir_with_status(
            data_dir,
            &created.id,
            vec![
                StructuredQuestionAnswer {
                    question_id: "q-1".into(),
                    selected_options: vec!["opt-1".into()],
                    free_text: None,
                },
                StructuredQuestionAnswer {
                    question_id: "q-features".into(),
                    selected_options: vec!["diff".into(), "prompt".into()],
                    free_text: Some("保持快捷键一致".into()),
                },
            ],
        )?;
        assert!(newly_answered);
        assert_eq!(submitted.status, "answered");
        assert!(submitted.answered_at.is_some());
        assert_eq!(submitted.answers.as_ref().unwrap().len(), 2);

        // Re-submitting an already-answered set must be strictly idempotent (`newly_answered == false`)
        let (replay, newly_answered_2) = submit_structured_question_answers_in_dir_with_status(
            data_dir,
            &created.id,
            vec![StructuredQuestionAnswer {
                question_id: "q-1".into(),
                selected_options: vec!["opt-json".into()],
                free_text: None,
            }],
        )?;
        assert!(!newly_answered_2);
        assert_eq!(replay.answered_at, submitted.answered_at);
        assert_eq!(
            replay.answers.as_ref().unwrap()[0].selected_options,
            vec!["opt-1".to_string()]
        );

        let listed = list_structured_questions_in_dir(data_dir, "thr-qa")?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, "answered");

        let summary = format_structured_answers_summary(&listed[0]);
        assert!(summary.contains("SQLite WAL（推荐）"));
        assert!(summary.contains("行级版本 Diff"));
        assert!(summary.contains("保持快捷键一致"));

        // Answered question sets must not appear in pending inbox query, while new pending sets do
        assert!(list_pending_structured_questions_in_dir(data_dir)?.is_empty());
        let pending2 = create_structured_question_set(
            data_dir,
            "thr-qa-2",
            "待确认方案",
            None,
            vec![StructuredQuestionItem {
                id: "q-only".into(),
                question: "是否继续？".into(),
                description: None,
                options: vec![StructuredQuestionOption {
                    id: "yes".into(),
                    label: "继续".into(),
                    description: None,
                    recommended: true,
                }],
                multi_select: false,
                allow_free_text: false,
                required: true,
            }],
        )?;
        let pending_all = list_pending_structured_questions_in_dir(data_dir)?;
        assert_eq!(pending_all.len(), 1);
        assert_eq!(pending_all[0].id, pending2.id);
        assert_eq!(pending_all[0].thread_id, "thr-qa-2");

        Ok(())
    }
}

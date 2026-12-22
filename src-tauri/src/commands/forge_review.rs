use crate::state::AppState;
use crate::traits::StoreApi;
use crate::types::{AcpPromptRequest, EngineId, StreamItem};
use crate::workspace::diff::{self, ScopedGitDiffResponse};
use crate::workspace::forge::{
    self, ForgeIssueItem, ForgePrStatus, ForgeRepoInfo,
};
use crate::workspace::git::expand_tilde;
use chrono::{SecondsFormat, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use tauri::State;

/// Maximum diff characters included in an independent AI self-review prompt (~60 KiB).
const MAX_REVIEW_DIFF_CHARS: usize = 60_000;

/// Maximum characters stored in fallback summary when an LLM responds in non-JSON prose.
const MAX_FALLBACK_SUMMARY_CHARS: usize = 1_200;

/* =========================================================================
 * Public DTOs (camelCase JSON)
 * ========================================================================= */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiReviewFinding {
    pub id: String,
    pub report_id: String,
    pub thread_id: String,
    pub file: String,
    pub line: i64,
    /// `"P0" | "P1" | "P2"`
    pub severity: String,
    pub title: String,
    pub summary: String,
    pub suggestion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_snippet: Option<String>,
    pub dismissed: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSelfReviewReport {
    pub id: String,
    pub thread_id: String,
    pub scope: String,
    pub engine: String,
    pub summary: String,
    pub reviewed_files: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviewed_file_paths: Vec<String>,
    pub findings: Vec<AiReviewFinding>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSelfReviewRequest {
    pub thread_id: String,
    pub repo_path: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub checkpoint_ref: Option<String>,
    #[serde(default)]
    pub engine: Option<EngineId>,
    #[serde(default)]
    pub base_branch: Option<String>,
}

/* =========================================================================
 * SQLite Persistence (`ai_review_reports` & `ai_review_findings` on keel.db)
 * ========================================================================= */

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

        CREATE TABLE IF NOT EXISTS ai_review_reports (
            id TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            engine TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            reviewed_files_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_ai_review_reports_thread_created
            ON ai_review_reports(thread_id, created_at DESC);

        CREATE TABLE IF NOT EXISTS ai_review_findings (
            id TEXT PRIMARY KEY,
            report_id TEXT NOT NULL,
            thread_id TEXT NOT NULL,
            file TEXT NOT NULL,
            line INTEGER NOT NULL DEFAULT 1,
            severity TEXT NOT NULL CHECK (severity IN ('P0', 'P1', 'P2')),
            title TEXT NOT NULL,
            summary TEXT NOT NULL,
            suggestion TEXT NOT NULL DEFAULT '',
            code_snippet TEXT,
            dismissed INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            FOREIGN KEY (report_id) REFERENCES ai_review_reports(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_ai_review_findings_thread_created
            ON ai_review_findings(thread_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_ai_review_findings_report
            ON ai_review_findings(report_id);
        "#,
    )
    .map_err(|e| format!("failed to initialize ai_review tables: {e}"))?;
    Ok(conn)
}

pub fn persist_ai_review_report_in_dir(
    data_dir: &Path,
    report: &AiSelfReviewReport,
) -> Result<(), String> {
    let mut conn = open_db(data_dir)?;
    let tx = conn
        .transaction()
        .map_err(|e| format!("failed to start ai_review transaction: {e}"))?;

    let reviewed_files_json = serde_json::to_string(&report.reviewed_file_paths)
        .map_err(|e| format!("failed to serialize reviewed_file_paths: {e}"))?;

    tx.execute(
        r#"
        INSERT INTO ai_review_reports
            (id, thread_id, scope, engine, summary, reviewed_files_json, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
        params![
            report.id,
            report.thread_id,
            report.scope,
            report.engine,
            report.summary,
            reviewed_files_json,
            report.created_at,
        ],
    )
    .map_err(|e| format!("failed to insert ai_review_report: {e}"))?;

    for f in &report.findings {
        tx.execute(
            r#"
            INSERT INTO ai_review_findings
                (id, report_id, thread_id, file, line, severity, title, summary, suggestion, code_snippet, dismissed, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            "#,
            params![
                f.id,
                f.report_id,
                f.thread_id,
                f.file,
                f.line,
                f.severity,
                f.title,
                f.summary,
                f.suggestion,
                f.code_snippet,
                if f.dismissed { 1i64 } else { 0i64 },
                f.created_at,
            ],
        )
        .map_err(|e| format!("failed to insert ai_review_finding: {e}"))?;
    }

    tx.commit()
        .map_err(|e| format!("failed to commit ai_review transaction: {e}"))?;
    Ok(())
}

pub fn list_ai_review_findings_in_dir(
    data_dir: &Path,
    thread_id: &str,
) -> Result<Vec<AiReviewFinding>, String> {
    let clean_tid = thread_id.trim();
    if clean_tid.is_empty() {
        return Ok(Vec::new());
    }

    let conn = open_db(data_dir)?;
    let mut stmt = conn
        .prepare(
            r#"
            SELECT id, report_id, thread_id, file, line, severity, title, summary,
                   suggestion, code_snippet, dismissed, created_at
            FROM ai_review_findings
            WHERE thread_id = ?1
            ORDER BY
                dismissed ASC,
                CASE severity WHEN 'P0' THEN 0 WHEN 'P1' THEN 1 ELSE 2 END ASC,
                created_at DESC
            "#,
        )
        .map_err(|e| format!("failed to prepare list_ai_review_findings query: {e}"))?;

    let rows = stmt
        .query_map(params![clean_tid], |row| {
            let dismissed_int: i64 = row.get(10)?;
            Ok(AiReviewFinding {
                id: row.get(0)?,
                report_id: row.get(1)?,
                thread_id: row.get(2)?,
                file: row.get(3)?,
                line: row.get(4)?,
                severity: row.get(5)?,
                title: row.get(6)?,
                summary: row.get(7)?,
                suggestion: row.get(8)?,
                code_snippet: row.get(9)?,
                dismissed: dismissed_int != 0,
                created_at: row.get(11)?,
            })
        })
        .map_err(|e| format!("failed to query ai_review_findings: {e}"))?;

    let mut out = Vec::new();
    for item in rows {
        out.push(item.map_err(|e| format!("failed to decode ai_review_finding row: {e}"))?);
    }
    Ok(out)
}

pub fn dismiss_ai_review_finding_in_dir(
    data_dir: &Path,
    finding_id: &str,
    dismissed: bool,
) -> Result<bool, String> {
    let clean_id = finding_id.trim();
    if clean_id.is_empty() {
        return Err("finding_id cannot be empty".to_string());
    }
    let conn = open_db(data_dir)?;
    let affected = conn
        .execute(
            "UPDATE ai_review_findings SET dismissed = ?1 WHERE id = ?2",
            params![if dismissed { 1i64 } else { 0i64 }, clean_id],
        )
        .map_err(|e| format!("failed to update ai_review_finding dismissed state: {e}"))?;
    Ok(affected > 0)
}

/* =========================================================================
 * Prompt Building & Robust Structured JSON Extraction
 * ========================================================================= */

pub fn build_independent_review_prompt(scoped: &ScopedGitDiffResponse) -> String {
    let mut diff_section = String::new();
    let mut truncated_files = 0usize;

    for f in &scoped.diff.files {
        let header = format!(
            "\n### File: {} (+{} / -{})\n",
            f.path, f.add, f.del
        );
        if diff_section.len() + header.len() > MAX_REVIEW_DIFF_CHARS {
            truncated_files += 1;
            continue;
        }
        diff_section.push_str(&header);

        for line in &f.lines {
            let formatted = format!("L{}: {}\n", line.ln, line.code);
            if diff_section.len() + formatted.len() > MAX_REVIEW_DIFF_CHARS {
                diff_section.push_str("... [diff truncated for review budget] ...\n");
                break;
            }
            diff_section.push_str(&formatted);
        }
    }

    if truncated_files > 0 {
        diff_section.push_str(&format!(
            "\n... ({truncated_files} additional changed files omitted due to context budget) ...\n"
        ));
    }

    format!(
        r#"You are an independent, clean-context, READ-ONLY senior code reviewer (BugBot).
STRICT RULES:
1. DO NOT modify any files, create files, run mutating commands, or invoke write tools.
2. Review ONLY the scoped diff below with fresh, skeptical eyes for real defects:
   - P0: Security vulnerability, data loss/corruption, crash/panic, broken auth/access control, severe race condition.
   - P1: Functional bug, logic regression, unhandled error path, resource leak, subtle concurrency/edge-case flaw.
   - P2: Maintainability, performance bottleneck, missing validation, minor edge case.
3. Avoid stylistic nitpicks. If there are no concrete issues, return `"findings": []`.
4. Respond with ONLY a valid JSON object matching this exact schema (you may wrap it in a ```json code block):

```json
{{
  "summary": "中文 1-2 句简明总体评审结论",
  "findings": [
    {{
      "file": "relative/path/to/file.rs",
      "line": 42,
      "severity": "P0",
      "title": "简短清晰的问题标题",
      "summary": "具体缺陷成因与潜在影响（中文）",
      "suggestion": "明确可执行的修复方案（中文）",
      "codeSnippet": "可选的相关代码片段或修复示例"
    }}
  ]
}}
```

Review Scope: {scope} (branch: {branch}, files: {file_count}, +{add} / -{del})
--- DIFF START ---
{diff_section}
--- DIFF END ---"#,
        scope = scoped.scope,
        branch = scoped.diff.branch,
        file_count = scoped.diff.files.len(),
        add = scoped.diff.total_add,
        del = scoped.diff.total_del,
    )
}

fn normalize_severity(raw: Option<&str>) -> String {
    match raw.unwrap_or("P2").trim().to_ascii_uppercase().as_str() {
        "P0" | "CRITICAL" | "HIGH" | "BLOCKER" | "ERROR" | "SEVERE" => "P0".to_string(),
        "P1" | "MEDIUM" | "MAJOR" | "WARN" | "WARNING" | "MODERATE" => "P1".to_string(),
        _ => "P2".to_string(),
    }
}

fn clean_diff_file_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('`');
    if let Some(rest) = trimmed.strip_prefix("a/") {
        rest.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("b/") {
        rest.to_string()
    } else {
        trimmed.to_string()
    }
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        return raw.to_string();
    }
    let truncated: String = raw.chars().take(max_chars).collect();
    format!("{truncated}…")
}

fn extract_fenced_blocks(raw: &str) -> Vec<(bool, String)> {
    let mut blocks = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find("```") {
        let after_ticks = &rest[start + 3..];
        let Some(nl_pos) = after_ticks.find('\n') else {
            break;
        };
        let lang = after_ticks[..nl_pos].trim().to_ascii_lowercase();
        let body_start = &after_ticks[nl_pos + 1..];
        let Some(end) = body_start.find("```") else {
            break;
        };
        let body = body_start[..end].trim().to_string();
        if !body.is_empty() {
            let is_json_lang = lang == "json" || lang == "jsonc";
            blocks.push((is_json_lang, body));
        }
        rest = &body_start[end + 3..];
    }
    // Prioritize explicitly tagged ```json blocks first.
    blocks.sort_by_key(|(is_json, _)| !*is_json);
    blocks
}

fn extract_balanced_json_candidates(raw: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    let bytes = raw.as_bytes();
    let mut idx = 0;

    while idx < bytes.len() {
        let open = bytes[idx];
        if open != b'{' && open != b'[' {
            idx += 1;
            continue;
        }
        let close = if open == b'{' { b'}' } else { b']' };
        let mut depth = 0usize;
        let mut in_str = false;
        let mut escaped = false;
        let mut end_pos = None;

        for (offset, &b) in bytes[idx..].iter().enumerate() {
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
                continue;
            }
            if b == b'"' {
                in_str = true;
            } else if b == open {
                depth += 1;
            } else if b == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end_pos = Some(idx + offset + 1);
                    break;
                }
            }
        }

        if let Some(end) = end_pos {
            candidates.push(raw[idx..end].to_string());
            idx = end;
        } else {
            idx += 1;
        }
    }

    candidates
}

fn parse_findings_from_json_value(
    val: &Value,
    report_id: &str,
    thread_id: &str,
    created_at: &str,
    fallback_file: &str,
) -> Option<(Option<String>, Vec<AiReviewFinding>)> {
    let (summary, arr) = if let Some(obj) = val.as_object() {
        let arr = obj.get("findings").and_then(Value::as_array)?;
        let summary = obj
            .get("summary")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        (summary, arr)
    } else if let Some(arr) = val.as_array() {
        // Accept raw array of findings if model omitted the outer wrapper object.
        if !arr.is_empty()
            && !arr.iter().any(|item| {
                item.is_object()
                    && (item.get("title").is_some()
                        || item.get("summary").is_some()
                        || item.get("file").is_some())
            })
        {
            return None;
        }
        (None, arr)
    } else {
        return None;
    };

    let mut findings = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let finding_summary = obj
            .get("summary")
            .or_else(|| obj.get("description"))
            .or_else(|| obj.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() && finding_summary.is_empty() {
            continue;
        }

        let file = obj
            .get("file")
            .or_else(|| obj.get("path"))
            .and_then(Value::as_str)
            .map(clean_diff_file_path)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_file.to_string());
        let line = obj
            .get("line")
            .and_then(Value::as_i64)
            .unwrap_or(1)
            .max(1);
        let severity = normalize_severity(obj.get("severity").and_then(Value::as_str));
        let suggestion = obj
            .get("suggestion")
            .or_else(|| obj.get("fix"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let code_snippet = obj
            .get("codeSnippet")
            .or_else(|| obj.get("code_snippet"))
            .or_else(|| obj.get("snippet"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let final_title = if title.is_empty() {
            truncate_chars(&finding_summary, 72)
        } else {
            title
        };
        let final_summary = if finding_summary.is_empty() {
            final_title.clone()
        } else {
            finding_summary
        };

        findings.push(AiReviewFinding {
            id: format!("arf-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            report_id: report_id.to_string(),
            thread_id: thread_id.to_string(),
            file,
            line,
            severity,
            title: final_title,
            summary: final_summary,
            suggestion,
            code_snippet,
            dismissed: false,
            created_at: created_at.to_string(),
        });
    }

    findings.sort_by_key(|f| match f.severity.as_str() {
        "P0" => 0u8,
        "P1" => 1u8,
        _ => 2u8,
    });

    Some((summary, findings))
}

/// Parses an independent AI reviewer's output into `(summary, findings)`, trying:
/// 1. Direct JSON parsing
/// 2. Fenced ```json / ``` block extraction
/// 3. Balanced `{...}` / `[...]` JSON scanning
/// 4. Safe plain-prose fallback (preserving reviewer's text in `summary` without crashing)
pub fn parse_ai_review_response(
    raw_reply: &str,
    report_id: &str,
    thread_id: &str,
    created_at: &str,
    reviewed_files: &[String],
) -> (String, Vec<AiReviewFinding>) {
    let trimmed = raw_reply.trim();
    let fallback_file = reviewed_files
        .first()
        .cloned()
        .unwrap_or_else(|| "(workspace)".to_string());

    // 1. Direct JSON parse
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some((sum, findings)) =
            parse_findings_from_json_value(&val, report_id, thread_id, created_at, &fallback_file)
        {
            return (default_review_summary(sum, &findings), findings);
        }
    }

    // 2. Fenced code block extraction
    for (_, block) in extract_fenced_blocks(trimmed) {
        if let Ok(val) = serde_json::from_str::<Value>(&block) {
            if let Some((sum, findings)) = parse_findings_from_json_value(
                &val,
                report_id,
                thread_id,
                created_at,
                &fallback_file,
            ) {
                return (default_review_summary(sum, &findings), findings);
            }
        }
    }

    // 3. Balanced JSON object/array scan
    for candidate in extract_balanced_json_candidates(trimmed) {
        if let Ok(val) = serde_json::from_str::<Value>(&candidate) {
            if let Some((sum, findings)) = parse_findings_from_json_value(
                &val,
                report_id,
                thread_id,
                created_at,
                &fallback_file,
            ) {
                return (default_review_summary(sum, &findings), findings);
            }
        }
    }

    // 4. Plain-prose graceful fallback
    let summary = if trimmed.is_empty() {
        "独立 AI 自审完成，未发现明确缺陷。".to_string()
    } else {
        truncate_chars(trimmed, MAX_FALLBACK_SUMMARY_CHARS)
    };
    (summary, Vec::new())
}

fn default_review_summary(explicit: Option<String>, findings: &[AiReviewFinding]) -> String {
    if let Some(s) = explicit {
        return s;
    }
    if findings.is_empty() {
        return "独立 AI 自审完成，未发现阻塞性问题。".to_string();
    }
    let p0 = findings.iter().filter(|f| f.severity == "P0").count();
    let p1 = findings.iter().filter(|f| f.severity == "P1").count();
    let p2 = findings.iter().filter(|f| f.severity == "P2").count();
    format!(
        "独立 AI 自审共发现 {} 项待关注问题（P0: {p0}, P1: {p1}, P2: {p2}）。",
        findings.len()
    )
}

/* =========================================================================
 * Tauri Commands (Track Q: Forge PR/CI/Issues, Turn Diff & Independent AI Review)
 * ========================================================================= */

async fn resolve_confined_git_repo(
    state: &AppState,
    raw_repo_path: &str,
) -> Result<String, String> {
    if raw_repo_path.contains('\0') {
        return Err("repo_path must not contain NUL bytes".to_string());
    }
    let clean_repo = raw_repo_path.trim().to_string();
    if clean_repo.is_empty() {
        return Err("repo_path cannot be empty".to_string());
    }
    let active_cwds: Vec<String> = state
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed" && !s.cwd.trim().is_empty())
        .map(|s| s.cwd)
        .collect();
    let allowed_roots =
        crate::workspace::path_guard::collect_store_allowed_roots(&state.store, &active_cwds);
    tokio::task::spawn_blocking(move || {
        let confined = crate::workspace::path_guard::validate_workspace_path(
            &allowed_roots,
            &clean_repo,
            false,
        )?;
        let validated = forge::validate_git_repo_path(&confined.to_string_lossy())
            .map_err(|e| e.to_string())?;
        Ok::<String, String>(validated.display().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn forge_detect_repo(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<ForgeRepoInfo, String> {
    let confined = resolve_confined_git_repo(&state, &repo_path).await?;
    forge::detect_forge_repo(&confined)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn forge_get_pr_status(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<Option<ForgePrStatus>, String> {
    let confined = resolve_confined_git_repo(&state, &repo_path).await?;
    forge::get_pr_status(&confined)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn forge_get_check_log(
    state: State<'_, AppState>,
    repo_path: String,
    check_id_or_url: String,
) -> Result<String, String> {
    let confined = resolve_confined_git_repo(&state, &repo_path).await?;
    forge::get_check_log(&confined, &check_id_or_url)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn forge_list_issues(
    state: State<'_, AppState>,
    repo_path: String,
    limit: Option<usize>,
) -> Result<Vec<ForgeIssueItem>, String> {
    let confined = resolve_confined_git_repo(&state, &repo_path).await?;
    forge::list_issues(&confined, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn git_diff_turn_scope(
    state: State<'_, AppState>,
    repo_path: String,
    thread_id: String,
    checkpoint_ref: String,
) -> Result<ScopedGitDiffResponse, String> {
    let confined = resolve_confined_git_repo(&state, &repo_path).await?;
    tokio::task::spawn_blocking(move || {
        forge::git_diff_turn_checkpoint(&confined, &thread_id, &checkpoint_ref)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn run_independent_ai_review(
    state: State<'_, AppState>,
    req: AiSelfReviewRequest,
) -> Result<AiSelfReviewReport, String> {
    let clean_thread = req.thread_id.trim().to_string();
    if clean_thread.is_empty() {
        return Err("thread_id cannot be empty".to_string());
    }
    let clean_repo = resolve_confined_git_repo(&state, &req.repo_path).await?;

    // 1. Resolve review engine: explicit request > thread engine > app default > AGY
    let resolved_engine = req
        .engine
        .or_else(|| {
            state
                .store
                .get_thread(&clean_thread)
                .ok()
                .flatten()
                .and_then(|t| t.acp_engine)
        })
        .or_else(|| state.store.get_settings().ok().map(|s| s.default_engine))
        .unwrap_or(EngineId::Agy);

    // 2. Compute scoped diff (either turn-checkpoint diff or standard scoped diff)
    let diff_repo = clean_repo.clone();
    let diff_thread = clean_thread.clone();
    let diff_ckpt = req
        .checkpoint_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let diff_scope = req
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all")
        .to_string();
    let diff_base = req.base_branch.clone();

    let scoped = tokio::task::spawn_blocking(move || {
        if let Some(ckpt_ref) = diff_ckpt {
            forge::git_diff_turn_checkpoint(&diff_repo, &diff_thread, &ckpt_ref)
        } else {
            let expanded = expand_tilde(&diff_repo);
            diff::git_diff_scoped_detailed(&expanded, &diff_scope, diff_base.as_deref())
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;

    let report_id = format!("air-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let reviewed_file_paths: Vec<String> =
        scoped.diff.files.iter().map(|f| f.path.clone()).collect();
    let reviewed_files = reviewed_file_paths.len();
    let data_dir = state.store.data_dir().clone();

    // 3. Deterministic static fallback when diff is empty (no unnecessary ACP turn)
    if scoped.diff.files.is_empty() {
        let report = AiSelfReviewReport {
            id: report_id,
            thread_id: clean_thread,
            scope: scoped.scope,
            engine: resolved_engine.as_str().to_string(),
            summary: "当前评审范围内未检测到代码变更，无需执行 AI 自审。".to_string(),
            reviewed_files,
            reviewed_file_paths,
            findings: Vec::new(),
            created_at,
        };
        let report_for_db = report.clone();
        tokio::task::spawn_blocking(move || {
            persist_ai_review_report_in_dir(&data_dir, &report_for_db)
        })
        .await
        .map_err(|e| e.to_string())??;
        return Ok(report);
    }

    // 4. Launch clean-context read-only review turn on an ephemeral synthetic thread ID
    //    so it NEVER reuses the code-writing session and avoids self-review blind spots.
    let review_thread_id = format!(
        "review::{}::{}",
        clean_thread,
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let review_prompt = build_independent_review_prompt(&scoped);
    let expanded_cwd = expand_tilde(&clean_repo).display().to_string();

    let acp_resp = state
        .acp
        .send_prompt(AcpPromptRequest {
            thread_id: review_thread_id,
            engine: resolved_engine,
            text: review_prompt,
            mention: None,
            cwd: Some(expanded_cwd),
            agent_handle: None,
            custom_agent_id: None,
            attachments: Vec::new(),
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: true,
        })
        .await
        .map_err(|e| format!("独立 AI 自审执行失败: {e}"))?;

    // Always tear down the ephemeral review session cleanly to avoid leaking processes.
    let _ = state.acp.close_session(&acp_resp.session_id).await;

    let reply_text = match &acp_resp.assistant_item {
        StreamItem::Assistant { text, .. } => text.as_str(),
        _ => "",
    };

    let (summary, findings) = parse_ai_review_response(
        reply_text,
        &report_id,
        &clean_thread,
        &created_at,
        &reviewed_file_paths,
    );

    let report = AiSelfReviewReport {
        id: report_id,
        thread_id: clean_thread,
        scope: scoped.scope,
        engine: resolved_engine.as_str().to_string(),
        summary,
        reviewed_files,
        reviewed_file_paths,
        findings,
        created_at,
    };

    let report_for_db = report.clone();
    tokio::task::spawn_blocking(move || persist_ai_review_report_in_dir(&data_dir, &report_for_db))
        .await
        .map_err(|e| e.to_string())??;

    Ok(report)
}

#[tauri::command]
pub async fn list_ai_review_findings(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<Vec<AiReviewFinding>, String> {
    let data_dir = state.store.data_dir().clone();
    tokio::task::spawn_blocking(move || list_ai_review_findings_in_dir(&data_dir, &thread_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn dismiss_ai_review_finding(
    state: State<'_, AppState>,
    finding_id: String,
    dismissed: Option<bool>,
) -> Result<bool, String> {
    let data_dir = state.store.data_dir().clone();
    let flag = dismissed.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        dismiss_ai_review_finding_in_dir(&data_dir, &finding_id, flag)
    })
    .await
    .map_err(|e| e.to_string())?
}

/* =========================================================================
 * Unit Tests
 * ========================================================================= */

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_tauri_generate_handler_compiles_for_all_forge_review_commands() {
        let _builder = tauri::Builder::default().invoke_handler(tauri::generate_handler![
            forge_detect_repo,
            forge_get_pr_status,
            forge_get_check_log,
            forge_list_issues,
            git_diff_turn_scope,
            run_independent_ai_review,
            list_ai_review_findings,
            dismiss_ai_review_finding,
        ]);
    }

    #[test]
    fn test_parse_ai_review_response_fenced_direct_array_and_fallback() {
        let files = vec!["src/auth.rs".to_string()];

        // 1. Fenced JSON embedded in explanatory prose + severity normalization + `b/` stripping
        let fenced = r#"
Here is my independent review:
```json
{
  "summary": "发现 2 处安全与边界缺陷。",
  "findings": [
    {
      "file": "b/src/auth.rs",
      "line": 88,
      "severity": "critical",
      "title": "JWT 未校验签名过期",
      "summary": "token 校验跳过了 exp 检查，导致已过期令牌仍可通过认证。",
      "suggestion": "启用 Validation::default() 强制校验 exp 字段。",
      "codeSnippet": "validation.validate_exp = true;"
    },
    {
      "file": "src/auth.rs",
      "line": 0,
      "severity": "warning",
      "title": "缺少空字符串判断",
      "summary": "空 header 触发不必要的 DB 查询。",
      "suggestion": "在入口处提前返回 Err。"
    }
  ]
}
```
"#;
        let (summary, findings) =
            parse_ai_review_response(fenced, "air-1", "thr-1", "2026-12-11T10:00:00Z", &files);
        assert_eq!(summary, "发现 2 处安全与边界缺陷。");
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].severity, "P0");
        assert_eq!(findings[0].file, "src/auth.rs");
        assert_eq!(findings[0].line, 88);
        assert_eq!(
            findings[0].code_snippet.as_deref(),
            Some("validation.validate_exp = true;")
        );
        assert_eq!(findings[1].severity, "P1");
        assert_eq!(findings[1].line, 1);

        // 2. Raw JSON array fallback
        let raw_arr = r#"[{"file":"src/lib.rs","line":12,"severity":"P2","title":"minor","summary":"detail","suggestion":"fix"}]"#;
        let (sum_arr, arr_findings) =
            parse_ai_review_response(raw_arr, "air-2", "thr-1", "2026-12-11T10:01:00Z", &files);
        assert!(sum_arr.contains("1 项"));
        assert_eq!(arr_findings.len(), 1);
        assert_eq!(arr_findings[0].severity, "P2");

        // 3. Unfenced inline JSON object embedded in prose
        let inline_json = r#"Review finished. Result: {"summary":"inline ok","findings":[{"file":"src/db.rs","line":5,"severity":"high","title":"missing tx","summary":"no transaction","suggestion":"wrap in tx"}]} End."#;
        let (sum_inline, inline_findings) = parse_ai_review_response(
            inline_json,
            "air-2b",
            "thr-1",
            "2026-12-11T10:01:30Z",
            &files,
        );
        assert_eq!(sum_inline, "inline ok");
        assert_eq!(inline_findings.len(), 1);
        assert_eq!(inline_findings[0].severity, "P0");
        assert_eq!(inline_findings[0].file, "src/db.rs");

        // 4. Plain prose fallback (never panics or errors)
        let (sum_prose, prose_findings) = parse_ai_review_response(
            "整体改动非常干净，未发现问题。",
            "air-3",
            "thr-1",
            "2026-12-11T10:02:00Z",
            &files,
        );
        assert_eq!(sum_prose, "整体改动非常干净，未发现问题。");
        assert!(prose_findings.is_empty());
    }

    #[test]
    fn test_ai_review_sqlite_persistence_and_dismiss_cycle() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path();

        let report = AiSelfReviewReport {
            id: "air-test1".to_string(),
            thread_id: "thr-review".to_string(),
            scope: "all".to_string(),
            engine: "AGY".to_string(),
            summary: "发现 2 个问题".to_string(),
            reviewed_files: 1,
            reviewed_file_paths: vec!["src/main.rs".to_string()],
            findings: vec![
                AiReviewFinding {
                    id: "arf-p2".to_string(),
                    report_id: "air-test1".to_string(),
                    thread_id: "thr-review".to_string(),
                    file: "src/main.rs".to_string(),
                    line: 10,
                    severity: "P2".to_string(),
                    title: "冗余克隆".to_string(),
                    summary: "可借用引用".to_string(),
                    suggestion: "改用 &str".to_string(),
                    code_snippet: None,
                    dismissed: false,
                    created_at: "2026-12-11T10:00:00Z".to_string(),
                },
                AiReviewFinding {
                    id: "arf-p0".to_string(),
                    report_id: "air-test1".to_string(),
                    thread_id: "thr-review".to_string(),
                    file: "src/main.rs".to_string(),
                    line: 42,
                    severity: "P0".to_string(),
                    title: "SQL 注入风险".to_string(),
                    summary: "直接拼接用户输入".to_string(),
                    suggestion: "改用参数化查询".to_string(),
                    code_snippet: Some("params![user_input]".to_string()),
                    dismissed: false,
                    created_at: "2026-12-11T10:00:00Z".to_string(),
                },
            ],
            created_at: "2026-12-11T10:00:00Z".to_string(),
        };

        persist_ai_review_report_in_dir(data_dir, &report).unwrap();

        // P0 must sort ahead of P2
        let listed = list_ai_review_findings_in_dir(data_dir, "thr-review").unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "arf-p0");
        assert_eq!(listed[1].id, "arf-p2");
        assert!(!listed[0].dismissed);

        // Dismiss P0 -> moves after active P2
        let ok = dismiss_ai_review_finding_in_dir(data_dir, "arf-p0", true).unwrap();
        assert!(ok);
        let after = list_ai_review_findings_in_dir(data_dir, "thr-review").unwrap();
        assert_eq!(after[0].id, "arf-p2");
        assert_eq!(after[1].id, "arf-p0");
        assert!(after[1].dismissed);

        // Re-open P0
        assert!(dismiss_ai_review_finding_in_dir(data_dir, "arf-p0", false).unwrap());
        let reopened = list_ai_review_findings_in_dir(data_dir, "thr-review").unwrap();
        assert_eq!(reopened[0].id, "arf-p0");
        assert!(!reopened[0].dismissed);

        // Non-existent finding returns false
        assert!(!dismiss_ai_review_finding_in_dir(data_dir, "arf-missing", true).unwrap());
    }
}

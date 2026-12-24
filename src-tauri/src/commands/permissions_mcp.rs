#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
#[cfg(feature = "desktop-gui")]
use tauri::State;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use url::Url;

const MCP_PROBE_TIMEOUT_SECS: u64 = 5;
const MAX_STDIO_LINE_BYTES: usize = 512 * 1024;
const MAX_STDIO_SKIPPED_LINES: usize = 128;

fn default_true() -> bool {
    true
}

#[allow(deprecated)]
fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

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

        CREATE TABLE IF NOT EXISTS permission_rules (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL CHECK (scope IN ('global', 'repo')),
            repo_id TEXT,
            action TEXT NOT NULL CHECK (action IN ('allow', 'deny')),
            match_kind TEXT NOT NULL CHECK (match_kind IN ('command_prefix', 'tool_name', 'path_glob', 'domain')),
            pattern TEXT NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_permission_rules_scope_repo
            ON permission_rules(scope, repo_id);

        CREATE TABLE IF NOT EXISTS external_mcp_servers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            transport TEXT NOT NULL CHECK (transport IN ('stdio', 'http')),
            command TEXT NOT NULL DEFAULT '',
            args_json TEXT NOT NULL DEFAULT '[]',
            url TEXT NOT NULL DEFAULT '',
            headers_json TEXT NOT NULL DEFAULT '{}',
            env_json TEXT NOT NULL DEFAULT '{}',
            enabled INTEGER NOT NULL DEFAULT 1,
            bot_id TEXT,
            last_probe_ok INTEGER,
            last_probe_tools_json TEXT NOT NULL DEFAULT '[]',
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_external_mcp_enabled
            ON external_mcp_servers(enabled, bot_id);

        CREATE TABLE IF NOT EXISTS extended_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            settings_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        "#,
    )
    .map_err(|e| format!("failed to initialize permissions/mcp/settings tables: {e}"))?;
    Ok(conn)
}

/* =========================================================================
 * 1. Persistent Permission Rules
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRule {
    pub id: String,
    /// `"global"` | `"repo"`
    pub scope: String,
    #[serde(default)]
    pub repo_id: Option<String>,
    /// `"allow"` | `"deny"`
    pub action: String,
    /// `"command_prefix"` | `"tool_name"` | `"path_glob"` | `"domain"`
    pub match_kind: String,
    pub pattern: String,
    #[serde(default)]
    pub note: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertPermissionRuleRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub scope: String,
    #[serde(default)]
    pub repo_id: Option<String>,
    pub action: String,
    pub match_kind: String,
    pub pattern: String,
    #[serde(default)]
    pub note: String,
}

fn normalize_scope(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "global" => Ok("global"),
        "repo" | "workspace" | "project" => Ok("repo"),
        other => Err(format!(
            "invalid permission rule scope '{other}': expected 'global' or 'repo'"
        )),
    }
}

fn normalize_action(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "allow" => Ok("allow"),
        "deny" => Ok("deny"),
        other => Err(format!(
            "invalid permission rule action '{other}': expected 'allow' or 'deny'"
        )),
    }
}

fn normalize_match_kind(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "command_prefix" | "commandprefix" => Ok("command_prefix"),
        "tool_name" | "toolname" => Ok("tool_name"),
        "path_glob" | "pathglob" => Ok("path_glob"),
        "domain" => Ok("domain"),
        other => Err(format!(
            "invalid permission rule match_kind '{other}': expected 'command_prefix', 'tool_name', 'path_glob', or 'domain'"
        )),
    }
}

fn map_permission_rule_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PermissionRule> {
    Ok(PermissionRule {
        id: row.get(0)?,
        scope: row.get(1)?,
        repo_id: row.get(2)?,
        action: row.get(3)?,
        match_kind: row.get(4)?,
        pattern: row.get(5)?,
        note: row.get(6)?,
        created_at: row.get(7)?,
    })
}

pub fn list_permission_rules_in_dir(
    data_dir: &Path,
    repo_id: Option<&str>,
) -> Result<Vec<PermissionRule>, String> {
    let conn = open_db(data_dir)?;
    let normalized_repo = repo_id.map(str::trim).filter(|s| !s.is_empty());

    let mut rules = Vec::new();
    if let Some(rid) = normalized_repo {
        let mut stmt = conn
            .prepare(
                "SELECT id, scope, repo_id, action, match_kind, pattern, note, created_at
                 FROM permission_rules
                 WHERE scope = 'global' OR (scope = 'repo' AND repo_id = ?1)
                 ORDER BY CASE scope WHEN 'repo' THEN 0 ELSE 1 END, created_at DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![rid], map_permission_rule_row)
            .map_err(|e| e.to_string())?;
        for r in rows {
            rules.push(r.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, scope, repo_id, action, match_kind, pattern, note, created_at
                 FROM permission_rules
                 ORDER BY CASE scope WHEN 'global' THEN 0 ELSE 1 END, created_at DESC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], map_permission_rule_row)
            .map_err(|e| e.to_string())?;
        for r in rows {
            rules.push(r.map_err(|e| e.to_string())?);
        }
    }
    Ok(rules)
}

pub fn upsert_permission_rule_in_dir(
    data_dir: &Path,
    req: UpsertPermissionRuleRequest,
) -> Result<PermissionRule, String> {
    let scope = normalize_scope(&req.scope)?;
    let action = normalize_action(&req.action)?;
    let match_kind = normalize_match_kind(&req.match_kind)?;
    let pattern = req.pattern.trim().to_string();
    if pattern.is_empty() {
        return Err("permission rule pattern must not be empty".to_string());
    }

    let repo_id = if scope == "repo" {
        let rid = req
            .repo_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "repo-scoped permission rule requires a non-empty repoId".to_string())?;
        Some(rid.to_string())
    } else {
        None
    };

    let id = req
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("perm-{}", uuid::Uuid::new_v4()));
    let note = req.note.trim().to_string();

    let conn = open_db(data_dir)?;
    let existing_created_at: Option<String> = conn
        .query_row(
            "SELECT created_at FROM permission_rules WHERE id = ?1",
            params![&id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let created_at = existing_created_at.unwrap_or_else(|| chrono::Utc::now().to_rfc3339());

    conn.execute(
        r#"
        INSERT INTO permission_rules (id, scope, repo_id, action, match_kind, pattern, note, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(id) DO UPDATE SET
            scope = excluded.scope,
            repo_id = excluded.repo_id,
            action = excluded.action,
            match_kind = excluded.match_kind,
            pattern = excluded.pattern,
            note = excluded.note
        "#,
        params![
            &id,
            scope,
            &repo_id,
            action,
            match_kind,
            &pattern,
            &note,
            &created_at
        ],
    )
    .map_err(|e| format!("failed to persist permission rule: {e}"))?;

    crate::acp::policy_cache::invalidate_permission_rules(data_dir);

    Ok(PermissionRule {
        id,
        scope: scope.to_string(),
        repo_id,
        action: action.to_string(),
        match_kind: match_kind.to_string(),
        pattern,
        note,
        created_at,
    })
}

pub fn delete_permission_rule_in_dir(data_dir: &Path, id: &str) -> Result<bool, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let conn = open_db(data_dir)?;
    let affected = conn
        .execute("DELETE FROM permission_rules WHERE id = ?1", params![trimmed])
        .map_err(|e| format!("failed to delete permission rule: {e}"))?;
    crate::acp::policy_cache::invalidate_permission_rules(data_dir);
    Ok(affected > 0)
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_shell_chaining(cmd: &str) -> bool {
    cmd.contains("&&")
        || cmd.contains("||")
        || cmd.contains(';')
        || cmd.contains('|')
        || cmd.contains('`')
        || cmd.contains("$(")
        || cmd.contains('\n')
        || cmd.contains('\r')
}

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let bytes = cmd.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let is_two = i + 1 < bytes.len()
            && ((bytes[i] == b'&' && bytes[i + 1] == b'&')
                || (bytes[i] == b'|' && bytes[i + 1] == b'|'));
        let is_one = matches!(bytes[i], b';' | b'|' | b'\n' | b'\r');
        if is_two {
            let seg = cmd[start..i].trim();
            if !seg.is_empty() {
                segments.push(seg);
            }
            i += 2;
            start = i;
        } else if is_one {
            let seg = cmd[start..i].trim();
            if !seg.is_empty() {
                segments.push(seg);
            }
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    let tail = cmd[start..].trim();
    if !tail.is_empty() {
        segments.push(tail);
    }
    segments
}

fn matches_single_command_prefix(command: &str, pattern: &str) -> bool {
    let norm_cmd = normalize_ws(command);
    let norm_pat = normalize_ws(pattern);
    if norm_cmd.is_empty() || norm_pat.is_empty() {
        return false;
    }
    if norm_cmd == norm_pat {
        return true;
    }
    if let Some(rest) = norm_cmd.strip_prefix(&norm_pat) {
        if norm_pat.ends_with('/') || norm_pat.ends_with(':') || norm_pat.ends_with('=') {
            return true;
        }
        return rest.starts_with(' ');
    }
    false
}

/// Glob matcher supporting `**` (cross-directory), `*` (within segment), and `?` (single char).
fn glob_match(pattern: &str, text: &str, cross_slash_star: bool) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut memo: Vec<Vec<Option<bool>>> = vec![vec![None; t.len() + 1]; p.len() + 1];

    fn dp(
        pi: usize,
        ti: usize,
        p: &[char],
        t: &[char],
        cross_slash_star: bool,
        memo: &mut [Vec<Option<bool>>],
    ) -> bool {
        if let Some(cached) = memo[pi][ti] {
            return cached;
        }
        let ans = if pi == p.len() {
            ti == t.len()
        } else if p[pi] == '*' {
            let is_double_star = pi + 1 < p.len() && p[pi + 1] == '*';
            if is_double_star {
                // Skip consecutive `*`
                let mut next_pi = pi + 2;
                while next_pi < p.len() && p[next_pi] == '*' {
                    next_pi += 1;
                }
                // `**/` can match zero directory segments (e.g. `**/.env` matching `.env`)
                let skip_slash = next_pi < p.len()
                    && p[next_pi] == '/'
                    && dp(next_pi + 1, ti, p, t, cross_slash_star, memo);
                skip_slash
                    || dp(next_pi, ti, p, t, cross_slash_star, memo)
                    || (ti < t.len() && dp(pi, ti + 1, p, t, cross_slash_star, memo))
            } else {
                dp(pi + 1, ti, p, t, cross_slash_star, memo)
                    || (ti < t.len()
                        && (cross_slash_star || t[ti] != '/')
                        && dp(pi, ti + 1, p, t, cross_slash_star, memo))
            }
        } else if p[pi] == '?' {
            ti < t.len()
                && (cross_slash_star || t[ti] != '/')
                && dp(pi + 1, ti + 1, p, t, cross_slash_star, memo)
        } else {
            ti < t.len() && p[pi] == t[ti] && dp(pi + 1, ti + 1, p, t, cross_slash_star, memo)
        };
        memo[pi][ti] = Some(ans);
        ans
    }

    dp(0, 0, &p, &t, cross_slash_star, &mut memo)
}

fn strip_quotes(raw: &str) -> &str {
    raw.trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | ',' | ';' | ')' | '('))
}

fn matches_path_glob(pattern: &str, tool_name: &str, command_text: &str) -> bool {
    let norm_pat = pattern.trim().replace('\\', "/");
    if norm_pat.is_empty() {
        return false;
    }
    let has_slash = norm_pat.contains('/');

    let mut candidates: Vec<String> = Vec::new();
    let trimmed_cmd = command_text.trim();
    if !trimmed_cmd.is_empty() {
        candidates.push(strip_quotes(trimmed_cmd).replace('\\', "/"));
        for tok in trimmed_cmd.split_whitespace() {
            let cleaned = strip_quotes(tok);
            if !cleaned.is_empty() {
                candidates.push(cleaned.replace('\\', "/"));
                if let Some((_, rhs)) = cleaned.split_once('=') {
                    let val = strip_quotes(rhs);
                    if !val.is_empty() {
                        candidates.push(val.replace('\\', "/"));
                    }
                }
            }
        }
    }
    let trimmed_tool = tool_name.trim();
    if !trimmed_tool.is_empty() {
        candidates.push(trimmed_tool.replace('\\', "/"));
    }

    for cand in candidates {
        let stripped = cand.trim_start_matches("./");
        if glob_match(&norm_pat, &cand, false) || glob_match(&norm_pat, stripped, false) {
            return true;
        }
        if !has_slash {
            if let Some(base) = stripped.rsplit('/').next() {
                if !base.is_empty() && glob_match(&norm_pat, base, false) {
                    return true;
                }
            }
        }
    }
    false
}

fn extract_domains(text: &str) -> Vec<String> {
    let mut domains = Vec::new();
    for raw_tok in text.split_whitespace() {
        let cleaned = strip_quotes(raw_tok);
        if cleaned.is_empty() {
            continue;
        }
        if let Ok(parsed) = Url::parse(cleaned) {
            if let Some(host) = parsed.host_str() {
                domains.push(host.to_ascii_lowercase());
                continue;
            }
        }
        // Check `flag=https://...`
        if let Some((_, rhs)) = cleaned.split_once('=') {
            let val = strip_quotes(rhs);
            if let Ok(parsed) = Url::parse(val) {
                if let Some(host) = parsed.host_str() {
                    domains.push(host.to_ascii_lowercase());
                    continue;
                }
            }
        }
        // Bare domain candidate (e.g. `api.github.com` or `github.com:443/repo`)
        let host_part = cleaned
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("");
        if host_part.contains('.')
            && !host_part.starts_with('.')
            && !host_part.ends_with('.')
            && host_part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            domains.push(host_part.to_ascii_lowercase());
        }
    }
    domains
}

fn normalize_domain_pattern(pattern: &str) -> String {
    let trimmed = pattern.trim();
    if let Ok(parsed) = Url::parse(trimmed) {
        if let Some(host) = parsed.host_str() {
            return host.to_ascii_lowercase();
        }
    }
    trimmed
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn matches_domain(pattern: &str, tool_name: &str, command_text: &str) -> bool {
    let pat = normalize_domain_pattern(pattern);
    if pat.is_empty() {
        return false;
    }
    let mut hosts = extract_domains(command_text);
    hosts.extend(extract_domains(tool_name));

    for host in hosts {
        if let Some(suffix) = pat.strip_prefix("*.") {
            if host == suffix || host.ends_with(&format!(".{suffix}")) {
                return true;
            }
        } else if host == pat {
            return true;
        }
    }
    false
}

pub(crate) fn rule_matches(rule: &PermissionRule, tool_name: &str, command_text: &str) -> bool {
    let is_deny = rule.action == "deny";
    match rule.match_kind.as_str() {
        "command_prefix" => {
            if is_deny {
                if matches_single_command_prefix(command_text, &rule.pattern) {
                    return true;
                }
                split_shell_segments(command_text)
                    .into_iter()
                    .any(|seg| matches_single_command_prefix(seg, &rule.pattern))
            } else {
                // Security: never auto-allow chained shell commands via a simple prefix match
                // unless the rule pattern itself explicitly specifies chaining.
                if has_shell_chaining(command_text) && !has_shell_chaining(&rule.pattern) {
                    return false;
                }
                matches_single_command_prefix(command_text, &rule.pattern)
            }
        }
        "tool_name" => {
            let pat = rule.pattern.trim().to_ascii_lowercase();
            let tool = tool_name.trim().to_ascii_lowercase();
            if pat.is_empty() || tool.is_empty() {
                return false;
            }
            glob_match(&pat, &tool, true)
        }
        "path_glob" => matches_path_glob(&rule.pattern, tool_name, command_text),
        "domain" => matches_domain(&rule.pattern, tool_name, command_text),
        _ => false,
    }
}

/// Evaluates persisted permission rules for an ACP tool/command request.
///
/// Precedence:
/// - Applies all `global` rules plus `repo`-scoped rules matching `repo_id`.
/// - Explicit `deny` always takes precedence over `allow`.
/// - Returns `Some("deny")`, `Some("allow")`, or `None` if no rule matches.
pub fn evaluate_permission_rule(
    data_dir: &Path,
    repo_id: Option<&str>,
    tool_name: &str,
    command_text: &str,
) -> Option<String> {
    let rules = list_permission_rules_in_dir(data_dir, repo_id).ok()?;
    let mut matched_allow = false;

    for rule in &rules {
        if rule.scope == "repo" && rule.repo_id.as_deref() != repo_id {
            continue;
        }
        if rule_matches(rule, tool_name, command_text) {
            if rule.action == "deny" {
                return Some("deny".to_string());
            }
            if rule.action == "allow" {
                matched_allow = true;
            }
        }
    }

    if matched_allow {
        Some("allow".to_string())
    } else {
        None
    }
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn list_permission_rules(
    state: State<'_, AppState>,
    repo_id: Option<String>,
) -> Result<Vec<PermissionRule>, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || list_permission_rules_in_dir(&data_dir, repo_id.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn upsert_permission_rule(
    state: State<'_, AppState>,
    req: UpsertPermissionRuleRequest,
) -> Result<PermissionRule, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || upsert_permission_rule_in_dir(&data_dir, req))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn delete_permission_rule(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || delete_permission_rule_in_dir(&data_dir, &id))
        .await
        .map_err(|e| e.to_string())?
}

/* =========================================================================
 * 2. External MCP Servers (Persistence, Live Probe, Safe Config Import)
 * ========================================================================= */

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpServerRecord {
    pub id: String,
    pub name: String,
    /// `"stdio"` | `"http"`
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub last_probe_ok: Option<bool>,
    #[serde(default)]
    pub last_probe_tools: Vec<String>,
    pub updated_at: String,
}

impl std::fmt::Debug for ExternalMcpServerRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print secret values from `headers` or `env`.
        let header_keys: Vec<&String> = self.headers.keys().collect();
        let env_keys: Vec<&String> = self.env.keys().collect();
        f.debug_struct("ExternalMcpServerRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("transport", &self.transport)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("url", &self.url)
            .field("header_keys", &header_keys)
            .field("env_keys", &env_keys)
            .field("enabled", &self.enabled)
            .field("bot_id", &self.bot_id)
            .field("last_probe_ok", &self.last_probe_ok)
            .field("last_probe_tools", &self.last_probe_tools)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertExternalMcpServerRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bot_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpProbeResult {
    pub id: String,
    pub name: String,
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default)]
    pub protocol_version: Option<String>,
    #[serde(default)]
    pub server_name: Option<String>,
    #[serde(default)]
    pub server_version: Option<String>,
    pub tools: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpImportResult {
    pub imported: Vec<ExternalMcpServerRecord>,
    pub skipped: usize,
    pub sources_scanned: Vec<String>,
    pub warnings: Vec<String>,
}

fn normalize_transport(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "stdio" => Ok("stdio"),
        "http" | "https" | "sse" | "streamable-http" | "streamable_http" => Ok("http"),
        other => Err(format!(
            "invalid MCP transport '{other}': expected 'stdio' or 'http'"
        )),
    }
}

fn map_external_mcp_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExternalMcpServerRecord> {
    let args_json: String = row.get(4)?;
    let headers_json: String = row.get(6)?;
    let env_json: String = row.get(7)?;
    let enabled_int: i64 = row.get(8)?;
    let last_probe_int: Option<i64> = row.get(10)?;
    let last_probe_tools_json: String = row.get(11)?;

    Ok(ExternalMcpServerRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        transport: row.get(2)?,
        command: row.get(3)?,
        args: serde_json::from_str(&args_json).unwrap_or_default(),
        url: row.get(5)?,
        headers: serde_json::from_str(&headers_json).unwrap_or_default(),
        env: serde_json::from_str(&env_json).unwrap_or_default(),
        enabled: enabled_int != 0,
        bot_id: row.get(9)?,
        last_probe_ok: last_probe_int.map(|v| v != 0),
        last_probe_tools: serde_json::from_str(&last_probe_tools_json).unwrap_or_default(),
        updated_at: row.get(12)?,
    })
}

pub fn list_external_mcp_servers_in_dir(
    data_dir: &Path,
    bot_id: Option<&str>,
) -> Result<Vec<ExternalMcpServerRecord>, String> {
    let conn = open_db(data_dir)?;
    let normalized_bot = bot_id.map(str::trim).filter(|s| !s.is_empty());

    let mut out = Vec::new();
    if let Some(bid) = normalized_bot {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, transport, command, args_json, url, headers_json, env_json,
                        enabled, bot_id, last_probe_ok, last_probe_tools_json, updated_at
                 FROM external_mcp_servers
                 WHERE bot_id IS NULL OR bot_id = '' OR bot_id = ?1
                 ORDER BY name COLLATE NOCASE ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![bid], map_external_mcp_row)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, transport, command, args_json, url, headers_json, env_json,
                        enabled, bot_id, last_probe_ok, last_probe_tools_json, updated_at
                 FROM external_mcp_servers
                 ORDER BY name COLLATE NOCASE ASC, id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], map_external_mcp_row)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

fn get_external_mcp_server_in_dir(
    data_dir: &Path,
    id: &str,
) -> Result<Option<ExternalMcpServerRecord>, String> {
    let conn = open_db(data_dir)?;
    conn.query_row(
        "SELECT id, name, transport, command, args_json, url, headers_json, env_json,
                enabled, bot_id, last_probe_ok, last_probe_tools_json, updated_at
         FROM external_mcp_servers
         WHERE id = ?1",
        params![id],
        map_external_mcp_row,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn upsert_external_mcp_server_in_dir(
    data_dir: &Path,
    req: UpsertExternalMcpServerRequest,
) -> Result<ExternalMcpServerRecord, String> {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err("MCP server name must not be empty".to_string());
    }
    let transport = normalize_transport(&req.transport)?;
    let command = req.command.trim().to_string();
    let url_str = req.url.trim().to_string();

    if transport == "stdio" && command.is_empty() {
        return Err("stdio MCP server requires a non-empty command".to_string());
    }
    if transport == "http" {
        let parsed = Url::parse(&url_str)
            .map_err(|e| format!("invalid HTTP MCP server URL: {e}"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err("HTTP MCP server URL must use http:// or https:// with a valid host".to_string());
        }
    }

    let id = req
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("mcp-{}", uuid::Uuid::new_v4()));
    let bot_id = req
        .bot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let args_json = serde_json::to_string(&req.args).map_err(|e| e.to_string())?;
    let headers_json = serde_json::to_string(&req.headers).map_err(|e| e.to_string())?;
    let env_json = serde_json::to_string(&req.env).map_err(|e| e.to_string())?;
    let updated_at = chrono::Utc::now().to_rfc3339();

    let conn = open_db(data_dir)?;
    let existing_probe: Option<(Option<i64>, String)> = conn
        .query_row(
            "SELECT last_probe_ok, last_probe_tools_json FROM external_mcp_servers WHERE id = ?1",
            params![&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let (last_probe_ok_int, last_probe_tools_json) =
        existing_probe.unwrap_or((None, "[]".to_string()));

    conn.execute(
        r#"
        INSERT INTO external_mcp_servers (
            id, name, transport, command, args_json, url, headers_json, env_json,
            enabled, bot_id, last_probe_ok, last_probe_tools_json, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            transport = excluded.transport,
            command = excluded.command,
            args_json = excluded.args_json,
            url = excluded.url,
            headers_json = excluded.headers_json,
            env_json = excluded.env_json,
            enabled = excluded.enabled,
            bot_id = excluded.bot_id,
            updated_at = excluded.updated_at
        "#,
        params![
            &id,
            &name,
            transport,
            &command,
            &args_json,
            &url_str,
            &headers_json,
            &env_json,
            if req.enabled { 1i64 } else { 0i64 },
            &bot_id,
            last_probe_ok_int,
            &last_probe_tools_json,
            &updated_at,
        ],
    )
    .map_err(|e| format!("failed to persist external MCP server: {e}"))?;

    Ok(ExternalMcpServerRecord {
        id,
        name,
        transport: transport.to_string(),
        command,
        args: req.args,
        url: url_str,
        headers: req.headers,
        env: req.env,
        enabled: req.enabled,
        bot_id,
        last_probe_ok: last_probe_ok_int.map(|v| v != 0),
        last_probe_tools: serde_json::from_str(&last_probe_tools_json).unwrap_or_default(),
        updated_at,
    })
}

pub fn delete_external_mcp_server_in_dir(data_dir: &Path, id: &str) -> Result<bool, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let conn = open_db(data_dir)?;
    let affected = conn
        .execute(
            "DELETE FROM external_mcp_servers WHERE id = ?1",
            params![trimmed],
        )
        .map_err(|e| format!("failed to delete external MCP server: {e}"))?;
    Ok(affected > 0)
}

fn record_mcp_probe_result_in_dir(
    data_dir: &Path,
    id: &str,
    ok: bool,
    tools: &[String],
) -> Result<(), String> {
    let conn = open_db(data_dir)?;
    let tools_json = serde_json::to_string(tools).unwrap_or_else(|_| "[]".to_string());
    let updated_at = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE external_mcp_servers
         SET last_probe_ok = ?1, last_probe_tools_json = ?2, updated_at = ?3
         WHERE id = ?4",
        params![if ok { 1i64 } else { 0i64 }, tools_json, updated_at, id],
    )
    .map_err(|e| format!("failed to update MCP probe metadata: {e}"))?;
    Ok(())
}

/// Returns enabled external MCP server entries formatted for ACP `session/new` `mcpServers`
/// injection (matching `crate::acp::protocol::build_session_new_params`).
pub fn enabled_external_mcp_servers_json(data_dir: &Path, bot_id: Option<&str>) -> Vec<Value> {
    let Ok(servers) = list_external_mcp_servers_in_dir(data_dir, bot_id) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for srv in servers {
        if !srv.enabled {
            continue;
        }
        if srv.transport == "stdio" {
            if srv.command.trim().is_empty() {
                continue;
            }
            let sorted_env: BTreeMap<&String, &String> = srv.env.iter().collect();
            let env_arr: Vec<Value> = sorted_env
                .into_iter()
                .map(|(k, v)| json!({ "name": k, "value": v }))
                .collect();
            entries.push(json!({
                "name": srv.name,
                "command": srv.command,
                "args": srv.args,
                "env": env_arr,
            }));
        } else if srv.transport == "http" {
            if srv.url.trim().is_empty() {
                continue;
            }
            let sorted_headers: BTreeMap<&String, &String> = srv.headers.iter().collect();
            let headers_arr: Vec<Value> = sorted_headers
                .into_iter()
                .map(|(k, v)| json!({ "name": k, "value": v }))
                .collect();
            entries.push(json!({
                "type": "http",
                "name": srv.name,
                "url": srv.url,
                "headers": headers_arr,
            }));
        }
    }
    entries
}

fn extract_tool_names(result: &Value) -> Vec<String> {
    result
        .get("tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn extract_init_metadata(result: &Value) -> (Option<String>, Option<String>, Option<String>) {
    let protocol_version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .map(str::to_string);
    let server_info = result.get("serverInfo");
    let server_name = server_info
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let server_version = server_info
        .and_then(|s| s.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);
    (protocol_version, server_name, server_version)
}

async fn read_jsonrpc_response<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    expected_id: u64,
) -> Result<Value, String> {
    for _ in 0..MAX_STDIO_SKIPPED_LINES {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("failed to read MCP stdio output: {e}"))?;
        if n == 0 {
            return Err("MCP server closed stdout before responding".to_string());
        }
        if line.len() > MAX_STDIO_LINE_BYTES {
            return Err("MCP server stdout line exceeded safety limit".to_string());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Support LSP-style `Content-Length: N` framing if used by a stdio MCP server.
        let payload_str = if trimmed.to_ascii_lowercase().starts_with("content-length:") {
            let len_str = trimmed.split_once(':').map(|(_, v)| v.trim()).unwrap_or("");
            let content_len: usize = len_str
                .parse()
                .map_err(|_| format!("invalid Content-Length header: {trimmed}"))?;
            if content_len > MAX_STDIO_LINE_BYTES {
                return Err("MCP Content-Length exceeded safety limit".to_string());
            }
            // Drain remaining headers until blank line.
            loop {
                let mut hdr = String::new();
                let hn = reader
                    .read_line(&mut hdr)
                    .await
                    .map_err(|e| format!("failed reading MCP header: {e}"))?;
                if hn == 0 || hdr.trim().is_empty() {
                    break;
                }
            }
            let mut buf = vec![0u8; content_len];
            reader
                .read_exact(&mut buf)
                .await
                .map_err(|e| format!("failed reading MCP framed payload: {e}"))?;
            String::from_utf8(buf)
                .map_err(|e| format!("invalid UTF-8 in MCP framed payload: {e}"))?
        } else {
            trimmed.to_string()
        };

        let Ok(val) = serde_json::from_str::<Value>(&payload_str) else {
            continue;
        };
        let matches_id = val
            .get("id")
            .and_then(Value::as_u64)
            .map(|id| id == expected_id)
            .unwrap_or(false);
        if !matches_id {
            continue;
        }
        if let Some(err) = val.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("JSON-RPC error");
            return Err(format!("MCP server returned error: {msg}"));
        }
        return Ok(val.get("result").cloned().unwrap_or(Value::Null));
    }
    Err("MCP server did not emit a matching JSON-RPC response".to_string())
}

async fn probe_stdio_mcp(
    server: &ExternalMcpServerRecord,
) -> Result<(Option<String>, Option<String>, Option<String>, Vec<String>), String> {
    let mut cmd = Command::new(&server.command);
    cmd.args(&server.args)
        .envs(&server.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn MCP command '{}': {e}", server.command))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "failed to open MCP server stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "failed to open MCP server stdout".to_string())?;
    let mut reader = BufReader::new(stdout);

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {
                "name": "keel",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    });
    let mut init_line = serde_json::to_string(&init_req).map_err(|e| e.to_string())?;
    init_line.push('\n');
    stdin
        .write_all(init_line.as_bytes())
        .await
        .map_err(|e| format!("failed writing initialize request: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("failed flushing initialize request: {e}"))?;

    let init_res = read_jsonrpc_response(&mut reader, 1).await?;
    let (protocol_version, server_name, server_version) = extract_init_metadata(&init_res);

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {}
    });
    if let Ok(mut notif_line) = serde_json::to_string(&notif) {
        notif_line.push('\n');
        let _ = stdin.write_all(notif_line.as_bytes()).await;
        let _ = stdin.flush().await;
    }

    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    let mut list_line = serde_json::to_string(&list_req).map_err(|e| e.to_string())?;
    list_line.push('\n');
    stdin
        .write_all(list_line.as_bytes())
        .await
        .map_err(|e| format!("failed writing tools/list request: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("failed flushing tools/list request: {e}"))?;

    let tools_res = read_jsonrpc_response(&mut reader, 2).await?;
    let tools = extract_tool_names(&tools_res);

    drop(stdin);
    let _ = child.kill().await;
    let _ = child.wait().await;

    Ok((protocol_version, server_name, server_version, tools))
}

fn parse_mcp_http_body(body: &str, expected_id: u64) -> Result<Value, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("empty HTTP response from MCP server".to_string());
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(err) = val.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("JSON-RPC error");
            return Err(format!("MCP server returned error: {msg}"));
        }
        return Ok(val.get("result").cloned().unwrap_or(Value::Null));
    }

    // Streamable HTTP servers may reply with `text/event-stream` SSE lines (`data: {...}`).
    let mut fallback_result: Option<Value> = None;
    for line in trimmed.lines() {
        let l = line.trim();
        let Some(data) = l.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(payload) {
            if let Some(err) = val.get("error") {
                let msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("JSON-RPC error");
                return Err(format!("MCP server returned error: {msg}"));
            }
            if val.get("id").and_then(Value::as_u64) == Some(expected_id) {
                return Ok(val.get("result").cloned().unwrap_or(Value::Null));
            }
            if let Some(res) = val.get("result") {
                fallback_result = Some(res.clone());
            }
        }
    }

    fallback_result.ok_or_else(|| "unable to parse JSON-RPC response from MCP HTTP server".to_string())
}

async fn probe_http_mcp(
    server: &ExternalMcpServerRecord,
) -> Result<(Option<String>, Option<String>, Option<String>, Vec<String>), String> {
    ensure_rustls_provider();
    let parsed_url = Url::parse(&server.url)
        .map_err(|e| format!("invalid HTTP MCP URL: {e}"))?;
    if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err("HTTP MCP URL must use http:// or https://".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(MCP_PROBE_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;

    let build_post = |session_id: Option<&str>, body: Value| {
        let mut req = client
            .post(parsed_url.as_str())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "application/json, text/event-stream");
        for (k, v) in &server.headers {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(v),
            ) {
                req = req.header(name, val);
            }
        }
        if let Some(sid) = session_id {
            if let Ok(val) = reqwest::header::HeaderValue::from_str(sid) {
                req = req.header("mcp-session-id", val);
            }
        }
        req.json(&body)
    };

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {
                "name": "keel",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    });

    let init_resp = build_post(None, init_req)
        .send()
        .await
        .map_err(|e| format!("HTTP MCP initialize request failed: {e}"))?;
    let status = init_resp.status();
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let init_body = init_resp
        .text()
        .await
        .map_err(|e| format!("failed reading HTTP MCP initialize body: {e}"))?;
    if !status.is_success() {
        return Err(format!("HTTP MCP initialize returned status {status}"));
    }
    let init_res = parse_mcp_http_body(&init_body, 1)?;
    let (protocol_version, server_name, server_version) = extract_init_metadata(&init_res);

    // Best-effort `notifications/initialized`.
    let _ = build_post(
        session_id.as_deref(),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }),
    )
    .send()
    .await;

    let list_resp = build_post(
        session_id.as_deref(),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    )
    .send()
    .await
    .map_err(|e| format!("HTTP MCP tools/list request failed: {e}"))?;
    let list_status = list_resp.status();
    let list_body = list_resp
        .text()
        .await
        .map_err(|e| format!("failed reading HTTP MCP tools/list body: {e}"))?;
    if !list_status.is_success() {
        return Err(format!("HTTP MCP tools/list returned status {list_status}"));
    }
    let tools_res = parse_mcp_http_body(&list_body, 2)?;
    let tools = extract_tool_names(&tools_res);

    Ok((protocol_version, server_name, server_version, tools))
}

pub async fn probe_external_mcp_server_in_dir(
    data_dir: &Path,
    id: &str,
) -> Result<ExternalMcpProbeResult, String> {
    let server = get_external_mcp_server_in_dir(data_dir, id.trim())?
        .ok_or_else(|| format!("external MCP server '{}' not found", id.trim()))?;

    let started = Instant::now();
    let probe_fut = async {
        match server.transport.as_str() {
            "stdio" => probe_stdio_mcp(&server).await,
            "http" => probe_http_mcp(&server).await,
            other => Err(format!("unsupported MCP transport '{other}'")),
        }
    };

    let outcome = match tokio::time::timeout(
        Duration::from_secs(MCP_PROBE_TIMEOUT_SECS),
        probe_fut,
    )
    .await
    {
        Ok(res) => res,
        Err(_) => Err(format!(
            "MCP probe timed out after {MCP_PROBE_TIMEOUT_SECS}s"
        )),
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok((protocol_version, server_name, server_version, tools)) => {
            let _ = record_mcp_probe_result_in_dir(data_dir, &server.id, true, &tools);
            Ok(ExternalMcpProbeResult {
                id: server.id,
                name: server.name,
                ok: true,
                latency_ms,
                protocol_version,
                server_name,
                server_version,
                tools,
                error: None,
            })
        }
        Err(err) => {
            let _ = record_mcp_probe_result_in_dir(data_dir, &server.id, false, &[]);
            Ok(ExternalMcpProbeResult {
                id: server.id,
                name: server.name,
                ok: false,
                latency_ms,
                protocol_version: None,
                server_name: None,
                server_version: None,
                tools: Vec::new(),
                error: Some(err),
            })
        }
    }
}

fn parse_string_map(val: Option<&Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(obj) = val.and_then(Value::as_object) else {
        return out;
    };
    for (k, v) in obj {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        if let Some(s) = v.as_str() {
            out.insert(key.to_string(), s.to_string());
        } else if v.is_number() || v.is_boolean() {
            out.insert(key.to_string(), v.to_string());
        }
    }
    out
}

fn parse_mcp_servers_object(
    servers_obj: &serde_json::Map<String, Value>,
    warnings: &mut Vec<String>,
) -> Vec<UpsertExternalMcpServerRequest> {
    let mut parsed = Vec::new();
    for (name, cfg) in servers_obj {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            continue;
        }
        let Some(obj) = cfg.as_object() else {
            warnings.push(format!("skipped MCP entry '{clean_name}': not a JSON object"));
            continue;
        };

        let enabled = !obj
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let command = obj
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let url_str = obj
            .get("url")
            .or_else(|| obj.get("serverUrl"))
            .or_else(|| obj.get("httpUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let explicit_type = obj
            .get("type")
            .or_else(|| obj.get("transport"))
            .and_then(Value::as_str)
            .unwrap_or("");

        let args: Vec<String> = obj
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let env = parse_string_map(obj.get("env"));
        let headers = parse_string_map(obj.get("headers"));

        let transport = if !command.is_empty()
            && !matches!(
                explicit_type.to_ascii_lowercase().as_str(),
                "http" | "https" | "sse" | "streamable-http"
            ) {
            "stdio"
        } else if !url_str.is_empty() {
            if Url::parse(&url_str)
                .map(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
                .unwrap_or(false)
            {
                "http"
            } else {
                warnings.push(format!(
                    "skipped MCP entry '{clean_name}': invalid HTTP URL"
                ));
                continue;
            }
        } else {
            warnings.push(format!(
                "skipped MCP entry '{clean_name}': missing both command and url"
            ));
            continue;
        };

        parsed.push(UpsertExternalMcpServerRequest {
            id: None,
            name: clean_name.to_string(),
            transport: transport.to_string(),
            command: if transport == "stdio" {
                command
            } else {
                String::new()
            },
            args: if transport == "stdio" {
                args
            } else {
                Vec::new()
            },
            url: if transport == "http" {
                url_str
            } else {
                String::new()
            },
            headers,
            env,
            enabled,
            bot_id: None,
        });
    }
    parsed
}

/// Scans external MCP JSON config files (default: `~/.gemini/config/mcp_config.json` & `~/.claude.json`)
/// and imports definitions into SQLite without ever logging secret header/env values.
pub fn import_external_mcp_configs_from_paths(
    data_dir: &Path,
    config_paths: &[PathBuf],
) -> Result<ExternalMcpImportResult, String> {
    let existing = list_external_mcp_servers_in_dir(data_dir, None)?;
    let mut seen_names: HashSet<String> = existing
        .iter()
        .map(|s| s.name.trim().to_ascii_lowercase())
        .collect();
    let mut seen_endpoints: HashSet<(String, String, String)> = existing
        .iter()
        .map(|s| {
            (
                s.transport.clone(),
                s.command.trim().to_string(),
                s.url.trim().to_string(),
            )
        })
        .collect();

    let mut imported = Vec::new();
    let mut skipped = 0usize;
    let mut sources_scanned = Vec::new();
    let mut warnings = Vec::new();

    for path in config_paths {
        if !path.is_file() {
            continue;
        }
        sources_scanned.push(path.display().to_string());
        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                warnings.push(format!("failed to read {}: {e}", path.display()));
                continue;
            }
        };
        let doc: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("invalid JSON in {}: {e}", path.display()));
                continue;
            }
        };

        let mut candidates = Vec::new();
        if let Some(obj) = doc.get("mcpServers").and_then(Value::as_object) {
            candidates.extend(parse_mcp_servers_object(obj, &mut warnings));
        }
        // `~/.claude.json` may also contain per-project `projects.<path>.mcpServers`.
        if let Some(projects) = doc.get("projects").and_then(Value::as_object) {
            for proj_val in projects.values() {
                if let Some(obj) = proj_val.get("mcpServers").and_then(Value::as_object) {
                    candidates.extend(parse_mcp_servers_object(obj, &mut warnings));
                }
            }
        }

        for cand in candidates {
            let name_key = cand.name.trim().to_ascii_lowercase();
            let ep_key = (
                cand.transport.clone(),
                cand.command.trim().to_string(),
                cand.url.trim().to_string(),
            );
            if seen_names.contains(&name_key)
                || (cand.transport == "http" && !ep_key.2.is_empty() && seen_endpoints.contains(&ep_key))
            {
                skipped += 1;
                continue;
            }
            match upsert_external_mcp_server_in_dir(data_dir, cand) {
                Ok(saved) => {
                    seen_names.insert(name_key);
                    seen_endpoints.insert(ep_key);
                    tracing::info!(
                        server_name = %saved.name,
                        transport = %saved.transport,
                        env_keys = saved.env.len(),
                        header_keys = saved.headers.len(),
                        "Imported external MCP server definition"
                    );
                    imported.push(saved);
                }
                Err(e) => {
                    warnings.push(e);
                }
            }
        }
    }

    Ok(ExternalMcpImportResult {
        imported,
        skipped,
        sources_scanned,
        warnings,
    })
}

pub(crate) fn default_external_mcp_config_paths() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    vec![
        home.join(".gemini").join("config").join("mcp_config.json"),
        home.join(".claude.json"),
    ]
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn list_external_mcp_servers(
    state: State<'_, AppState>,
    bot_id: Option<String>,
) -> Result<Vec<ExternalMcpServerRecord>, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        list_external_mcp_servers_in_dir(&data_dir, bot_id.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn upsert_external_mcp_server(
    state: State<'_, AppState>,
    req: UpsertExternalMcpServerRequest,
) -> Result<ExternalMcpServerRecord, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || upsert_external_mcp_server_in_dir(&data_dir, req))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn delete_external_mcp_server(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || delete_external_mcp_server_in_dir(&data_dir, &id))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn probe_external_mcp_server(
    state: State<'_, AppState>,
    id: String,
) -> Result<ExternalMcpProbeResult, String> {
    let data_dir = state.data_dir.clone();
    probe_external_mcp_server_in_dir(&data_dir, &id).await
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn import_external_mcp_configs(
    state: State<'_, AppState>,
) -> Result<ExternalMcpImportResult, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let paths = default_external_mcp_config_paths();
        import_external_mcp_configs_from_paths(&data_dir, &paths)
    })
    .await
    .map_err(|e| e.to_string())?
}

/* =========================================================================
 * 3. Rust-Persisted Extended Settings (12 Real Runtime-Wired Fields)
 * ========================================================================= */

const MIGRATED_EXT_MCP_META_KEY: &str = "migrated_ext_mcp_servers_v1";

fn default_parallel_split_policy() -> &'static str {
    "conservative"
}

fn split_legacy_shell_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quote: Option<char> = None;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            in_quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Idempotent startup migration (`meta['migrated_ext_mcp_servers_v1'] == '1'`) that moves
/// legacy `extended_settings.externalMcpServers` entries into the authoritative SQLite
/// `external_mcp_servers` table with case-insensitive name deduplication.
pub(crate) fn migrate_legacy_ext_mcp_servers_once(conn: &Connection) -> Result<(), String> {
    let already_migrated: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![MIGRATED_EXT_MCP_META_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to check legacy MCP migration gate: {e}"))?;

    if already_migrated.as_deref() == Some("1") {
        return Ok(());
    }

    let has_ext_table: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'extended_settings'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to inspect extended_settings table: {e}"))?;

    let raw_json: Option<String> = if has_ext_table.is_some() {
        conn.query_row(
            "SELECT settings_json FROM extended_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to read legacy extended_settings: {e}"))?
    } else {
        None
    };

    let legacy_entries: Vec<Value> = match raw_json.as_deref() {
        Some(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => v
                .get("externalMcpServers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            Err(err) => {
                tracing::warn!(
                    "Skipping legacy externalMcpServers migration due to malformed extended_settings JSON: {err}"
                );
                Vec::new()
            }
        },
        None => Vec::new(),
    };

    if !legacy_entries.is_empty() {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS external_mcp_servers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                transport TEXT NOT NULL CHECK (transport IN ('stdio', 'http')),
                command TEXT NOT NULL DEFAULT '',
                args_json TEXT NOT NULL DEFAULT '[]',
                url TEXT NOT NULL DEFAULT '',
                headers_json TEXT NOT NULL DEFAULT '{}',
                env_json TEXT NOT NULL DEFAULT '{}',
                enabled INTEGER NOT NULL DEFAULT 1,
                bot_id TEXT,
                last_probe_ok INTEGER,
                last_probe_tools_json TEXT NOT NULL DEFAULT '[]',
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_external_mcp_enabled
                ON external_mcp_servers(enabled, bot_id);
            "#,
        )
        .map_err(|e| format!("failed to ensure external_mcp_servers table during migration: {e}"))?;
    }

    conn.execute_batch("SAVEPOINT migrate_ext_mcp_v1")
        .map_err(|e| format!("failed to start legacy MCP migration savepoint: {e}"))?;

    let migrate_res: Result<(), String> = (|| {
        if !legacy_entries.is_empty() {
            let mut seen_names: HashSet<String> = HashSet::new();
            let mut seen_ids: HashSet<String> = HashSet::new();

            {
                let mut name_stmt = conn
                    .prepare("SELECT TRIM(name) FROM external_mcp_servers WHERE bot_id IS NULL")
                    .map_err(|e| format!("failed to query existing external MCP names: {e}"))?;
                let rows = name_stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(|e| format!("failed to read existing external MCP names: {e}"))?;
                for name in rows.flatten() {
                    let key = name.trim().to_lowercase();
                    if !key.is_empty() {
                        seen_names.insert(key);
                    }
                }
            }

            {
                let mut id_stmt = conn
                    .prepare("SELECT id FROM external_mcp_servers")
                    .map_err(|e| format!("failed to query existing external MCP ids: {e}"))?;
                let rows = id_stmt
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(|e| format!("failed to read existing external MCP ids: {e}"))?;
                for id in rows.flatten() {
                    seen_ids.insert(id);
                }
            }

            let first_non_empty_str =
                |obj: &serde_json::Map<String, Value>, keys: &[&str]| -> String {
                    for key in keys {
                        if let Some(s) = obj.get(*key).and_then(Value::as_str) {
                            let trimmed = s.trim();
                            if !trimmed.is_empty() {
                                return trimmed.to_string();
                            }
                        }
                    }
                    String::new()
                };

            let now = chrono::Utc::now().to_rfc3339();
            for item in &legacy_entries {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let name_key = name.to_lowercase();
                if seen_names.contains(&name_key) {
                    continue;
                }

                let raw_transport = obj
                    .get("transport")
                    .and_then(Value::as_str)
                    .unwrap_or("stdio")
                    .trim()
                    .to_ascii_lowercase();
                let transport = match raw_transport.as_str() {
                    "http" | "https" | "sse" | "streamable-http" | "streamable_http" => "http",
                    _ => "stdio",
                };

                let raw_endpoint = if transport == "http" {
                    first_non_empty_str(obj, &["commandOrUrl", "command_or_url", "url", "endpoint"])
                } else {
                    first_non_empty_str(
                        obj,
                        &["commandOrUrl", "command_or_url", "command", "endpoint"],
                    )
                };

                let (command, args, url_str) = if transport == "http" {
                    let Ok(parsed) = Url::parse(&raw_endpoint) else {
                        continue;
                    };
                    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                        continue;
                    }
                    (String::new(), Vec::new(), raw_endpoint)
                } else {
                    let mut parsed_args: Vec<String> = match obj.get("args") {
                        Some(Value::Array(arr)) => arr
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect(),
                        Some(Value::String(s)) => split_legacy_shell_args(s),
                        _ => Vec::new(),
                    };

                    let cmd = if parsed_args.is_empty()
                        && raw_endpoint.chars().any(char::is_whitespace)
                    {
                        let mut parts = split_legacy_shell_args(&raw_endpoint);
                        if parts.is_empty() {
                            String::new()
                        } else {
                            let head = parts.remove(0);
                            parsed_args = parts;
                            head
                        }
                    } else {
                        raw_endpoint
                    };

                    if cmd.trim().is_empty() {
                        continue;
                    }
                    (cmd, parsed_args, String::new())
                };

                // Record dedup key only after validation succeeds so an invalid entry
                // never blocks a subsequent valid entry with the same name.
                seen_names.insert(name_key);

                let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let raw_id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let id = match raw_id {
                    Some(candidate) if !seen_ids.contains(candidate) => candidate.to_string(),
                    _ => format!("mcp-{}", uuid::Uuid::new_v4()),
                };
                seen_ids.insert(id.clone());

                let args_json = serde_json::to_string(&args).map_err(|e| e.to_string())?;
                conn.execute(
                    r#"
                    INSERT INTO external_mcp_servers (
                        id, name, transport, command, args_json, url, headers_json, env_json,
                        enabled, bot_id, last_probe_ok, last_probe_tools_json, updated_at
                    )
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, '{}', '{}', ?7, NULL, NULL, '[]', ?8)
                    "#,
                    params![
                        &id,
                        name,
                        transport,
                        &command,
                        &args_json,
                        &url_str,
                        if enabled { 1i64 } else { 0i64 },
                        &now,
                    ],
                )
                .map_err(|e| format!("failed to migrate legacy external MCP '{name}': {e}"))?;
            }
        }

        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
            params![MIGRATED_EXT_MCP_META_KEY],
        )
        .map_err(|e| format!("failed to persist legacy MCP migration marker: {e}"))?;
        Ok(())
    })();

    match migrate_res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT migrate_ext_mcp_v1")
                .map_err(|e| format!("failed to commit legacy MCP migration savepoint: {e}"))?;
            Ok(())
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT migrate_ext_mcp_v1; RELEASE SAVEPOINT migrate_ext_mcp_v1;",
            );
            Err(err)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtendedAppSettings {
    /* Orchestration & Sub-threads (4 active fields) */
    pub proactive_delegation: String,
    pub auto_review_after_diff: bool,
    pub auto_verify_tests: bool,
    pub subagent_model_policy: String,

    /* Layered Memory Injection (3 active fields) */
    pub inject_l1: bool,
    pub inject_l2: bool,
    pub inject_l3: bool,

    /* Appearance, Terminal & Notifications (4 active fields) */
    pub compact_density: bool,
    pub terminal_shell: String,
    pub desktop_notifications_enabled: bool,
    pub keep_awake_while_running: bool,

    /* Git Base Branch (1 active field) */
    pub default_base_branch: String,

    /// Internal compile-compatibility constant for untouched `mcp_hub/tools.rs`.
    /// Never serialized to or deserialized from `extended_settings` JSON.
    #[serde(skip, default = "default_parallel_split_policy")]
    pub parallel_split_policy: &'static str,
}

impl Default for ExtendedAppSettings {
    fn default() -> Self {
        Self {
            proactive_delegation: "ask".to_string(),
            auto_review_after_diff: false,
            auto_verify_tests: false,
            subagent_model_policy: "same_as_parent".to_string(),

            inject_l1: true,
            inject_l2: true,
            inject_l3: true,

            compact_density: false,
            terminal_shell: "system".to_string(),
            desktop_notifications_enabled: true,
            keep_awake_while_running: false,

            default_base_branch: "main".to_string(),
            parallel_split_policy: default_parallel_split_policy(),
        }
    }
}

pub fn load_extended_settings(data_dir: &Path) -> Result<ExtendedAppSettings, String> {
    let conn = open_db(data_dir)?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT settings_json FROM extended_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to query extended settings: {e}"))?;

    match raw {
        Some(json_str) => serde_json::from_str::<ExtendedAppSettings>(&json_str)
            .map_err(|e| format!("failed to parse persisted extended settings: {e}")),
        None => Ok(ExtendedAppSettings::default()),
    }
}

pub fn update_extended_settings_in_dir(
    data_dir: &Path,
    patch: Value,
) -> Result<ExtendedAppSettings, String> {
    let Some(patch_obj) = patch.as_object() else {
        return Err("extended settings payload must be a JSON object".to_string());
    };

    let current = load_extended_settings(data_dir)?;
    let mut merged = serde_json::to_value(&current).map_err(|e| e.to_string())?;
    let merged_obj = merged
        .as_object_mut()
        .ok_or_else(|| "internal error serializing extended settings".to_string())?;

    for (k, v) in patch_obj {
        merged_obj.insert(k.clone(), v.clone());
    }

    let next: ExtendedAppSettings = serde_json::from_value(merged)
        .map_err(|e| format!("invalid extended settings fields: {e}"))?;
    let serialized = serde_json::to_string(&next).map_err(|e| e.to_string())?;
    let updated_at = chrono::Utc::now().to_rfc3339();

    let conn = open_db(data_dir)?;
    conn.execute(
        r#"
        INSERT INTO extended_settings (id, settings_json, updated_at)
        VALUES (1, ?1, ?2)
        ON CONFLICT(id) DO UPDATE SET
            settings_json = excluded.settings_json,
            updated_at = excluded.updated_at
        "#,
        params![serialized, updated_at],
    )
    .map_err(|e| format!("failed to persist extended settings: {e}"))?;

    crate::acp::policy_cache::invalidate_extended_settings(data_dir);

    Ok(next)
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn get_extended_settings(
    state: State<'_, AppState>,
) -> Result<ExtendedAppSettings, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || load_extended_settings(&data_dir))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn update_extended_settings(
    state: State<'_, AppState>,
    settings: Value,
) -> Result<ExtendedAppSettings, String> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || update_extended_settings_in_dir(&data_dir, settings))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_permission_rule_prefix_matching_and_deny_precedence() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        upsert_permission_rule_in_dir(
            dir,
            UpsertPermissionRuleRequest {
                id: Some("allow-cargo-test".to_string()),
                scope: "global".to_string(),
                repo_id: None,
                action: "allow".to_string(),
                match_kind: "command_prefix".to_string(),
                pattern: "cargo test".to_string(),
                note: "Safe local test runs".to_string(),
            },
        )
        .expect("insert allow rule");

        upsert_permission_rule_in_dir(
            dir,
            UpsertPermissionRuleRequest {
                id: Some("deny-rm-rf".to_string()),
                scope: "global".to_string(),
                repo_id: None,
                action: "deny".to_string(),
                match_kind: "command_prefix".to_string(),
                pattern: "rm -rf".to_string(),
                note: "Never auto-run recursive force delete".to_string(),
            },
        )
        .expect("insert deny rule");

        upsert_permission_rule_in_dir(
            dir,
            UpsertPermissionRuleRequest {
                id: Some("repo-allow-pnpm".to_string()),
                scope: "repo".to_string(),
                repo_id: Some("keel".to_string()),
                action: "allow".to_string(),
                match_kind: "command_prefix".to_string(),
                pattern: "pnpm build".to_string(),
                note: "Allow build in keel repo".to_string(),
            },
        )
        .expect("insert repo rule");

        // Exact & argument prefix match works
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "cargo test"),
            Some("allow".to_string())
        );
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "cargo   test --lib"),
            Some("allow".to_string())
        );
        // Word boundary prevents prefix spoofing
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "cargo testing"),
            None
        );
        // Chained command blocked from allow AND caught by deny rule
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "cargo test && rm -rf /tmp/foo"),
            Some("deny".to_string())
        );
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "cargo test && echo hi"),
            None
        );
        // Repo scoping honored
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "pnpm build --mode dev"),
            Some("allow".to_string())
        );
        assert_eq!(
            evaluate_permission_rule(dir, Some("other-repo"), "bash", "pnpm build"),
            None
        );

        // Delete rule and verify removal
        assert!(delete_permission_rule_in_dir(dir, "allow-cargo-test").expect("delete"));
        assert_eq!(
            evaluate_permission_rule(dir, Some("keel"), "bash", "cargo test"),
            None
        );
    }

    #[test]
    fn test_permission_rule_tool_path_and_domain_matching() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        upsert_permission_rule_in_dir(
            dir,
            UpsertPermissionRuleRequest {
                id: None,
                scope: "global".to_string(),
                repo_id: None,
                action: "deny".to_string(),
                match_kind: "path_glob".to_string(),
                pattern: "**/.env*".to_string(),
                note: "Protect secrets".to_string(),
            },
        )
        .unwrap();

        upsert_permission_rule_in_dir(
            dir,
            UpsertPermissionRuleRequest {
                id: None,
                scope: "global".to_string(),
                repo_id: None,
                action: "allow".to_string(),
                match_kind: "domain".to_string(),
                pattern: "*.github.com".to_string(),
                note: "Allow GitHub API".to_string(),
            },
        )
        .unwrap();

        upsert_permission_rule_in_dir(
            dir,
            UpsertPermissionRuleRequest {
                id: None,
                scope: "global".to_string(),
                repo_id: None,
                action: "allow".to_string(),
                match_kind: "tool_name".to_string(),
                pattern: "mcp__docs_*".to_string(),
                note: "Read-only docs tools".to_string(),
            },
        )
        .unwrap();

        assert_eq!(
            evaluate_permission_rule(dir, None, "read_file", "apps/web/.env.local"),
            Some("deny".to_string())
        );
        assert_eq!(
            evaluate_permission_rule(dir, None, "read_file", ".env"),
            Some("deny".to_string())
        );
        assert_eq!(
            evaluate_permission_rule(dir, None, "web_fetch", "https://api.github.com/repos/a/b"),
            Some("allow".to_string())
        );
        assert_eq!(
            evaluate_permission_rule(dir, None, "mcp__docs_search", "query rust"),
            Some("allow".to_string())
        );
    }

    #[test]
    fn test_external_mcp_json_import_and_acp_injection_format() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        let gemini_cfg = dir.join("mcp_config.json");
        std::fs::write(
            &gemini_cfg,
            r#"{
                "mcpServers": {
                    "context7": {
                        "command": "npx",
                        "args": ["-y", "@upstash/context7-mcp"],
                        "env": { "CONTEXT7_API_KEY": "super-secret-value" }
                    },
                    "remote-docs": {
                        "url": "https://mcp.example.com/mcp",
                        "headers": { "Authorization": "Bearer top-secret" }
                    },
                    "disabled-srv": {
                        "command": "node",
                        "args": ["srv.js"],
                        "disabled": true
                    }
                }
            }"#,
        )
        .expect("write gemini cfg");

        let claude_cfg = dir.join("claude.json");
        std::fs::write(
            &claude_cfg,
            r#"{
                "mcpServers": {
                    "context7": {
                        "command": "npx",
                        "args": ["-y", "@upstash/context7-mcp"]
                    }
                },
                "projects": {
                    "/repo/demo": {
                        "mcpServers": {
                            "github": {
                                "command": "npx",
                                "args": ["-y", "@modelcontextprotocol/server-github"]
                            }
                        }
                    }
                }
            }"#,
        )
        .expect("write claude cfg");

        let first = import_external_mcp_configs_from_paths(dir, &[gemini_cfg.clone(), claude_cfg.clone()])
            .expect("import configs");
        assert_eq!(first.sources_scanned.len(), 2);
        assert_eq!(first.imported.len(), 4);
        assert_eq!(first.skipped, 1); // duplicate context7 skipped

        // Ensure Debug formatting redacts secret values
        let ctx7 = first
            .imported
            .iter()
            .find(|s| s.name == "context7")
            .expect("context7 imported");
        let debug_repr = format!("{ctx7:?}");
        assert!(!debug_repr.contains("super-secret-value"));
        assert!(debug_repr.contains("CONTEXT7_API_KEY"));

        // Running import again is idempotent
        let second = import_external_mcp_configs_from_paths(dir, &[gemini_cfg, claude_cfg])
            .expect("re-import");
        assert_eq!(second.imported.len(), 0);
        assert_eq!(second.skipped, 5);

        // Verify ACP session/new injection JSON excludes disabled servers and uses ACP env/header arrays
        let acp_entries = enabled_external_mcp_servers_json(dir, None);
        assert_eq!(acp_entries.len(), 3);
        assert!(acp_entries.iter().all(|v| v["name"] != "disabled-srv"));

        let ctx7_acp = acp_entries
            .iter()
            .find(|v| v["name"] == "context7")
            .expect("context7 in ACP list");
        assert_eq!(ctx7_acp["command"], "npx");
        assert_eq!(ctx7_acp["env"][0]["name"], "CONTEXT7_API_KEY");
        assert_eq!(ctx7_acp["env"][0]["value"], "super-secret-value");

        let http_acp = acp_entries
            .iter()
            .find(|v| v["name"] == "remote-docs")
            .expect("remote-docs in ACP list");
        assert_eq!(http_acp["type"], "http");
        assert_eq!(http_acp["url"], "https://mcp.example.com/mcp");
        assert_eq!(http_acp["headers"][0]["name"], "Authorization");
    }

    #[test]
    fn test_extended_settings_sqlite_persistence_and_partial_patch() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        let defaults = load_extended_settings(dir).expect("load defaults");
        assert_eq!(defaults.terminal_shell, "system");
        assert_eq!(defaults.default_base_branch, "main");
        assert_eq!(defaults.proactive_delegation, "ask");
        assert!(!defaults.auto_review_after_diff);
        assert!(!defaults.auto_verify_tests);
        assert_eq!(defaults.subagent_model_policy, "same_as_parent");
        assert!(defaults.inject_l1 && defaults.inject_l2 && defaults.inject_l3);
        assert!(!defaults.compact_density);
        assert!(defaults.desktop_notifications_enabled);
        assert!(!defaults.keep_awake_while_running);

        // Serialized schema must contain strictly the 12 real active fields.
        let serialized = serde_json::to_value(&defaults).expect("serialize defaults");
        let obj = serialized.as_object().expect("json object");
        assert_eq!(obj.len(), 12, "expected strictly 12 active fields, got: {:?}", obj.keys().collect::<Vec<_>>());
        assert!(!obj.contains_key("parallelSplitPolicy"));
        assert!(!obj.contains_key("externalMcpServers"));
        assert!(!obj.contains_key("crossProjectIsolationGuard"));
        assert!(!obj.contains_key("autoRedactSecretsInMemory"));

        let updated = update_extended_settings_in_dir(
            dir,
            json!({
                "terminalShell": "/bin/zsh",
                "defaultBaseBranch": "develop",
                "injectL3": false,
                "keepAwakeWhileRunning": true,
                "desktopNotificationsEnabled": false,
                "unknownLegacyKey": 123,
                "parallelSplitPolicy": "aggressive"
            }),
        )
        .expect("partial update");

        assert_eq!(updated.terminal_shell, "/bin/zsh");
        assert_eq!(updated.default_base_branch, "develop");
        assert!(updated.inject_l1);
        assert!(updated.inject_l2);
        assert!(!updated.inject_l3);
        assert!(updated.keep_awake_while_running);
        assert!(!updated.desktop_notifications_enabled);
        assert_eq!(updated.parallel_split_policy, "conservative");

        let reloaded = load_extended_settings(dir).expect("reload");
        assert_eq!(reloaded, updated);
    }

    #[test]
    fn test_extended_settings_reads_legacy_43_field_json_without_error() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();
        let conn = open_db(dir).expect("open db");

        let legacy_43 = r#"{
            "enginePermissions": { "CLAUDE": "supervised" },
            "enginePreferredModel": { "CLAUDE": "sonnet" },
            "enginePreferredEffort": { "CLAUDE": "high" },
            "externalMcpServers": [
                { "id": "legacy-1", "name": "Context7", "transport": "stdio", "commandOrUrl": "npx", "args": "-y @upstash/context7-mcp", "enabled": true }
            ],
            "maxConcurrentSubagents": 8,
            "defaultIsolation": "shared",
            "proactiveDelegation": "auto",
            "autoReviewAfterDiff": true,
            "autoVerifyTests": true,
            "parallelSplitPolicy": "aggressive",
            "subagentModelPolicy": "fast_preferred",
            "autoWakeupSummary": false,
            "highRiskTwoStepConfirm": false,
            "injectL1": false,
            "injectL2": true,
            "injectL3": false,
            "botPrivateMemoryPolicy": "isolated",
            "crossProjectIsolationGuard": false,
            "autoRedactSecretsInMemory": false,
            "privateRelayUrl": "https://relay.example.com",
            "preferLanDirect": false,
            "clashFakeIpBypass": false,
            "autoAdvertiseCapabilities": false,
            "hostFreeFloorGb": 25,
            "warmCacheTtl": "72h",
            "bareMirrorRetentionDays": 30,
            "extraShadowWipExcludes": ["*.log"],
            "remoteControlledGuardMode": false,
            "requireHumanApprovalForControl": false,
            "auditRemoteExecLog": false,
            "compactDensity": true,
            "cjkImeEnterGuard": false,
            "defaultWorkspaceDir": "~/work",
            "terminalShell": "fish",
            "desktopNotificationsEnabled": false,
            "keepAwakeWhileRunning": true,
            "showMascotPet": false,
            "defaultBaseBranch": "master",
            "worktreeRootStrategy": "sibling",
            "dirtyWorktreeProtection": false,
            "shadowWipRefNamespace": "refs/custom/*",
            "autoPruneStaleWorktrees": false,
            "staleWorktreeDays": 7
        }"#;

        conn.execute(
            "INSERT INTO extended_settings (id, settings_json, updated_at) VALUES (1, ?1, '2026-01-01T00:00:00Z')",
            params![legacy_43],
        )
        .expect("seed legacy 43-field json");
        drop(conn);

        let loaded = load_extended_settings(dir).expect("load legacy 43-field json");
        assert_eq!(loaded.proactive_delegation, "auto");
        assert!(loaded.auto_review_after_diff);
        assert!(loaded.auto_verify_tests);
        assert_eq!(loaded.subagent_model_policy, "fast_preferred");
        assert!(!loaded.inject_l1);
        assert!(loaded.inject_l2);
        assert!(!loaded.inject_l3);
        assert!(loaded.compact_density);
        assert_eq!(loaded.terminal_shell, "fish");
        assert!(!loaded.desktop_notifications_enabled);
        assert!(loaded.keep_awake_while_running);
        assert_eq!(loaded.default_base_branch, "master");
        assert_eq!(loaded.parallel_split_policy, "conservative");

        // Anti-safety dirty booleans in legacy JSON must stay locked true in MemoryPolicyRuntimeConfig
        let policy = crate::acp::memory_policy::MemoryPolicyRuntimeConfig::from_extended_settings(&loaded);
        assert!(policy.cross_project_isolation_guard);
        assert!(policy.auto_redact_secrets_in_memory);
        assert!(!policy.inject_l1 && policy.inject_l2 && !policy.inject_l3);
    }

    #[test]
    fn test_migrate_legacy_ext_mcp_servers_once_dedup_and_idempotent() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        // Pre-seed an existing v0.4.24 database with meta table, one existing authoritative
        // server, and legacy extended_settings.externalMcpServers (2 stdio + 1 http + 1 case dup + 1 existing dup).
        let conn = open_db(dir).expect("open db");
        conn.execute(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
            [],
        )
        .expect("create meta");
        conn.execute(
            r#"
            INSERT INTO external_mcp_servers (
                id, name, transport, command, args_json, url, headers_json, env_json,
                enabled, bot_id, last_probe_ok, last_probe_tools_json, updated_at
            )
            VALUES ('existing-gh', 'GitHub MCP', 'stdio', 'npx', '["-y","@modelcontextprotocol/server-github"]', '', '{}', '{}', 1, NULL, NULL, '[]', '2026-01-01T00:00:00Z')
            "#,
            [],
        )
        .expect("seed existing server");

        let legacy_json = json!({
            "externalMcpServers": [
                {
                    "id": "legacy-ctx7",
                    "name": "Context7",
                    "transport": "stdio",
                    "commandOrUrl": "npx",
                    "args": "-y \"@upstash/context7-mcp\"",
                    "enabled": true
                },
                {
                    "id": "legacy-pw",
                    "name": "Playwright",
                    "transport": "stdio",
                    "endpoint": "npx -y @playwright/mcp@latest",
                    "enabled": false
                },
                {
                    "id": "legacy-http",
                    "name": "Docs HTTP",
                    "transport": "http",
                    "commandOrUrl": "https://mcp.example.com/v1",
                    "args": "",
                    "enabled": true
                },
                {
                    "id": "legacy-dup-case",
                    "name": "context7",
                    "transport": "stdio",
                    "commandOrUrl": "npx",
                    "args": "-y duplicate",
                    "enabled": true
                },
                {
                    "id": "legacy-dup-existing",
                    "name": "github mcp",
                    "transport": "stdio",
                    "commandOrUrl": "npx",
                    "args": "-y duplicate-existing",
                    "enabled": true
                },
                {
                    "id": "legacy-invalid-http",
                    "name": "Broken HTTP",
                    "transport": "http",
                    "commandOrUrl": "not-a-url",
                    "enabled": true
                },
                {
                    "id": "legacy-valid-after-invalid",
                    "name": "Broken HTTP",
                    "transport": "streamable_http",
                    "commandOrUrl": "",
                    "url": "https://recovered.example.com/mcp",
                    "enabled": true
                },
                {
                    "id": "legacy-shadowed-stdio",
                    "name": "Shadowed Stdio",
                    "transport": "stdio",
                    "commandOrUrl": null,
                    "url": "",
                    "command": "uvx",
                    "args": ["mcp-server-git"],
                    "enabled": true
                }
            ]
        });

        conn.execute(
            "INSERT INTO extended_settings (id, settings_json, updated_at) VALUES (1, ?1, '2026-01-01T00:00:00Z')",
            params![legacy_json.to_string()],
        )
        .expect("seed extended_settings");

        migrate_legacy_ext_mcp_servers_once(&conn).expect("first migration");

        let marker: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'migrated_ext_mcp_servers_v1'",
                [],
                |row| row.get(0),
            )
            .optional()
            .expect("query marker");
        assert_eq!(marker.as_deref(), Some("1"));

        let first_list = list_external_mcp_servers_in_dir(dir, None).expect("list after first");
        assert_eq!(
            first_list.len(),
            6,
            "expected 1 existing + 5 unique valid migrated servers (including recovered & shadowed entries)"
        );

        let recovered = first_list
            .iter()
            .find(|s| s.name == "Broken HTTP")
            .expect("valid entry after invalid same-name entry must not be blocked");
        assert_eq!(recovered.transport, "http");
        assert_eq!(recovered.url, "https://recovered.example.com/mcp");

        let shadowed = first_list
            .iter()
            .find(|s| s.name == "Shadowed Stdio")
            .expect("null/empty fields must not shadow command");
        assert_eq!(shadowed.transport, "stdio");
        assert_eq!(shadowed.command, "uvx");
        assert_eq!(shadowed.args, vec!["mcp-server-git"]);

        let ctx7 = first_list.iter().find(|s| s.name == "Context7").expect("Context7");
        assert_eq!(ctx7.transport, "stdio");
        assert_eq!(ctx7.command, "npx");
        assert_eq!(ctx7.args, vec!["-y", "@upstash/context7-mcp"]);
        assert!(ctx7.enabled);

        let pw = first_list.iter().find(|s| s.name == "Playwright").expect("Playwright");
        assert_eq!(pw.transport, "stdio");
        assert_eq!(pw.command, "npx");
        assert_eq!(pw.args, vec!["-y", "@playwright/mcp@latest"]);
        assert!(!pw.enabled);

        let docs = first_list.iter().find(|s| s.name == "Docs HTTP").expect("Docs HTTP");
        assert_eq!(docs.transport, "http");
        assert_eq!(docs.url, "https://mcp.example.com/v1");
        assert!(docs.enabled);

        // Second invocation must be an O(1) no-op without duplicating rows
        migrate_legacy_ext_mcp_servers_once(&conn).expect("second migration idempotent");
        let second_list = list_external_mcp_servers_in_dir(dir, None).expect("list after second");
        assert_eq!(second_list.len(), 6);
    }

    #[test]
    fn test_store_open_in_dir_triggers_legacy_ext_mcp_migration_idempotently() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path().to_path_buf();

        // Seed legacy extended_settings before Store::open_in_dir initializes the database
        {
            let conn = open_db(&dir).expect("open db");
            let legacy_json = json!({
                "externalMcpServers": [
                    {
                        "id": "boot-ctx7",
                        "name": "Boot Context7",
                        "transport": "stdio",
                        "commandOrUrl": "npx",
                        "args": "-y @upstash/context7-mcp",
                        "enabled": true
                    },
                    {
                        "id": "boot-http",
                        "name": "Boot HTTP",
                        "transport": "http",
                        "commandOrUrl": "https://docs.example.com/mcp",
                        "enabled": true
                    }
                ]
            });
            conn.execute(
                "INSERT INTO extended_settings (id, settings_json, updated_at) VALUES (1, ?1, '2026-01-01T00:00:00Z')",
                params![legacy_json.to_string()],
            )
            .expect("seed legacy extended_settings");
        }

        // First boot migrates both records
        let _store1 = crate::store::Store::open_in_dir(dir.clone()).expect("first Store::open_in_dir");
        drop(_store1);
        let after_first = list_external_mcp_servers_in_dir(&dir, None).expect("list after boot 1");
        assert_eq!(after_first.len(), 2);

        // Second boot is idempotent
        let _store2 = crate::store::Store::open_in_dir(dir.clone()).expect("second Store::open_in_dir");
        drop(_store2);
        let after_second = list_external_mcp_servers_in_dir(&dir, None).expect("list after boot 2");
        assert_eq!(after_second.len(), 2);
    }

    #[tokio::test]
    async fn test_http_mcp_probe_real_jsonrpc_handshake() {
        use axum::routing::post;
        use axum::{Json, Router};

        let app = Router::new().route(
            "/mcp",
            post(|Json(payload): Json<Value>| async move {
                let id = payload.get("id").cloned().unwrap_or(Value::Null);
                let method = payload.get("method").and_then(Value::as_str).unwrap_or("");
                match method {
                    "initialize" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2024-11-05",
                            "serverInfo": { "name": "mock-http-mcp", "version": "1.2.3" },
                            "capabilities": { "tools": {} }
                        }
                    })),
                    "tools/list" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                { "name": "search_docs" },
                                { "name": "fetch_schema" }
                            ]
                        }
                    })),
                    _ => Json(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();
        let saved = upsert_external_mcp_server_in_dir(
            dir,
            UpsertExternalMcpServerRequest {
                id: Some("mock-http".to_string()),
                name: "Mock HTTP MCP".to_string(),
                transport: "http".to_string(),
                command: String::new(),
                args: vec![],
                url: format!("http://{addr}/mcp"),
                headers: HashMap::new(),
                env: HashMap::new(),
                enabled: true,
                bot_id: None,
            },
        )
        .expect("save mock server");

        let probe = probe_external_mcp_server_in_dir(dir, &saved.id)
            .await
            .expect("probe server");
        assert!(probe.ok, "expected probe ok, got err: {:?}", probe.error);
        assert_eq!(probe.protocol_version.as_deref(), Some("2024-11-05"));
        assert_eq!(probe.server_name.as_deref(), Some("mock-http-mcp"));
        assert_eq!(probe.tools, vec!["search_docs", "fetch_schema"]);

        // Verify probe result persisted into SQLite
        let listed = list_external_mcp_servers_in_dir(dir, None).expect("list");
        assert_eq!(listed[0].last_probe_ok, Some(true));
        assert_eq!(
            listed[0].last_probe_tools,
            vec!["search_docs", "fetch_schema"]
        );

        server_handle.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_stdio_mcp_probe_real_jsonrpc_handshake() {
        let tmp = TempDir::new().expect("temp dir");
        let dir = tmp.path();

        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","serverInfo":{"name":"mock-stdio-mcp","version":"0.1.0"},"capabilities":{"tools":{}}}}'
      ;;
    *'"tools/list"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"stdio_echo"},{"name":"stdio_ping"}]}}'
      exit 0
      ;;
  esac
done
"#;

        let saved = upsert_external_mcp_server_in_dir(
            dir,
            UpsertExternalMcpServerRequest {
                id: Some("mock-stdio".to_string()),
                name: "Mock Stdio MCP".to_string(),
                transport: "stdio".to_string(),
                command: "/bin/sh".to_string(),
                args: vec!["-c".to_string(), script.to_string()],
                url: String::new(),
                headers: HashMap::new(),
                env: HashMap::new(),
                enabled: true,
                bot_id: None,
            },
        )
        .expect("save stdio server");

        let probe = probe_external_mcp_server_in_dir(dir, &saved.id)
            .await
            .expect("probe stdio server");
        assert!(probe.ok, "expected stdio probe ok, got err: {:?}", probe.error);
        assert_eq!(probe.server_name.as_deref(), Some("mock-stdio-mcp"));
        assert_eq!(probe.tools, vec!["stdio_echo", "stdio_ping"]);
    }
}

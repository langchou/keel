use crate::acp::policy_cache::PolicyRuntimeCache;
use crate::commands::rules_skills::LifecycleHookRecord;
use crate::security::redact_secrets;
use crate::traits::EventSink;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Event emitted via [`EventSink`] each time a lifecycle hook finishes running.
pub const HOOKS_EXECUTED_EVENT: &str = "hooks:executed";

/// Bounded in-memory ring buffer capacity for recent lifecycle hook executions.
pub const MAX_RECENT_HOOK_RUNS: usize = 100;

/// Default per-hook execution timeout (10 seconds).
pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 10_000;
const MIN_HOOK_TIMEOUT_MS: u64 = 500;
const MAX_HOOK_TIMEOUT_MS: u64 = 10_000;

/// Maximum bytes read from each hook stdout/stderr pipe to avoid memory spikes.
const MAX_CAPTURE_BYTES: usize = 64 * 1024;

/// Maximum Unicode scalar values kept in `stdout_tail` / `stderr_tail`.
const MAX_OUTPUT_TAIL_CHARS: usize = 1_000;

/// Maximum Unicode scalar values passed via `KEEL_TOOL_INPUT` env var.
const MAX_TOOL_INPUT_ENV_CHARS: usize = 4_096;

/// Context supplied when invoking configured lifecycle hooks (`PreToolUse`, `PostToolUse`, `OnTurnComplete`).
#[derive(Debug, Clone)]
pub struct HookExecutionContext {
    pub data_dir: PathBuf,
    pub thread_id: String,
    pub repo_id: Option<String>,
    pub repo_path: Option<PathBuf>,
    /// `"PreToolUse"` | `"PostToolUse"` | `"OnTurnComplete"`
    pub event: String,
    pub tool_name: Option<String>,
    pub tool_input_preview: Option<String>,
}

/// Telemetry & redacted output captured from a single lifecycle hook run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HookRunRecord {
    pub id: String,
    pub hook_id: String,
    pub hook_name: String,
    pub event: String,
    pub thread_id: String,
    pub tool_name: Option<String>,
    pub exit_code: Option<i32>,
    pub blocked: bool,
    pub block_reason: Option<String>,
    pub stdout_tail: String,
    pub stderr_tail: String,
    pub duration_ms: u64,
    pub created_at: String,
}

/// Aggregate result of running all matching enabled hooks for an event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HookOutcome {
    pub blocked: bool,
    pub reason: Option<String>,
    pub runs: Vec<HookRunRecord>,
}

struct HookRunRingBuffer {
    cap: usize,
    items: VecDeque<HookRunRecord>,
}

impl HookRunRingBuffer {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            items: VecDeque::with_capacity(cap.max(1)),
        }
    }

    fn push(&mut self, record: HookRunRecord) {
        while self.items.len() >= self.cap {
            self.items.pop_front();
        }
        self.items.push_back(record);
    }

    fn list_newest(&self, limit: Option<usize>) -> Vec<HookRunRecord> {
        let cap = limit.unwrap_or(50).min(self.cap);
        if cap == 0 {
            return Vec::new();
        }
        self.items.iter().rev().take(cap).cloned().collect()
    }

    fn clear(&mut self) {
        self.items.clear();
    }
}

static RECENT_HOOK_RUNS: OnceLock<Mutex<HookRunRingBuffer>> = OnceLock::new();

fn recent_runs_store() -> &'static Mutex<HookRunRingBuffer> {
    RECENT_HOOK_RUNS.get_or_init(|| Mutex::new(HookRunRingBuffer::new(MAX_RECENT_HOOK_RUNS)))
}

fn push_recent_run(record: HookRunRecord) {
    if let Ok(mut guard) = recent_runs_store().lock() {
        guard.push(record);
    }
}

/// Returns recent hook executions (newest first), capped to `limit` (default 50, max 100).
pub fn recent_hook_runs(limit: Option<usize>) -> Vec<HookRunRecord> {
    recent_runs_store()
        .lock()
        .map(|guard| guard.list_newest(limit))
        .unwrap_or_default()
}

/// Clears the in-memory recent hook runs ring buffer.
pub fn clear_recent_hook_runs() {
    if let Ok(mut guard) = recent_runs_store().lock() {
        guard.clear();
    }
}

/* ── 1. Matcher, Redaction Tail & Deny-Signal Helpers ── */

/// Checks whether a hook's `matcher` applies to `tool_name`.
///
/// Semantics:
/// - Empty matcher or `*` matches every tool (and events with `tool_name == None`, like `OnTurnComplete`).
/// - Supports `|` or `,` separated alternatives (e.g. `"Bash|Write|Edit"`).
/// - Case-insensitive globbing (`*` and `?`) when wildcards are present; otherwise case-insensitive
///   exact match or token match across `_`, `.`, `-`, `/`, `:` boundaries.
pub fn hook_matcher_matches(matcher: &str, tool_name: Option<&str>) -> bool {
    let trimmed = matcher.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return true;
    }

    let Some(tool) = tool_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let tool_lower = tool.to_ascii_lowercase();
    let tool_tokens: Vec<&str> = tool_lower
        .split(['_', '.', '-', '/', ':'])
        .filter(|s| !s.is_empty())
        .collect();

    for raw_pat in trimmed.split(['|', ',']) {
        let pat = raw_pat.trim().to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        if pat == "*" {
            return true;
        }
        if pat.contains('*') || pat.contains('?') {
            if glob_match_ci(&pat, &tool_lower) {
                return true;
            }
        } else if tool_lower == pat || tool_tokens.iter().any(|tok| *tok == pat) {
            return true;
        }
    }

    false
}

/// Non-backtracking wildcard matcher (`*` matches 0+ chars, `?` matches 1 char).
fn glob_match_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    star_pi = Some(pi);
                    star_ti = ti;
                    pi += 1;
                    continue;
                }
                '?' => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                ch if ch == t[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }

        if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn take_tail_chars(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    let total = trimmed.chars().count();
    if total <= max_chars {
        return trimmed.to_string();
    }
    let skip = total - max_chars;
    trimmed.chars().skip(skip).collect()
}

fn truncate_head_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        input.to_string()
    } else {
        input.chars().take(max_chars).collect()
    }
}

fn extract_json_deny_reason(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Try whole payload first, then scan individual lines for JSON objects.
    let candidates = std::iter::once(trimmed).chain(trimmed.lines().map(str::trim).rev());
    for cand in candidates {
        if !cand.starts_with('{') || !cand.ends_with('}') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(cand) else {
            continue;
        };
        let Some(obj) = val.as_object() else {
            continue;
        };
        let decision = obj
            .get("decision")
            .or_else(|| obj.get("action"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase());
        let is_denied = matches!(decision.as_deref(), Some("deny" | "block" | "reject"))
            || obj.get("blocked").and_then(Value::as_bool) == Some(true)
            || obj.get("allow").and_then(Value::as_bool) == Some(false);
        if is_denied {
            let reason = obj
                .get("reason")
                .or_else(|| obj.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "blocked by lifecycle hook policy".to_string());
            return Some(reason);
        }
    }

    None
}

fn extract_text_deny_reason(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        for prefix in ["DENY:", "BLOCK:", "HOOK_DENY:", "HOOK_BLOCK:"] {
            if upper.starts_with(prefix) {
                let rest = trimmed[prefix.len()..].trim();
                return Some(if rest.is_empty() {
                    trimmed.to_string()
                } else {
                    rest.to_string()
                });
            }
        }
        if upper == "DENY" || upper == "BLOCK" || upper.contains("HOOK_DENY") {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Evaluates whether a `PreToolUse` hook result blocks tool execution.
///
/// Blocking rules:
/// 1. Exit code `2` ALWAYS blocks (standard lifecycle hook block convention).
/// 2. Any other non-zero exit code blocks when stdout/stderr explicitly signals deny
///    (JSON `{"decision":"deny"|"block"}` / `{"blocked":true}` / `{"allow":false}` or `DENY:` / `BLOCK:`).
pub fn evaluate_pre_tool_use_block(
    hook_label: &str,
    exit_code: Option<i32>,
    redacted_stdout: &str,
    redacted_stderr: &str,
) -> (bool, Option<String>) {
    if exit_code == Some(2) {
        let reason = extract_json_deny_reason(redacted_stdout)
            .or_else(|| extract_json_deny_reason(redacted_stderr))
            .or_else(|| extract_text_deny_reason(redacted_stderr))
            .or_else(|| extract_text_deny_reason(redacted_stdout))
            .or_else(|| {
                let err = redacted_stderr.trim();
                if !err.is_empty() {
                    Some(take_tail_chars(err, 320))
                } else {
                    let out = redacted_stdout.trim();
                    if !out.is_empty() {
                        Some(take_tail_chars(out, 320))
                    } else {
                        None
                    }
                }
            })
            .unwrap_or_else(|| {
                format!("PreToolUse hook '{hook_label}' blocked tool execution (exit code 2)")
            });
        return (true, Some(redact_secrets(&reason).redacted_text));
    }

    if exit_code != Some(0) {
        if let Some(reason) = extract_json_deny_reason(redacted_stdout)
            .or_else(|| extract_json_deny_reason(redacted_stderr))
            .or_else(|| extract_text_deny_reason(redacted_stderr))
            .or_else(|| extract_text_deny_reason(redacted_stdout))
        {
            return (true, Some(redact_secrets(&reason).redacted_text));
        }
    }

    (false, None)
}

/* ── 2. Safe Cross-Platform Shell Execution Engine ── */

fn build_hook_command(command: &str) -> tokio::process::Command {
    #[cfg(unix)]
    {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = tokio::process::Command::new("cmd");
        cmd.arg("/C").arg(command);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
}

async fn read_bounded<R: AsyncRead + Unpin>(mut reader: R, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while buf.len() < max_bytes {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes - buf.len();
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
            }
            Err(_) => break,
        }
    }
    buf
}

async fn run_single_hook(hook: &LifecycleHookRecord, ctx: &HookExecutionContext) -> HookRunRecord {
    let started = Instant::now();
    let hook_label = if hook.name.trim().is_empty() {
        hook.id.clone()
    } else {
        hook.name.clone()
    };

    let redacted_tool_input = ctx
        .tool_input_preview
        .as_deref()
        .map(|raw| {
            let red = redact_secrets(raw).redacted_text;
            truncate_head_chars(&red, MAX_TOOL_INPUT_ENV_CHARS)
        })
        .unwrap_or_default();

    let repo_path_env = ctx
        .repo_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut cmd = build_hook_command(&hook.command);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("KEEL_HOOK_EVENT", &hook.event)
        .env("KEEL_THREAD_ID", &ctx.thread_id)
        .env("KEEL_REPO_PATH", &repo_path_env)
        .env("KEEL_TOOL_NAME", ctx.tool_name.as_deref().unwrap_or(""))
        .env("KEEL_TOOL_INPUT", &redacted_tool_input);

    if let Some(ref repo_dir) = ctx.repo_path {
        if repo_dir.is_dir() {
            cmd.current_dir(repo_dir);
        }
    }

    let timeout_ms = if hook.timeout_ms == 0 {
        DEFAULT_HOOK_TIMEOUT_MS
    } else {
        hook.timeout_ms
            .clamp(MIN_HOOK_TIMEOUT_MS, MAX_HOOK_TIMEOUT_MS)
    };
    let timeout = Duration::from_millis(timeout_ms);

    let (exit_code, raw_stdout, raw_stderr) = match cmd.spawn() {
        Err(err) => (
            None,
            String::new(),
            format!("failed to spawn lifecycle hook command: {err}"),
        ),
        Ok(mut child) => {
            let stdout_handle = child.stdout.take();
            let stderr_handle = child.stderr.take();

            let stdout_task = tokio::spawn(async move {
                match stdout_handle {
                    Some(r) => read_bounded(r, MAX_CAPTURE_BYTES).await,
                    None => Vec::new(),
                }
            });
            let stderr_task = tokio::spawn(async move {
                match stderr_handle {
                    Some(r) => read_bounded(r, MAX_CAPTURE_BYTES).await,
                    None => Vec::new(),
                }
            });

            match tokio::time::timeout(timeout, child.wait()).await {
                Ok(Ok(status)) => {
                    let out_bytes = stdout_task.await.unwrap_or_default();
                    let err_bytes = stderr_task.await.unwrap_or_default();
                    (
                        status.code(),
                        String::from_utf8_lossy(&out_bytes).into_owned(),
                        String::from_utf8_lossy(&err_bytes).into_owned(),
                    )
                }
                Ok(Err(err)) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    stdout_task.abort();
                    stderr_task.abort();
                    (
                        None,
                        String::new(),
                        format!("failed while waiting for lifecycle hook: {err}"),
                    )
                }
                Err(_) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    stdout_task.abort();
                    stderr_task.abort();
                    (
                        None,
                        String::new(),
                        format!("lifecycle hook timed out after {timeout_ms}ms"),
                    )
                }
            }
        }
    };

    let redacted_stdout_full = redact_secrets(&raw_stdout).redacted_text;
    let redacted_stderr_full = redact_secrets(&raw_stderr).redacted_text;
    let stdout_tail = take_tail_chars(&redacted_stdout_full, MAX_OUTPUT_TAIL_CHARS);
    let stderr_tail = take_tail_chars(&redacted_stderr_full, MAX_OUTPUT_TAIL_CHARS);

    let (blocked, block_reason) = if hook.event == "PreToolUse" {
        evaluate_pre_tool_use_block(
            &hook_label,
            exit_code,
            &redacted_stdout_full,
            &redacted_stderr_full,
        )
    } else {
        (false, None)
    };

    HookRunRecord {
        id: format!("hookrun-{}", uuid::Uuid::new_v4()),
        hook_id: hook.id.clone(),
        hook_name: hook_label,
        event: hook.event.clone(),
        thread_id: ctx.thread_id.clone(),
        tool_name: ctx.tool_name.clone(),
        exit_code,
        blocked,
        block_reason,
        stdout_tail,
        stderr_tail,
        duration_ms: started.elapsed().as_millis() as u64,
        created_at: Utc::now().to_rfc3339(),
    }
}

/// Executes all matching enabled lifecycle hooks for `ctx`, records each run into the
/// bounded ring buffer, emits `"hooks:executed"` via `events`, and returns the [`HookOutcome`].
pub async fn execute_lifecycle_hooks(
    ctx: &HookExecutionContext,
    events: Option<&dyn EventSink>,
) -> HookOutcome {
    let hooks_res = if let Some(cached) = PolicyRuntimeCache::global()
        .try_enabled_lifecycle_hooks_cached(&ctx.data_dir, &ctx.event, ctx.repo_id.as_deref())
    {
        cached
    } else {
        let data_dir = ctx.data_dir.clone();
        let event_name = ctx.event.clone();
        let repo_id = ctx.repo_id.clone();
        match tokio::task::spawn_blocking(move || {
            PolicyRuntimeCache::global().enabled_lifecycle_hooks(
                &data_dir,
                &event_name,
                repo_id.as_deref(),
            )
        })
        .await
        {
            Ok(res) => res,
            Err(err) => {
                tracing::warn!("failed to join lifecycle hooks query task: {err}");
                return HookOutcome {
                    blocked: false,
                    reason: None,
                    runs: Vec::new(),
                };
            }
        }
    };

    let hooks = match hooks_res {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!("failed to query lifecycle hooks for {}: {err}", ctx.event);
            return HookOutcome {
                blocked: false,
                reason: None,
                runs: Vec::new(),
            };
        }
    };

    if hooks.is_empty() {
        return HookOutcome {
            blocked: false,
            reason: None,
            runs: Vec::new(),
        };
    }

    let matching: Vec<LifecycleHookRecord> = hooks
        .into_iter()
        .filter(|h| hook_matcher_matches(&h.matcher, ctx.tool_name.as_deref()))
        .collect();

    if matching.is_empty() {
        return HookOutcome {
            blocked: false,
            reason: None,
            runs: Vec::new(),
        };
    }

    execute_preloaded_lifecycle_hooks(ctx, &matching, events).await
}

/// Runs an already-filtered list of matching lifecycle hooks without touching SQLite or cache.
pub async fn execute_preloaded_lifecycle_hooks(
    ctx: &HookExecutionContext,
    matching: &[LifecycleHookRecord],
    events: Option<&dyn EventSink>,
) -> HookOutcome {
    let mut runs = Vec::with_capacity(matching.len());
    let mut blocked = false;
    let mut block_reason: Option<String> = None;

    for hook in matching {
        let record = run_single_hook(hook, ctx).await;
        push_recent_run(record.clone());

        if let Some(sink) = events {
            sink.emit_json(
                HOOKS_EXECUTED_EVENT,
                serde_json::to_value(&record).unwrap_or_default(),
            );
        }

        let is_blocked = record.blocked;
        let reason = record.block_reason.clone();
        runs.push(record);

        if is_blocked {
            blocked = true;
            block_reason = reason;
            break;
        }
    }

    HookOutcome {
        blocked,
        reason: block_reason,
        runs,
    }
}

/* ── 3. Tauri Command ── */

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn hooks_list_recent_runs(limit: Option<usize>) -> Result<Vec<HookRunRecord>, String> {
    Ok(recent_hook_runs(limit))
}

/* ── 4. Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::rules_skills::{upsert_lifecycle_hook_in_dir, UpsertLifecycleHookRequest};
    use tempfile::TempDir;

    struct RecordingSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }

        fn events(&self) -> Vec<(String, Value)> {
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

    #[test]
    fn hook_matcher_handles_wildcards_pipes_and_word_boundaries() {
        assert!(hook_matcher_matches("", None));
        assert!(hook_matcher_matches("*", Some("Bash")));
        assert!(hook_matcher_matches("Bash|Write|Edit", Some("write")));
        assert!(hook_matcher_matches("bash", Some("terminal_bash")));
        assert!(hook_matcher_matches("mcp__*", Some("mcp__keel__delegate")));
        assert!(!hook_matcher_matches("Edit", Some("credit_check")));
        assert!(!hook_matcher_matches("Bash", None));
    }

    #[tokio::test]
    async fn pre_tool_use_allows_exit_zero_and_redacts_secrets_in_env_and_output() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().to_path_buf();
        let repo_dir = tmp.path().join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let fake_secret = ["sk-", "proj-", "1234567890abcdefghijklmnopqrstuvwxyzABCD"].concat();
        let fake_gh_token = ["ghp_", "1234567890abcdef1234567890abcdef1234"].concat();

        #[cfg(unix)]
        let cmd = format!(
            "printf 'event=%s thread=%s tool=%s input=%s leaked=%s\\n' \"$KEEL_HOOK_EVENT\" \"$KEEL_THREAD_ID\" \"$KEEL_TOOL_NAME\" \"$KEEL_TOOL_INPUT\" '{fake_gh_token}'"
        );
        #[cfg(windows)]
        let cmd = format!(
            "echo event=%KEEL_HOOK_EVENT% thread=%KEEL_THREAD_ID% tool=%KEEL_TOOL_NAME% input=%KEEL_TOOL_INPUT% leaked={fake_gh_token}"
        );

        upsert_lifecycle_hook_in_dir(
            &data_dir,
            UpsertLifecycleHookRequest {
                id: Some("hook-allow-1".to_string()),
                event: "PreToolUse".to_string(),
                name: "Allow & Audit".to_string(),
                matcher: "Bash|Write".to_string(),
                command: cmd,
                enabled: true,
                repo_id: Some("repo-1".to_string()),
                timeout_ms: Some(5_000),
            },
        )
        .unwrap();

        let sink = RecordingSink::new();
        let ctx = HookExecutionContext {
            data_dir,
            thread_id: "thr-hook-allow".to_string(),
            repo_id: Some("repo-1".to_string()),
            repo_path: Some(repo_dir),
            event: "PreToolUse".to_string(),
            tool_name: Some("Bash".to_string()),
            tool_input_preview: Some(format!("curl -H 'Authorization: Bearer {fake_secret}'")),
        };

        let outcome = execute_lifecycle_hooks(&ctx, Some(&sink)).await;
        assert!(!outcome.blocked);
        assert_eq!(outcome.reason, None);
        assert_eq!(outcome.runs.len(), 1);

        let run = &outcome.runs[0];
        assert_eq!(run.hook_id, "hook-allow-1");
        assert_eq!(run.exit_code, Some(0));
        assert!(!run.blocked);
        assert!(run.stdout_tail.contains("event=PreToolUse"));
        assert!(run.stdout_tail.contains("thread=thr-hook-allow"));
        assert!(run.stdout_tail.contains("tool=Bash"));
        // Both KEEL_TOOL_INPUT and hook stdout must have secrets redacted!
        assert!(!run.stdout_tail.contains(&fake_secret));
        assert!(!run.stdout_tail.contains(&fake_gh_token));

        let emitted = sink.events();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, HOOKS_EXECUTED_EVENT);
        assert_eq!(emitted[0].1["hookId"], "hook-allow-1");
        assert_eq!(emitted[0].1["blocked"], false);

        // Ring buffer contains the recorded run.
        let recent = recent_hook_runs(Some(10));
        assert!(recent.iter().any(|r| r.id == run.id));
    }

    #[tokio::test]
    async fn pre_tool_use_exit_code_2_blocks_and_redacts_block_reason() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().to_path_buf();

        let secret = ["ghp_", "abcdef1234567890abcdef1234567890abcd"].concat();
        #[cfg(unix)]
        let block_cmd = format!(
            "echo 'blocked deploy because token {secret} detected' >&2; exit 2"
        );
        #[cfg(windows)]
        let block_cmd = format!(
            "echo blocked deploy because token {secret} detected 1>&2 & exit /b 2"
        );

        upsert_lifecycle_hook_in_dir(
            &data_dir,
            UpsertLifecycleHookRequest {
                id: Some("hook-block-exit2".to_string()),
                event: "PreToolUse".to_string(),
                name: "Secret Deploy Blocker".to_string(),
                matcher: "*".to_string(),
                command: block_cmd,
                enabled: true,
                repo_id: None,
                timeout_ms: Some(5_000),
            },
        )
        .unwrap();

        let sink = RecordingSink::new();
        let ctx = HookExecutionContext {
            data_dir,
            thread_id: "thr-hook-block".to_string(),
            repo_id: None,
            repo_path: None,
            event: "PreToolUse".to_string(),
            tool_name: Some("Bash".to_string()),
            tool_input_preview: Some("git push --force".to_string()),
        };

        let outcome = execute_lifecycle_hooks(&ctx, Some(&sink)).await;
        assert!(outcome.blocked, "exit code 2 on PreToolUse must block");
        let reason = outcome.reason.expect("expected block reason");
        assert!(reason.contains("blocked deploy"));
        assert!(
            !reason.contains(&secret),
            "block reason must redact secrets: {reason}"
        );
        assert_eq!(outcome.runs.len(), 1);
        assert_eq!(outcome.runs[0].exit_code, Some(2));
        assert!(outcome.runs[0].blocked);
        assert!(!outcome.runs[0].stderr_tail.contains(&secret));

        let emitted = sink.events();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].0, HOOKS_EXECUTED_EVENT);
        assert_eq!(emitted[0].1["blocked"], true);
    }

    #[tokio::test]
    async fn pre_tool_use_nonzero_with_deny_signal_blocks() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().to_path_buf();

        #[cfg(unix)]
        let cmd = r#"echo '{"decision":"deny","reason":"production branch protected"}'; exit 1"#;
        #[cfg(windows)]
        let cmd = r#"echo {"decision":"deny","reason":"production branch protected"} & exit /b 1"#;

        upsert_lifecycle_hook_in_dir(
            &data_dir,
            UpsertLifecycleHookRequest {
                id: Some("hook-block-json".to_string()),
                event: "PreToolUse".to_string(),
                name: "Branch Guard".to_string(),
                matcher: "Bash".to_string(),
                command: cmd.to_string(),
                enabled: true,
                repo_id: None,
                timeout_ms: Some(5_000),
            },
        )
        .unwrap();

        let ctx = HookExecutionContext {
            data_dir,
            thread_id: "thr-json-deny".to_string(),
            repo_id: None,
            repo_path: None,
            event: "PreToolUse".to_string(),
            tool_name: Some("Bash".to_string()),
            tool_input_preview: None,
        };

        let outcome = execute_lifecycle_hooks(&ctx, None).await;
        assert!(outcome.blocked);
        assert_eq!(
            outcome.reason.as_deref(),
            Some("production branch protected")
        );
    }

    #[tokio::test]
    async fn post_tool_use_never_blocks_and_timeout_terminates_hung_hook() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().to_path_buf();

        #[cfg(unix)]
        let post_cmd = "echo 'post check' >&2; exit 2";
        #[cfg(windows)]
        let post_cmd = "echo post check 1>&2 & exit /b 2";

        upsert_lifecycle_hook_in_dir(
            &data_dir,
            UpsertLifecycleHookRequest {
                id: Some("hook-post-nonblocking".to_string()),
                event: "PostToolUse".to_string(),
                name: "Post Observer".to_string(),
                matcher: "*".to_string(),
                command: post_cmd.to_string(),
                enabled: true,
                repo_id: None,
                timeout_ms: Some(5_000),
            },
        )
        .unwrap();

        let post_ctx = HookExecutionContext {
            data_dir: data_dir.clone(),
            thread_id: "thr-post".to_string(),
            repo_id: None,
            repo_path: None,
            event: "PostToolUse".to_string(),
            tool_name: Some("Write".to_string()),
            tool_input_preview: None,
        };
        let post_outcome = execute_lifecycle_hooks(&post_ctx, None).await;
        assert!(!post_outcome.blocked, "PostToolUse hooks must not block");
        assert_eq!(post_outcome.runs.len(), 1);
        assert_eq!(post_outcome.runs[0].exit_code, Some(2));

        // Timeout test on OnTurnComplete (500ms timeout vs 5s sleep)
        #[cfg(unix)]
        let sleep_cmd = "sleep 5";
        #[cfg(windows)]
        let sleep_cmd = "ping -n 6 127.0.0.1 >nul";

        upsert_lifecycle_hook_in_dir(
            &data_dir,
            UpsertLifecycleHookRequest {
                id: Some("hook-timeout-1".to_string()),
                event: "OnTurnComplete".to_string(),
                name: "Slow Hook".to_string(),
                matcher: String::new(),
                command: sleep_cmd.to_string(),
                enabled: true,
                repo_id: None,
                timeout_ms: Some(500),
            },
        )
        .unwrap();

        let turn_ctx = HookExecutionContext {
            data_dir,
            thread_id: "thr-timeout".to_string(),
            repo_id: None,
            repo_path: None,
            event: "OnTurnComplete".to_string(),
            tool_name: None,
            tool_input_preview: None,
        };
        let turn_outcome = execute_lifecycle_hooks(&turn_ctx, None).await;
        assert!(!turn_outcome.blocked);
        assert_eq!(turn_outcome.runs.len(), 1);
        assert_eq!(turn_outcome.runs[0].exit_code, None);
        assert!(turn_outcome.runs[0].stderr_tail.contains("timed out"));
    }

    #[test]
    fn recent_runs_ring_buffer_is_bounded_to_100() {
        let mut ring = HookRunRingBuffer::new(MAX_RECENT_HOOK_RUNS);
        for i in 0..120usize {
            ring.push(HookRunRecord {
                id: format!("cap-{i}"),
                hook_id: "h-cap".to_string(),
                hook_name: "Cap Test".to_string(),
                event: "OnTurnComplete".to_string(),
                thread_id: "thr-cap".to_string(),
                tool_name: None,
                exit_code: Some(0),
                blocked: false,
                block_reason: None,
                stdout_tail: String::new(),
                stderr_tail: String::new(),
                duration_ms: 1,
                created_at: Utc::now().to_rfc3339(),
            });
        }
        let all = ring.list_newest(Some(200));
        assert_eq!(all.len(), MAX_RECENT_HOOK_RUNS);
        assert_eq!(all[0].id, "cap-119");
        assert_eq!(all[99].id, "cap-20");
    }
}

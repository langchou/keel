//! Track L Backend: Agent Fault Classification, Partial-Output Preservation,
//! Real Engine Auth/Health Probing, and Cross-Engine Lossless `RehydrationPack` Handoff.

use crate::acp::agy_env;
use crate::acp::engine_catalog::{catalog_entry, ENGINE_CATALOG};
use crate::acp::registry;
use crate::diagnostics::strip_ansi;
use crate::types::{AcpPlanEntry, AppSettings, EngineId, ProjectRun, StreamItem};
use keel_sync::{
    NodeId, PendingNoteItem, ProjectKey, RehydrationInput, RehydrationPackBuilder,
    ResolvedDecisionItem, RollingSummarySection, ThreadIdentitySection, VerbatimTurn,
    WorkspaceSnapshotSection, MAX_REHYDRATION_PACK_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use tokio::task::JoinSet;

/// Hard upper bound for cross-engine handoff context (`32 KiB`).
pub const MAX_HANDOFF_BYTES: usize = MAX_REHYDRATION_PACK_BYTES;

/// Reserve bytes for the cross-engine handoff wrapper header & directive around the pack.
const HANDOFF_WRAPPER_RESERVE_BYTES: usize = 1024;

/// Maximum stderr tail retained in `AcpTurnError` diagnostics.
const MAX_STDERR_TAIL_BYTES: usize = 2048;

/// Default ACP turn idle timeout in seconds (matches `acp/mod.rs` 600s silence budget).
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 600;

/// Maximum number of recent tool log lines appended into an interrupted partial stream item.
const MAX_PARTIAL_TOOL_LOGS: usize = 12;

/// Fast timeout for `--version` checks during health probing.
const VERSION_PROBE_TIMEOUT_MS: u64 = 1500;

/* ── 1. Structured ACP Turn Error Classification ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum AcpTurnErrorKind {
    RateLimit {
        #[serde(default, alias = "retry_after_sec")]
        retry_after_sec: Option<u64>,
    },
    AuthExpired {
        #[serde(alias = "provider_hint")]
        provider_hint: String,
    },
    ContextOverflow {
        #[serde(default, alias = "approx_tokens")]
        approx_tokens: Option<u64>,
    },
    ProcessCrashed {
        #[serde(default, alias = "exit_code")]
        exit_code: Option<i32>,
        #[serde(alias = "stderr_tail")]
        stderr_tail: String,
    },
    IdleTimeout {
        #[serde(alias = "idle_secs")]
        idle_secs: u64,
    },
    Network {
        detail: String,
    },
    Cancelled,
    Unknown {
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTurnError {
    pub kind: AcpTurnErrorKind,
    pub title: String,
    pub message: String,
    pub retryable: bool,
    pub partial_saved: bool,
    pub suggested_action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_stderr_tail: Option<String>,
}

/// Deterministically classify an ACP turn error into a structured, actionable `AcpTurnError`.
///
/// Priority order ensures upstream semantic errors (cancellation, HTTP 429 rate limit,
/// HTTP 401/403 auth expiration, context window overflow, idle timeout, network failures)
/// are never masked by a non-zero child process exit code.
pub fn classify_acp_error(
    raw_error: &str,
    exit_code: Option<i32>,
    stderr_tail: Option<&str>,
    partial_saved: bool,
) -> AcpTurnError {
    let cleaned_error = strip_ansi(raw_error).trim().to_string();
    let cleaned_stderr = stderr_tail
        .map(strip_ansi)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| clamp_utf8_tail(&s, MAX_STDERR_TAIL_BYTES));

    let combined = match &cleaned_stderr {
        Some(stderr) if !cleaned_error.is_empty() => format!("{cleaned_error}\n{stderr}"),
        Some(stderr) => stderr.clone(),
        None => cleaned_error.clone(),
    };
    let lower = combined.to_ascii_lowercase();
    let raw_lower = cleaned_error.to_ascii_lowercase();

    // 1. Explicit user/turn cancellation
    if is_cancelled_error(&raw_lower, &lower) {
        return AcpTurnError {
            kind: AcpTurnErrorKind::Cancelled,
            title: "本轮对话已取消".to_string(),
            message: if partial_saved {
                "已按你的指令中止当前回复，并保留已生成的部分输出。".to_string()
            } else {
                "已按你的指令中止当前回复。".to_string()
            },
            retryable: false,
            partial_saved,
            suggested_action: "可随时补充说明或重新发送请求".to_string(),
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 2. Rate limit / HTTP 429 / Quota throttling
    if is_rate_limit_error(&lower) {
        let retry_after_sec = parse_retry_after_secs(&combined);
        let message = match retry_after_sec {
            Some(secs) => format!("上游模型服务暂时限流，建议等待 {secs} 秒后重试。"),
            None => "上游模型服务返回频率限制或配额繁忙，请稍后重试。".to_string(),
        };
        let suggested_action = match retry_after_sec {
            Some(secs) => format!("等待 {secs} 秒后自动或手动重试，或切换其他可用引擎续跑"),
            None => "稍后重试，或切换其他可用引擎续跑".to_string(),
        };
        return AcpTurnError {
            kind: AcpTurnErrorKind::RateLimit { retry_after_sec },
            title: "触发频率限制 (429)".to_string(),
            message,
            retryable: true,
            partial_saved,
            suggested_action,
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 3. Authentication / Authorization expired (HTTP 401/403, invalid key, OAuth expired)
    if is_auth_expired_error(&lower) {
        let provider_hint = infer_provider_hint(&lower);
        return AcpTurnError {
            kind: AcpTurnErrorKind::AuthExpired {
                provider_hint: provider_hint.clone(),
            },
            title: "引擎认证已失效".to_string(),
            message: format!(
                "{provider_hint} 凭证无效、缺失或已过期，请重新登录或检查环境变量配置。"
            ),
            retryable: false,
            partial_saved,
            suggested_action: "点击「重新登录」完成授权后继续".to_string(),
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 4. Context window overflow
    if is_context_overflow_error(&lower) {
        let approx_tokens = parse_approx_tokens(&combined);
        let message = match approx_tokens {
            Some(tokens) => {
                format!("当前上下文约 {tokens} tokens，已超出模型单次窗口上限。")
            }
            None => "当前对话与附件内容超出模型单次上下文长度上限。".to_string(),
        };
        return AcpTurnError {
            kind: AcpTurnErrorKind::ContextOverflow { approx_tokens },
            title: "上下文窗口已满".to_string(),
            message,
            retryable: true,
            partial_saved,
            suggested_action: "执行 /compact 压缩上下文后重试，或换用更长上下文引擎".to_string(),
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 5. Idle / RPC timeout
    if is_idle_timeout_error(&lower) {
        let idle_secs = parse_timeout_secs(&combined).unwrap_or(DEFAULT_IDLE_TIMEOUT_SECS);
        return AcpTurnError {
            kind: AcpTurnErrorKind::IdleTimeout { idle_secs },
            title: "引擎响应超时".to_string(),
            message: format!("连续 {idle_secs} 秒未收到引擎输出或工具活动，已中止本次等待。"),
            retryable: true,
            partial_saved,
            suggested_action: "点击「续跑重试」继续当前任务，或切换其他引擎续跑".to_string(),
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 6. Network / DNS / TLS / Upstream 502/503/504
    if is_network_error(&lower) {
        let detail = concise_error_detail(&cleaned_error, cleaned_stderr.as_deref(), 240);
        return AcpTurnError {
            kind: AcpTurnErrorKind::Network {
                detail: detail.clone(),
            },
            title: "网络连接异常".to_string(),
            message: format!("与上游模型服务的网络连接中断：{detail}"),
            retryable: true,
            partial_saved,
            suggested_action: "检查本机网络或代理设置后重试".to_string(),
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 7. Local ACP process crash / EOF / broken pipe / non-zero exit code
    let inferred_exit = exit_code.or_else(|| parse_exit_code(&combined));
    if is_process_crash_error(&lower, inferred_exit) {
        let diag_tail = cleaned_stderr
            .clone()
            .unwrap_or_else(|| concise_error_detail(&cleaned_error, None, 512));
        let title = match inferred_exit {
            Some(code) => format!("引擎进程意外退出 (code {code})"),
            None => "引擎进程意外中断".to_string(),
        };
        let message = if partial_saved {
            "本地 ACP 引擎子进程意外中断，已为你保留已输出的部分内容。".to_string()
        } else {
            "本地 ACP 引擎子进程意外中断或通道提前关闭。".to_string()
        };
        return AcpTurnError {
            kind: AcpTurnErrorKind::ProcessCrashed {
                exit_code: inferred_exit,
                stderr_tail: diag_tail,
            },
            title,
            message,
            retryable: true,
            partial_saved,
            suggested_action: "点击「续跑重试」自动拉起新会话，或换引擎续跑".to_string(),
            raw_stderr_tail: cleaned_stderr,
        };
    }

    // 8. Unknown fallback
    let detail = concise_error_detail(&cleaned_error, cleaned_stderr.as_deref(), 320);
    AcpTurnError {
        kind: AcpTurnErrorKind::Unknown {
            detail: detail.clone(),
        },
        title: "本轮执行失败".to_string(),
        message: detail,
        retryable: true,
        partial_saved,
        suggested_action: "查看诊断详情后重试，或切换其他可用引擎续跑".to_string(),
        raw_stderr_tail: cleaned_stderr,
    }
}

fn is_cancelled_error(raw_lower: &str, combined_lower: &str) -> bool {
    let strong_cancel = [
        "user_cancelled",
        "user cancelled",
        "user canceled",
        "turn cancelled",
        "turn canceled",
        "aborted by user",
        "request was cancelled",
        "request was canceled",
        "operation was cancelled",
        "operation was canceled",
        "stopreason: cancelled",
        "stop_reason: cancelled",
        "stopreason\":\"cancelled",
        "已取消",
        "用户取消",
        "手动停止",
    ];
    if strong_cancel.iter().any(|pat| combined_lower.contains(pat)) {
        return true;
    }
    raw_lower == "cancelled"
        || raw_lower == "canceled"
        || raw_lower.contains("cancelled")
        || raw_lower.contains("canceled")
        || raw_lower.contains("request aborted")
}

fn is_rate_limit_error(lower: &str) -> bool {
    let phrases = [
        "rate limit",
        "rate_limit",
        "ratelimit",
        "too many requests",
        "resource_exhausted",
        "resource exhausted",
        "quota exceeded",
        "quota_exceeded",
        "insufficient_quota",
        "overloaded_error",
        "server overloaded",
        "api overloaded",
        "requests per minute",
        "tokens per minute",
        "rpm limit",
        "tpm limit",
        "throttl",
        "retry-after",
        "retry_after",
        "频率限制",
        "请求过于频繁",
    ];
    phrases.iter().any(|p| lower.contains(p)) || contains_http_status(lower, "429")
}

fn is_auth_expired_error(lower: &str) -> bool {
    let phrases = [
        "invalid_api_key",
        "invalid api key",
        "incorrect api key",
        "api_key_invalid",
        "missing api key",
        "api key not set",
        "api key is required",
        "authentication_error",
        "authentication failed",
        "auth failed",
        "auth_error",
        "unauthenticated",
        "unauthorized",
        "token expired",
        "token has expired",
        "expired token",
        "invalid_grant",
        "invalid_token",
        "oauth token",
        "refresh token",
        "not logged in",
        "please login",
        "please log in",
        "login required",
        "sign in required",
        "credentials not found",
        "no credentials",
        "billing_hard_limit",
        "account suspended",
        "未登录",
        "认证失败",
        "令牌已过期",
        "登录已过期",
    ];
    if phrases.iter().any(|p| lower.contains(p)) {
        return true;
    }
    if contains_http_status(lower, "401") || contains_http_status(lower, "403") {
        return true;
    }
    // gRPC PERMISSION_DENIED or explicit API access denied (avoid local filesystem EACCES)
    if lower.contains("permission_denied") && !lower.contains("eacces") {
        return true;
    }
    false
}

fn is_context_overflow_error(lower: &str) -> bool {
    let phrases = [
        "context_length_exceeded",
        "context length exceeded",
        "maximum context length",
        "max context length",
        "context window exceeded",
        "exceeds the context window",
        "too many tokens",
        "prompt is too long",
        "prompt too long",
        "input is too long",
        "input too long",
        "exceeds the maximum number of tokens",
        "exceeds maximum token",
        "token limit exceeded",
        "max_tokens_exceeded",
        "payload too large",
        "request too large",
        "message is too long",
        "上下文超出",
        "上下文过长",
    ];
    phrases.iter().any(|p| lower.contains(p)) || contains_http_status(lower, "413")
}

fn is_idle_timeout_error(lower: &str) -> bool {
    let phrases = [
        "idle timed out",
        "idle timeout",
        "timed out after",
        "timeout after",
        "request timed out",
        "deadline exceeded",
        "deadline_exceeded",
        "etimedout",
        "operation timed out",
        "read timeout",
        "stream timeout",
        "response timeout",
        "rpc timeout",
        "响应超时",
        "等待超时",
    ];
    phrases.iter().any(|p| lower.contains(p))
}

fn is_network_error(lower: &str) -> bool {
    let phrases = [
        "dns",
        "failed to lookup address",
        "nodename nor servname",
        "name or service not known",
        "eai_again",
        "enotfound",
        "econnrefused",
        "econnreset",
        "connection refused",
        "connection reset",
        "connection aborted",
        "network is unreachable",
        "enetunreach",
        "ehostunreach",
        "host unreachable",
        "tls handshake",
        "ssl error",
        "certificate verify failed",
        "invalid certificate",
        "self-signed certificate",
        "bad gateway",
        "service unavailable",
        "gateway timeout",
        "fetch failed",
        "socket hang up",
        "proxy error",
        "proxy connection",
        "network error",
        "err_network",
        "网络连接",
    ];
    phrases.iter().any(|p| lower.contains(p))
        || contains_http_status(lower, "502")
        || contains_http_status(lower, "503")
        || contains_http_status(lower, "504")
}

fn is_process_crash_error(lower: &str, exit_code: Option<i32>) -> bool {
    if matches!(exit_code, Some(code) if code != 0) {
        return true;
    }
    let phrases = [
        "broken pipe",
        "unexpected eof",
        "reached eof",
        "stdout eof",
        "stdio eof",
        "eof while",
        "process exited",
        "child exited",
        "exited with",
        "exit status",
        "exit code",
        "sigkill",
        "sigsegv",
        "sigabrt",
        "sigterm",
        "segmentation fault",
        "abort trap",
        "panicked at",
        "is already closed",
        "closed stdout",
        "stdout closed",
        "stdin closed",
        "stdin write",
        "failed to spawn",
        "spawn failed",
        "进程退出",
        "进程崩溃",
    ];
    if phrases.iter().any(|p| lower.contains(p)) {
        return true;
    }
    // Standalone "eof" token (e.g. "EOF" or "error: eof")
    contains_word(lower, "eof")
}

fn contains_http_status(lower: &str, code: &str) -> bool {
    let patterns = [
        format!("http {code}"),
        format!("http/{code}"),
        format!("status {code}"),
        format!("status: {code}"),
        format!("status={code}"),
        format!("status_code: {code}"),
        format!("status_code={code}"),
        format!("status code {code}"),
        format!("status code: {code}"),
        format!("error {code}"),
        format!("error: {code}"),
        format!("code {code}"),
        format!("code: {code}"),
        format!("code\": {code}"),
        format!("code\":{code}"),
        format!("({code})"),
        format!("[{code}]"),
        format!("{code} too many"),
        format!("{code} unauthorized"),
        format!("{code} forbidden"),
        format!("{code} payload"),
        format!("{code} request"),
        format!("{code} bad gateway"),
        format!("{code} service unavailable"),
        format!("{code} gateway timeout"),
    ];
    if patterns.iter().any(|pat| lower.contains(pat)) {
        return true;
    }
    let prefix_colon = format!("{code}:");
    let prefix_space = format!("{code} ");
    lower.starts_with(&prefix_colon) || lower.starts_with(&prefix_space)
}

fn contains_word(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let wlen = word.len();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(word) {
        let abs = start + pos;
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right_idx = abs + wlen;
        let right_ok = right_idx >= bytes.len() || !bytes[right_idx].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + wlen;
    }
    false
}

/// Parse retry delay in seconds from common provider headers and prose (`Retry-After: 45`,
/// `retry-after-ms: 15000`, `retry in 12.5s`, `try again in 2m 30s`, `"retry_after": 30`).
pub fn parse_retry_after_secs(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();

    // 1. Millisecond explicit headers first (`retry-after-ms: 12500`, `retry_after_ms: 500`)
    for anchor in [
        "retry-after-ms",
        "retry_after_ms",
        "retryafterms",
        "retry-after-millis",
    ] {
        if let Some(secs) = parse_after_anchor(&lower, anchor, true) {
            return Some(secs.clamp(1, 86_400));
        }
    }

    // 2. Standard Retry-After headers & JSON keys & natural-language phrases
    for anchor in [
        "retry-after",
        "retry_after",
        "retryafter",
        "retry in",
        "retry after",
        "try again in",
        "try again after",
        "wait ",
        "reset in",
        "resets in",
        "available in",
    ] {
        if let Some(secs) = parse_after_anchor(&lower, anchor, false) {
            return Some(secs.clamp(1, 86_400));
        }
    }

    None
}

fn parse_after_anchor(lower: &str, anchor: &str, force_millis: bool) -> Option<u64> {
    let mut search_from = 0usize;
    while let Some(rel_idx) = lower[search_from..].find(anchor) {
        let after_idx = search_from + rel_idx + anchor.len();
        let tail = &lower[after_idx..];
        let trimmed = tail.trim_start_matches(|c: char| {
            c.is_ascii_whitespace() || matches!(c, ':' | '=' | '"' | '\'' | '(' | '[')
        });
        if let Some(secs) = parse_duration_expr(trimmed, force_millis) {
            return Some(secs);
        }
        search_from = after_idx;
    }
    None
}

/// Parse a duration prefix such as `45`, `12.5s`, `500ms`, `2m`, `2m 30s`, `1m20s`, `2 minutes`, `1h 5m`.
fn parse_duration_expr(s: &str, force_millis: bool) -> Option<u64> {
    let mut rest = s;
    let mut total_secs: f64 = 0.0;
    let mut matched_any = false;

    for _ in 0..3 {
        rest = rest.trim_start_matches([' ', '\t']);
        let Some((num, after_num)) = take_number_prefix(rest) else {
            break;
        };
        let after_ws = after_num.trim_start_matches([' ', '\t']);
        let (unit_word, after_unit) = take_alpha_prefix(after_ws);

        let (mult, may_continue) = if force_millis && unit_word.is_empty() {
            (0.001, false)
        } else {
            match unit_word {
                "ms" | "msec" | "msecs" | "millisecond" | "milliseconds" => (0.001, false),
                "" | "s" | "sec" | "secs" | "second" | "seconds" => (1.0, false),
                "m" | "min" | "mins" | "minute" | "minutes" => (60.0, true),
                "h" | "hr" | "hrs" | "hour" | "hours" => (3600.0, true),
                _ => {
                    // Unrelated trailing word (e.g. `Retry-After: 45 before retrying`)
                    if matched_any {
                        break;
                    }
                    (1.0, false)
                }
            }
        };

        total_secs += num * mult;
        matched_any = true;
        rest = after_unit;

        if !may_continue {
            break;
        }
    }

    if !matched_any || total_secs <= 0.0 || !total_secs.is_finite() {
        return None;
    }
    Some(total_secs.ceil() as u64)
}

fn take_number_prefix(s: &str) -> Option<(f64, &str)> {
    let mut end = 0usize;
    let mut has_digit = false;
    let mut has_dot = false;
    for (idx, ch) in s.char_indices() {
        if ch.is_ascii_digit() {
            has_digit = true;
            end = idx + ch.len_utf8();
        } else if ch == '.' && !has_dot && has_digit {
            has_dot = true;
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if !has_digit {
        return None;
    }
    let val = s[..end].parse::<f64>().ok()?;
    Some((val, &s[end..]))
}

fn take_alpha_prefix(s: &str) -> (&str, &str) {
    let mut end = 0usize;
    for (idx, ch) in s.char_indices() {
        if ch.is_ascii_alphabetic() {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    (&s[..end], &s[end..])
}

fn infer_provider_hint(lower: &str) -> String {
    let hints: &[(&[&str], &str)] = &[
        (&["anthropic", "claude", "sk-ant"], "Anthropic / Claude"),
        (&["openai", "codex", "chatgpt", "gpt-"], "OpenAI / Codex"),
        (&["antigravity", "agy"], "Google Antigravity"),
        (&["gemini", "googleapis", "vertex", "ai studio", "google"], "Google Gemini"),
        (&["copilot", "github"], "GitHub Copilot"),
        (&["opencode"], "OpenCode"),
        (&["cursor"], "Cursor"),
        (&["deepseek", "dsh"], "DeepSeek"),
        (&["qwen", "dashscope", "alibaba"], "Qwen / Alibaba"),
        (&["kimi", "moonshot"], "Moonshot / Kimi"),
        (&["kiro", "bedrock", "aws"], "AWS Kiro"),
        (&["mistral", "vibe"], "Mistral"),
        (&["goose"], "Goose"),
        (&["sourcegraph", "amp"], "Sourcegraph Amp"),
        (&["devin", "cognition"], "Devin"),
        (&["cline"], "Cline"),
    ];
    for (needles, label) in hints {
        if needles.iter().any(|n| lower.contains(n)) {
            return (*label).to_string();
        }
    }
    "AI 引擎服务".to_string()
}

/// Extract an approximate token count from overflow diagnostics, preferring actual prompt size
/// over the model ceiling when both numbers appear.
fn parse_approx_tokens(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    let mut candidates: Vec<(usize, u64)> = Vec::new();
    let mut start = 0usize;
    while let Some(rel) = lower[start..].find("token") {
        let pos = start + rel;
        let prefix = lower[..pos].trim_end();
        if let Some(count) = parse_trailing_token_number(prefix) {
            if count >= 100 {
                candidates.push((pos, count));
            }
        }
        start = pos + 5;
    }

    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return Some(candidates[0].1);
    }

    // Prefer the candidate preceded by "resulted in" / "prompt is too long" / "has" / "received"
    // or otherwise the largest count (since actual tokens > max limit on overflow).
    for &(pos, count) in &candidates {
        let window_start = pos.saturating_sub(40);
        let ctx = &lower[window_start..pos];
        if ctx.contains("resulted in")
            || ctx.contains("too long")
            || ctx.contains("received")
            || ctx.contains("sent")
            || ctx.contains("input")
        {
            return Some(count);
        }
    }
    candidates.into_iter().map(|(_, c)| c).max()
}

fn parse_trailing_token_number(prefix: &str) -> Option<u64> {
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let (body, is_k) = if let Some(stripped) = trimmed.strip_suffix('k') {
        (stripped, true)
    } else {
        (trimmed, false)
    };
    let mut start_idx = body.len();
    for (idx, ch) in body.char_indices().rev() {
        if ch.is_ascii_digit() || ch == ',' || ch == '_' {
            start_idx = idx;
        } else {
            break;
        }
    }
    let raw_num: String = body[start_idx..]
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    if raw_num.is_empty() {
        return None;
    }
    let parsed = raw_num.parse::<u64>().ok()?;
    Some(if is_k { parsed.saturating_mul(1000) } else { parsed })
}

fn parse_timeout_secs(text: &str) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    for anchor in ["after ", "timeout ", "timeout:", "timed out (", "exceeded "] {
        if let Some(secs) = parse_after_anchor(&lower, anchor, false) {
            return Some(secs.clamp(1, 86_400));
        }
    }
    None
}

fn parse_exit_code(text: &str) -> Option<i32> {
    let lower = text.to_ascii_lowercase();
    for anchor in [
        "exit code ",
        "exit code: ",
        "exit_code=",
        "exit_code: ",
        "exit status ",
        "exit status: ",
        "exited with code ",
        "exited with status ",
        "exited with ",
    ] {
        if let Some(pos) = lower.find(anchor) {
            let tail = lower[pos + anchor.len()..].trim_start_matches(|c: char| {
                c.is_ascii_whitespace() || matches!(c, '(' | '[' | ':' | '=')
            });
            let mut end = 0usize;
            for (idx, ch) in tail.char_indices() {
                if (idx == 0 && ch == '-') || ch.is_ascii_digit() {
                    end = idx + ch.len_utf8();
                } else {
                    break;
                }
            }
            if end > 0 {
                if let Ok(code) = tail[..end].parse::<i32>() {
                    return Some(code);
                }
            }
        }
    }
    None
}

fn concise_error_detail(primary: &str, stderr_tail: Option<&str>, max_bytes: usize) -> String {
    let source = if !primary.trim().is_empty() {
        primary.trim()
    } else if let Some(stderr) = stderr_tail.filter(|s| !s.trim().is_empty()) {
        stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(stderr.trim())
    } else {
        "发生未知错误"
    };
    let single_line = source.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" | ");
    clamp_utf8_prefix(&single_line, max_bytes)
}

/* ── 2. Real Engine Auth & Health Probing + Login Command Recipes ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineAuthStatus {
    Authenticated,
    Unauthenticated,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCapabilityFlags {
    pub supports_resume: bool,
    pub supports_fork: bool,
    pub supports_set_mode: bool,
    pub supports_slash_commands: bool,
    pub supports_plan: bool,
    pub supports_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineHealthProbeResult {
    pub engine_id: EngineId,
    pub installed: bool,
    pub binary_path: Option<String>,
    pub version: Option<String>,
    pub auth_status: EngineAuthStatus,
    pub ready: bool,
    pub account_hint: Option<String>,
    pub quota_hint: Option<String>,
    pub capabilities: EngineCapabilityFlags,
    pub detail: String,
    pub login_command_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineLoginCommandSpec {
    pub engine_id: EngineId,
    pub display_name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_hints: Vec<String>,
    pub install_command: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthProbeOutcome {
    pub status: EngineAuthStatus,
    pub account_hint: Option<String>,
    pub quota_hint: Option<String>,
    pub source_detail: String,
}

/// Baseline ACP capability profile per engine (live handshake overrides when connected).
pub fn default_engine_capabilities(engine: EngineId) -> EngineCapabilityFlags {
    match engine {
        EngineId::Agy => EngineCapabilityFlags {
            supports_resume: true,
            supports_fork: true,
            supports_set_mode: true,
            supports_slash_commands: true,
            supports_plan: true,
            supports_image: true,
        },
        EngineId::Claude => EngineCapabilityFlags {
            supports_resume: true,
            supports_fork: true,
            supports_set_mode: true,
            supports_slash_commands: true,
            supports_plan: true,
            supports_image: true,
        },
        EngineId::Cdx => EngineCapabilityFlags {
            supports_resume: true,
            supports_fork: false,
            supports_set_mode: true,
            supports_slash_commands: true,
            supports_plan: true,
            supports_image: true,
        },
        EngineId::Opencode | EngineId::Cursor | EngineId::Devin | EngineId::Cline | EngineId::Kiro => {
            EngineCapabilityFlags {
                supports_resume: true,
                supports_fork: false,
                supports_set_mode: true,
                supports_slash_commands: true,
                supports_plan: true,
                supports_image: true,
            }
        }
        EngineId::Pi => EngineCapabilityFlags {
            supports_resume: true,
            supports_fork: true,
            // `pi-acp` maps ACP `modes`/`session/set_mode` to thinking levels (`off`..`max`),
            // which Keel already controls via `configOptions[id="thought_level"]`, not execution modes.
            supports_set_mode: false,
            supports_slash_commands: true,
            supports_plan: false,
            supports_image: true,
        },
        EngineId::Gemini | EngineId::Amp | EngineId::Kimi | EngineId::Qwen => {
            EngineCapabilityFlags {
                supports_resume: true,
                supports_fork: false,
                supports_set_mode: false,
                supports_slash_commands: true,
                supports_plan: false,
                supports_image: true,
            }
        }
        EngineId::Goose | EngineId::Copilot | EngineId::Dsh => EngineCapabilityFlags {
            supports_resume: true,
            supports_fork: false,
            supports_set_mode: false,
            supports_slash_commands: true,
            supports_plan: false,
            supports_image: false,
        },
        EngineId::Vibe => EngineCapabilityFlags {
            supports_resume: false,
            supports_fork: false,
            supports_set_mode: false,
            supports_slash_commands: true,
            supports_plan: false,
            supports_image: false,
        },
        EngineId::Aider => EngineCapabilityFlags {
            supports_resume: false,
            supports_fork: false,
            supports_set_mode: false,
            supports_slash_commands: true,
            supports_plan: false,
            supports_image: true,
        },
    }
}

/// Real 1-click built-in terminal login / installation recipes for every supported Keel engine.
pub fn login_command_for_engine(engine: EngineId) -> EngineLoginCommandSpec {
    let entry = catalog_entry(engine);
    let display_name = entry.name.to_string();
    match engine {
        EngineId::Agy => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "agy".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["GEMINI_API_KEY".to_string(), "GOOGLE_API_KEY".to_string()],
            install_command: "安装 Antigravity CLI 后执行 agy login".to_string(),
            instructions: "在内置终端执行 `agy login` 完成 Google OAuth 浏览器授权，Keel 会自动共享 ~/.gemini 认证态。".to_string(),
        },
        EngineId::Claude => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "claude".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec![
                "ANTHROPIC_API_KEY".to_string(),
                "CLAUDE_CODE_OAUTH_TOKEN".to_string(),
            ],
            install_command: "npm i -g @anthropic-ai/claude-code @zed-industries/claude-code-acp".to_string(),
            instructions: "执行 `claude login` 完成 Anthropic 账号授权，或在环境变量中配置 ANTHROPIC_API_KEY；ACP 集成需同时安装 `claude-code-acp`。".to_string(),
        },
        EngineId::Cdx => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "codex".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["OPENAI_API_KEY".to_string(), "CODEX_API_KEY".to_string()],
            install_command: "npm i -g @openai/codex @zed-industries/codex-acp".to_string(),
            instructions: "执行 `codex login` 使用 ChatGPT 账号登录，或配置 OPENAI_API_KEY；ACP 集成需安装 `codex-acp`。".to_string(),
        },
        EngineId::Gemini => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "gemini".to_string(),
            args: vec![],
            env_hints: vec!["GEMINI_API_KEY".to_string(), "GOOGLE_API_KEY".to_string()],
            install_command: "npm i -g @google/gemini-cli".to_string(),
            instructions: "在终端运行 `gemini` 按引导完成 Google OAuth 登录，或设置 GEMINI_API_KEY 环境变量。".to_string(),
        },
        EngineId::Opencode => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "opencode".to_string(),
            args: vec!["auth".to_string(), "login".to_string()],
            env_hints: vec![
                "OPENCODE_API_KEY".to_string(),
                "ANTHROPIC_API_KEY".to_string(),
                "OPENAI_API_KEY".to_string(),
                "OPENROUTER_API_KEY".to_string(),
            ],
            install_command: "brew install opencode".to_string(),
            instructions: "执行 `opencode auth login` 绑定模型提供商，或导出对应的 API Key 环境变量。".to_string(),
        },
        EngineId::Goose => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "goose".to_string(),
            args: vec!["configure".to_string()],
            env_hints: vec![
                "GOOSE_PROVIDER".to_string(),
                "ANTHROPIC_API_KEY".to_string(),
                "OPENAI_API_KEY".to_string(),
            ],
            install_command: "brew install block-goose-cli".to_string(),
            instructions: "执行 `goose configure` 选择默认模型提供商并写入本地 ~/.config/goose 配置。".to_string(),
        },
        EngineId::Pi => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "pi".to_string(),
            args: vec![],
            env_hints: vec![
                "ANTHROPIC_API_KEY".to_string(),
                "OPENAI_API_KEY".to_string(),
                "GEMINI_API_KEY".to_string(),
            ],
            install_command: "npm i -g @mariozechner/pi-coding-agent".to_string(),
            instructions: "启动 `pi` 后输入 `/login` 完成 OAuth 登录，或导出 ANTHROPIC_API_KEY / OPENAI_API_KEY。".to_string(),
        },
        EngineId::Cursor => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "cursor-agent".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["CURSOR_API_KEY".to_string()],
            install_command: "curl https://cursor.com/install -fsS | bash".to_string(),
            instructions: "执行 `cursor-agent login` 通过浏览器授权 Cursor 账号，或配置 CURSOR_API_KEY。".to_string(),
        },
        EngineId::Copilot => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "gh".to_string(),
            args: vec!["auth".to_string(), "login".to_string()],
            env_hints: vec![
                "GH_TOKEN".to_string(),
                "GITHUB_TOKEN".to_string(),
                "COPILOT_GITHUB_TOKEN".to_string(),
            ],
            install_command: "npm i -g @github/copilot".to_string(),
            instructions: "执行 `gh auth login` 或在 `copilot` 终端内完成 GitHub Copilot 授权。".to_string(),
        },
        EngineId::Amp => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "amp".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["AMP_API_KEY".to_string()],
            install_command: "curl -fsSL https://ampcode.com/install.sh | bash".to_string(),
            instructions: "执行 `amp login` 登录 Sourcegraph Amp 账号，或配置 AMP_API_KEY。".to_string(),
        },
        EngineId::Devin => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "devin".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["DEVIN_API_KEY".to_string()],
            install_command: "curl -fsSL https://cli.devin.ai/install.sh | sh".to_string(),
            instructions: "执行 `devin login` 完成 Cognition 认证，或配置 DEVIN_API_KEY。".to_string(),
        },
        EngineId::Cline => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "cline".to_string(),
            args: vec!["auth".to_string()],
            env_hints: vec![
                "CLINE_API_KEY".to_string(),
                "ANTHROPIC_API_KEY".to_string(),
                "OPENAI_API_KEY".to_string(),
            ],
            install_command: "npm i -g cline".to_string(),
            instructions: "执行 `cline auth` 配置账号或 API 提供商凭证。".to_string(),
        },
        EngineId::Kimi => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "kimi".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["KIMI_API_KEY".to_string(), "MOONSHOT_API_KEY".to_string()],
            install_command: "uv tool install kimi-cli".to_string(),
            instructions: "执行 `kimi login` 登录 Moonshot 账号，或配置 KIMI_API_KEY / MOONSHOT_API_KEY。".to_string(),
        },
        EngineId::Qwen => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "qwen".to_string(),
            args: vec!["auth".to_string()],
            env_hints: vec!["DASHSCOPE_API_KEY".to_string(), "QWEN_API_KEY".to_string()],
            install_command: "npm i -g @qwen-code/qwen-code".to_string(),
            instructions: "执行 `qwen auth` 完成千问账号 OAuth 认证，或导出 DASHSCOPE_API_KEY。".to_string(),
        },
        EngineId::Dsh => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "dsh".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["DEEPSEEK_API_KEY".to_string()],
            install_command: entry.install_hint.to_string(),
            instructions: "执行 `dsh login` 或导出 DEEPSEEK_API_KEY 环境变量。".to_string(),
        },
        EngineId::Kiro => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "kiro-cli".to_string(),
            args: vec!["login".to_string()],
            env_hints: vec!["AWS_PROFILE".to_string(), "KIRO_API_KEY".to_string()],
            install_command: "curl -fsSL https://cli.kiro.dev/install | bash".to_string(),
            instructions: "执行 `kiro-cli login` 完成 AWS Builder ID / SSO 授权。".to_string(),
        },
        EngineId::Vibe => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "vibe".to_string(),
            args: vec!["--setup".to_string()],
            env_hints: vec!["MISTRAL_API_KEY".to_string()],
            install_command: "uv tool install mistral-vibe".to_string(),
            instructions: "执行 `vibe --setup` 或导出 MISTRAL_API_KEY 环境变量。".to_string(),
        },
        EngineId::Aider => EngineLoginCommandSpec {
            engine_id: engine,
            display_name,
            command: "aider".to_string(),
            args: vec!["--help".to_string()],
            env_hints: vec![
                "ANTHROPIC_API_KEY".to_string(),
                "OPENAI_API_KEY".to_string(),
                "DEEPSEEK_API_KEY".to_string(),
            ],
            install_command: "uv tool install aider-chat".to_string(),
            instructions: "Aider 通过环境变量（ANTHROPIC_API_KEY / OPENAI_API_KEY / DEEPSEEK_API_KEY）或 ~/.aider.env 认证。".to_string(),
        },
    }
}

fn format_login_command(spec: &EngineLoginCommandSpec) -> String {
    if spec.args.is_empty() {
        spec.command.clone()
    } else {
        format!("{} {}", spec.command, spec.args.join(" "))
    }
}

/// Secret-safe environment and credential-file detector.
///
/// `env_is_set` only returns `bool` (whether an env var exists and is non-empty),
/// guaranteeing at the type level that raw secret values are NEVER passed in or returned.
pub fn detect_engine_auth_in_env<F>(
    engine: EngineId,
    home_dir: &Path,
    keel_data_dir: &Path,
    override_env: &HashMap<String, String>,
    env_is_set: F,
    is_running: bool,
) -> AuthProbeOutcome
where
    F: Fn(&str) -> bool,
{
    let has_env = |key: &str| -> bool {
        if let Some(val) = override_env.get(key) {
            if !val.trim().is_empty() {
                return true;
            }
        }
        env_is_set(key)
    };

    // Check engine-specific non-secret auth indicators.
    match engine {
        EngineId::Agy => {
            if is_running {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("Antigravity 守护进程已就绪".to_string()),
                    quota_hint: None,
                    source_detail: "共享 agy 守护进程正在运行".to_string(),
                };
            }
            for key in ["ANTIGRAVITY_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            let agy_pool = agy_env::compute_agy_app_data_env_with_gemini_dir(
                keel_data_dir,
                &home_dir.join(".gemini"),
                agy_env::DEFAULT_AGY_POOL_KEY,
            );
            let candidates = [
                home_dir.join(".gemini/antigravity-cli/mcp_oauth_tokens.json"),
                home_dir.join(".gemini/antigravity/oauth_creds.json"),
                home_dir.join(".gemini/oauth_creds.json"),
                home_dir.join(".gemini/google_accounts.json"),
                agy_pool.app_data_dir_abs.join("mcp_oauth_tokens.json"),
            ];
            for path in &candidates {
                if let Some(outcome) = inspect_json_cred_file(path, "Google / Antigravity") {
                    return outcome;
                }
            }
            // Also check ~/.gemini/antigravity-cli/installation_id + ~/.gemini/antigravity dir
            let agy_cli_id = home_dir.join(".gemini/antigravity-cli/installation_id");
            let agy_dir = home_dir.join(".gemini/antigravity");
            if is_non_empty_file(&agy_cli_id) || dir_has_entries(&agy_dir) {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("本地 Antigravity 授权态".to_string()),
                    quota_hint: None,
                    source_detail: "检测到 ~/.gemini/antigravity 本地授权目录".to_string(),
                };
            }
            unauthenticated("未检测到 Antigravity 登录态，请执行 `agy login`")
        }
        EngineId::Claude => {
            for key in [
                "ANTHROPIC_API_KEY",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [
                ".claude/.credentials.json",
                ".config/claude/credentials.json",
            ] {
                let path = home_dir.join(rel);
                if let Some(outcome) = inspect_json_cred_file(&path, "Claude OAuth") {
                    return outcome;
                }
            }
            // ~/.claude.json only counts as authenticated if oauthAccount or primaryApiKey is populated
            let claude_json = home_dir.join(".claude.json");
            if let Some(outcome) = inspect_claude_json(&claude_json) {
                return outcome;
            }
            if is_running {
                return auth_from_running("Claude Code");
            }
            unauthenticated("未检测到 Claude 登录态或 ANTHROPIC_API_KEY")
        }
        EngineId::Cdx => {
            for key in ["OPENAI_API_KEY", "CODEX_API_KEY"] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [".codex/auth.json", ".config/codex/auth.json"] {
                let path = home_dir.join(rel);
                if let Some(outcome) = inspect_codex_auth_json(&path) {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Codex");
            }
            unauthenticated("未检测到 Codex 登录态 (~/.codex/auth.json) 或 OPENAI_API_KEY")
        }
        EngineId::Gemini => {
            for key in [
                "GEMINI_API_KEY",
                "GOOGLE_API_KEY",
                "GOOGLE_GENAI_USE_VERTEXAI",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [
                ".gemini/oauth_creds.json",
                ".gemini/google_accounts.json",
                ".config/gemini/oauth_creds.json",
            ] {
                let path = home_dir.join(rel);
                if let Some(outcome) = inspect_json_cred_file(&path, "Google OAuth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Gemini CLI");
            }
            unauthenticated("未检测到 Gemini OAuth 凭证或 GEMINI_API_KEY")
        }
        EngineId::Opencode => {
            for key in [
                "OPENCODE_API_KEY",
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "OPENROUTER_API_KEY",
                "GEMINI_API_KEY",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [
                ".local/share/opencode/auth.json",
                ".config/opencode/auth.json",
                "Library/Application Support/opencode/auth.json",
            ] {
                let path = home_dir.join(rel);
                if let Some(outcome) = inspect_json_cred_file(&path, "OpenCode Auth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("OpenCode");
            }
            unauthenticated("未检测到 OpenCode auth.json 或模型 API Key")
        }
        EngineId::Goose => {
            for key in [
                "GOOSE_PROVIDER",
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "GOOGLE_API_KEY",
                "OPENROUTER_API_KEY",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [".config/goose/config.yaml", ".config/goose/profiles.yaml"] {
                if is_non_empty_file(&home_dir.join(rel)) {
                    return AuthProbeOutcome {
                        status: EngineAuthStatus::Authenticated,
                        account_hint: Some("Goose 本地配置文件".to_string()),
                        quota_hint: None,
                        source_detail: format!("检测到 ~/{rel}"),
                    };
                }
            }
            if is_running {
                return auth_from_running("Goose");
            }
            unauthenticated("未检测到 Goose 配置或模型 API Key")
        }
        EngineId::Pi => {
            for key in [
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "DEEPSEEK_API_KEY",
                "GEMINI_API_KEY",
                "OPENROUTER_API_KEY",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [".pi/agent/auth.json", ".config/pi/auth.json"] {
                if let Some(outcome) = inspect_json_cred_file(&home_dir.join(rel), "Pi Auth") {
                    return outcome;
                }
            }
            for rel in [".pi/agent/models.json", ".config/pi/models.json"] {
                if is_non_empty_file(&home_dir.join(rel)) {
                    return AuthProbeOutcome {
                        status: EngineAuthStatus::Authenticated,
                        account_hint: Some("Pi 本地模型提供商配置".to_string()),
                        quota_hint: None,
                        source_detail: format!("检测到 ~/{rel}"),
                    };
                }
            }
            if is_running {
                return auth_from_running("Pi");
            }
            unauthenticated("未检测到 Pi 登录凭证或模型 API Key")
        }
        EngineId::Cursor => {
            if has_env("CURSOR_API_KEY") {
                return auth_from_env("CURSOR_API_KEY");
            }
            for rel in [
                ".cursor/auth.json",
                ".config/cursor/auth.json",
                ".config/cursor-agent/auth.json",
            ] {
                if let Some(outcome) = inspect_json_cred_file(&home_dir.join(rel), "Cursor Auth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Cursor CLI");
            }
            unauthenticated("未检测到 Cursor 登录凭证或 CURSOR_API_KEY")
        }
        EngineId::Copilot => {
            for key in ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [
                ".config/github-copilot/hosts.json",
                ".config/github-copilot/apps.json",
            ] {
                if let Some(outcome) =
                    inspect_json_cred_file(&home_dir.join(rel), "GitHub Copilot")
                {
                    return outcome;
                }
            }
            if is_non_empty_file(&home_dir.join(".config/gh/hosts.yml")) {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("GitHub CLI (~/.config/gh)".to_string()),
                    quota_hint: None,
                    source_detail: "检测到 GitHub CLI 认证配置".to_string(),
                };
            }
            if is_running {
                return auth_from_running("GitHub Copilot");
            }
            unauthenticated("未检测到 GitHub Copilot 认证或 GH_TOKEN")
        }
        EngineId::Amp => {
            if has_env("AMP_API_KEY") {
                return auth_from_env("AMP_API_KEY");
            }
            for rel in [".local/share/amp/secrets.json", ".config/amp/auth.json"] {
                if let Some(outcome) = inspect_json_cred_file(&home_dir.join(rel), "Amp Auth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Amp");
            }
            unauthenticated("未检测到 Amp 登录凭证或 AMP_API_KEY")
        }
        EngineId::Devin => {
            if has_env("DEVIN_API_KEY") {
                return auth_from_env("DEVIN_API_KEY");
            }
            for rel in [".config/devin/auth.json", ".devin/auth.json"] {
                if let Some(outcome) = inspect_json_cred_file(&home_dir.join(rel), "Devin Auth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Devin CLI");
            }
            unauthenticated("未检测到 Devin 登录凭证或 DEVIN_API_KEY")
        }
        EngineId::Cline => {
            for key in [
                "CLINE_API_KEY",
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "OPENROUTER_API_KEY",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [".cline/auth.json", ".config/cline/config.json"] {
                if let Some(outcome) = inspect_json_cred_file(&home_dir.join(rel), "Cline Auth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Cline CLI");
            }
            unauthenticated("未检测到 Cline 认证凭证或 API Key")
        }
        EngineId::Kimi => {
            for key in ["KIMI_API_KEY", "MOONSHOT_API_KEY"] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            if let Some(outcome) =
                inspect_json_cred_file(&home_dir.join(".config/kimi/auth.json"), "Kimi Auth")
            {
                return outcome;
            }
            if is_non_empty_file(&home_dir.join(".kimi/config.toml")) {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("Kimi 本地配置".to_string()),
                    quota_hint: None,
                    source_detail: "检测到 ~/.kimi/config.toml".to_string(),
                };
            }
            if is_running {
                return auth_from_running("Kimi CLI");
            }
            unauthenticated("未检测到 Kimi 登录态或 MOONSHOT_API_KEY")
        }
        EngineId::Qwen => {
            for key in ["DASHSCOPE_API_KEY", "QWEN_API_KEY", "OPENAI_API_KEY"] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [".qwen/oauth_creds.json", ".qwen/settings.json"] {
                if let Some(outcome) = inspect_json_cred_file(&home_dir.join(rel), "Qwen OAuth") {
                    return outcome;
                }
            }
            if is_running {
                return auth_from_running("Qwen Code");
            }
            unauthenticated("未检测到 Qwen 登录凭证或 DASHSCOPE_API_KEY")
        }
        EngineId::Dsh => {
            if has_env("DEEPSEEK_API_KEY") {
                return auth_from_env("DEEPSEEK_API_KEY");
            }
            if let Some(outcome) =
                inspect_json_cred_file(&home_dir.join(".dsh/auth.json"), "DeepSeek")
            {
                return outcome;
            }
            if is_non_empty_file(&home_dir.join(".config/dsh/config.toml")) {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("DeepSeek 本地配置".to_string()),
                    quota_hint: None,
                    source_detail: "检测到 ~/.config/dsh/config.toml".to_string(),
                };
            }
            if is_running {
                return auth_from_running("DeepSeek Harness");
            }
            unauthenticated("未检测到 DeepSeek 配置或 DEEPSEEK_API_KEY")
        }
        EngineId::Kiro => {
            for key in ["KIRO_API_KEY", "AWS_PROFILE", "AWS_ACCESS_KEY_ID"] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            if let Some(outcome) =
                inspect_json_cred_file(&home_dir.join(".kiro/auth.json"), "AWS Kiro")
            {
                return outcome;
            }
            if dir_has_entries(&home_dir.join(".aws/sso/cache"))
                || is_non_empty_file(&home_dir.join(".local/share/amazon-q/data.sqlite3"))
            {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("AWS SSO / Kiro 本地凭证".to_string()),
                    quota_hint: None,
                    source_detail: "检测到 AWS SSO / Kiro 本地认证缓存".to_string(),
                };
            }
            if is_running {
                return auth_from_running("Kiro CLI");
            }
            unauthenticated("未检测到 Kiro / AWS SSO 登录态")
        }
        EngineId::Vibe => {
            if has_env("MISTRAL_API_KEY") {
                return auth_from_env("MISTRAL_API_KEY");
            }
            if let Some(outcome) = inspect_json_cred_file(
                &home_dir.join(".config/mistral-vibe/auth.json"),
                "Mistral Vibe",
            ) {
                return outcome;
            }
            if is_non_empty_file(&home_dir.join(".vibe/config.toml")) {
                return AuthProbeOutcome {
                    status: EngineAuthStatus::Authenticated,
                    account_hint: Some("Mistral Vibe 本地配置".to_string()),
                    quota_hint: None,
                    source_detail: "检测到 ~/.vibe/config.toml".to_string(),
                };
            }
            if is_running {
                return auth_from_running("Mistral Vibe");
            }
            unauthenticated("未检测到 Mistral Vibe 配置或 MISTRAL_API_KEY")
        }
        EngineId::Aider => {
            for key in [
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "GEMINI_API_KEY",
                "DEEPSEEK_API_KEY",
                "OPENROUTER_API_KEY",
            ] {
                if has_env(key) {
                    return auth_from_env(key);
                }
            }
            for rel in [".aider.env", ".aider.conf.yml"] {
                if is_non_empty_file(&home_dir.join(rel)) {
                    return AuthProbeOutcome {
                        status: EngineAuthStatus::Authenticated,
                        account_hint: Some(format!("Aider 配置 (~/{rel})")),
                        quota_hint: None,
                        source_detail: format!("检测到 ~/{rel}"),
                    };
                }
            }
            if is_running {
                return auth_from_running("Aider");
            }
            unauthenticated("未检测到 Aider API Key 环境变量或 ~/.aider.env")
        }
    }
}

fn auth_from_env(var_name: &str) -> AuthProbeOutcome {
    AuthProbeOutcome {
        status: EngineAuthStatus::Authenticated,
        account_hint: Some(format!("环境变量 {var_name}")),
        quota_hint: Some("API Key".to_string()),
        source_detail: format!("检测到已配置环境变量 {var_name}"),
    }
}

fn auth_from_running(engine_name: &str) -> AuthProbeOutcome {
    AuthProbeOutcome {
        status: EngineAuthStatus::Authenticated,
        account_hint: Some(format!("{engine_name} 活跃会话")),
        quota_hint: None,
        source_detail: format!("{engine_name} 当前会话已连接并运行"),
    }
}

fn unauthenticated(detail: &str) -> AuthProbeOutcome {
    AuthProbeOutcome {
        status: EngineAuthStatus::Unauthenticated,
        account_hint: None,
        quota_hint: None,
        source_detail: detail.to_string(),
    }
}

fn is_non_empty_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 2)
        .unwrap_or(false)
}

fn dir_has_entries(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    std::fs::read_dir(path)
        .ok()
        .and_then(|mut rd| rd.next())
        .is_some()
}

/// Inspect a JSON credential file strictly for non-empty presence and allowlisted non-secret metadata
/// (such as email/username/plan). Secret fields (`token`, `api_key`, etc.) are NEVER copied or returned.
fn inspect_json_cred_file(path: &Path, fallback_label: &str) -> Option<AuthProbeOutcome> {
    if !is_non_empty_file(path) {
        return None;
    }
    let meta_len = std::fs::metadata(path).ok()?.len();
    // Guard against accidentally reading huge files.
    if meta_len > 256 * 1024 {
        return Some(AuthProbeOutcome {
            status: EngineAuthStatus::Authenticated,
            account_hint: Some(fallback_label.to_string()),
            quota_hint: None,
            source_detail: format!("检测到本地凭证文件 {}", path.file_name()?.to_string_lossy()),
        });
    }

    let raw = std::fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    if is_empty_json_container(&val) {
        return None;
    }

    let account_hint = extract_safe_account_hint(&val)
        .or_else(|| Some(fallback_label.to_string()));
    let quota_hint = extract_safe_quota_hint(&val);
    let fname = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "credentials".to_string());

    Some(AuthProbeOutcome {
        status: EngineAuthStatus::Authenticated,
        account_hint,
        quota_hint,
        source_detail: format!("检测到本地凭证 ({fname})"),
    })
}

/// Claude's `~/.claude.json` also stores UI preferences; only treat it as authenticated when
/// an `oauthAccount` object or non-empty `primaryApiKey` boolean presence exists.
fn inspect_claude_json(path: &Path) -> Option<AuthProbeOutcome> {
    if !is_non_empty_file(path) {
        return None;
    }
    if std::fs::metadata(path).ok()?.len() > 2 * 1024 * 1024 {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let obj = val.as_object()?;

    if let Some(oauth) = obj.get("oauthAccount").filter(|v| !is_empty_json_container(v)) {
        let account_hint =
            extract_safe_account_hint(oauth).or_else(|| Some("Claude OAuth".to_string()));
        let quota_hint = extract_safe_quota_hint(oauth);
        return Some(AuthProbeOutcome {
            status: EngineAuthStatus::Authenticated,
            account_hint,
            quota_hint,
            source_detail: "检测到 ~/.claude.json OAuth 账号信息".to_string(),
        });
    }

    let has_primary_key = obj
        .get("primaryApiKey")
        .and_then(Value::as_str)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if has_primary_key {
        return Some(AuthProbeOutcome {
            status: EngineAuthStatus::Authenticated,
            account_hint: Some("Claude 本地 API Key".to_string()),
            quota_hint: Some("API Key".to_string()),
            source_detail: "检测到 ~/.claude.json 已配置凭证".to_string(),
        });
    }

    None
}

/// Codex's `~/.codex/auth.json` stores `auth_mode`, `tokens`, or `OPENAI_API_KEY`.
/// We only inspect presence booleans and safe mode labels — NEVER token or key values.
fn inspect_codex_auth_json(path: &Path) -> Option<AuthProbeOutcome> {
    if !is_non_empty_file(path) {
        return None;
    }
    let raw = std::fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let obj = val.as_object()?;

    let has_tokens = obj
        .get("tokens")
        .map(|v| !is_empty_json_container(v))
        .unwrap_or(false);
    let has_api_key = obj
        .get("OPENAI_API_KEY")
        .and_then(Value::as_str)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    if !has_tokens && !has_api_key {
        return None;
    }

    let mode_label = obj
        .get("auth_mode")
        .and_then(Value::as_str)
        .and_then(sanitize_safe_hint);
    let account_hint = extract_safe_account_hint(&val).or_else(|| {
        if has_tokens {
            Some("ChatGPT / Codex OAuth".to_string())
        } else {
            Some("Codex API Key".to_string())
        }
    });

    Some(AuthProbeOutcome {
        status: EngineAuthStatus::Authenticated,
        account_hint,
        quota_hint: mode_label,
        source_detail: "检测到 ~/.codex/auth.json 本地认证".to_string(),
    })
}

fn is_empty_json_container(val: &Value) -> bool {
    match val {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => arr.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::Number(_) => false,
    }
}

/// Extract ONLY explicitly allowlisted non-secret account display fields from JSON.
fn extract_safe_account_hint(val: &Value) -> Option<String> {
    const SAFE_ACCOUNT_KEYS: &[&str] = &[
        "emailAddress",
        "email",
        "accountEmail",
        "userEmail",
        "active",
        "login",
        "username",
        "displayName",
        "accountName",
        "organizationName",
        "organization",
    ];
    find_allowlisted_string(val, SAFE_ACCOUNT_KEYS, 0)
}

/// Extract ONLY explicitly allowlisted non-secret plan/tier labels from JSON.
fn extract_safe_quota_hint(val: &Value) -> Option<String> {
    const SAFE_QUOTA_KEYS: &[&str] = &[
        "subscriptionType",
        "billingType",
        "planType",
        "plan",
        "tier",
        "accountType",
        "auth_mode",
    ];
    find_allowlisted_string(val, SAFE_QUOTA_KEYS, 0)
}

fn find_allowlisted_string(val: &Value, keys: &[&str], depth: usize) -> Option<String> {
    if depth > 2 {
        return None;
    }
    let obj = val.as_object()?;
    for &key in keys {
        if let Some(raw) = obj.get(key).and_then(Value::as_str) {
            if let Some(safe) = sanitize_safe_hint(raw) {
                return Some(safe);
            }
        }
    }
    // Search one level deeper only inside explicitly non-secret nested objects
    for nested_key in ["account", "user", "oauthAccount", "profile"] {
        if let Some(nested) = obj.get(nested_key) {
            if let Some(found) = find_allowlisted_string(nested, keys, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Defense-in-depth guard ensuring a display hint can NEVER look like a secret token or key.
fn sanitize_safe_hint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 || trimmed.contains('\n') || trimmed.contains('\r')
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let secret_prefixes = [
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "aiza",
        "akia",
        "asia",
        "xox",
        "eyj",
        "bearer ",
        "basic ",
        "-----begin",
    ];
    if secret_prefixes.iter().any(|p| lower.starts_with(p)) {
        return None;
    }
    // Reject opaque high-entropy single-token blobs >= 36 chars without `@` or spaces
    if trimmed.len() >= 36 && !trimmed.contains('@') && !trimmed.contains(' ') {
        return None;
    }
    Some(trimmed.to_string())
}

async fn probe_binary_version(binary_path: String) -> Option<String> {
    let mut cmd = Command::new(&binary_path);
    cmd.arg("--version")
        .env("PATH", registry::augmented_path_env())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_millis(VERSION_PROBE_TIMEOUT_MS), cmd.output())
        .await
        .ok()?
        .ok()?;

    let raw = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).to_string()
    } else {
        String::from_utf8_lossy(&output.stderr).to_string()
    };
    let cleaned = strip_ansi(&raw);
    cleaned
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| clamp_utf8_prefix(line, 64))
}

/// Probe a single engine's installation, binary path, version, secret-safe auth state, and capabilities.
pub async fn probe_single_engine_health(
    engine: EngineId,
    settings: &AppSettings,
    running_engines: &HashSet<EngineId>,
) -> EngineHealthProbeResult {
    let resolved = registry::resolve_engine_sync(engine, settings, running_engines);
    let version = match resolved.info.resolved_path.clone() {
        Some(path) => probe_binary_version(path).await,
        None => None,
    };
    assemble_health_result(engine, &resolved, version, settings, running_engines)
}

/// Concurrently probe all 18 Keel engines and return results in canonical `ENGINE_CATALOG` order.
pub async fn probe_all_engines_health(
    settings: &AppSettings,
    running_engines: &HashSet<EngineId>,
) -> Vec<EngineHealthProbeResult> {
    let resolved_list: Vec<(EngineId, registry::ResolvedEngine)> = ENGINE_CATALOG
        .iter()
        .map(|entry| {
            (
                entry.id,
                registry::resolve_engine_sync(entry.id, settings, running_engines),
            )
        })
        .collect();

    let mut versions: Vec<Option<String>> = vec![None; resolved_list.len()];
    let mut join_set: JoinSet<(usize, Option<String>)> = JoinSet::new();
    for (idx, (_, resolved)) in resolved_list.iter().enumerate() {
        if let Some(path) = resolved.info.resolved_path.clone() {
            join_set.spawn(async move { (idx, probe_binary_version(path).await) });
        }
    }

    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, ver)) = joined {
            if let Some(slot) = versions.get_mut(idx) {
                *slot = ver;
            }
        }
    }

    resolved_list
        .iter()
        .zip(versions)
        .map(|((engine, resolved), version)| {
            assemble_health_result(*engine, resolved, version, settings, running_engines)
        })
        .collect()
}

fn assemble_health_result(
    engine: EngineId,
    resolved: &registry::ResolvedEngine,
    version: Option<String>,
    settings: &AppSettings,
    running_engines: &HashSet<EngineId>,
) -> EngineHealthProbeResult {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let keel_data_dir = agy_env::resolve_keel_data_dir(settings);
    let is_running = running_engines.contains(&engine);
    let auth = detect_engine_auth_in_env(
        engine,
        &home,
        &keel_data_dir,
        &resolved.spawn_env,
        |key| {
            std::env::var_os(key)
                .map(|v| !v.to_string_lossy().trim().is_empty())
                .unwrap_or(false)
        },
        is_running,
    );

    let login_spec = login_command_for_engine(engine);
    let installed = resolved.info.installed;
    let enabled = resolved.info.enabled;
    let supports_acp = resolved.info.supports_acp;
    let adapter_required = resolved.info.adapter_required;

    let ready = enabled
        && installed
        && supports_acp
        && auth.status == EngineAuthStatus::Authenticated;

    let (detail, login_command_hint) = if !enabled {
        ("已在设置中禁用此引擎".to_string(), None)
    } else if !installed {
        (
            format!("未安装 {}，请先安装后登录", resolved.info.name),
            Some(login_spec.install_command),
        )
    } else if adapter_required {
        (
            format!(
                "已检测到 CLI，但缺少 ACP 适配器 `{}`，请先安装适配层",
                resolved.info.binary
            ),
            Some(resolved.info.install_hint.clone()),
        )
    } else if auth.status != EngineAuthStatus::Authenticated {
        (auth.source_detail, Some(format_login_command(&login_spec)))
    } else {
        (auth.source_detail, None)
    };

    EngineHealthProbeResult {
        engine_id: engine,
        installed,
        binary_path: resolved.info.resolved_path.clone(),
        version,
        auth_status: auth.status,
        ready,
        account_hint: auth.account_hint,
        quota_hint: auth.quota_hint,
        capabilities: default_engine_capabilities(engine),
        detail,
        login_command_hint,
    }
}

/* ── 3. Cross-Engine Lossless Handoff (`RehydrationPackBuilder`) & Partial Output Persistence ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineHandoffSummary {
    pub thread_id: String,
    pub from_engine: EngineId,
    pub to_engine: EngineId,
    pub turn_count: usize,
    pub touched_files: Vec<String>,
    pub summary_markdown: String,
    pub prompt_prefix: String,
    pub byte_len: usize,
}

/// Build a deterministic `<= 32 KiB` cross-engine context rehydration pack from `ProjectRun`
/// using `keel_sync::RehydrationPackBuilder` so mid-thread engine switches or post-crash
/// failovers carry full continuity (goal, recent turns, resolved decisions, active plan steps,
/// pending notes, and touched files).
pub fn build_engine_handoff_context(
    thread: &ProjectRun,
    from_engine: EngineId,
    to_engine: EngineId,
    active_plan: &[AcpPlanEntry],
) -> EngineHandoffSummary {
    let mut touched_files: Vec<String> = Vec::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut push_file = |raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen_files.insert(trimmed.to_string()) {
            touched_files.push(trimmed.to_string());
        }
    };

    for file in &thread.files {
        push_file(&file.path);
    }

    let mut all_turns: Vec<VerbatimTurn> = Vec::new();
    let mut resolved_decisions: Vec<ResolvedDecisionItem> = Vec::new();
    let mut open_todos: Vec<String> = Vec::new();
    let mut user_turns = 0usize;
    let mut assistant_turns = 0usize;
    let mut turn_seq = 0u64;

    for entry in active_plan {
        let status = entry.status.trim().to_ascii_lowercase();
        let content = entry.content.trim();
        if content.is_empty() {
            continue;
        }
        if status != "completed" && status != "done" {
            let tag = if status.is_empty() { "pending" } else { &status };
            open_todos.push(format!("[{tag}] {content}"));
        }
    }

    for item in &thread.stream {
        match item {
            StreamItem::User {
                text, attachments, ..
            } => {
                user_turns += 1;
                turn_seq += 1;
                let mut content = text.trim().to_string();
                let mut att_paths = Vec::new();
                let image_indices = super::resolve_image_attachment_indices(attachments);
                for (att, resolved_idx) in attachments.iter().zip(image_indices.iter()) {
                    if !att.is_directory {
                        push_file(&att.path);
                    }
                    if att.kind == "image" {
                        if let Some(num) = resolved_idx {
                            att_paths.push(format!("[图片 #{num}] {}", att.path));
                            continue;
                        }
                    }
                    att_paths.push(att.path.clone());
                }
                if !att_paths.is_empty() {
                    if !content.is_empty() {
                        content.push('\n');
                    }
                    content.push_str(&format!("[attachments: {}]", att_paths.join(", ")));
                }
                all_turns.push(VerbatimTurn {
                    turn_index: turn_seq,
                    role: "user".to_string(),
                    content,
                    tool_outputs: Vec::new(),
                });
            }
            StreamItem::Assistant {
                engine,
                author,
                text,
                badge,
                tool_calls,
                ..
            } => {
                let clean = crate::acp::sanitize::sanitize_assistant_text(text);
                let trimmed = clean.trim();
                let tool_outputs: Vec<keel_sync::ToolOutputItem> = tool_calls
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .map(|tc| {
                        let output = match (tc.target.as_deref(), tc.summary.as_deref()) {
                            (Some(t), Some(s)) => format!("{t} -> {s}"),
                            (Some(t), None) => t.to_string(),
                            (None, Some(s)) => s.to_string(),
                            (None, None) => String::new(),
                        };
                        keel_sync::ToolOutputItem {
                            call_id: tc.id.clone(),
                            tool_name: tc.tool_name.clone(),
                            status: tc.status.clone(),
                            output,
                        }
                    })
                    .collect();
                if trimmed.is_empty() && tool_outputs.is_empty() {
                    continue;
                }
                assistant_turns += 1;
                turn_seq += 1;
                let role = match author.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(a) => format!("assistant:{}:{a}", engine.as_str()),
                    None => format!("assistant:{}", engine.as_str()),
                };
                let content = match badge.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(b) if !trimmed.is_empty() => format!("[{b}]\n{trimmed}"),
                    Some(b) => format!("[{b}]"),
                    None => trimmed.to_string(),
                };
                all_turns.push(VerbatimTurn {
                    turn_index: turn_seq,
                    role,
                    content,
                    tool_outputs,
                });
            }
            StreamItem::PlanProposal {
                title,
                summary,
                launched,
                ..
            } => {
                turn_seq += 1;
                let status_label = if *launched { "launched" } else { "pending" };
                if !launched {
                    open_todos.push(format!("[plan] {}: {}", title.trim(), summary.trim()));
                }
                all_turns.push(VerbatimTurn {
                    turn_index: turn_seq,
                    role: format!("plan_proposal:{status_label}"),
                    content: format!("**{}**\n{}", title.trim(), summary.trim()),
                    tool_outputs: Vec::new(),
                });
            }
            StreamItem::AutoSummary {
                headline, steps, ..
            } => {
                turn_seq += 1;
                let mut lines = vec![headline.trim().to_string()];
                for step in steps {
                    lines.push(format!("- [{}] {}", step.tag, step.summary.trim()));
                }
                all_turns.push(VerbatimTurn {
                    turn_index: turn_seq,
                    role: "auto_summary".to_string(),
                    content: lines.join("\n"),
                    tool_outputs: Vec::new(),
                });
            }
            StreamItem::Deliverable {
                text,
                files_count,
                add,
                del,
                tests_summary,
                ..
            } => {
                assistant_turns += 1;
                turn_seq += 1;
                all_turns.push(VerbatimTurn {
                    turn_index: turn_seq,
                    role: "deliverable".to_string(),
                    content: format!(
                        "{}\n(files: {files_count}, +{add}/-{del}, tests: {})",
                        text.trim(),
                        tests_summary.trim()
                    ),
                    tool_outputs: Vec::new(),
                });
            }
            StreamItem::ProductDecision {
                id,
                title,
                options,
                resolved,
            } => {
                if let Some(chosen_id) = resolved.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    let label = options
                        .iter()
                        .find(|o| o.id == chosen_id)
                        .map(|o| format!("{} ({})", o.label, o.id))
                        .unwrap_or_else(|| chosen_id.to_string());
                    resolved_decisions.push(ResolvedDecisionItem {
                        decision_id: id.clone(),
                        title: title.clone(),
                        option_id: label,
                        rationale: None,
                        resolved_by_node: NodeId::new("local"),
                    });
                } else {
                    open_todos.push(format!("[decision pending] {}", title.trim()));
                }
            }
            StreamItem::DelegationCard {
                role,
                slug,
                status,
                summary,
                ..
            } => {
                turn_seq += 1;
                all_turns.push(VerbatimTurn {
                    turn_index: turn_seq,
                    role: format!("subagent:{role}"),
                    content: format!("`{slug}` ({status}): {}", summary.trim()),
                    tool_outputs: Vec::new(),
                });
            }
        }
    }

    let pending_notes: Vec<PendingNoteItem> = thread
        .notes
        .iter()
        .filter(|n| !n.dispatched)
        .map(|n| PendingNoteItem {
            note_id: n.id.clone(),
            file_path: thread.files.get(n.file_idx).map(|f| f.path.clone()),
            line: u32::try_from(n.line).ok(),
            body: n.text.clone(),
        })
        .collect();

    let diff_stat = thread
        .files
        .iter()
        .map(|f| {
            if f.summary.trim().is_empty() {
                format!("{} (+{} / -{})", f.path, f.add, f.del)
            } else {
                format!("{} (+{} / -{}) — {}", f.path, f.add, f.del, f.summary.trim())
            }
        })
        .collect::<Vec<_>>()
        .join("\n");

    let project_key = if thread.repo.trim().is_empty() {
        ProjectKey::global()
    } else {
        ProjectKey::local_from_seed(thread.repo.trim())
    };

    let identity = ThreadIdentitySection {
        thread_id: thread.id.clone(),
        slug: thread.slug.clone(),
        project_key,
        title: Some(format!(
            "Handoff {} -> {}",
            from_engine.display_name(),
            to_engine.display_name()
        )),
        branch_name: thread.branch_name.clone(),
        pr_url: thread.pr_url.clone(),
        swarm_goal: thread.swarm_goal.clone(),
    };

    let mut input = RehydrationInput::new(identity);
    input.rolling_summary = Some(RollingSummarySection {
        up_to_turn: 0,
        summary_text: String::new(),
        key_files: touched_files.clone(),
        open_todos,
        latest_test_result: (!thread.tests_label.trim().is_empty())
            .then(|| thread.tests_label.trim().to_string()),
    });
    input.resolved_decisions = resolved_decisions;
    input.pending_notes = pending_notes;
    input.all_turns = all_turns;
    input.workspace = WorkspaceSnapshotSection {
        base_commit_oid: None,
        wip_commit_oid: None,
        diff_stat,
        skipped_files: Vec::new(),
    };
    input.verbatim_k = 6;
    input.max_bytes = MAX_HANDOFF_BYTES.saturating_sub(HANDOFF_WRAPPER_RESERVE_BYTES);

    let pack = RehydrationPackBuilder::build(input);
    let summary_markdown = clamp_utf8_prefix(pack.render_markdown(), MAX_HANDOFF_BYTES);

    let turn_count = user_turns.max(assistant_turns).max(if turn_seq > 0 { 1 } else { 0 });

    let raw_prefix = format!(
        "[Keel Cross-Engine Context Handoff]\n\
         You are taking over an active session switched from {} ({}) to {} ({}).\n\
         Continue seamlessly from the verified state below without redoing completed edits or asking already-resolved questions.\n\n\
         {}\n\n\
         [End of Handoff Context — Respond directly to the user's next instruction]",
        from_engine.display_name(),
        from_engine.as_str(),
        to_engine.display_name(),
        to_engine.as_str(),
        summary_markdown,
    );
    let prompt_prefix = clamp_utf8_prefix(&raw_prefix, MAX_HANDOFF_BYTES);
    let byte_len = prompt_prefix.len();

    EngineHandoffSummary {
        thread_id: thread.id.clone(),
        from_engine,
        to_engine,
        turn_count,
        touched_files,
        summary_markdown,
        prompt_prefix,
        byte_len,
    }
}

/// Returns `true` when there is meaningful partial output, reasoning, or tool progress worth preserving.
pub fn has_preservable_partial_output(
    partial_text: &str,
    thought: Option<&str>,
    tool_logs: &[String],
) -> bool {
    !partial_text.trim().is_empty()
        || thought.map(|t| !t.trim().is_empty()).unwrap_or(false)
        || tool_logs.iter().any(|l| !l.trim().is_empty())
}

/// Construct a persisted `StreamItem::Assistant` capturing partial streamed text, thought,
/// completed tool logs, and an explicit interruption notice so `acp/client.rs` never drops
/// partial output on EOF, crash, or idle timeout.
pub fn build_interrupted_stream_item(
    partial_text: &str,
    thought: Option<&str>,
    tool_logs: &[String],
    error: &AcpTurnError,
) -> StreamItem {
    build_interrupted_stream_item_for_engine(
        EngineId::Agy,
        None,
        partial_text,
        thought,
        tool_logs,
        error,
    )
}

/// Engine-aware companion of [`build_interrupted_stream_item`] for `acp/client.rs` and `acp/mod.rs`.
pub fn build_interrupted_stream_item_for_engine(
    engine: EngineId,
    author: Option<String>,
    partial_text: &str,
    thought: Option<&str>,
    tool_logs: &[String],
    error: &AcpTurnError,
) -> StreamItem {
    let trimmed_text = partial_text.trim_end();
    let cleaned_thought = thought
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let non_empty_logs: Vec<&str> = tool_logs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let mut body = String::new();
    if !trimmed_text.is_empty() {
        body.push_str(trimmed_text);
    } else {
        body.push_str("（本轮在生成正文前中断，已保留已执行的思考与工具进度）");
    }

    if !non_empty_logs.is_empty() {
        let skipped = non_empty_logs.len().saturating_sub(MAX_PARTIAL_TOOL_LOGS);
        body.push_str("\n\n**已执行的工具记录：**\n");
        if skipped > 0 {
            body.push_str(&format!("- *（已省略更早 {skipped} 条记录）*\n"));
        }
        for line in non_empty_logs.iter().skip(skipped) {
            body.push_str(&format!("- {}\n", clamp_utf8_prefix(line, 240)));
        }
    }

    let badge = if matches!(error.kind, AcpTurnErrorKind::Cancelled) {
        "已取消 · 已保留输出".to_string()
    } else {
        "中断 · 已保留半截输出".to_string()
    };

    body.push_str(&format!(
        "\n\n> **{}**：{}\n> 建议操作：{}",
        error.title, error.message, error.suggested_action
    ));

    StreamItem::Assistant {
        id: format!("a-partial-{}", uuid::Uuid::new_v4()),
        engine,
        author,
        badge: Some(badge),
        time: chrono::Local::now().format("%H:%M").to_string(),
        text: body,
        thought: cleaned_thought,
        thought_sec: None,
        tool_calls: None,
        artifact_id: None,
        artifact_ids: None,
        memory_refs: None,
        memory_write: None,
        metrics: None,
    }
}

/* ── UTF-8 Safe Clamping Utilities ── */

fn clamp_utf8_prefix(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    const ELLIPSIS: &str = "…";
    if max_bytes <= ELLIPSIS.len() {
        return String::new();
    }
    let mut end = max_bytes - ELLIPSIS.len();
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}", &s[..end], ELLIPSIS)
}

fn clamp_utf8_tail(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    const PREFIX: &str = "…\n";
    if max_bytes <= PREFIX.len() {
        return String::new();
    }
    let mut start = s.len().saturating_sub(max_bytes - PREFIX.len());
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    format!("{}{}", PREFIX, &s[start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DecisionOption, DiffFile, InlineNote, PromptAttachment};

    fn sample_project_run() -> ProjectRun {
        ProjectRun {
            id: "thread-resilience-1".to_string(),
            slug: "fix-auth-retry".to_string(),
            title_source: None,
            repo: "/tmp/keel-demo".to_string(),
            project_state: "running".to_string(),
            ambient: "emerald".to_string(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: Some("https://github.com/org/repo/pull/42".to_string()),
            worktree_path: None,
            branch_name: Some("feat/resilience".to_string()),
            acp_session_id: Some("acp-sess-1".to_string()),
            acp_engine: Some(EngineId::Claude),
            parent_thread_id: None,
            thread_source: Some("user".to_string()),
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle: None,
            linked_todo_id: None,
            linked_todo_seq: None,
            pending_question: None,
            tests_label: "cargo test: 18 passed".to_string(),
            tests_log: String::new(),
            swarm_goal: Some("Harden ACP error recovery and cross-engine handoff".to_string()),
            swarm_board: Vec::new(),
            swarm_snapshots: Vec::new(),
            artifacts: Vec::new(),
            workers: Vec::new(),
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: vec![
                DiffFile {
                    path: "src-tauri/src/acp/resilience.rs".to_string(),
                    short: "resilience.rs".to_string(),
                    summary: "Add fault classifier and handoff builder".to_string(),
                    worker_id: "w1".to_string(),
                    add: 420,
                    del: 0,
                    lines: Vec::new(),
                },
                DiffFile {
                    path: "src-tauri/src/commands/resilience.rs".to_string(),
                    short: "resilience.rs".to_string(),
                    summary: "Expose Tauri IPC commands".to_string(),
                    worker_id: "w1".to_string(),
                    add: 85,
                    del: 0,
                    lines: Vec::new(),
                },
            ],
            notes: vec![InlineNote {
                id: "note-1".to_string(),
                file_idx: 0,
                line: 42,
                author: "user".to_string(),
                text: "Ensure Retry-After supports ms and minutes".to_string(),
                dispatched: false,
            }],
            stream: vec![
                StreamItem::User {
                    id: "u1".to_string(),
                    time: "10:00".to_string(),
                    text: "Implement structured ACP error recovery".to_string(),
                    mention: None,
                    attachments: vec![PromptAttachment {
                        id: "att1".to_string(),
                        kind: "file".to_string(),
                        path: "src-tauri/src/types.rs".to_string(),
                        name: "types.rs".to_string(),
                        mime_type: None,
                        is_directory: false,
                        image_index: None,
                    }],
                },
                StreamItem::Assistant {
                    id: "a1".to_string(),
                    engine: EngineId::Claude,
                    author: None,
                    badge: None,
                    time: "10:01".to_string(),
                    text: "Drafted AcpTurnError classifier and auth prober.".to_string(),
                    thought: None,
                    thought_sec: None,
                    tool_calls: None,
                    artifact_id: None,
                    artifact_ids: None,
                    memory_refs: None,
                    memory_write: None,
                    metrics: None,
                },
                StreamItem::ProductDecision {
                    id: "dec-1".to_string(),
                    title: "Handoff pack ceiling".to_string(),
                    options: vec![
                        DecisionOption {
                            id: "opt-32k".to_string(),
                            label: "32 KiB RehydrationPack".to_string(),
                            primary: Some(true),
                        },
                        DecisionOption {
                            id: "opt-64k".to_string(),
                            label: "64 KiB Raw".to_string(),
                            primary: Some(false),
                        },
                    ],
                    resolved: Some("opt-32k".to_string()),
                },
            ],
        }
    }

    #[test]
    fn classifies_all_eight_acp_error_kinds_accurately() {
        // 1. RateLimit with Retry-After seconds, ms, and compound minutes
        let e_rate = classify_acp_error(
            "HTTP 429 Too Many Requests; Retry-After: 45",
            Some(1),
            None,
            false,
        );
        assert_eq!(
            e_rate.kind,
            AcpTurnErrorKind::RateLimit {
                retry_after_sec: Some(45)
            }
        );
        assert!(e_rate.retryable);

        let e_rate_prose = classify_acp_error(
            "rate_limit_exceeded: Please try again in 2m 15s",
            None,
            None,
            true,
        );
        assert_eq!(
            e_rate_prose.kind,
            AcpTurnErrorKind::RateLimit {
                retry_after_sec: Some(135)
            }
        );
        assert!(e_rate_prose.partial_saved);

        let e_rate_ms = classify_acp_error(
            "429 Too Many Requests (retry-after-ms: 12500)",
            None,
            None,
            false,
        );
        assert_eq!(
            e_rate_ms.kind,
            AcpTurnErrorKind::RateLimit {
                retry_after_sec: Some(13)
            }
        );

        let e_rate_frac = classify_acp_error(
            "Resource exhausted, retry in 0.4s",
            None,
            None,
            false,
        );
        assert_eq!(
            e_rate_frac.kind,
            AcpTurnErrorKind::RateLimit {
                retry_after_sec: Some(1)
            }
        );

        // 2. AuthExpired
        let e_auth = classify_acp_error(
            "HTTP 401 Unauthorized: invalid_api_key for Anthropic Claude",
            Some(1),
            Some("claude-code-acp: authentication_error"),
            false,
        );
        assert_eq!(
            e_auth.kind,
            AcpTurnErrorKind::AuthExpired {
                provider_hint: "Anthropic / Claude".to_string()
            }
        );
        assert!(!e_auth.retryable);

        let e_auth_login = classify_acp_error("OAuth token expired: not logged in to OpenAI Codex", None, None, false);
        assert_eq!(
            e_auth_login.kind,
            AcpTurnErrorKind::AuthExpired {
                provider_hint: "OpenAI / Codex".to_string()
            }
        );

        // 3. ContextOverflow with token count extraction
        let e_ctx = classify_acp_error(
            "context_length_exceeded: prompt is too long: 215,432 tokens > 200,000 maximum",
            None,
            None,
            false,
        );
        assert_eq!(
            e_ctx.kind,
            AcpTurnErrorKind::ContextOverflow {
                approx_tokens: Some(215_432)
            }
        );
        assert!(e_ctx.retryable);

        let e_ctx_openai = classify_acp_error(
            "This model's maximum context length is 128000 tokens. However, your messages resulted in 134520 tokens.",
            None,
            None,
            false,
        );
        assert_eq!(
            e_ctx_openai.kind,
            AcpTurnErrorKind::ContextOverflow {
                approx_tokens: Some(134_520)
            }
        );

        // 4. IdleTimeout
        let e_idle = classify_acp_error(
            "ACP RPC 'session/prompt' idle timed out after 600s with no activity",
            None,
            None,
            true,
        );
        assert_eq!(
            e_idle.kind,
            AcpTurnErrorKind::IdleTimeout { idle_secs: 600 }
        );
        assert!(e_idle.retryable);
        assert!(e_idle.partial_saved);

        // 5. Network
        let e_net = classify_acp_error(
            "fetch failed: ECONNRESET while connecting to api.openai.com (TLS handshake failed)",
            None,
            None,
            false,
        );
        assert!(matches!(e_net.kind, AcpTurnErrorKind::Network { .. }));
        assert!(e_net.retryable);

        // 6. ProcessCrashed
        let e_crash = classify_acp_error(
            "ACP stdout reached unexpected EOF (broken pipe)",
            Some(137),
            Some("fatal runtime error: out of memory"),
            true,
        );
        assert_eq!(
            e_crash.kind,
            AcpTurnErrorKind::ProcessCrashed {
                exit_code: Some(137),
                stderr_tail: "fatal runtime error: out of memory".to_string()
            }
        );
        assert!(e_crash.retryable);
        assert!(e_crash.partial_saved);
        assert_eq!(
            e_crash.raw_stderr_tail.as_deref(),
            Some("fatal runtime error: out of memory")
        );

        // 7. Cancelled
        let e_cancel = classify_acp_error("Turn cancelled by user", None, None, true);
        assert_eq!(e_cancel.kind, AcpTurnErrorKind::Cancelled);
        assert!(!e_cancel.retryable);
        assert!(e_cancel.partial_saved);

        // 8. Unknown
        let e_unk = classify_acp_error("weird internal invariant failure on port 54290", None, None, false);
        assert!(matches!(e_unk.kind, AcpTurnErrorKind::Unknown { .. }));
        assert!(e_unk.retryable);
    }

    #[test]
    fn turn_error_json_wire_shape_is_camel_case_with_snake_case_tag() {
        let err = classify_acp_error("HTTP 429 Too Many Requests; Retry-After: 30", None, None, true);
        let json = serde_json::to_value(&err).expect("serialize AcpTurnError");
        assert_eq!(json["partialSaved"], Value::Bool(true));
        assert_eq!(json["kind"]["type"], Value::String("rate_limit".to_string()));
        assert_eq!(json["kind"]["retryAfterSec"], Value::from(30));

        // Round-trip deserialization works seamlessly
        let decoded: AcpTurnError = serde_json::from_value(json).expect("deserialize AcpTurnError");
        assert_eq!(decoded, err);
    }

    #[test]
    fn auth_detection_is_secret_safe_and_accurate() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let keel_data = tmp.path().join("keel");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
        std::fs::create_dir_all(home.join(".local/share/opencode")).unwrap();

        let fake_secret = ["sk-ant-", "api03-", "SUPER_SECRET_NEVER_LEAK_1234567890"].concat();
        let fake_openai = ["sk-", "proj-", "OPENAI_SECRET_NEVER_LEAK_9876543210"].concat();
        let fake_token = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.SECRET_PAYLOAD.SIG";

        // 1. Env var detection NEVER leaks raw values
        let mut overrides = HashMap::new();
        overrides.insert("ANTHROPIC_API_KEY".to_string(), fake_secret.clone());
        let env_res = detect_engine_auth_in_env(
            EngineId::Claude,
            &home,
            &keel_data,
            &overrides,
            |_| false,
            false,
        );
        assert_eq!(env_res.status, EngineAuthStatus::Authenticated);
        assert_eq!(
            env_res.account_hint.as_deref(),
            Some("环境变量 ANTHROPIC_API_KEY")
        );
        assert!(!format!("{env_res:?}").contains(&fake_secret));

        // 2. Claude ~/.claude.json with oauthAccount extracts safe email & plan, ignores secrets
        std::fs::write(
            home.join(".claude.json"),
            format!(
                r#"{{"oauthAccount":{{"emailAddress":"dev@example.com","billingType":"max","accessToken":"{fake_token}"}}}}"#
            ),
        )
        .unwrap();
        let claude_res = detect_engine_auth_in_env(
            EngineId::Claude,
            &home,
            &keel_data,
            &HashMap::new(),
            |_| false,
            false,
        );
        assert_eq!(claude_res.status, EngineAuthStatus::Authenticated);
        assert_eq!(claude_res.account_hint.as_deref(), Some("dev@example.com"));
        assert_eq!(claude_res.quota_hint.as_deref(), Some("max"));
        assert!(!format!("{claude_res:?}").contains(fake_token));

        // 3. Codex ~/.codex/auth.json NEVER leaks OPENAI_API_KEY
        std::fs::write(
            home.join(".codex/auth.json"),
            format!(r#"{{"OPENAI_API_KEY":"{fake_openai}","auth_mode":"api_key"}}"#),
        )
        .unwrap();
        let codex_res = detect_engine_auth_in_env(
            EngineId::Cdx,
            &home,
            &keel_data,
            &HashMap::new(),
            |_| false,
            false,
        );
        assert_eq!(codex_res.status, EngineAuthStatus::Authenticated);
        assert!(!format!("{codex_res:?}").contains(&fake_openai));

        // 4. OpenCode ~/.local/share/opencode/auth.json
        std::fs::write(
            home.join(".local/share/opencode/auth.json"),
            format!(r#"{{"anthropic":{{"type":"api","key":"{fake_secret}"}}}}"#),
        )
        .unwrap();
        let oc_res = detect_engine_auth_in_env(
            EngineId::Opencode,
            &home,
            &keel_data,
            &HashMap::new(),
            |_| false,
            false,
        );
        assert_eq!(oc_res.status, EngineAuthStatus::Authenticated);
        assert!(!format!("{oc_res:?}").contains(&fake_secret));

        // 5. Missing credentials cleanly report Unauthenticated
        let empty_home = tmp.path().join("empty_home");
        std::fs::create_dir_all(&empty_home).unwrap();
        let missing_res = detect_engine_auth_in_env(
            EngineId::Gemini,
            &empty_home,
            &keel_data,
            &HashMap::new(),
            |_| false,
            false,
        );
        assert_eq!(missing_res.status, EngineAuthStatus::Unauthenticated);

        // 6. Malicious secret placed inside email field is still rejected by sanitize_safe_hint
        assert_eq!(sanitize_safe_hint(&fake_secret), None);
        assert_eq!(sanitize_safe_hint(fake_token), None);
        assert_eq!(sanitize_safe_hint("dev@example.com").as_deref(), Some("dev@example.com"));
    }

    #[test]
    fn login_command_specs_exist_for_all_18_engines() {
        assert_eq!(EngineId::ALL.len(), 18);
        for &engine in EngineId::ALL {
            let spec = login_command_for_engine(engine);
            assert_eq!(spec.engine_id, engine);
            assert!(!spec.display_name.trim().is_empty());
            assert!(!spec.command.trim().is_empty());
            assert!(!spec.install_command.trim().is_empty());
            assert!(!spec.instructions.trim().is_empty());
        }
        let agy = login_command_for_engine(EngineId::Agy);
        assert_eq!(agy.command, "agy");
        assert_eq!(agy.args, vec!["login"]);
        let claude = login_command_for_engine(EngineId::Claude);
        assert_eq!(claude.command, "claude");
        assert_eq!(claude.args, vec!["login"]);
    }

    #[test]
    fn build_engine_handoff_context_preserves_continuity_and_respects_32k_cap() {
        let mut thread = sample_project_run();
        let plan = vec![
            AcpPlanEntry {
                content: "Write error classifier".to_string(),
                status: "completed".to_string(),
                priority: Some("high".to_string()),
            },
            AcpPlanEntry {
                content: "Wire Tauri commands".to_string(),
                status: "in_progress".to_string(),
                priority: Some("high".to_string()),
            },
        ];

        let summary = build_engine_handoff_context(&thread, EngineId::Claude, EngineId::Cdx, &plan);
        assert_eq!(summary.thread_id, "thread-resilience-1");
        assert_eq!(summary.from_engine, EngineId::Claude);
        assert_eq!(summary.to_engine, EngineId::Cdx);
        assert_eq!(summary.turn_count, 1);
        assert!(summary.touched_files.contains(&"src-tauri/src/acp/resilience.rs".to_string()));
        assert!(summary.touched_files.contains(&"src-tauri/src/types.rs".to_string()));
        assert!(summary.summary_markdown.contains("Handoff pack ceiling"));
        assert!(summary.summary_markdown.contains("32 KiB RehydrationPack"));
        assert!(summary.summary_markdown.contains("Wire Tauri commands"));
        assert!(summary.summary_markdown.contains("Ensure Retry-After supports ms and minutes"));
        assert!(summary.prompt_prefix.contains("Claude Code"));
        assert!(summary.prompt_prefix.contains("Codex"));
        assert_eq!(summary.byte_len, summary.prompt_prefix.len());
        assert!(summary.byte_len <= MAX_HANDOFF_BYTES);

        // Stress test: 60 huge multi-KB turns + CJK text MUST stay strictly <= 32 KiB on valid UTF-8
        let big_payload = "中文上下文恢复测试 payload ".repeat(200);
        for i in 0..60 {
            thread.stream.push(StreamItem::User {
                id: format!("u-big-{i}"),
                time: "10:10".to_string(),
                text: format!("Turn {i}: {big_payload}"),
                mention: None,
                attachments: Vec::new(),
            });
            thread.stream.push(StreamItem::Assistant {
                id: format!("a-big-{i}"),
                engine: EngineId::Claude,
                author: None,
                badge: None,
                time: "10:11".to_string(),
                text: format!("Reply {i}: {big_payload}"),
                thought: None,
                thought_sec: None,
                tool_calls: None,
                artifact_id: None,
                artifact_ids: None,
                memory_refs: None,
                memory_write: None,
                metrics: None,
            });
        }

        let bounded = build_engine_handoff_context(&thread, EngineId::Claude, EngineId::Agy, &plan);
        assert!(bounded.turn_count >= 60);
        assert!(
            bounded.summary_markdown.len() <= MAX_HANDOFF_BYTES,
            "summary_markdown {} exceeded 32 KiB",
            bounded.summary_markdown.len()
        );
        assert!(
            bounded.prompt_prefix.len() <= MAX_HANDOFF_BYTES,
            "prompt_prefix {} exceeded 32 KiB",
            bounded.prompt_prefix.len()
        );
        assert_eq!(bounded.byte_len, bounded.prompt_prefix.len());
    }

    #[test]
    fn build_interrupted_stream_item_preserves_partial_text_thought_and_tools() {
        let err = classify_acp_error(
            "ACP stdout reached unexpected EOF",
            Some(1),
            Some("panic: out of memory"),
            true,
        );
        let logs = vec![
            "read_file src-tauri/src/acp/client.rs (ok)".to_string(),
            "cargo test --lib (running)".to_string(),
        ];

        assert!(has_preservable_partial_output("halfway answer", Some("thinking"), &logs));
        assert!(!has_preservable_partial_output("   ", None, &[]));

        let item = build_interrupted_stream_item(
            "Here is the first half of the patch...",
            Some("Checking edge cases on UTF-8 boundary"),
            &logs,
            &err,
        );

        match item {
            StreamItem::Assistant {
                id,
                badge,
                text,
                thought,
                ..
            } => {
                assert!(id.starts_with("a-partial-"));
                assert_eq!(badge.as_deref(), Some("中断 · 已保留半截输出"));
                assert!(text.contains("Here is the first half of the patch..."));
                assert!(text.contains("read_file src-tauri/src/acp/client.rs"));
                assert!(text.contains("引擎进程意外退出 (code 1)"));
                assert_eq!(
                    thought.as_deref(),
                    Some("Checking edge cases on UTF-8 boundary")
                );
            }
            other => panic!("expected StreamItem::Assistant, got {other:?}"),
        }

        // Empty partial text + >12 tool logs + cancelled badge
        let many_logs: Vec<String> = (1..=15).map(|i| format!("tool step #{i}")).collect();
        let cancel_err = classify_acp_error("user_cancelled", None, None, true);
        let partial_only_tools = build_interrupted_stream_item_for_engine(
            EngineId::Claude,
            Some("Architect".to_string()),
            "   ",
            None,
            &many_logs,
            &cancel_err,
        );
        match partial_only_tools {
            StreamItem::Assistant {
                engine,
                author,
                badge,
                text,
                ..
            } => {
                assert_eq!(engine, EngineId::Claude);
                assert_eq!(author.as_deref(), Some("Architect"));
                assert_eq!(badge.as_deref(), Some("已取消 · 已保留输出"));
                assert!(text.contains("已省略更早 3 条记录"));
                assert!(text.contains("tool step #15"));
                assert!(!text.contains("tool step #1\n"));
            }
            other => panic!("expected StreamItem::Assistant, got {other:?}"),
        }
    }

    #[test]
    fn retry_after_parser_handles_multiline_units_and_compound_durations() {
        assert_eq!(parse_retry_after_secs("Retry-After: 18\nupstream throttle"), Some(18));
        assert_eq!(parse_retry_after_secs("Retry-After: 45 before retrying"), Some(45));
        assert_eq!(parse_retry_after_secs("Please try again in 2m"), Some(120));
        assert_eq!(parse_retry_after_secs("Please try again in 2 minutes."), Some(120));
        assert_eq!(parse_retry_after_secs("Reset in 1h 5m 10s"), Some(3910));
        assert_eq!(parse_retry_after_secs(r#"{"retry_after": 30}"#), Some(30));
        assert_eq!(parse_retry_after_secs("retry in 500ms"), Some(1));
        assert_eq!(parse_retry_after_secs("HTTP 429 Too Many Requests"), None);

        // Local EACCES permission denied must NOT be misclassified as AuthExpired
        let eacces = classify_acp_error("EACCES: permission denied, open '/etc/hosts'", None, None, false);
        assert!(!matches!(eacces.kind, AcpTurnErrorKind::AuthExpired { .. }));

        // Deserialization accepts both camelCase and snake_case field aliases
        let snake_json = serde_json::json!({
            "type": "rate_limit",
            "retry_after_sec": 25
        });
        let parsed: AcpTurnErrorKind = serde_json::from_value(snake_json).expect("snake alias");
        assert_eq!(parsed, AcpTurnErrorKind::RateLimit { retry_after_sec: Some(25) });
    }

    #[tokio::test]
    async fn probe_all_engines_health_returns_all_18_in_catalog_order() {
        let mut settings = AppSettings::default();
        settings.acp_overrides.insert(
            "VIBE".to_string(),
            crate::types::AcpEngineOverride {
                engine_id: EngineId::Vibe,
                enabled: false,
                binary_path: String::new(),
                extra_args: Vec::new(),
                env: HashMap::new(),
            },
        );
        let mut running = HashSet::new();
        running.insert(EngineId::Agy);

        let single = probe_single_engine_health(EngineId::Vibe, &settings, &running).await;
        assert_eq!(single.engine_id, EngineId::Vibe);
        assert!(!single.ready);
        assert!(single.detail.contains("禁用"));

        let all = probe_all_engines_health(&settings, &running).await;
        assert_eq!(all.len(), ENGINE_CATALOG.len());
        for (res, entry) in all.iter().zip(ENGINE_CATALOG.iter()) {
            assert_eq!(res.engine_id, entry.id);
        }
        let agy = all.iter().find(|r| r.engine_id == EngineId::Agy).expect("agy entry");
        assert_eq!(agy.auth_status, EngineAuthStatus::Authenticated);
        assert!(agy.capabilities.supports_fork);
        assert!(agy.capabilities.supports_plan);
    }
}

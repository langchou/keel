use crate::acp::AcpRouter;
#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPromptRequest, CreateThreadRequest, EngineId, GlobalAgent, MemoryQueryRequest,
    MeshNodeRecord, RepoWorkspace, SharedBotRecord, StreamItem, UpsertSharedBotRequest,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Datelike, FixedOffset, Local, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;

/// Default local cron evaluation interval (30 seconds, deduped per minute).
pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 30;

/// Maximum UTF-8 byte length persisted into `bot_runs.output_summary`.
const MAX_OUTPUT_SUMMARY_BYTES: usize = 2048;

/// Maximum UTF-8 byte length persisted into `shared_bots.last_summary`.
const MAX_BOT_LAST_SUMMARY_BYTES: usize = 320;

/// Maximum UTF-8 byte length read from optional on-disk `SOUL.md` / `MEMORY.md`.
const MAX_MARKDOWN_CONTEXT_BYTES: usize = 8192;

/// Rolling retention limit for `bot_runs` per bot to prevent unbounded SQLite growth.
const BOT_RUNS_RETENTION_PER_BOT: usize = 500;

/// Hard timeout & output cap for scheduled `precheck_cmd` zero-token gate.
const PRECHECK_TIMEOUT_SECS: u64 = 60;
const MAX_PRECHECK_OUTPUT_BYTES: usize = 8192;

/// Consecutive scheduled/execution failure count that trips `circuit_open`.
const CIRCUIT_BREAKER_FAILURE_THRESHOLD: i64 = 3;

/// Sensitive environment variables stripped from bounded precheck shells.
const PRECHECK_SCRUBBED_ENV_VARS: &[&str] = &[
    "KEEL_SERVER_API_TOKEN",
    "KEEL_PUSH_WEBHOOK_URL",
    "KEEL_ENROLL_TICKET",
    "KEEL_MESH_ROOT_MNEMONIC",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Default and hard ceiling for `list_bot_runs` queries.
const DEFAULT_LIST_RUNS_LIMIT: usize = 50;
const MAX_LIST_RUNS_LIMIT: usize = 500;

const ORCA_META_PREFIX: &str = "<!--keel-orca-bot:v1:";
const ORCA_META_SUFFIX: &str = "-->";

/// Persistent history row for a single desktop Shared BOT execution in `keel.db` (`bot_runs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotRunRecord {
    pub id: String,
    pub bot_id: String,
    pub bot_name: String,
    pub trigger_kind: String, // "manual" | "cron"
    pub engine: String,
    pub host_node_id: String,
    pub status: String, // "running" | "ok" | "silent_ok" | "skipped_precheck" | "error"
    pub prompt: String,
    pub output_summary: String,
    pub thread_id: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck_exit_code: Option<i32>,
}

/// Authoritative on-disk profile & runtime metadata for a Shared BOT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotDiskProfile {
    pub bot_id: String,
    pub slug: String,
    pub soul_path: String,
    pub memory_path: String,
    pub soul_md: String,
    pub memory_md: String,
    pub soul_exists: bool,
    pub memory_exists: bool,
    pub timezone: String,
    pub consecutive_failures: i64,
    pub config_json: String,
}

/// Live telemetry snapshot for the desktop 30s local cron scheduler daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSchedulerStatus {
    pub running: bool,
    pub poll_interval_secs: u64,
    pub scheduled_bot_count: usize,
    pub active_run_count: usize,
    pub active_bot_ids: Vec<String>,
    pub total_ticks: u64,
    pub total_runs_triggered: u64,
    pub started_at: Option<String>,
    pub last_tick_at: Option<String>,
    pub last_fired_minute: HashMap<String, String>,
}

/* ── 1. Standard 5-Field Cron Matcher ── */

/// Evaluates a standard 5-field cron expression (`min hour dom month dow`) against local time `dt`.
///
/// Supports `*`, `*/n`, exact integers, ranges `a-b`, stepped ranges `a-b/n`, start-step `a/n`,
/// comma lists, and both `0` and `7` for Sunday — matching `crates/keel-server/src/bot_runner.rs`.
pub fn cron_matches(expr: &str, dt: &DateTime<Local>) -> bool {
    cron_matches_tz(expr, dt)
}

/// Timezone-generic 5-field cron matcher used by `cron_matches` and unit tests.
pub fn cron_matches_tz<Tz: chrono::TimeZone>(expr: &str, dt: &DateTime<Tz>) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }

    let minute = dt.minute();
    let hour = dt.hour();
    let dom = dt.day();
    let month = dt.month();
    let dow = dt.weekday().num_days_from_sunday(); // 0=Sun..6=Sat

    cron_field_matches(fields[0], minute, 0, 59)
        && cron_field_matches(fields[1], hour, 0, 23)
        && cron_field_matches(fields[2], dom, 1, 31)
        && cron_field_matches(fields[3], month, 1, 12)
        && cron_dow_matches(fields[4], dow)
}

/// Validates whether `expr` is a syntactically valid 5-field cron expression.
pub fn is_valid_cron(expr: &str) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    cron_field_valid(fields[0], 0, 59)
        && cron_field_valid(fields[1], 0, 23)
        && cron_field_valid(fields[2], 1, 31)
        && cron_field_valid(fields[3], 1, 12)
        && cron_field_valid(fields[4], 0, 7)
}

fn cron_dow_matches(field: &str, dow: u32) -> bool {
    // Allow both 0 and 7 for Sunday while still enforcing full syntax validation.
    cron_field_matches(field, dow, 0, 7) || (dow == 0 && cron_field_matches(field, 7, 0, 7))
}

fn cron_field_valid(field: &str, min: u32, max: u32) -> bool {
    let mut count = 0usize;
    for raw_part in field.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            return false;
        }
        count += 1;
        if parse_cron_part(part, min, max).is_none() {
            return false;
        }
    }
    count > 0
}

fn cron_field_matches(field: &str, value: u32, min: u32, max: u32) -> bool {
    let mut matched = false;
    let mut count = 0usize;
    for raw_part in field.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            return false;
        }
        count += 1;
        let Some((start, end, step)) = parse_cron_part(part, min, max) else {
            return false;
        };
        if value >= start && value <= end && (value - start).is_multiple_of(step) {
            matched = true;
        }
    }
    count > 0 && matched
}

fn parse_cron_part(part: &str, min: u32, max: u32) -> Option<(u32, u32, u32)> {
    let (range_part, step, has_step) = match part.split_once('/') {
        Some((lhs, rhs)) => {
            if rhs.contains('/') {
                return None;
            }
            let step_val = rhs.parse::<u32>().ok()?;
            if step_val == 0 {
                return None;
            }
            (lhs, step_val, true)
        }
        None => (part, 1, false),
    };

    if range_part == "*" {
        return Some((min, max, step));
    }

    if let Some((start_s, end_s)) = range_part.split_once('-') {
        if end_s.contains('-') {
            return None;
        }
        let start = start_s.parse::<u32>().ok()?;
        let end = end_s.parse::<u32>().ok()?;
        if start < min || end > max || start > end {
            return None;
        }
        return Some((start, end, step));
    }

    let exact = range_part.parse::<u32>().ok()?;
    if exact < min || exact > max {
        return None;
    }
    if has_step {
        // Vixie cron `a/n` means `a-max/n`.
        Some((exact, max, step))
    } else {
        Some((exact, exact, 1))
    }
}

/// Formats a local timestamp into a minute-granularity dedup key (`YYYY-MM-DDTHH:MM`).
pub fn local_minute_key(dt: &DateTime<Local>) -> String {
    dt.format("%Y-%m-%dT%H:%M").to_string()
}

/// Evaluates a 5-field cron expression against a UTC instant in an explicit IANA timezone
/// (e.g. `"Asia/Shanghai"`, `"America/New_York"`, `"UTC"`, `"+08:00"`).
/// Empty `tz_name` falls back to the host's local timezone.
pub fn cron_matches_in_timezone(expr: &str, utc: DateTime<Utc>, tz_name: &str) -> bool {
    let dt = resolve_datetime_in_timezone(utc, tz_name);
    cron_matches_tz(expr, &dt)
}

/// Converts `utc` into a `DateTime<FixedOffset>` for an explicit IANA timezone name or offset.
pub fn resolve_datetime_in_timezone(utc: DateTime<Utc>, tz_name: &str) -> DateTime<FixedOffset> {
    let clean = tz_name.trim();
    if clean.is_empty() {
        return utc.with_timezone(&Local).fixed_offset();
    }
    if let Some(offset) = resolve_timezone_offset_secs(clean, utc.timestamp())
        .and_then(FixedOffset::east_opt)
    {
        return utc.with_timezone(&offset);
    }
    utc.with_timezone(&Local).fixed_offset()
}

/// Detects the host OS IANA timezone name (e.g. `"Asia/Shanghai"`) from `$TZ` or `/etc/localtime`.
pub fn detect_system_iana_timezone() -> String {
    if let Ok(tz_env) = std::env::var("TZ") {
        let cleaned = tz_env.trim().trim_start_matches(':');
        if is_safe_iana_name(cleaned) && !cleaned.is_empty() {
            return cleaned.to_string();
        }
    }
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
        let s = link.to_string_lossy();
        if let Some((_, rest)) = s.split_once("zoneinfo/") {
            let trimmed = rest.trim_matches('/');
            if is_safe_iana_name(trimmed) && !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn is_safe_iana_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('/')
        && !name.contains("..")
        && !name.contains('\\')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+' | b'.'))
}

fn resolve_timezone_offset_secs(tz_name: &str, unix_ts: i64) -> Option<i32> {
    let clean = tz_name.trim();
    if clean.is_empty() {
        return None;
    }
    if clean.eq_ignore_ascii_case("UTC")
        || clean.eq_ignore_ascii_case("GMT")
        || clean.eq_ignore_ascii_case("Z")
        || clean.eq_ignore_ascii_case("Etc/UTC")
        || clean.eq_ignore_ascii_case("Etc/GMT")
    {
        return Some(0);
    }
    if let Some(fixed) = parse_fixed_offset_secs(clean) {
        return Some(fixed);
    }
    if is_safe_iana_name(clean) {
        if let Some(secs) = resolve_tzif_offset_secs(clean, unix_ts) {
            return Some(secs);
        }
    }
    fallback_iana_offset_secs(clean)
}

fn parse_fixed_offset_secs(raw: &str) -> Option<i32> {
    // Support `Etc/GMT+N` / `Etc/GMT-N` (POSIX inverted sign: Etc/GMT-8 == +08:00)
    if let Some(rest) = raw
        .strip_prefix("Etc/GMT")
        .or_else(|| raw.strip_prefix("etc/gmt"))
    {
        if rest.is_empty() {
            return Some(0);
        }
        let hours: i32 = rest.parse().ok()?;
        if (-14..=14).contains(&hours) {
            return Some(-hours * 3600);
        }
        return None;
    }
    let trimmed = raw
        .strip_prefix("UTC")
        .or_else(|| raw.strip_prefix("utc"))
        .or_else(|| raw.strip_prefix("GMT"))
        .or_else(|| raw.strip_prefix("gmt"))
        .unwrap_or(raw)
        .trim();
    let (sign, digits) = if let Some(rest) = trimmed.strip_prefix('+') {
        (1, rest)
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        (-1, rest)
    } else {
        return None;
    };
    let (h, m) = if let Some((hs, ms)) = digits.split_once(':') {
        (hs.parse::<i32>().ok()?, ms.parse::<i32>().ok()?)
    } else if digits.is_ascii() && digits.len() == 4 {
        (
            digits[..2].parse::<i32>().ok()?,
            digits[2..].parse::<i32>().ok()?,
        )
    } else {
        (digits.parse::<i32>().ok()?, 0)
    };
    if (0..=14).contains(&h) && (0..60).contains(&m) {
        Some(sign * (h * 3600 + m * 60))
    } else {
        None
    }
}

fn fallback_iana_offset_secs(tz_name: &str) -> Option<i32> {
    match tz_name {
        "Asia/Shanghai" | "Asia/Chongqing" | "Asia/Hong_Kong" | "Asia/Taipei"
        | "Asia/Singapore" | "Asia/Manila" | "Asia/Kuala_Lumpur" | "Australia/Perth" => {
            Some(8 * 3600)
        }
        "Asia/Tokyo" | "Asia/Seoul" => Some(9 * 3600),
        "Asia/Bangkok" | "Asia/Ho_Chi_Minh" | "Asia/Jakarta" => Some(7 * 3600),
        "Asia/Kolkata" | "Asia/Calcutta" => Some(5 * 3600 + 1800),
        "Asia/Dubai" => Some(4 * 3600),
        "Europe/Moscow" => Some(3 * 3600),
        _ => None,
    }
}

static DESKTOP_TZIF_CACHE: OnceLock<RwLock<HashMap<String, Vec<u8>>>> = OnceLock::new();

fn resolve_tzif_offset_secs(tz_name: &str, unix_ts: i64) -> Option<i32> {
    let cache = DESKTOP_TZIF_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read() {
        if let Some(bytes) = guard.get(tz_name) {
            return parse_tzif_offset_at(bytes, unix_ts);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::with_capacity(3);
    if let Ok(tzdir) = std::env::var("TZDIR") {
        if !tzdir.trim().is_empty() {
            candidates.push(PathBuf::from(tzdir).join(tz_name));
        }
    }
    candidates.push(PathBuf::from("/usr/share/zoneinfo").join(tz_name));
    candidates.push(PathBuf::from("/var/db/timezone/zoneinfo").join(tz_name));

    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Some(off) = parse_tzif_offset_at(&bytes, unix_ts) {
                if let Ok(mut guard) = cache.write() {
                    if guard.len() >= 64 {
                        guard.clear();
                    }
                    guard.insert(tz_name.to_string(), bytes);
                }
                return Some(off);
            }
        }
    }
    None
}

/// Pure-Rust RFC 8536 TZif v1/v2/v3 UTC offset lookup for `unix_ts` (including v2/v3 POSIX TZ footer).
fn parse_tzif_offset_at(data: &[u8], unix_ts: i64) -> Option<i32> {
    fn read_u32(b: &[u8], off: usize) -> Option<u32> {
        let slice: [u8; 4] = b.get(off..off + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(slice))
    }
    fn read_i32(b: &[u8], off: usize) -> Option<i32> {
        let slice: [u8; 4] = b.get(off..off + 4)?.try_into().ok()?;
        Some(i32::from_be_bytes(slice))
    }
    fn read_i64(b: &[u8], off: usize) -> Option<i64> {
        let slice: [u8; 8] = b.get(off..off + 8)?.try_into().ok()?;
        Some(i64::from_be_bytes(slice))
    }

    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let isutcnt_v1 = read_u32(data, 20)? as usize;
    let isstdcnt_v1 = read_u32(data, 24)? as usize;
    let leapcnt_v1 = read_u32(data, 28)? as usize;
    let timecnt_v1 = read_u32(data, 32)? as usize;
    let typecnt_v1 = read_u32(data, 36)? as usize;
    let charcnt_v1 = read_u32(data, 40)? as usize;

    let v1_body_len = timecnt_v1
        .checked_mul(5)?
        .checked_add(typecnt_v1.checked_mul(6)?)?
        .checked_add(charcnt_v1)?
        .checked_add(leapcnt_v1.checked_mul(8)?)?
        .checked_add(isstdcnt_v1)?
        .checked_add(isutcnt_v1)?;

    let (header_off, is_64bit) = if matches!(version, b'2' | b'3' | b'4') {
        let v2_off = 44usize.checked_add(v1_body_len)?;
        if data.get(v2_off..v2_off + 4) == Some(b"TZif") && data.len() >= v2_off + 44 {
            (v2_off, true)
        } else {
            (0, false)
        }
    } else {
        (0, false)
    };

    let isutcnt = read_u32(data, header_off + 20)? as usize;
    let isstdcnt = read_u32(data, header_off + 24)? as usize;
    let leapcnt = read_u32(data, header_off + 28)? as usize;
    let timecnt = read_u32(data, header_off + 32)? as usize;
    let typecnt = read_u32(data, header_off + 36)? as usize;
    let charcnt = read_u32(data, header_off + 40)? as usize;
    if typecnt == 0 {
        return None;
    }

    let time_size = if is_64bit { 8usize } else { 4usize };
    let leap_size = if is_64bit { 12usize } else { 8usize };
    let times_off = header_off + 44;
    let indices_off = times_off.checked_add(timecnt.checked_mul(time_size)?)?;
    let types_off = indices_off.checked_add(timecnt)?;
    let types_end = types_off.checked_add(typecnt.checked_mul(6)?)?;
    if types_end > data.len() {
        return None;
    }

    let mut chosen_type: usize = 0;
    let mut past_last_transition = timecnt == 0;
    if timecnt > 0 {
        // Binary search for the last transition timestamp <= unix_ts
        let mut lo = 0usize;
        let mut hi = timecnt;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let t = if is_64bit {
                read_i64(data, times_off + mid * 8)?
            } else {
                read_i32(data, times_off + mid * 4)? as i64
            };
            if t <= unix_ts {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        past_last_transition = lo == timecnt;
        if lo > 0 {
            chosen_type = *data.get(indices_off + lo - 1)? as usize;
        } else {
            // Before first transition: pick first non-DST type if present
            for idx in 0..typecnt {
                if *data.get(types_off + idx * 6 + 4)? == 0 {
                    chosen_type = idx;
                    break;
                }
            }
        }
    }

    // RFC 8536 v2/v3 slim tzdata: timestamps past the last transition use the trailing POSIX TZ footer.
    if is_64bit && past_last_transition {
        if let Some(footer_off) = types_end
            .checked_add(charcnt)
            .and_then(|o| o.checked_add(leapcnt.checked_mul(leap_size)?))
            .and_then(|o| o.checked_add(isstdcnt))
            .and_then(|o| o.checked_add(isutcnt))
        {
            if footer_off < data.len() {
                if let Ok(footer_str) = std::str::from_utf8(&data[footer_off..]) {
                    let tz_rule = footer_str.trim();
                    if !tz_rule.is_empty() {
                        if let Some(off) = evaluate_posix_tz_footer(tz_rule, unix_ts) {
                            return Some(off);
                        }
                    }
                }
            }
        }
    }

    if chosen_type >= typecnt {
        return None;
    }
    read_i32(data, types_off + chosen_type * 6)
}

/// Pure-Rust RFC 8536 Section 3.3.1 POSIX TZ footer evaluator (e.g. `EST5EDT,M3.2.0,M11.1.0`,
/// `CET-1CEST,M3.5.0,M10.5.0/3`, `AEST-10AEDT,M10.1.0,M4.1.0/3`, `CST-8`).
fn evaluate_posix_tz_footer(rule: &str, unix_ts: i64) -> Option<i32> {
    fn skip_tz_name(s: &str) -> Option<&str> {
        let bytes = s.as_bytes();
        if bytes.is_empty() {
            return None;
        }
        if bytes[0] == b'<' {
            let end = s.find('>')?;
            Some(&s[end + 1..])
        } else {
            let len = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            if len == 0 {
                return None;
            }
            Some(&s[len..])
        }
    }

    fn parse_hms_secs(s: &str, allow_sign: bool) -> Option<(i32, &str)> {
        let mut rest = s;
        let mut sign = 1i32;
        if allow_sign {
            if let Some(r) = rest.strip_prefix('-') {
                sign = -1;
                rest = r;
            } else if let Some(r) = rest.strip_prefix('+') {
                rest = r;
            }
        }
        let h_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if h_len == 0 {
            return None;
        }
        let h: i32 = rest[..h_len].parse().ok()?;
        rest = &rest[h_len..];
        let mut m = 0i32;
        let mut sec = 0i32;
        if let Some(after_colon) = rest.strip_prefix(':') {
            let m_len = after_colon.bytes().take_while(|b| b.is_ascii_digit()).count();
            if m_len == 0 {
                return None;
            }
            m = after_colon[..m_len].parse().ok()?;
            rest = &after_colon[m_len..];
            if let Some(after_colon2) = rest.strip_prefix(':') {
                let s_len = after_colon2.bytes().take_while(|b| b.is_ascii_digit()).count();
                if s_len == 0 {
                    return None;
                }
                sec = after_colon2[..s_len].parse().ok()?;
                rest = &after_colon2[s_len..];
            }
        }
        Some((sign * (h * 3600 + m * 60 + sec), rest))
    }

    fn resolve_rule_midnight_utc(spec: &str, year: i32) -> Option<(i64, i32)> {
        let (date_part, time_secs) = match spec.split_once('/') {
            Some((d, t)) => {
                let (secs, rem) = parse_hms_secs(t, true)?;
                if !rem.is_empty() {
                    return None;
                }
                (d, secs)
            }
            None => (spec, 2 * 3600),
        };
        let naive_date = if let Some(m_rest) = date_part.strip_prefix('M') {
            let mut parts = m_rest.split('.');
            let month: u32 = parts.next()?.parse().ok()?;
            let week: u32 = parts.next()?.parse().ok()?;
            let dow: u32 = parts.next()?.parse().ok()?;
            if parts.next().is_some()
                || !(1..=12).contains(&month)
                || !(1..=5).contains(&week)
                || dow > 6
            {
                return None;
            }
            let first = chrono::NaiveDate::from_ymd_opt(year, month, 1)?;
            let first_dow = first.weekday().num_days_from_sunday();
            let offset_days = (dow + 7 - first_dow) % 7;
            let mut day = 1 + offset_days + (week - 1) * 7;
            let next_month_first = if month == 12 {
                chrono::NaiveDate::from_ymd_opt(year + 1, 1, 1)?
            } else {
                chrono::NaiveDate::from_ymd_opt(year, month + 1, 1)?
            };
            let days_in_month = (next_month_first - first).num_days() as u32;
            while day > days_in_month {
                day -= 7;
            }
            chrono::NaiveDate::from_ymd_opt(year, month, day)?
        } else if let Some(j_rest) = date_part.strip_prefix('J') {
            let jday: u32 = j_rest.parse().ok()?;
            if !(1..=365).contains(&jday) {
                return None;
            }
            let is_leap = chrono::NaiveDate::from_ymd_opt(year, 2, 29).is_some();
            let ordinal = if is_leap && jday >= 60 { jday + 1 } else { jday };
            chrono::NaiveDate::from_yo_opt(year, ordinal)?
        } else {
            let zday: u32 = date_part.parse().ok()?;
            chrono::NaiveDate::from_yo_opt(year, zday + 1)?
        };
        let midnight = naive_date.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
        Some((midnight, time_secs))
    }

    let rest = skip_tz_name(rule)?;
    let (posix_std, rest) = parse_hms_secs(rest, true)?;
    let std_offset_secs = -posix_std;
    if rest.is_empty() {
        return Some(std_offset_secs);
    }
    let rest = skip_tz_name(rest)?;
    let (dst_offset_secs, rest) = if rest.is_empty() || rest.starts_with(',') {
        (std_offset_secs + 3600, rest)
    } else {
        let (posix_dst, after) = parse_hms_secs(rest, true)?;
        (-posix_dst, after)
    };
    let Some(rules_part) = rest.strip_prefix(',') else {
        return Some(std_offset_secs);
    };
    let (start_spec, end_spec) = rules_part.split_once(',')?;
    let approx_dt = DateTime::from_timestamp(unix_ts + std_offset_secs as i64, 0)?;
    let year = approx_dt.year();
    let (start_mid, start_t) = resolve_rule_midnight_utc(start_spec, year)?;
    let (end_mid, end_t) = resolve_rule_midnight_utc(end_spec, year)?;
    let start_utc = start_mid + start_t as i64 - std_offset_secs as i64;
    let end_utc = end_mid + end_t as i64 - dst_offset_secs as i64;
    let in_dst = if start_utc < end_utc {
        unix_ts >= start_utc && unix_ts < end_utc
    } else {
        unix_ts >= start_utc || unix_ts < end_utc
    };
    Some(if in_dst {
        dst_offset_secs
    } else {
        std_offset_secs
    })
}

/// Returns true when a Bot's scheduled patrol reply is an explicit silent-OK sentinel
/// (`[SILENT_OK]`, `SILENT_OK`, `NO_REPLY`, `[NO_REPLY]`) indicating zero actionable anomalies.
pub fn is_silent_ok_reply(text: &str) -> bool {
    let trimmed = text
        .trim()
        .trim_matches(|c: char| matches!(c, '`' | '*' | '_' | '"' | '\'' | ' ' | '\t' | '\r' | '\n'));
    let upper = trimmed.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "[SILENT_OK]" | "SILENT_OK" | "NO_REPLY" | "[NO_REPLY]"
    )
}

/* ── 2. SQLite `bot_runs` Persistence & Extra Bot Columns ── */

static INITIALIZED_BOT_RUNS_DBS: OnceLock<RwLock<HashSet<PathBuf>>> = OnceLock::new();

/// Opens `data_dir/keel.db` with busy timeout and runs `bot_runs` DDL once per database path.
pub fn open_bot_runs_db(data_dir: &Path) -> Result<Connection> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("create data dir {}", data_dir.display()))?;
    let db_path = data_dir.join("keel.db");
    let existed_before = db_path.is_file();
    let conn = Connection::open(&db_path)
        .with_context(|| format!("open sqlite database {}", db_path.display()))?;
    let _ = conn.busy_timeout(Duration::from_millis(5000));

    let cache = INITIALIZED_BOT_RUNS_DBS.get_or_init(|| RwLock::new(HashSet::new()));
    let already_init = existed_before
        && cache
            .read()
            .map(|g| g.contains(&db_path))
            .unwrap_or(false);
    if !already_init {
        ensure_bot_runs_table(&conn)?;
        if let Ok(mut g) = cache.write() {
            if g.len() >= 64 {
                g.clear();
            }
            g.insert(db_path);
        }
    }
    Ok(conn)
}

/// Idempotently creates the `bot_runs` table and indexes on `keel.db`.
pub fn ensure_bot_runs_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS bot_runs (
            id TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            bot_name TEXT NOT NULL,
            trigger_kind TEXT NOT NULL,
            engine TEXT NOT NULL,
            host_node_id TEXT NOT NULL,
            status TEXT NOT NULL,
            prompt TEXT NOT NULL,
            output_summary TEXT NOT NULL DEFAULT '',
            thread_id TEXT,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            duration_ms INTEGER,
            precheck_exit_code INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_bot_runs_bot_started
            ON bot_runs(bot_id, started_at DESC);
        CREATE INDEX IF NOT EXISTS idx_bot_runs_started
            ON bot_runs(started_at DESC);
        "#,
    )?;
    let _ = conn.execute(
        "ALTER TABLE bot_runs ADD COLUMN precheck_exit_code INTEGER",
        [],
    );
    Ok(())
}

fn row_to_bot_run(row: &Row<'_>) -> rusqlite::Result<BotRunRecord> {
    Ok(BotRunRecord {
        id: row.get(0)?,
        bot_id: row.get(1)?,
        bot_name: row.get(2)?,
        trigger_kind: row.get(3)?,
        engine: row.get(4)?,
        host_node_id: row.get(5)?,
        status: row.get(6)?,
        prompt: row.get(7)?,
        output_summary: row.get(8)?,
        thread_id: row.get(9)?,
        started_at: row.get(10)?,
        finished_at: row.get(11)?,
        duration_ms: row.get(12)?,
        precheck_exit_code: row.get(13).ok().flatten(),
    })
}

fn prune_bot_runs_for_bot_conn(conn: &Connection, bot_id: &str, keep: usize) -> Result<usize> {
    let deleted = conn.execute(
        r#"
        DELETE FROM bot_runs
        WHERE bot_id = ?1
          AND id NOT IN (
              SELECT id FROM bot_runs
              WHERE bot_id = ?1
              ORDER BY started_at DESC, rowid DESC
              LIMIT ?2
          )
        "#,
        params![bot_id, keep as i64],
    )?;
    Ok(deleted)
}

pub fn insert_bot_run(data_dir: &Path, run: &BotRunRecord) -> Result<()> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.execute(
        r#"
        INSERT INTO bot_runs (
            id, bot_id, bot_name, trigger_kind, engine, host_node_id,
            status, prompt, output_summary, thread_id, started_at, finished_at,
            duration_ms, precheck_exit_code
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
        "#,
        params![
            run.id,
            run.bot_id,
            run.bot_name,
            run.trigger_kind,
            run.engine,
            run.host_node_id,
            run.status,
            run.prompt,
            run.output_summary,
            run.thread_id,
            run.started_at,
            run.finished_at,
            run.duration_ms,
            run.precheck_exit_code,
        ],
    )?;
    let _ = prune_bot_runs_for_bot_conn(&conn, &run.bot_id, BOT_RUNS_RETENTION_PER_BOT);
    Ok(())
}

pub fn update_bot_run(data_dir: &Path, run: &BotRunRecord) -> Result<()> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.execute(
        r#"
        UPDATE bot_runs
        SET status = ?2,
            output_summary = ?3,
            thread_id = ?4,
            finished_at = ?5,
            duration_ms = ?6,
            precheck_exit_code = ?7
        WHERE id = ?1
        "#,
        params![
            run.id,
            run.status,
            run.output_summary,
            run.thread_id,
            run.finished_at,
            run.duration_ms,
            run.precheck_exit_code,
        ],
    )?;
    Ok(())
}

pub fn get_bot_run(data_dir: &Path, run_id: &str) -> Result<Option<BotRunRecord>> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.query_row(
        r#"
        SELECT id, bot_id, bot_name, trigger_kind, engine, host_node_id,
               status, prompt, output_summary, thread_id, started_at, finished_at,
               duration_ms, precheck_exit_code
        FROM bot_runs
        WHERE id = ?1
        "#,
        params![run_id],
        row_to_bot_run,
    )
    .optional()
    .map_err(Into::into)
}

pub fn list_bot_runs_from_db(
    data_dir: &Path,
    bot_id: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<BotRunRecord>> {
    let conn = open_bot_runs_db(data_dir)?;
    let clamped_limit = limit
        .unwrap_or(DEFAULT_LIST_RUNS_LIMIT)
        .clamp(1, MAX_LIST_RUNS_LIMIT) as i64;
    let filtered_bot = bot_id.map(str::trim).filter(|s| !s.is_empty());

    let mut out = Vec::new();
    if let Some(bid) = filtered_bot {
        let mut stmt = conn.prepare(
            r#"
            SELECT id, bot_id, bot_name, trigger_kind, engine, host_node_id,
                   status, prompt, output_summary, thread_id, started_at, finished_at,
                   duration_ms, precheck_exit_code
            FROM bot_runs
            WHERE bot_id = ?1
            ORDER BY started_at DESC, rowid DESC
            LIMIT ?2
            "#,
        )?;
        let rows = stmt.query_map(params![bid, clamped_limit], row_to_bot_run)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            r#"
            SELECT id, bot_id, bot_name, trigger_kind, engine, host_node_id,
                   status, prompt, output_summary, thread_id, started_at, finished_at,
                   duration_ms, precheck_exit_code
            FROM bot_runs
            ORDER BY started_at DESC, rowid DESC
            LIMIT ?1
            "#,
        )?;
        let rows = stmt.query_map(params![clamped_limit], row_to_bot_run)?;
        for r in rows {
            out.push(r?);
        }
    }
    Ok(out)
}

pub fn delete_bot_runs_for_bot(data_dir: &Path, bot_id: &str) -> Result<usize> {
    let conn = open_bot_runs_db(data_dir)?;
    let affected = conn.execute("DELETE FROM bot_runs WHERE bot_id = ?1", params![bot_id])?;
    Ok(affected)
}

/* ── 3. Bot Metadata Extraction, Workspace Resolution & Prompt Composition ── */

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddedOrcaBotMeta {
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    watches: String,
    #[serde(default)]
    does: String,
    #[serde(default)]
    reports: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    memory_enabled: Option<bool>,
    #[serde(default)]
    memory_scope: Option<String>,
    #[serde(default)]
    bound_repos: Vec<String>,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    mcp_tools: Vec<EmbeddedBotMcpTool>,
    #[serde(default)]
    precheck_cmd: String,
    #[serde(default)]
    runs_in: Option<String>,
    #[serde(default)]
    results_to: Option<String>,
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    permission_mode: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddedBotMcpTool {
    #[serde(default)]
    name: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedBotMetadata {
    pub(crate) purpose: String,
    pub(crate) watches: String,
    pub(crate) does: String,
    pub(crate) reports: String,
    pub(crate) instructions: String,
    pub(crate) memory_enabled: bool,
    pub(crate) memory_scope: String,
    pub(crate) bound_repos: Vec<String>,
    pub(crate) skills: Vec<String>,
    pub(crate) enabled_mcp_tools: Vec<String>,
    pub(crate) precheck_cmd: String,
    pub(crate) runs_in: String,
    #[allow(dead_code)]
    pub(crate) results_to: String,
    pub(crate) timezone: String,
    pub(crate) permission_mode: String,
}

/// Normalizes a per-Bot ACP permission mode string (`auto` | `guard_destructive` | `ask_all`).
pub fn normalize_bot_permission_mode(raw: Option<&str>) -> String {
    match raw
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "guard_destructive" | "guard-destructive" | "guard" | "destructive" => {
            "guard_destructive".to_string()
        }
        "ask_all" | "ask-all" | "ask" | "strict" | "manual" => "ask_all".to_string(),
        _ => "auto".to_string(),
    }
}

/// Extracts the configured per-Bot permission mode from a `SharedBotRecord`'s embedded metadata.
pub fn extract_bot_permission_mode(description: &str) -> String {
    parse_bot_metadata(description, None).permission_mode
}

fn normalize_runs_in(raw: Option<&str>) -> String {
    match raw
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "new_chat" | "new" => "new_chat".to_string(),
        _ => "home_chat".to_string(),
    }
}

fn normalize_results_to(raw: Option<&str>) -> String {
    match raw
        .map(str::trim)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "thread" => "thread".to_string(),
        "push" => "push".to_string(),
        _ => "home_chat".to_string(),
    }
}

fn extract_embedded_meta_json_str(description: &str) -> Option<&str> {
    let raw = description.trim();
    let start_idx = raw.find(ORCA_META_PREFIX)?;
    let json_start = start_idx + ORCA_META_PREFIX.len();
    let rel_end = raw[json_start..].find(ORCA_META_SUFFIX)?;
    Some(&raw[json_start..json_start + rel_end])
}

fn parse_meta_from_json_str(
    json_str: &str,
    plain_prefix: &str,
    matched_agent: Option<&GlobalAgent>,
) -> Option<ParsedBotMetadata> {
    let parsed = serde_json::from_str::<EmbeddedOrcaBotMeta>(json_str).ok()?;
    let scope = parsed
        .memory_scope
        .unwrap_or_else(|| "bot_private".to_string());
    let mem_enabled = parsed.memory_enabled.unwrap_or(scope != "off");
    let mut skills = parsed.skills;
    if skills.is_empty() {
        if let Some(agent) = matched_agent {
            skills = agent.skills.clone();
        }
    }
    let enabled_mcp_tools = parsed
        .mcp_tools
        .into_iter()
        .filter(|t| t.enabled && !t.name.trim().is_empty())
        .map(|t| {
            if t.source.trim().is_empty() {
                t.name.trim().to_string()
            } else {
                format!("{} ({})", t.name.trim(), t.source.trim())
            }
        })
        .collect();

    Some(ParsedBotMetadata {
        purpose: if !parsed.purpose.trim().is_empty() {
            parsed.purpose.trim().to_string()
        } else {
            plain_prefix.to_string()
        },
        watches: parsed.watches.trim().to_string(),
        does: parsed.does.trim().to_string(),
        reports: parsed.reports.trim().to_string(),
        instructions: parsed.instructions.trim().to_string(),
        memory_enabled: mem_enabled && scope != "off",
        memory_scope: scope,
        bound_repos: parsed
            .bound_repos
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        skills: skills
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        enabled_mcp_tools,
        precheck_cmd: parsed.precheck_cmd.trim().to_string(),
        runs_in: normalize_runs_in(parsed.runs_in.as_deref()),
        results_to: normalize_results_to(parsed.results_to.as_deref()),
        timezone: parsed.timezone.trim().to_string(),
        permission_mode: normalize_bot_permission_mode(parsed.permission_mode.as_deref()),
    })
}

pub(crate) fn parse_bot_metadata(
    description: &str,
    matched_agent: Option<&GlobalAgent>,
) -> ParsedBotMetadata {
    parse_bot_metadata_with_config(description, None, matched_agent)
}

pub(crate) fn parse_bot_metadata_with_config(
    description: &str,
    config_json: Option<&str>,
    matched_agent: Option<&GlobalAgent>,
) -> ParsedBotMetadata {
    let raw = description.trim();
    let plain_prefix = match raw.find(ORCA_META_PREFIX) {
        Some(idx) => raw[..idx].trim().to_string(),
        None => raw.to_string(),
    };

    // Prefer embedded `<!--keel-orca-bot:v1:...-->` in `description` when present because
    // `upsert_shared_bot` always persists the latest UI/API edits there; fall back to the
    // dedicated `config_json` column when `description` has no embedded metadata.
    if let Some(json_str) = extract_embedded_meta_json_str(raw) {
        if let Some(meta) = parse_meta_from_json_str(json_str, &plain_prefix, matched_agent) {
            return meta;
        }
    }

    if let Some(cfg) = config_json
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "{}")
    {
        if let Some(meta) = parse_meta_from_json_str(cfg, &plain_prefix, matched_agent) {
            return meta;
        }
    }

    let mut out = ParsedBotMetadata {
        purpose: plain_prefix,
        memory_enabled: true,
        memory_scope: "bot_private".to_string(),
        runs_in: "home_chat".to_string(),
        results_to: "home_chat".to_string(),
        permission_mode: "auto".to_string(),
        ..Default::default()
    };
    if let Some(agent) = matched_agent {
        if out.purpose.is_empty() {
            out.purpose = agent.role.trim().to_string();
        }
        out.instructions = agent.instructions.trim().to_string();
        out.skills = agent.skills.clone();
    }
    out
}

#[derive(Debug, Clone, Default)]
struct BotExtraDbState {
    config_json: String,
    timezone: String,
    consecutive_failures: i64,
}

fn read_bot_extra_db_state(data_dir: &Path, bot_id: &str) -> BotExtraDbState {
    let Ok(conn) = open_bot_runs_db(data_dir) else {
        return BotExtraDbState::default();
    };
    conn.query_row(
        "SELECT COALESCE(config_json, '{}'), COALESCE(timezone, ''), COALESCE(consecutive_failures, 0) \
         FROM shared_bots WHERE id = ?1",
        params![bot_id],
        |r| {
            Ok(BotExtraDbState {
                config_json: r.get(0)?,
                timezone: r.get(1)?,
                consecutive_failures: r.get(2)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn read_all_bot_extra_db_states(data_dir: &Path) -> HashMap<String, BotExtraDbState> {
    let mut map = HashMap::new();
    let Ok(conn) = open_bot_runs_db(data_dir) else {
        return map;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, COALESCE(config_json, '{}'), COALESCE(timezone, ''), COALESCE(consecutive_failures, 0) \
         FROM shared_bots",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            BotExtraDbState {
                config_json: r.get(1)?,
                timezone: r.get(2)?,
                consecutive_failures: r.get(3)?,
            },
        ))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        map.insert(row.0, row.1);
    }
    map
}

fn update_bot_extra_db_state(
    data_dir: &Path,
    bot_id: &str,
    config_json: Option<&str>,
    timezone: Option<&str>,
    consecutive_failures: Option<i64>,
    status_override: Option<&str>,
) -> Result<()> {
    let conn = open_bot_runs_db(data_dir)?;
    if let Some(cfg) = config_json {
        let _ = conn.execute(
            "UPDATE shared_bots SET config_json = ?2 WHERE id = ?1",
            params![bot_id, cfg],
        );
    }
    if let Some(tz) = timezone {
        let _ = conn.execute(
            "UPDATE shared_bots SET timezone = ?2 WHERE id = ?1",
            params![bot_id, tz],
        );
    }
    if let Some(fails) = consecutive_failures {
        let _ = conn.execute(
            "UPDATE shared_bots SET consecutive_failures = ?2 WHERE id = ?1",
            params![bot_id, fails.max(0)],
        );
    }
    if let Some(st) = status_override {
        let _ = conn.execute(
            "UPDATE shared_bots SET status = ?2 WHERE id = ?1",
            params![bot_id, st],
        );
    }
    Ok(())
}

/// Binds `memories.agent_id` and `scope` directly for pure `SharedBot` memories so
/// `store/mod.rs`'s legacy `global_agents` lookup never strips `bot_private` rows to `NULL`.
pub fn bind_bot_memory_agent_id(
    data_dir: &Path,
    memory_id: &str,
    agent_id: &str,
    scope: &str,
) -> Result<()> {
    let conn = open_bot_runs_db(data_dir)?;
    conn.execute(
        "UPDATE memories SET agent_id = ?2, scope = ?3 WHERE id = ?1",
        params![memory_id, agent_id, scope],
    )
    .context("bind SharedBot agent_id on memories row")?;
    Ok(())
}

/// Atomically writes UTF-8 text to `path` via sibling temp file + rename.
fn write_atomic_text_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create bot directory {}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bot-file"),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, content)
        .with_context(|| format!("write temp file {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path).with_context(|| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("rename {} -> {}", tmp_path.display(), path.display())
    })?;
    Ok(())
}

/// Authoritative write of `~/.keel/bots/<slug>/SOUL.md`.
pub fn write_bot_soul_md(data_dir: &Path, handle: &str, content: &str) -> Result<PathBuf> {
    let slug = sanitize_bot_slug(handle);
    let path = data_dir.join("bots").join(&slug).join("SOUL.md");
    write_atomic_text_file(&path, content)?;
    Ok(path)
}

/// Authoritative write of `~/.keel/bots/<slug>/MEMORY.md`.
pub fn write_bot_memory_md(data_dir: &Path, handle: &str, content: &str) -> Result<PathBuf> {
    let slug = sanitize_bot_slug(handle);
    let path = data_dir.join("bots").join(&slug).join("MEMORY.md");
    write_atomic_text_file(&path, content)?;
    Ok(path)
}

/// Appends a single dated fact line to `~/.keel/bots/<slug>/MEMORY.md` (deduping identical facts).
pub fn append_bot_memory_md_line(data_dir: &Path, handle: &str, fact: &str) -> Result<PathBuf> {
    let clean = fact.trim().replace('\n', " ");
    let slug = sanitize_bot_slug(handle);
    let path = data_dir.join("bots").join(&slug).join("MEMORY.md");
    if clean.is_empty() {
        return Ok(path);
    }
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|line| line.contains(&clean)) {
        return Ok(path);
    }
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let entry = format!("- {today} {clean}");
    let next = if existing.trim().is_empty() {
        format!("# Memory\n\n{entry}\n")
    } else if existing.ends_with('\n') {
        format!("{existing}{entry}\n")
    } else {
        format!("{existing}\n{entry}\n")
    };
    write_atomic_text_file(&path, &next)?;
    Ok(path)
}

fn compose_fallback_soul_from_meta(bot_name: &str, meta: &ParsedBotMetadata) -> String {
    if !meta.instructions.trim().is_empty() {
        return meta.instructions.trim().to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    if !bot_name.trim().is_empty() {
        parts.push(format!("# {}", bot_name.trim()));
    }
    if !meta.purpose.is_empty() {
        parts.push(meta.purpose.clone());
    }
    if !meta.watches.is_empty() {
        parts.push(format!("## Watches\n{}", meta.watches));
    }
    if !meta.does.is_empty() {
        parts.push(format!("## Does\n{}", meta.does));
    }
    if !meta.reports.is_empty() {
        parts.push(format!("## Reports\n{}", meta.reports));
    }
    parts.join("\n\n")
}

/// Lossless startup migration: extracts legacy `<!--keel-orca-bot:v1:...-->` metadata into
/// `shared_bots.config_json` / `shared_bots.timezone` and seeds missing `~/.keel/bots/<slug>/SOUL.md`
/// files on disk so disk `SOUL.md` becomes the single authoritative persona source.
pub fn sync_legacy_bots_to_disk_and_config_json(data_dir: &Path) -> Result<usize> {
    let db_path = data_dir.join("keel.db");
    if !db_path.is_file() {
        return Ok(0);
    }
    let conn = open_bot_runs_db(data_dir)?;
    let has_table: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='shared_bots'",
            [],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !has_table {
        return Ok(0);
    }

    let host_tz = detect_system_iana_timezone();
    let mut stmt = conn.prepare(
        "SELECT id, name, handle, description, COALESCE(config_json, '{}'), COALESCE(timezone, '') \
         FROM shared_bots",
    )?;
    let rows: Vec<(String, String, String, String, String, String)> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .filter_map(|r| r.ok())
        .collect();

    let mut migrated = 0usize;
    for (id, name, handle, description, existing_cfg, existing_tz) in rows {
        let embedded = extract_embedded_meta_json_str(&description);
        let cfg_empty = existing_cfg.trim().is_empty() || existing_cfg.trim() == "{}";
        if cfg_empty {
            if let Some(json_str) = embedded {
                if serde_json::from_str::<serde_json::Value>(json_str).is_ok() {
                    let _ = conn.execute(
                        "UPDATE shared_bots SET config_json = ?2 WHERE id = ?1",
                        params![id, json_str],
                    );
                    migrated += 1;
                }
            }
        }
        let meta = parse_bot_metadata_with_config(
            &description,
            if cfg_empty { embedded } else { Some(&existing_cfg) },
            None,
        );
        if existing_tz.trim().is_empty() {
            let next_tz = if !meta.timezone.is_empty() {
                meta.timezone.clone()
            } else {
                host_tz.clone()
            };
            if !next_tz.is_empty() {
                let _ = conn.execute(
                    "UPDATE shared_bots SET timezone = ?2 WHERE id = ?1",
                    params![id, next_tz],
                );
            }
        }

        let slug = sanitize_bot_slug(&handle);
        let soul_path = data_dir.join("bots").join(&slug).join("SOUL.md");
        if !soul_path.exists() {
            let seeded = compose_fallback_soul_from_meta(&name, &meta);
            if !seeded.trim().is_empty() {
                if write_atomic_text_file(&soul_path, &format!("{seeded}\n")).is_ok() {
                    migrated += 1;
                }
            }
        }
    }

    Ok(migrated)
}

fn sanitize_bot_slug(handle: &str) -> String {
    let cleaned: String = handle
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "bot".to_string()
    } else {
        trimmed
    }
}

fn read_optional_bot_markdown(data_dir: &Path, slug: &str, filename: &str) -> Option<String> {
    if slug.is_empty() || slug.contains("..") || slug.contains('/') || slug.contains('\\') {
        return None;
    }
    let path: PathBuf = data_dir.join("bots").join(slug).join(filename);
    let content = std::fs::read_to_string(path).ok()?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_utf8(trimmed, MAX_MARKDOWN_CONTEXT_BYTES))
}

fn match_global_agent_for_bot(
    bot: &SharedBotRecord,
    agents: &[GlobalAgent],
) -> Option<GlobalAgent> {
    let clean_handle = bot
        .handle
        .trim()
        .trim_start_matches('@')
        .to_ascii_lowercase();
    agents
        .iter()
        .find(|a| {
            a.id == bot.id
                || a.handle
                    .trim()
                    .trim_start_matches('@')
                    .eq_ignore_ascii_case(&clean_handle)
        })
        .cloned()
}

fn resolve_bound_workspaces(
    meta: &ParsedBotMetadata,
    repos: &[RepoWorkspace],
) -> (Option<String>, Option<String>, Vec<String>) {
    let mut primary_repo_id: Option<String> = None;
    let mut primary_cwd: Option<String> = None;
    let mut summary_lines: Vec<String> = Vec::new();

    for bound in &meta.bound_repos {
        if let Some(repo) = repos
            .iter()
            .find(|r| r.id == *bound || r.name == *bound || r.path == *bound)
        {
            if primary_repo_id.is_none() {
                primary_repo_id = Some(repo.id.clone());
            }
            if primary_cwd.is_none() && !repo.path.trim().is_empty() {
                primary_cwd = Some(repo.path.clone());
            }
            summary_lines.push(format!("- {} ({})", repo.name, repo.path));
        } else {
            let p = Path::new(bound);
            if p.is_absolute() && p.exists() && primary_cwd.is_none() {
                primary_cwd = Some(bound.clone());
            }
            summary_lines.push(format!("- {bound}"));
        }
    }

    (primary_repo_id, primary_cwd, summary_lines)
}

/// Resolved Bot persona, memory policy, and bound workspace context shared between
/// scheduled/manual Bot runs and interactive 1-on-1 standalone Bot conversations.
#[derive(Debug, Clone)]
pub struct BotChatContext {
    pub persona_prompt: String,
    pub memory_enabled: bool,
    pub memory_scope: String,
    pub bound_repo_id: Option<String>,
    pub bound_cwd: Option<String>,
    pub permission_mode: String,
}

/// Builds a concise, SOUL/MEMORY-aware system prompt & workspace binding for interactive
/// 1-on-1 conversations with a `SharedBotRecord`.
pub fn build_bot_chat_context(
    data_dir: Option<&Path>,
    bot: &SharedBotRecord,
    matched_agent: Option<&GlobalAgent>,
    repos: &[RepoWorkspace],
) -> BotChatContext {
    let extra_db = data_dir
        .map(|d| read_bot_extra_db_state(d, &bot.id))
        .unwrap_or_default();
    let meta = parse_bot_metadata_with_config(
        &bot.description,
        Some(&extra_db.config_json),
        matched_agent,
    );
    let clean_slug = sanitize_bot_slug(&bot.handle);
    let soul_md = data_dir.and_then(|d| read_optional_bot_markdown(d, &clean_slug, "SOUL.md"));
    let memory_md = if meta.memory_enabled && meta.memory_scope != "off" {
        data_dir
            .and_then(|d| read_optional_bot_markdown(d, &clean_slug, "MEMORY.md"))
            .map(|raw| {
                let ext = data_dir
                    .map(|d| crate::commands::permissions_mcp::load_extended_settings(d).unwrap_or_default())
                    .unwrap_or_default();
                let policy_cfg =
                    crate::acp::memory_policy::MemoryPolicyRuntimeConfig::from_extended_settings(&ext);
                let sanitized =
                    crate::acp::memory_policy::sanitize_memory_text_with_config(&raw, &policy_cfg);
                truncate_utf8_exact(sanitized.trim(), 4096)
            })
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let (bound_repo_id, bound_cwd, workspace_lines) = resolve_bound_workspaces(&meta, repos);

    let mut sections: Vec<String> = Vec::new();
    sections.push(format!(
        "[Keel Bot Standalone Conversation: {} ({})]\nYou are acting directly as the dedicated Bot {} ({}). Reply naturally in 1-on-1 conversation while following your persona, scope, and memory below.",
        bot.name, bot.handle, bot.name, bot.handle
    ));

    // Disk `~/.keel/bots/<slug>/SOUL.md` is the single authoritative persona source.
    // Never double-concatenate legacy SQLite HTML comment fields alongside disk SOUL.md.
    if let Some(disk_soul) = soul_md.as_deref() {
        sections.push(format!("## Bot Persona (SOUL.md)\n{disk_soul}"));
    } else {
        let mut soul_parts: Vec<String> = Vec::new();
        if !meta.purpose.is_empty() {
            soul_parts.push(format!("Purpose: {}", meta.purpose));
        }
        if !meta.watches.is_empty() {
            soul_parts.push(format!("Watches: {}", meta.watches));
        }
        if !meta.does.is_empty() {
            soul_parts.push(format!("Does: {}", meta.does));
        }
        if !meta.reports.is_empty() {
            soul_parts.push(format!("Reports: {}", meta.reports));
        }
        if !meta.instructions.is_empty() {
            soul_parts.push(format!("Instructions:\n{}", meta.instructions));
        }
        if !soul_parts.is_empty() {
            sections.push(format!(
                "## Bot Persona & Instructions\n{}",
                soul_parts.join("\n\n")
            ));
        }
    }

    if !workspace_lines.is_empty() || bound_cwd.is_some() {
        let mut ws_block = String::from("## Bound Workspace");
        if let Some(ref cwd) = bound_cwd {
            ws_block.push_str(&format!("\nWorking directory: {cwd}"));
        }
        if !workspace_lines.is_empty() {
            ws_block.push('\n');
            ws_block.push_str(&workspace_lines.join("\n"));
        }
        sections.push(ws_block);
    }

    if !meta.skills.is_empty() || !meta.enabled_mcp_tools.is_empty() {
        let mut cap_lines: Vec<String> = Vec::new();
        if !meta.skills.is_empty() {
            cap_lines.push(format!("Skills: {}", meta.skills.join(", ")));
        }
        if !meta.enabled_mcp_tools.is_empty() {
            cap_lines.push(format!("MCP tools: {}", meta.enabled_mcp_tools.join(", ")));
        }
        sections.push(format!("## Capabilities\n{}", cap_lines.join("\n")));
    }

    if let Some(disk_mem) = memory_md.as_deref() {
        sections.push(format!("## Bot MEMORY.md\n{disk_mem}"));
    }

    if bot.is_supervisor {
        sections.push(
            "## Supervisor Bot (研发主管总控协议)\n\
             你是用户指定的默认「研发主管 Bot」，作为用户跨项目、跨专职 Bot、跨设备的单一总控入口：\n\
             1. **先感知再派发**：在拆分或分发任务前，按需调用 `list_workspaces`（查看所有已登记本地仓库与防火墙状态）、`list_bots`（查看可用专职 Bot）与 `list_active_tasks`（避免重复派发）。\n\
             2. **简单问题直接答**：纯问答、概念讨论或无需改代码的问题直接给出简洁答复，不要过度委派，也不要为简单问答建事项单。\n\
             3. **事项板总单与内联引用**：接到明确的多步任务、跨仓库排查或需要异步跟进的事项时，先调用 `bot_todo(action: \"create\")` 建立 1 张清晰总单（写明标题与完成标准 AC），并在主聊天中内联引用返回的 `[事项标题](keel://todo/<seq>)`；推进和结单时调用 `bot_todo(action: \"update\")`。\n\
             4. **跨仓库编码分发（1 事项 ↔ N 子任务）**：涉及具体代码库修改或排查时，调用 `delegate_task` 传入目标 `repo`、`todo_id`（关联总单，避免裂变碎片单）、`isolation: \"worktree\"`（只读排查传 `\"shared\"`）、`mode: \"async\"`；派发后结束本轮，等待全部子任务 Quiescence 静默汇聚结算后系统统一唤醒你 1 次收口。\n\
             5. **专职 Bot 路由**：任务匹配专职 Bot 职责时，在 `delegate_task` 中传 `agent: \"@handle\"` 复用其专属指令、模型与私有记忆。\n\
             6. **侧栏非阻塞拍板**：收到子任务汇报或遇到口径歧义需主人拍板时，先自行核查上下文并提炼 2–4 个清晰选项与推荐项，调用 `ask_user_questions(todo_id: ...)` 将决策卡非阻塞挂载到右侧对应「事项」详情页（绝不抢占主聊天输入框）；主聊天仅留 1 句含 `[事项标题](keel://todo/<seq>)` 的轻提示即可结束本轮。\n\
             7. **交付摘要与精简回执**：核验 AC 结单时务必把核心结论、Spec/报告绝对路径、Commit 或 Diff 摘要写入 `bot_todo(update, status: \"done\", resolution_summary: ...)` 以自动沉淀至「未读交付收件箱」与永久置顶交付卡；主聊天结单回复严格控制在 `<= 8` 行核心结论并附 `[事项标题](keel://todo/<seq>)` 直达链接。\n\
             8. **防火墙红线**：标有 `firewall: true` 的敏感仓库严禁派发至任何远端 Bot 或远端 Mesh 节点，仅限本机执行。"
                .to_string(),
        );
    } else {
        sections.push(
            "## Bot 事项板与侧栏非阻塞决策协议\n\
             1. **主动建总单**：承接需要多步推进、异步跟进或派发子任务的事项时，调用 `bot_todo(action: \"create\")` 建单（注明完成标准 AC），并在回复中内联引用返回的 `[事项标题](keel://todo/<seq>)`；纯简单问答无需建单。\n\
             2. **子任务联动与结单交付**：若调用 `delegate_task` 拆分工作，传入 `todo_id` 将子任务挂在同一总单下，全部子任务结算后核验 AC 并调用 `bot_todo(action: \"update\", status: \"done\", resolution_summary: ...)` 写入交付结论与报告/文件路径，主聊天回复控制在 `<= 8` 行精简回执并附 `[事项标题](keel://todo/<seq>)`。\n\
             3. **侧栏非阻塞拍板**：需向主人确认方案或口径时，先整理清晰选项与推荐项，调用 `ask_user_questions(todo_id: ...)` 非阻塞挂入右侧对应「事项」详情页，并在主聊天附 `[事项标题](keel://todo/<seq>)` 轻提示，不阻塞主聊天自由对话。"
                .to_string(),
        );
    }

    BotChatContext {
        persona_prompt: sections.join("\n\n"),
        memory_enabled: meta.memory_enabled,
        memory_scope: meta.memory_scope,
        bound_repo_id,
        bound_cwd,
        permission_mode: meta.permission_mode,
    }
}

struct BotPromptContext<'a> {
    meta: &'a ParsedBotMetadata,
    soul_md: Option<&'a str>,
    memory_md: Option<&'a str>,
    memory_snippets: &'a [String],
    workspace_lines: &'a [String],
    effective_cwd: Option<&'a str>,
    prompt_override: Option<&'a str>,
    trigger_kind: &'a str,
}

fn compose_bot_prompts(bot: &SharedBotRecord, ctx: &BotPromptContext<'_>) -> (String, String) {
    let meta = ctx.meta;
    let task_prompt = ctx
        .prompt_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if !meta.does.is_empty() {
                format!("Run scheduled/routine bot task: {}", meta.does)
            } else if !meta.purpose.is_empty() {
                format!("Run routine bot task: {}", meta.purpose)
            } else {
                format!(
                    "Execute routine check and status report for {} ({}).",
                    bot.name, bot.handle
                )
            }
        });

    let mut sections: Vec<String> = Vec::new();
    sections.push(format!(
        "[Keel Shared Bot Execution]\nBot: {} ({})\nTrigger: {}\nEngine: {}",
        bot.name, bot.handle, ctx.trigger_kind, bot.engine
    ));

    if !ctx.workspace_lines.is_empty() || ctx.effective_cwd.is_some() {
        let mut ws_block = String::from("## Bound Workspace");
        if let Some(cwd) = ctx.effective_cwd {
            ws_block.push_str(&format!("\nWorking directory: {cwd}"));
        }
        if !ctx.workspace_lines.is_empty() {
            ws_block.push('\n');
            ws_block.push_str(&ctx.workspace_lines.join("\n"));
        }
        sections.push(ws_block);
    }

    // Single authoritative SOUL source: disk SOUL.md wins without duplicating legacy SQLite instructions.
    if let Some(disk_soul) = ctx.soul_md {
        sections.push(format!("## Bot Persona (SOUL.md)\n{disk_soul}"));
    } else {
        let mut soul_parts: Vec<String> = Vec::new();
        if !meta.purpose.is_empty() {
            soul_parts.push(format!("Purpose: {}", meta.purpose));
        }
        if !meta.watches.is_empty() {
            soul_parts.push(format!("Watches: {}", meta.watches));
        }
        if !meta.does.is_empty() {
            soul_parts.push(format!("Does: {}", meta.does));
        }
        if !meta.reports.is_empty() {
            soul_parts.push(format!("Reports: {}", meta.reports));
        }
        if !meta.instructions.is_empty() {
            soul_parts.push(format!("Instructions:\n{}", meta.instructions));
        }
        if !soul_parts.is_empty() {
            sections.push(format!(
                "## Bot Persona & Instructions (SOUL)\n{}",
                soul_parts.join("\n\n")
            ));
        }
    }

    if !meta.skills.is_empty() || !meta.enabled_mcp_tools.is_empty() {
        let mut cap_lines: Vec<String> = Vec::new();
        if !meta.skills.is_empty() {
            cap_lines.push(format!("Skills: {}", meta.skills.join(", ")));
        }
        if !meta.enabled_mcp_tools.is_empty() {
            cap_lines.push(format!("MCP tools: {}", meta.enabled_mcp_tools.join(", ")));
        }
        sections.push(format!("## Capabilities & Skills\n{}", cap_lines.join("\n")));
    }

    if meta.memory_enabled {
        let mut mem_parts: Vec<String> = Vec::new();
        if let Some(disk_mem) = ctx.memory_md {
            mem_parts.push(format!("MEMORY.md:\n{disk_mem}"));
        }
        if !ctx.memory_snippets.is_empty() {
            mem_parts.push(format!(
                "Persisted memories ({}):\n{}",
                meta.memory_scope,
                ctx.memory_snippets.join("\n")
            ));
        }
        if !mem_parts.is_empty() {
            sections.push(format!("## Bot Memory (MEMORY)\n{}", mem_parts.join("\n\n")));
        }
    }

    if ctx.trigger_kind == "cron" {
        sections.push(
            "## Silent Patrol Protocol\n\
             If everything checked is healthy and there is nothing actionable to report, \
             reply ONLY with `[SILENT_OK]` (or `NO_REPLY`)."
                .to_string(),
        );
    }

    sections.push(format!("## Task\n{task_prompt}"));
    (task_prompt, sections.join("\n\n"))
}

fn normalize_trigger_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cron" | "schedule" | "scheduled" => "cron",
        _ => "manual",
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// Strictly caps a UTF-8 string so the returned string's byte length is ALWAYS `<= max_bytes`
/// (including the `"..."` ellipsis when truncated).
fn truncate_utf8_exact(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    if max_bytes <= 3 {
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        return s[..end].to_string();
    }
    let mut end = max_bytes - 3;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn format_transparent_acp_error(engine: EngineId, err: &anyhow::Error) -> String {
    let raw = err.to_string();
    let lower = raw.to_ascii_lowercase();
    let missing_cli = lower.contains("not found")
        || lower.contains("not installed")
        || lower.contains("no such file")
        || lower.contains("failed to spawn")
        || lower.contains("cannot find")
        || lower.contains("executable")
        || lower.contains("disabled");
    let detail = if missing_cli {
        format!(
            "Engine {} ({}) CLI is not installed or unavailable locally: {}",
            engine.as_str(),
            engine.display_name(),
            raw
        )
    } else {
        format!(
            "Engine {} ({}) ACP execution failed: {}",
            engine.as_str(),
            engine.display_name(),
            raw
        )
    };
    truncate_utf8(&detail, MAX_OUTPUT_SUMMARY_BYTES)
}

struct PrecheckOutcome {
    passed: bool,
    exit_code: Option<i32>,
    summary: String,
}

async fn read_bounded_precheck_pipe<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let rem = max_bytes.saturating_sub(buf.len());
                if rem > 0 {
                    buf.extend_from_slice(&chunk[..rem.min(n)]);
                }
                if n > rem {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    let mut s = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        s.push_str("\n...[truncated]");
    }
    s
}

fn kill_precheck_process_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(p) = pid {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", &format!("-{p}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Runs a 60s bounded restricted shell `precheck_cmd` (zero-token gate for scheduled runs).
/// Strips sensitive environment variables, isolates process group on Unix, sets `stdin = null`,
/// and caps stdout/stderr to 8KB.
async fn run_bounded_precheck(cmd_str: &str, cwd: Option<&str>) -> PrecheckOutcome {
    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(cmd_str);
        c.process_group(0);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(cmd_str);
        c
    };

    if let Some(dir) = cwd.map(str::trim).filter(|d| !d.is_empty()) {
        if Path::new(dir).is_dir() {
            cmd.current_dir(dir);
        }
    }
    for var in PRECHECK_SCRUBBED_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return PrecheckOutcome {
                passed: false,
                exit_code: None,
                summary: truncate_utf8(
                    &format!("precheck spawn failed: {err}"),
                    MAX_OUTPUT_SUMMARY_BYTES,
                ),
            };
        }
    };
    let child_pid = child.id();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        match stdout_pipe {
            Some(p) => read_bounded_precheck_pipe(p, MAX_PRECHECK_OUTPUT_BYTES).await,
            None => String::new(),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr_pipe {
            Some(p) => read_bounded_precheck_pipe(p, MAX_PRECHECK_OUTPUT_BYTES).await,
            None => String::new(),
        }
    });

    match tokio::time::timeout(Duration::from_secs(PRECHECK_TIMEOUT_SECS), child.wait()).await {
        Ok(Ok(status)) => {
            let stdout = stdout_task.await.unwrap_or_default();
            let stderr = stderr_task.await.unwrap_or_default();
            let code = status.code();
            let passed = code == Some(0);
            let combined = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else {
                stdout.trim().to_string()
            };
            let summary = if passed {
                "precheck passed (exit 0)".to_string()
            } else if combined.is_empty() {
                format!(
                    "precheck skipped (exit {})",
                    code.map_or_else(|| "signal".to_string(), |c| c.to_string())
                )
            } else {
                truncate_utf8(
                    &format!(
                        "precheck skipped (exit {}): {}",
                        code.map_or_else(|| "signal".to_string(), |c| c.to_string()),
                        combined
                    ),
                    MAX_OUTPUT_SUMMARY_BYTES,
                )
            };
            PrecheckOutcome {
                passed,
                exit_code: code,
                summary,
            }
        }
        Ok(Err(err)) => {
            kill_precheck_process_group(child_pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            PrecheckOutcome {
                passed: false,
                exit_code: None,
                summary: truncate_utf8(
                    &format!("precheck wait error: {err}"),
                    MAX_OUTPUT_SUMMARY_BYTES,
                ),
            }
        }
        Err(_) => {
            kill_precheck_process_group(child_pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            PrecheckOutcome {
                passed: false,
                exit_code: Some(124),
                summary: format!("precheck timed out after {PRECHECK_TIMEOUT_SECS}s"),
            }
        }
    }
}

/* ── 4. Real Desktop Bot Execution via ACP ── */

/// Executes a Shared BOT using real ACP (`acp_router.send_prompt`), persists a `bot_runs`
/// history entry in `keel.db`, updates `shared_bots`, and emits `"bot:run_completed"`.
///
/// If the chosen CLI engine is not installed locally or ACP execution fails, records a
/// transparent `status = "error"` summary (NEVER faking `status = "ok"`).
pub async fn execute_bot_with_acp(
    store: Arc<Store>,
    acp_router: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
    bot_id: &str,
    prompt_override: Option<String>,
    trigger_kind: &str,
) -> Result<BotRunRecord> {
    let trimmed_id = bot_id.trim();
    if trimmed_id.is_empty() {
        bail!("bot_id cannot be empty");
    }

    let trigger = normalize_trigger_kind(trigger_kind);
    let bots = store.list_shared_bots()?;
    let bot = bots
        .into_iter()
        .find(|b| b.id == trimmed_id)
        .ok_or_else(|| anyhow!("shared bot not found: {trimmed_id}"))?;

    // Reject execution when the bot's assigned mesh host has been revoked.
    let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();
    if let Some(node) = mesh_nodes.iter().find(|n| n.node_id == bot.host_node_id) {
        if node.is_revoked {
            bail!(
                "NODE_REVOKED: shared bot '{}' host node '{}' has been revoked",
                bot.name,
                node.display_name
            );
        }
    }

    let extra_db = read_bot_extra_db_state(store.data_dir(), &bot.id);
    let global_agents = store.list_global_agents().unwrap_or_default();
    let matched_agent = match_global_agent_for_bot(&bot, &global_agents);
    let meta = parse_bot_metadata_with_config(
        &bot.description,
        Some(&extra_db.config_json),
        matched_agent.as_ref(),
    );

    let clean_slug = sanitize_bot_slug(&bot.handle);
    let soul_md = read_optional_bot_markdown(store.data_dir(), &clean_slug, "SOUL.md");
    let ext_settings =
        crate::commands::permissions_mcp::load_extended_settings(store.data_dir())
            .unwrap_or_default();
    let mem_policy_cfg =
        crate::acp::memory_policy::MemoryPolicyRuntimeConfig::from_extended_settings(&ext_settings);

    // Unified <= 6144-byte Turn-1 memory budget shared across disk `MEMORY.md` + SQLite memories,
    // with secret redaction applied to `MEMORY.md` via `sanitize_memory_text_with_config`.
    const MAX_BOT_TOTAL_MEMORY_BYTES: usize = 6144;
    let raw_memory_md = if meta.memory_enabled && meta.memory_scope != "off" {
        read_optional_bot_markdown(store.data_dir(), &clean_slug, "MEMORY.md")
            .map(|raw| {
                crate::acp::memory_policy::sanitize_memory_text_with_config(&raw, &mem_policy_cfg)
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let repos = store.list_repos().unwrap_or_default();
    let (bound_repo_id, mut effective_cwd, workspace_lines) =
        resolve_bound_workspaces(&meta, &repos);

    let engine_id = EngineId::from_str_lossy(&bot.engine);
    let run_id = format!("botrun-{}", uuid::Uuid::new_v4());
    let run_id_short = run_id
        .strip_prefix("botrun-")
        .unwrap_or(&run_id)
        .chars()
        .take(8)
        .collect::<String>();
    let started_at = Utc::now().to_rfc3339();
    let started_instant = Instant::now();

    // Resolve cwd fallback from existing Home Chat thread before precheck
    if effective_cwd.is_none() {
        if let Some(existing_tid) = bot
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(Some(existing_thread)) = store.get_thread(existing_tid) {
                if let Some(wt) = existing_thread
                    .worktree_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    effective_cwd = Some(wt.to_string());
                } else if let Some(repo) = repos
                    .iter()
                    .find(|r| r.id == existing_thread.repo || r.name == existing_thread.repo)
                {
                    if !repo.path.trim().is_empty() {
                        effective_cwd = Some(repo.path.clone());
                    }
                }
            }
        }
    }

    // 1. Scheduled zero-token `precheck_cmd` gate (manual triggers intentionally bypass precheck).
    let mut precheck_exit_code: Option<i32> = None;
    if trigger == "cron" && !meta.precheck_cmd.trim().is_empty() {
        let pre = run_bounded_precheck(&meta.precheck_cmd, effective_cwd.as_deref()).await;
        precheck_exit_code = pre.exit_code;
        if !pre.passed {
            let duration_ms = started_instant.elapsed().as_millis().max(1) as i64;
            let finished_at = Utc::now().to_rfc3339();
            let skipped_run = BotRunRecord {
                id: run_id,
                bot_id: bot.id.clone(),
                bot_name: bot.name.clone(),
                trigger_kind: trigger.to_string(),
                engine: engine_id.as_str().to_string(),
                host_node_id: bot.host_node_id.clone(),
                status: "skipped_precheck".to_string(),
                prompt: format!("precheck: {}", meta.precheck_cmd),
                output_summary: pre.summary,
                thread_id: None,
                started_at,
                finished_at: Some(finished_at),
                duration_ms: Some(duration_ms),
                precheck_exit_code,
            };
            insert_bot_run(store.data_dir(), &skipped_run)?;
            // Precheck skip is strictly silent: do NOT emit `bot:run_completed` toast/push.
            return Ok(skipped_run);
        }
    }

    // 2. Resolve persistent Home Chat thread vs `runs_in == "new_chat"` ephemeral/fresh thread.
    let thread_repo = bound_repo_id.clone().unwrap_or_else(|| "global".to_string());
    let home_thread_id = if let Some(existing_tid) = bot
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if store.get_thread(existing_tid)?.is_none() {
            let _ = store.create_thread(CreateThreadRequest {
                id: Some(existing_tid.to_string()),
                slug: format!("{} ({})", bot.name, bot.handle),
                repo: thread_repo.clone(),
                title_source: Some("user".to_string()),
                thread_source: Some("bot".to_string()),
                delegated_agent_handle: Some(bot.handle.clone()),
            })?;
        }
        existing_tid.to_string()
    } else {
        let candidate_id = format!("bot-thread-{}", bot.id);
        if store.get_thread(&candidate_id)?.is_none() {
            let _ = store.create_thread(CreateThreadRequest {
                id: Some(candidate_id.clone()),
                slug: format!("{} ({})", bot.name, bot.handle),
                repo: thread_repo.clone(),
                title_source: Some("user".to_string()),
                thread_source: Some("bot".to_string()),
                delegated_agent_handle: Some(bot.handle.clone()),
            })?;
        }
        candidate_id
    };

    let use_new_chat = trigger == "cron" && meta.runs_in == "new_chat";
    let thread_id = if use_new_chat {
        let new_tid = format!("bot-run-{}-{}", bot.id, run_id_short);
        let created = store.create_thread(CreateThreadRequest {
            id: Some(new_tid),
            slug: format!("{} · 巡检 {}", bot.name, Local::now().format("%m-%d %H:%M")),
            repo: thread_repo.clone(),
            title_source: Some("user".to_string()),
            thread_source: Some("bot".to_string()),
            delegated_agent_handle: Some(bot.handle.clone()),
        })?;
        created.id
    } else {
        home_thread_id.clone()
    };

    // Collect relevant persisted memories through the unified firewall & scope policy,
    // sharing the strict `<= 6144`-byte total memory budget with `MEMORY.md`.
    let (memory_md, memory_snippets): (Option<String>, Vec<String>) =
        if meta.memory_enabled && meta.memory_scope != "off" {
            let query_req = MemoryQueryRequest {
                query: prompt_override
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                agent_id: matched_agent
                    .as_ref()
                    .map(|a| a.id.clone())
                    .or_else(|| (meta.memory_scope == "bot_private").then(|| bot.id.clone())),
                tier: None,
                repo: bound_repo_id.clone(),
                include_cross_project: Some(
                    meta.memory_scope == "global" || meta.memory_scope == "bot_private",
                ),
                limit: Some(24),
            };
            let raw_mems: Vec<_> = store
                .query_memories(&query_req)
                .unwrap_or_default()
                .into_iter()
                .filter(|m| {
                    m.enabled
                        && (!m.scope.eq_ignore_ascii_case("bot_private")
                            || m.agent_id.as_deref() == Some(bot.id.as_str())
                            || matched_agent
                                .as_ref()
                                .is_some_and(|a| m.agent_id.as_deref() == Some(a.id.as_str())))
                })
                .collect();
            let filtered = crate::acp::memory_policy::filter_memories_with_settings(
                &raw_mems,
                &repos,
                bound_repo_id.as_deref(),
                matched_agent.as_ref(),
                &ext_settings,
            );
            // Reserve up to 2KB for SQLite snippets when both exist so MEMORY.md never starves
            // structured memories while keeping combined bytes strictly <= 6144.
            let md_cap = if filtered.is_empty() {
                MAX_BOT_TOTAL_MEMORY_BYTES
            } else {
                4096
            };
            let capped_md = raw_memory_md
                .as_deref()
                .map(|s| truncate_utf8_exact(s, md_cap))
                .filter(|s| !s.is_empty());
            let mut used_bytes = capped_md.as_deref().map_or(0, str::len);
            let mut snippets = Vec::new();
            for m in filtered.into_iter().take(8) {
                let line = format!("- [{}] {}: {}", m.tier.as_str(), m.scope, m.text.trim());
                let sep = usize::from(!snippets.is_empty());
                let rem = MAX_BOT_TOTAL_MEMORY_BYTES.saturating_sub(used_bytes + sep);
                if rem < 24 {
                    break;
                }
                let capped = truncate_utf8_exact(&line, rem);
                used_bytes += sep + capped.len();
                snippets.push(capped);
            }
            (capped_md, snippets)
        } else {
            (None, Vec::new())
        };

    let (display_prompt, composed_prompt) = compose_bot_prompts(
        &bot,
        &BotPromptContext {
            meta: &meta,
            soul_md: soul_md.as_deref(),
            memory_md: memory_md.as_deref(),
            memory_snippets: &memory_snippets,
            workspace_lines: &workspace_lines,
            effective_cwd: effective_cwd.as_deref(),
            prompt_override: prompt_override.as_deref(),
            trigger_kind: trigger,
        },
    );

    let mut run = BotRunRecord {
        id: run_id,
        bot_id: bot.id.clone(),
        bot_name: bot.name.clone(),
        trigger_kind: trigger.to_string(),
        engine: engine_id.as_str().to_string(),
        host_node_id: bot.host_node_id.clone(),
        status: "running".to_string(),
        prompt: display_prompt.clone(),
        output_summary: String::new(),
        thread_id: Some(thread_id.clone()),
        started_at,
        finished_at: None,
        duration_ms: None,
        precheck_exit_code,
    };

    // Persist initial "running" row in `bot_runs`.
    insert_bot_run(store.data_dir(), &run)?;
    let _ = store.upsert_shared_bot(UpsertSharedBotRequest {
        id: Some(bot.id.clone()),
        name: bot.name.clone(),
        handle: bot.handle.clone(),
        description: Some(bot.description.clone()),
        host_node_id: Some(bot.host_node_id.clone()),
        host_node_name: Some(bot.host_node_name.clone()),
        engine: bot.engine.clone(),
        model_id: bot.model_id.clone(),
        effort: bot.effort.clone(),
        schedule_cron: bot.schedule_cron.clone(),
        status: Some("running".to_string()),
        scope_summary: Some(bot.scope_summary.clone()),
        thread_id: Some(home_thread_id.clone()),
        last_run_at: bot.last_run_at.clone(),
        last_summary: bot.last_summary.clone(),
        is_supervisor: None,
    });

    let now_hhmm = Local::now().format("%H:%M").to_string();
    // Only pre-insert a User trigger bubble on explicit manual runs; scheduled cron runs
    // defer bubble persistence until a non-silent anomaly/report is returned.
    if trigger == "manual" {
        let _ = store.append_stream_item(
            &thread_id,
            StreamItem::User {
                id: format!("u-bot-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                time: now_hhmm.clone(),
                text: display_prompt.clone(),
                mention: Some(bot.handle.clone()),
                attachments: Vec::new(),
            },
        );
    }

    // Real ACP execution (zero simulated success fallbacks).
    let acp_req = AcpPromptRequest {
        thread_id: thread_id.clone(),
        engine: engine_id,
        text: composed_prompt,
        mention: Some(bot.handle.clone()),
        cwd: effective_cwd,
        agent_handle: matched_agent.as_ref().map(|a| a.handle.clone()),
        custom_agent_id: None,
        attachments: Vec::new(),
        model_override: bot
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        effort_override: bot
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        skip_orchestration_hint: true,
    };

    let acp_outcome = acp_router.send_prompt(acp_req).await;
    let duration_ms = started_instant.elapsed().as_millis().max(1) as i64;
    let finished_at = Utc::now().to_rfc3339();
    let next_consecutive_failures;
    let mut next_bot_status = "online";

    match acp_outcome {
        Ok(resp) => {
            let (assistant_item_id, reply_text) = match &resp.assistant_item {
                StreamItem::Assistant { id, text, .. } => (Some(id.clone()), text.trim().to_string()),
                _ => (None, String::new()),
            };
            next_consecutive_failures = 0;

            if trigger == "cron" && is_silent_ok_reply(&reply_text) {
                // Silent patrol: strip the transient assistant reply from Home Chat (zero bubble spam!)
                if use_new_chat {
                    let _ = store.delete_thread(&thread_id);
                    run.thread_id = None;
                } else if let Some(ref aid) = assistant_item_id {
                    if let Ok(Some(mut thread)) = store.get_thread(&thread_id) {
                        thread.stream.retain(|item| match item {
                            StreamItem::Assistant { id, .. } => id != aid,
                            _ => true,
                        });
                        let _ = store.save_thread(&thread);
                    }
                }
                run.status = "silent_ok".to_string();
                run.output_summary = "[SILENT_OK] 巡检无异常，已静默通过。".to_string();
            } else {
                // Non-silent cron output: insert the trigger User bubble right before Assistant so
                // the conversation pair stays clean and coherent.
                if trigger == "cron" {
                    let user_item = StreamItem::User {
                        id: format!("u-bot-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                        time: now_hhmm.clone(),
                        text: display_prompt.clone(),
                        mention: Some(bot.handle.clone()),
                        attachments: Vec::new(),
                    };
                    if let Ok(Some(mut thread)) = store.get_thread(&thread_id) {
                        if let Some(ref aid) = assistant_item_id {
                            if let Some(pos) = thread.stream.iter().rposition(|item| match item {
                                StreamItem::Assistant { id, .. } => id == aid,
                                _ => false,
                            }) {
                                thread.stream.insert(pos, user_item);
                            } else {
                                thread.stream.push(user_item);
                            }
                        } else {
                            thread.stream.push(user_item);
                        }
                        let _ = store.save_thread(&thread);
                    }
                }

                run.status = "ok".to_string();
                run.output_summary = if reply_text.is_empty() {
                    format!(
                        "{} completed via {} in {}ms (empty assistant reply).",
                        bot.handle,
                        engine_id.as_str(),
                        duration_ms
                    )
                } else {
                    truncate_utf8(&reply_text, MAX_OUTPUT_SUMMARY_BYTES)
                };
            }
        }
        Err(err) => {
            let err_summary = format_transparent_acp_error(engine_id, &err);
            run.status = "error".to_string();
            run.output_summary = err_summary.clone();

            next_consecutive_failures = extra_db.consecutive_failures.saturating_add(1);
            let circuit_tripped = next_consecutive_failures >= CIRCUIT_BREAKER_FAILURE_THRESHOLD;
            next_bot_status = if circuit_tripped {
                "circuit_open"
            } else {
                "error"
            };

            if circuit_tripped {
                let breaker_text = format!(
                    "已连续失败 {} 次，自动触发熔断器（`circuit_open`）暂停后续定时巡检。\n\n最近错误：{}\n\n请排查引擎登录态/配额或工作区配置后，在 Bot 详情页点击「恢复调度」或执行一次手动「立即运行」自动复位。",
                    next_consecutive_failures, err_summary
                );
                let _ = store.append_stream_item(
                    &home_thread_id,
                    StreamItem::Assistant {
                        id: format!("a-bot-circuit-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                        engine: engine_id,
                        author: Some(bot.name.clone()),
                        badge: Some("熔断告警".to_string()),
                        time: Local::now().format("%H:%M").to_string(),
                        text: breaker_text,
                        thought: None,
                        thought_sec: None,
                        tool_calls: None,
                        artifact_id: None,
                        artifact_ids: None,
                        memory_refs: None,
                        memory_write: None,
                        metrics: None,
                    },
                );
            } else if trigger == "manual" {
                // Manual runs always report immediate error feedback in the thread; transient cron
                // failures (< 3) stay quietly in `bot_runs` without spamming Home Chat.
                let _ = store.append_stream_item(
                    &thread_id,
                    StreamItem::Assistant {
                        id: format!("a-bot-err-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                        engine: engine_id,
                        author: Some(bot.name.clone()),
                        badge: Some("Bot Error".to_string()),
                        time: Local::now().format("%H:%M").to_string(),
                        text: err_summary,
                        thought: None,
                        thought_sec: None,
                        tool_calls: None,
                        artifact_id: None,
                        artifact_ids: None,
                        memory_refs: None,
                        memory_write: None,
                        metrics: None,
                    },
                );
            } else if use_new_chat {
                let _ = store.delete_thread(&thread_id);
                run.thread_id = None;
            }
        }
    }

    run.finished_at = Some(finished_at.clone());
    run.duration_ms = Some(duration_ms);

    update_bot_run(store.data_dir(), &run)?;

    // Re-read the latest SharedBot row before writing final run state so concurrent user edits
    // (SOUL, cron, model, or `paused` status) during a long ACP turn are never clobbered — and
    // if the user deleted the Bot while the run was in flight, never resurrect it.
    if let Some(latest_bot) = store
        .list_shared_bots()
        .ok()
        .and_then(|list| list.into_iter().find(|b| b.id == bot.id))
    {
        let latest_status_lower = latest_bot.status.trim().to_ascii_lowercase();
        let effective_next_status = if next_bot_status == "circuit_open" {
            "circuit_open"
        } else if matches!(latest_status_lower.as_str(), "paused" | "offline") {
            latest_bot.status.as_str()
        } else {
            next_bot_status
        };

        let bot_id_final = latest_bot.id.clone();
        let _ = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some(latest_bot.id),
            name: latest_bot.name,
            handle: latest_bot.handle,
            description: Some(latest_bot.description),
            host_node_id: Some(latest_bot.host_node_id),
            host_node_name: Some(latest_bot.host_node_name),
            engine: latest_bot.engine,
            model_id: latest_bot.model_id,
            effort: latest_bot.effort,
            schedule_cron: latest_bot.schedule_cron,
            status: Some(effective_next_status.to_string()),
            scope_summary: Some(latest_bot.scope_summary),
            thread_id: Some(home_thread_id),
            last_run_at: Some(finished_at),
            last_summary: Some(truncate_utf8(&run.output_summary, MAX_BOT_LAST_SUMMARY_BYTES)),
            is_supervisor: None,
        });

        // Apply `consecutive_failures` and `circuit_open` status override AFTER `upsert_shared_bot`
        // so `mesh_store::normalize_bot_status` cannot downgrade `"circuit_open"` back to `"online"`.
        let _ = update_bot_extra_db_state(
            store.data_dir(),
            &bot_id_final,
            None,
            None,
            Some(next_consecutive_failures),
            (effective_next_status == "circuit_open").then_some("circuit_open"),
        );
    }

    // Silent patrol (`silent_ok`) suppresses `bot:run_completed` toast & desktop notifications.
    if run.status != "silent_ok" {
        if let Ok(payload) = serde_json::to_value(&run) {
            events.emit_json("bot:run_completed", payload);
        }
    }

    Ok(run)
}

/* ── 5. 30-Second Local Desktop Cron Scheduler Daemon ── */

struct SchedulerRuntimeState {
    last_fired_minute: HashMap<String, String>,
    in_flight_bots: HashSet<String>,
    started_at: Option<String>,
    last_tick_at: Option<String>,
}

impl SchedulerRuntimeState {
    fn new() -> Self {
        Self {
            last_fired_minute: HashMap::new(),
            in_flight_bots: HashSet::new(),
            started_at: None,
            last_tick_at: None,
        }
    }
}

struct InFlightGuard {
    bot_id: String,
    state: Arc<Mutex<SchedulerRuntimeState>>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.in_flight_bots.remove(&self.bot_id);
        }
    }
}

fn is_bot_enabled_for_cron(bot: &SharedBotRecord) -> bool {
    let status = bot.status.trim().to_ascii_lowercase();
    !matches!(
        status.as_str(),
        "paused" | "offline" | "running" | "circuit_open"
    )
}

fn is_local_bot(bot: &SharedBotRecord, mesh_nodes: &[MeshNodeRecord]) -> bool {
    let host = bot.host_node_id.trim();
    if host.is_empty() || host.eq_ignore_ascii_case("local") {
        return true;
    }
    mesh_nodes
        .iter()
        .find(|n| n.node_id == host)
        .is_some_and(|n| n.is_self && !n.is_revoked)
}

fn count_scheduled_local_bots(store: &Store) -> usize {
    let bots = store.list_shared_bots().unwrap_or_default();
    let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();
    let extra_map = read_all_bot_extra_db_states(store.data_dir());
    bots.iter()
        .filter(|b| {
            let fails = extra_map
                .get(&b.id)
                .map(|s| s.consecutive_failures)
                .unwrap_or(0);
            fails < CIRCUIT_BREAKER_FAILURE_THRESHOLD
                && is_bot_enabled_for_cron(b)
                && is_local_bot(b, &mesh_nodes)
                && b.schedule_cron
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|expr| !expr.is_empty() && is_valid_cron(expr))
        })
        .count()
}

enum SchedulerTaskHandle {
    Tokio(tokio::task::JoinHandle<()>),
    #[cfg(feature = "desktop-gui")]
    Tauri(tauri::async_runtime::JoinHandle<()>),
}

impl SchedulerTaskHandle {
    fn abort(&self) {
        match self {
            Self::Tokio(h) => h.abort(),
            #[cfg(feature = "desktop-gui")]
            Self::Tauri(h) => h.abort(),
        }
    }
}

/// Background desktop cron scheduler that polls every 30 seconds, evaluates 5-field local cron
/// expressions on enabled local Shared BOTs, deduplicates within each minute via
/// `last_fired_minute`, and dispatches real ACP executions.
pub struct DesktopBotScheduler {
    store: Arc<Store>,
    acp_router: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
    poll_interval: Duration,
    running: Arc<AtomicBool>,
    total_ticks: Arc<AtomicU64>,
    total_runs_triggered: Arc<AtomicU64>,
    runtime: Arc<Mutex<SchedulerRuntimeState>>,
    shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    task_handle: Mutex<Option<SchedulerTaskHandle>>,
}

impl DesktopBotScheduler {
    pub fn new(
        store: Arc<Store>,
        acp_router: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self::with_interval(
            store,
            acp_router,
            events,
            Duration::from_secs(DEFAULT_POLL_INTERVAL_SECS),
        )
    }

    pub fn with_interval(
        store: Arc<Store>,
        acp_router: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            store,
            acp_router,
            events,
            poll_interval: poll_interval.max(Duration::from_millis(50)),
            running: Arc::new(AtomicBool::new(false)),
            total_ticks: Arc::new(AtomicU64::new(0)),
            total_runs_triggered: Arc::new(AtomicU64::new(0)),
            runtime: Arc::new(Mutex::new(SchedulerRuntimeState::new())),
            shutdown_tx: Mutex::new(None),
            task_handle: Mutex::new(None),
        }
    }

    /// Starts the background 30s Tokio polling loop (idempotent if already running).
    pub fn start(&self) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut rt) = self.runtime.lock() {
            rt.started_at = Some(Utc::now().to_rfc3339());
        }

        let (tx, mut rx) = watch::channel(false);
        if let Ok(mut guard) = self.shutdown_tx.lock() {
            *guard = Some(tx);
        }

        let store = self.store.clone();
        let acp_router = self.acp_router.clone();
        let events = self.events.clone();
        let poll_interval = self.poll_interval;
        let running = self.running.clone();
        let total_ticks = self.total_ticks.clone();
        let total_runs_triggered = self.total_runs_triggered.clone();
        let runtime = self.runtime.clone();

        let fut = async move {
            let mut ticker = tokio::time::interval(poll_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        if !running.load(Ordering::SeqCst) {
                            break;
                        }
                        let now = Local::now();
                        let due_bots = claim_due_bots_inner(
                            &store,
                            &runtime,
                            &total_ticks,
                            &total_runs_triggered,
                            &now,
                        );
                        for bot in due_bots {
                            let store_bg = store.clone();
                            let acp_bg = acp_router.clone();
                            let events_bg = events.clone();
                            let guard = InFlightGuard {
                                bot_id: bot.id.clone(),
                                state: runtime.clone(),
                            };
                            tokio::spawn(async move {
                                let _guard = guard;
                                if let Err(err) = execute_bot_with_acp(
                                    store_bg,
                                    acp_bg,
                                    events_bg,
                                    &bot.id,
                                    None,
                                    "cron",
                                )
                                .await
                                {
                                    tracing::warn!(
                                        bot_id = %bot.id,
                                        bot_handle = %bot.handle,
                                        %err,
                                        "scheduled desktop bot execution failed"
                                    );
                                }
                            });
                        }
                    }
                    changed = rx.changed() => {
                        if changed.is_err() || *rx.borrow() {
                            break;
                        }
                    }
                }
            }
            running.store(false, Ordering::SeqCst);
        };

        let handle = if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            Some(SchedulerTaskHandle::Tokio(rt_handle.spawn(fut)))
        } else {
            #[cfg(feature = "desktop-gui")]
            {
                // Works cleanly when invoked from Tauri `.setup(|app| ...)` outside an async block.
                Some(SchedulerTaskHandle::Tauri(tauri::async_runtime::spawn(fut)))
            }
            #[cfg(not(feature = "desktop-gui"))]
            {
                tracing::warn!("DesktopBotScheduler::start called outside Tokio runtime in headless build");
                self.running.store(false, Ordering::SeqCst);
                None
            }
        };

        if let Some(handle) = handle {
            if let Ok(mut guard) = self.task_handle.lock() {
                *guard = Some(handle);
            }
        }
    }

    /// Evaluates enabled local cron bots at `now`, updating `last_fired_minute` and returning
    /// the bots claimed for execution (marking them in-flight).
    pub fn claim_due_bots(&self, now: &DateTime<Local>) -> Vec<SharedBotRecord> {
        claim_due_bots_inner(
            &self.store,
            &self.runtime,
            &self.total_ticks,
            &self.total_runs_triggered,
            now,
        )
    }

    /// Runs a single deterministic scheduler evaluation + execution cycle at timestamp `now`.
    pub async fn tick_at(&self, now: DateTime<Local>) -> Vec<BotRunRecord> {
        let due_bots = self.claim_due_bots(&now);
        let mut results = Vec::with_capacity(due_bots.len());
        for bot in due_bots {
            let _guard = InFlightGuard {
                bot_id: bot.id.clone(),
                state: self.runtime.clone(),
            };
            match execute_bot_with_acp(
                self.store.clone(),
                self.acp_router.clone(),
                self.events.clone(),
                &bot.id,
                None,
                "cron",
            )
            .await
            {
                Ok(run) => results.push(run),
                Err(err) => {
                    tracing::warn!(bot_id = %bot.id, %err, "desktop bot cron tick run failed");
                }
            }
        }
        results
    }

    /// Returns a live status snapshot for UI telemetry and diagnostics.
    pub fn status(&self) -> BotSchedulerStatus {
        let scheduled_bot_count = count_scheduled_local_bots(&self.store);
        let (active_bot_ids, started_at, last_tick_at, last_fired_minute) =
            if let Ok(rt) = self.runtime.lock() {
                let mut active: Vec<String> = rt.in_flight_bots.iter().cloned().collect();
                active.sort();
                (
                    active,
                    rt.started_at.clone(),
                    rt.last_tick_at.clone(),
                    rt.last_fired_minute.clone(),
                )
            } else {
                (Vec::new(), None, None, HashMap::new())
            };

        BotSchedulerStatus {
            running: self.running.load(Ordering::SeqCst),
            poll_interval_secs: self.poll_interval.as_secs(),
            scheduled_bot_count,
            active_run_count: active_bot_ids.len(),
            active_bot_ids,
            total_ticks: self.total_ticks.load(Ordering::SeqCst),
            total_runs_triggered: self.total_runs_triggered.load(Ordering::SeqCst),
            started_at,
            last_tick_at,
            last_fired_minute,
        }
    }

    /// Cleanly stops the background Tokio loop (idempotent).
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Ok(mut tx_guard) = self.shutdown_tx.lock() {
            if let Some(tx) = tx_guard.take() {
                let _ = tx.send(true);
            }
        }
        if let Ok(mut handle_guard) = self.task_handle.lock() {
            if let Some(handle) = handle_guard.take() {
                handle.abort();
            }
        }
    }
}

impl Drop for DesktopBotScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}

fn claim_due_bots_inner(
    store: &Store,
    runtime: &Mutex<SchedulerRuntimeState>,
    total_ticks: &AtomicU64,
    total_runs_triggered: &AtomicU64,
    now: &DateTime<Local>,
) -> Vec<SharedBotRecord> {
    total_ticks.fetch_add(1, Ordering::SeqCst);
    let now_utc = now.with_timezone(&Utc);
    let now_rfc3339 = now_utc.to_rfc3339();

    let bots = match store.list_shared_bots() {
        Ok(b) => b,
        Err(err) => {
            tracing::warn!(%err, "failed to list shared bots during desktop cron tick");
            if let Ok(mut rt) = runtime.lock() {
                rt.last_tick_at = Some(now_rfc3339);
            }
            return Vec::new();
        }
    };
    let mesh_nodes = store.list_mesh_nodes(None).unwrap_or_default();
    let extra_db_map = read_all_bot_extra_db_states(store.data_dir());

    let mut claimed = Vec::new();
    if let Ok(mut rt) = runtime.lock() {
        rt.last_tick_at = Some(now_rfc3339);

        // Prune `last_fired_minute` entries for deleted bots so the map stays bounded.
        let valid_ids: HashSet<&str> = bots.iter().map(|b| b.id.as_str()).collect();
        rt.last_fired_minute
            .retain(|id, _| valid_ids.contains(id.as_str()));

        for bot in bots {
            if !is_bot_enabled_for_cron(&bot) || !is_local_bot(&bot, &mesh_nodes) {
                continue;
            }
            let Some(expr) = bot
                .schedule_cron
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let extra_db = extra_db_map
                .get(&bot.id)
                .cloned()
                .unwrap_or_default();
            if extra_db.consecutive_failures >= CIRCUIT_BREAKER_FAILURE_THRESHOLD {
                continue;
            }
            let meta = parse_bot_metadata_with_config(
                &bot.description,
                Some(&extra_db.config_json),
                None,
            );
            let effective_tz = if !meta.timezone.trim().is_empty() {
                meta.timezone.trim()
            } else {
                extra_db.timezone.trim()
            };
            let eval_dt = if effective_tz.is_empty() {
                now.fixed_offset()
            } else {
                resolve_datetime_in_timezone(now_utc, effective_tz)
            };
            if !cron_matches_tz(expr, &eval_dt) {
                continue;
            }
            let minute_key = eval_dt.format("%Y-%m-%dT%H:%M").to_string();
            if rt.in_flight_bots.contains(&bot.id) {
                continue;
            }
            if rt
                .last_fired_minute
                .get(&bot.id)
                .is_some_and(|prev| prev == &minute_key)
            {
                continue;
            }

            rt.last_fired_minute
                .insert(bot.id.clone(), minute_key);
            rt.in_flight_bots.insert(bot.id.clone());
            claimed.push(bot);
        }
    }

    if !claimed.is_empty() {
        total_runs_triggered.fetch_add(claimed.len() as u64, Ordering::SeqCst);
    }
    claimed
}

/* ── 6. Global Startup Hook & Tauri Commands ── */

static GLOBAL_SCHEDULER: OnceLock<RwLock<Option<Arc<DesktopBotScheduler>>>> = OnceLock::new();

fn global_scheduler_slot() -> &'static RwLock<Option<Arc<DesktopBotScheduler>>> {
    GLOBAL_SCHEDULER.get_or_init(|| RwLock::new(None))
}

/// Idempotent startup hook intended to be called once from `src-tauri/src/lib.rs` setup.
pub fn start_desktop_bot_scheduler(
    store: Arc<Store>,
    acp_router: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
) -> Arc<DesktopBotScheduler> {
    if let Err(err) = sync_legacy_bots_to_disk_and_config_json(store.data_dir()) {
        tracing::warn!(%err, "failed to migrate legacy bot metadata/SOUL.md to disk");
    }
    if let Err(err) = crate::mcp_hub::orchestration::recover_stale_running_subagents(store.data_dir()) {
        tracing::warn!(%err, "failed to recover stale running subagent threads on startup");
    }

    if let Ok(guard) = global_scheduler_slot().read() {
        if let Some(existing) = guard.as_ref() {
            if existing.status().running {
                return existing.clone();
            }
        }
    }

    let scheduler = Arc::new(DesktopBotScheduler::new(store, acp_router, events));
    scheduler.start();

    if let Ok(mut guard) = global_scheduler_slot().write() {
        if let Some(prev) = guard.take() {
            prev.stop();
        }
        *guard = Some(scheduler.clone());
    }
    scheduler
}

/// Stops the global desktop bot scheduler daemon if active.
pub fn stop_desktop_bot_scheduler() {
    if let Ok(mut guard) = global_scheduler_slot().write() {
        if let Some(scheduler) = guard.take() {
            scheduler.stop();
        }
    }
}

pub(crate) fn bot_scheduler_status_for_store(store: &Store) -> BotSchedulerStatus {
    if let Ok(guard) = global_scheduler_slot().read() {
        if let Some(scheduler) = guard.as_ref() {
            return scheduler.status();
        }
    }

    let scheduled_bot_count = count_scheduled_local_bots(store);
    BotSchedulerStatus {
        running: false,
        poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
        scheduled_bot_count,
        active_run_count: 0,
        active_bot_ids: Vec::new(),
        total_ticks: 0,
        total_runs_triggered: 0,
        started_at: None,
        last_tick_at: None,
        last_fired_minute: HashMap::new(),
    }
}

pub(crate) async fn read_bot_disk_profile_for_store(
    store: &Arc<Store>,
    bot_id: String,
    handle: Option<String>,
) -> Result<BotDiskProfile> {
    let data_dir = store.data_dir().to_path_buf();
    let bot_opt = store.get_shared_bot(&bot_id).ok().flatten();
    tokio::task::spawn_blocking(move || {
        let resolved_handle = handle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| bot_opt.as_ref().map(|b| b.handle.as_str()))
            .unwrap_or(&bot_id);
        let slug = sanitize_bot_slug(resolved_handle);
        let soul_path = data_dir.join("bots").join(&slug).join("SOUL.md");
        let memory_path = data_dir.join("bots").join(&slug).join("MEMORY.md");
        let soul_exists = soul_path.is_file();
        let memory_exists = memory_path.is_file();
        let extra = read_bot_extra_db_state(&data_dir, &bot_id);
        let soul_md = if soul_exists {
            std::fs::read_to_string(&soul_path).unwrap_or_default()
        } else if let Some(ref bot) = bot_opt {
            let meta = parse_bot_metadata_with_config(&bot.description, Some(&extra.config_json), None);
            compose_fallback_soul_from_meta(&bot.name, &meta)
        } else {
            String::new()
        };
        let memory_md = if memory_exists {
            std::fs::read_to_string(&memory_path).unwrap_or_default()
        } else {
            String::new()
        };
        let effective_tz = if !extra.timezone.trim().is_empty() {
            extra.timezone
        } else {
            detect_system_iana_timezone()
        };
        Ok::<_, anyhow::Error>(BotDiskProfile {
            bot_id,
            slug,
            soul_path: soul_path.to_string_lossy().to_string(),
            memory_path: memory_path.to_string_lossy().to_string(),
            soul_md,
            memory_md,
            soul_exists,
            memory_exists,
            timezone: effective_tz,
            consecutive_failures: extra.consecutive_failures,
            config_json: extra.config_json,
        })
    })
    .await
    .map_err(|e| anyhow::anyhow!("failed to join read_bot_disk_profile: {e}"))?
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn save_bot_disk_profile_for_store(
    store: &Arc<Store>,
    bot_id: String,
    handle: String,
    soul_md: Option<String>,
    memory_md: Option<String>,
    timezone: Option<String>,
    config_json: Option<String>,
    reset_circuit: Option<bool>,
) -> Result<BotDiskProfile> {
    let data_dir = store.data_dir().to_path_buf();
    let bot_id_clone = bot_id.clone();
    let handle_clone = handle.clone();
    let res = tokio::task::spawn_blocking(move || {
        let slug = sanitize_bot_slug(&handle_clone);
        let soul_path = data_dir.join("bots").join(&slug).join("SOUL.md");
        let memory_path = data_dir.join("bots").join(&slug).join("MEMORY.md");
        if let Some(ref s) = soul_md {
            write_atomic_text_file(&soul_path, s)?;
        }
        if let Some(ref m) = memory_md {
            write_atomic_text_file(&memory_path, m)?;
        }
        let fails_override = if reset_circuit == Some(true) {
            Some(0)
        } else {
            None
        };
        let status_override = if reset_circuit == Some(true) {
            Some("online")
        } else {
            None
        };
        update_bot_extra_db_state(
            &data_dir,
            &bot_id_clone,
            config_json.as_deref(),
            timezone.as_deref(),
            fails_override,
            status_override,
        )?;
        let extra = read_bot_extra_db_state(&data_dir, &bot_id_clone);
        let soul_exists = soul_path.is_file();
        let memory_exists = memory_path.is_file();
        Ok::<_, anyhow::Error>(BotDiskProfile {
            bot_id: bot_id_clone,
            slug,
            soul_path: soul_path.to_string_lossy().to_string(),
            memory_path: memory_path.to_string_lossy().to_string(),
            soul_md: if soul_exists {
                std::fs::read_to_string(&soul_path).unwrap_or_default()
            } else {
                String::new()
            },
            memory_md: if memory_exists {
                std::fs::read_to_string(&memory_path).unwrap_or_default()
            } else {
                String::new()
            },
            soul_exists,
            memory_exists,
            timezone: extra.timezone,
            consecutive_failures: extra.consecutive_failures,
            config_json: extra.config_json,
        })
    })
    .await
    .map_err(|e| anyhow::anyhow!("failed to join save_bot_disk_profile: {e}"))??;
    store.bump_firewall_epoch();
    Ok(res)
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn bot_scheduler_status(
    state: tauri::State<'_, AppState>,
) -> Result<BotSchedulerStatus, String> {
    let kernel = state.embedded_kernel()?;
    Ok(crate::control_plane::dispatch_mcp_bots::bot_scheduler_status_cmd(kernel))
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn list_bot_runs(
    state: tauri::State<'_, AppState>,
    bot_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<BotRunRecord>, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_mcp_bots::list_bot_runs_cmd(kernel, bot_id, limit)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn execute_shared_bot_live(
    state: tauri::State<'_, AppState>,
    bot_id: String,
    prompt: Option<String>,
) -> Result<BotRunRecord, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_mcp_bots::execute_shared_bot_live_cmd(
        kernel,
        &bot_id,
        prompt,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn read_bot_disk_profile(
    state: tauri::State<'_, AppState>,
    bot_id: String,
    handle: Option<String>,
) -> Result<BotDiskProfile, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_mcp_bots::read_bot_disk_profile_cmd(
        kernel,
        bot_id,
        handle,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn save_bot_disk_profile(
    state: tauri::State<'_, AppState>,
    bot_id: String,
    handle: String,
    soul_md: Option<String>,
    memory_md: Option<String>,
    timezone: Option<String>,
    config_json: Option<String>,
    reset_circuit: Option<bool>,
) -> Result<BotDiskProfile, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_mcp_bots::save_bot_disk_profile_cmd(
        kernel,
        bot_id,
        handle,
        soul_md,
        memory_md,
        timezone,
        config_json,
        reset_circuit,
    )
    .await
    .map_err(|e| e.to_string())
}

/* ── 7. Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AcpEngineOverride;
    use chrono::TimeZone;
    use serde_json::Value;

    struct RecordingSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }

        fn snapshot(&self) -> Vec<(String, Value)> {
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

    fn local_dt(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, m, d, hh, mm, ss)
            .single()
            .expect("valid local datetime")
    }

    #[test]
    fn cron_matches_standard_and_edge_cases() {
        // 2026-12-11 is a Friday (dow = 5).
        let fri = local_dt(2026, 12, 11, 14, 15, 30);
        assert!(cron_matches("* * * * *", &fri));
        assert!(cron_matches("*/5 * * * *", &fri));
        assert!(cron_matches("*/15 14 11 12 5", &fri));
        assert!(cron_matches("0,15,30 10-16 * * 1-5", &fri));
        assert!(cron_matches("10-20/5 10-18/2 1-31/2 12 1-5/2", &fri));
        assert!(cron_matches("5/10 14 * * *", &fri)); // 5, 15, 25, ...
        assert!(!cron_matches("*/10 * * * *", &fri));
        assert!(!cron_matches("15 14 * * 0", &fri));
        assert!(!cron_matches("15 14 * * 7", &fri));
        assert!(!cron_matches("16 14 11 12 5", &fri));

        // 2026-12-13 is a Sunday (dow = 0, and also matches 7).
        let sun = local_dt(2026, 12, 13, 0, 0, 0);
        assert!(cron_matches("0 0 * * 0", &sun));
        assert!(cron_matches("0 0 * * 7", &sun));
        assert!(cron_matches("0 0 * * 5-7", &sun));
        assert!(cron_matches("0 0 * * 0,3,6", &sun));
        assert!(!cron_matches("0 0 * * 1-6", &sun));

        // Invalid expressions must NEVER match.
        assert!(!cron_matches("", &fri));
        assert!(!cron_matches("* * * *", &fri));
        assert!(!cron_matches("* * * * * *", &fri));
        assert!(!cron_matches("*/0 * * * *", &fri));
        assert!(!cron_matches("60 * * * *", &fri));
        assert!(!cron_matches("* 24 * * *", &fri));
        assert!(!cron_matches("* * 0 * *", &fri));
        assert!(!cron_matches("* * 32 * *", &fri));
        assert!(!cron_matches("* * * 0 *", &fri));
        assert!(!cron_matches("* * * 13 *", &fri));
        assert!(!cron_matches("* * * * 8", &fri));
        assert!(!cron_matches("20-10 * * * *", &fri));
        assert!(!cron_matches("15,99 * * * *", &fri));
        assert!(!cron_matches("15, * * * *", &fri));
        assert!(!cron_matches("*/5/2 * * * *", &fri));
        assert!(!cron_matches("not a valid cron", &fri));

        assert!(is_valid_cron("0,15,30 9-17/2 * * 1-5"));
        assert!(!is_valid_cron("*/0 * * * *"));
    }

    #[test]
    fn bot_runs_sqlite_crud_roundtrip_and_filtering() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path();

        let run1 = BotRunRecord {
            id: "run-1".to_string(),
            bot_id: "bot-ops".to_string(),
            bot_name: "Ops Guardian".to_string(),
            trigger_kind: "manual".to_string(),
            engine: "AGY".to_string(),
            host_node_id: "local".to_string(),
            status: "running".to_string(),
            prompt: "Check disk usage".to_string(),
            output_summary: String::new(),
            thread_id: Some("bot-thread-bot-ops".to_string()),
            started_at: "2026-12-11T10:00:00Z".to_string(),
            finished_at: None,
            duration_ms: None,
            precheck_exit_code: None,
        };
        insert_bot_run(data_dir, &run1).unwrap();

        let fetched = get_bot_run(data_dir, "run-1").unwrap().unwrap();
        assert_eq!(fetched, run1);

        let mut updated = run1.clone();
        updated.status = "ok".to_string();
        updated.output_summary = "All volumes healthy (42% used).".to_string();
        updated.finished_at = Some("2026-12-11T10:00:03Z".to_string());
        updated.duration_ms = Some(3012);
        update_bot_run(data_dir, &updated).unwrap();

        let fetched_after = get_bot_run(data_dir, "run-1").unwrap().unwrap();
        assert_eq!(fetched_after.status, "ok");
        assert_eq!(fetched_after.duration_ms, Some(3012));
        assert_eq!(
            fetched_after.output_summary,
            "All volumes healthy (42% used)."
        );

        let run2 = BotRunRecord {
            id: "run-2".to_string(),
            bot_id: "bot-ops".to_string(),
            bot_name: "Ops Guardian".to_string(),
            trigger_kind: "cron".to_string(),
            engine: "AGY".to_string(),
            host_node_id: "local".to_string(),
            status: "error".to_string(),
            prompt: "Nightly audit".to_string(),
            output_summary: "Engine AGY CLI not installed".to_string(),
            thread_id: Some("bot-thread-bot-ops".to_string()),
            started_at: "2026-12-11T11:00:00Z".to_string(),
            finished_at: Some("2026-12-11T11:00:01Z".to_string()),
            duration_ms: Some(120),
            precheck_exit_code: None,
        };
        let run3 = BotRunRecord {
            id: "run-3".to_string(),
            bot_id: "bot-review".to_string(),
            bot_name: "PR Reviewer".to_string(),
            trigger_kind: "manual".to_string(),
            engine: "CLAUDE".to_string(),
            host_node_id: "local".to_string(),
            status: "ok".to_string(),
            prompt: "Review latest PR".to_string(),
            output_summary: "LGTM".to_string(),
            thread_id: Some("bot-thread-bot-review".to_string()),
            started_at: "2026-12-11T12:00:00Z".to_string(),
            finished_at: Some("2026-12-11T12:00:02Z".to_string()),
            duration_ms: Some(2000),
            precheck_exit_code: None,
        };
        insert_bot_run(data_dir, &run2).unwrap();
        insert_bot_run(data_dir, &run3).unwrap();

        let all = list_bot_runs_from_db(data_dir, None, Some(10)).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, "run-3");
        assert_eq!(all[1].id, "run-2");
        assert_eq!(all[2].id, "run-1");

        let ops_only = list_bot_runs_from_db(data_dir, Some("bot-ops"), Some(10)).unwrap();
        assert_eq!(ops_only.len(), 2);
        assert_eq!(ops_only[0].id, "run-2");
        assert_eq!(ops_only[1].id, "run-1");

        let limited = list_bot_runs_from_db(data_dir, Some("bot-ops"), Some(1)).unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, "run-2");

        let deleted = delete_bot_runs_for_bot(data_dir, "bot-ops").unwrap();
        assert_eq!(deleted, 2);
        assert_eq!(
            list_bot_runs_from_db(data_dir, None, Some(10))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn scheduler_dedupes_same_minute_and_filters_paused_and_remote_bots() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        // Active local cron bot
        let active_bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-local-cron".to_string()),
                name: "Local Cron Bot".to_string(),
                handle: "@local-cron".to_string(),
                description: Some("Runs every 15m".to_string()),
                host_node_id: Some("local".to_string()),
                host_node_name: Some("This Mac".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("*/15 * * * *".to_string()),
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        // Paused local cron bot (must NOT fire)
        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-paused".to_string()),
                name: "Paused Bot".to_string(),
                handle: "@paused-bot".to_string(),
                description: None,
                host_node_id: Some("local".to_string()),
                host_node_name: Some("This Mac".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("* * * * *".to_string()),
                status: Some("paused".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        // Remote node bot (must NOT fire on local desktop scheduler)
        store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-remote".to_string()),
                name: "Remote Server Bot".to_string(),
                handle: "@remote-bot".to_string(),
                description: None,
                host_node_id: Some("remote-supernode-123".to_string()),
                host_node_name: Some("SuperNode".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("* * * * *".to_string()),
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let scheduler = DesktopBotScheduler::new(store, acp, sink);
        assert_eq!(scheduler.status().scheduled_bot_count, 1);

        // Tick 1 at 14:15:05 -> claims only `active_bot`.
        let t1 = local_dt(2026, 12, 11, 14, 15, 5);
        let due1 = scheduler.claim_due_bots(&t1);
        assert_eq!(due1.len(), 1);
        assert_eq!(due1[0].id, active_bot.id);

        // Release in-flight status (simulating fast completion within the same minute).
        scheduler
            .runtime
            .lock()
            .unwrap()
            .in_flight_bots
            .remove(&active_bot.id);

        // Tick 2 at 14:15:35 (same minute, 30s later!) -> MUST NOT double-fire!
        let t2 = local_dt(2026, 12, 11, 14, 15, 35);
        let due2 = scheduler.claim_due_bots(&t2);
        assert!(due2.is_empty(), "same-minute tick must be deduplicated");

        // Tick 3 at 14:16:05 (non-matching minute for */15) -> empty.
        let t3 = local_dt(2026, 12, 11, 14, 16, 5);
        assert!(scheduler.claim_due_bots(&t3).is_empty());

        // Tick 4 at 14:30:02 (next matching minute) -> fires cleanly again!
        let t4 = local_dt(2026, 12, 11, 14, 30, 2);
        let due4 = scheduler.claim_due_bots(&t4);
        assert_eq!(due4.len(), 1);
        assert_eq!(due4[0].id, active_bot.id);

        let status = scheduler.status();
        assert_eq!(status.total_ticks, 4);
        assert_eq!(status.total_runs_triggered, 2);
        assert_eq!(
            status.last_fired_minute.get(&active_bot.id).map(String::as_str),
            Some("2026-12-11T14:30")
        );
    }

    #[test]
    fn bot_metadata_and_soul_memory_context_composition() {
        let dir = tempfile::tempdir().unwrap();
        let bot_dir = dir.path().join("bots").join("ops-guard");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::write(bot_dir.join("SOUL.md"), "# Ops Guard\nNever reboot blindly.").unwrap();
        std::fs::write(bot_dir.join("MEMORY.md"), "- Prod DB runs on port 5432.").unwrap();

        let desc = r#"Server health watcher
<!--keel-orca-bot:v1:{"purpose":"Watch prod services","watches":"systemd & disk","does":"Inspect logs and summarize anomalies","reports":"Concise markdown table","instructions":"Always read-only first.","memoryEnabled":true,"memoryScope":"bot_private","boundRepos":["my-repo"],"skills":["ops-audit","log-triage"]}-->"#;
        let bot = SharedBotRecord {
            id: "bot-1".to_string(),
            name: "Ops Guard".to_string(),
            handle: "@ops-guard".to_string(),
            description: desc.to_string(),
            host_node_id: "local".to_string(),
            host_node_name: "Mac".to_string(),
            engine: "AGY".to_string(),
            model_id: None,
            effort: None,
            schedule_cron: Some("*/30 * * * *".to_string()),
            status: "online".to_string(),
            scope_summary: String::new(),
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_native: false,
            is_supervisor: false,
            created_at: String::new(),
            updated_at: String::new(),
        };

        let meta = parse_bot_metadata(&bot.description, None);
        assert_eq!(meta.purpose, "Watch prod services");
        assert_eq!(meta.skills, vec!["ops-audit", "log-triage"]);
        assert_eq!(meta.bound_repos, vec!["my-repo"]);

        let slug = sanitize_bot_slug(&bot.handle);
        let soul = read_optional_bot_markdown(dir.path(), &slug, "SOUL.md");
        let memory = read_optional_bot_markdown(dir.path(), &slug, "MEMORY.md");
        let (display, full) = compose_bot_prompts(
            &bot,
            &BotPromptContext {
                meta: &meta,
                soul_md: soul.as_deref(),
                memory_md: memory.as_deref(),
                memory_snippets: &[],
                workspace_lines: &["- my-repo (/tmp/my-repo)".to_string()],
                effective_cwd: Some("/tmp/my-repo"),
                prompt_override: Some("Check nginx errors"),
                trigger_kind: "manual",
            },
        );

        assert_eq!(display, "Check nginx errors");
        // Disk SOUL.md is the single authoritative persona source — legacy SQLite instructions
        // must NOT be double-concatenated alongside disk SOUL.md.
        assert!(full.contains("Never reboot blindly."));
        assert!(
            !full.contains("Always read-only first."),
            "disk SOUL.md must supersede legacy SQLite instructions without double concatenation"
        );
        assert!(full.contains("Prod DB runs on port 5432."));
        assert!(full.contains("ops-audit, log-triage"));
        assert!(full.contains("/tmp/my-repo"));
        assert!(full.contains("Check nginx errors"));
    }

    #[tokio::test]
    async fn execute_bot_with_acp_reports_transparent_error_when_engine_cli_missing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());

        // Override AGY engine command to a definitely nonexistent binary so this test is
        // 100% deterministic regardless of what CLIs are installed on the host machine.
        let mut settings = store.get_settings().unwrap();
        settings.acp_overrides.insert(
            "AGY".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Agy,
                enabled: true,
                binary_path: "/nonexistent-keel-test-binary-xyz-99999".to_string(),
                extra_args: Vec::new(),
                env: HashMap::new(),
            },
        );
        store.update_settings(settings).unwrap();

        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-missing-cli".to_string()),
                name: "Missing CLI Bot".to_string(),
                handle: "@missing-cli".to_string(),
                description: Some("Diagnose missing binary behavior".to_string()),
                host_node_id: Some("local".to_string()),
                host_node_name: Some("Local".to_string()),
                engine: "AGY".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        let run = execute_bot_with_acp(
            store.clone(),
            acp,
            sink.clone(),
            &bot.id,
            Some("Run live health check".to_string()),
            "manual",
        )
        .await
        .unwrap();

        // MUST NOT fake success when the CLI engine is missing or fails to launch!
        assert_eq!(run.status, "error");
        assert_eq!(run.trigger_kind, "manual");
        assert_eq!(run.engine, "AGY");
        assert!(run.finished_at.is_some());
        assert!(run.duration_ms.is_some());
        assert!(run.thread_id.is_some());
        assert!(
            run.output_summary.contains("AGY"),
            "expected transparent engine error summary, got: {}",
            run.output_summary
        );

        // Verify persisted in SQLite `bot_runs`.
        let runs = list_bot_runs_from_db(store.data_dir(), Some(&bot.id), Some(10)).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, run.id);
        assert_eq!(runs[0].status, "error");

        // Verify `bot:run_completed` event emitted with matching payload.
        let emitted = sink.snapshot();
        assert!(emitted.iter().any(|(ev, payload)| {
            ev == "bot:run_completed"
                && payload.get("id").and_then(Value::as_str) == Some(run.id.as_str())
                && payload.get("status").and_then(Value::as_str) == Some("error")
        }));

        // Verify `shared_bots` status updated honestly to "error" with bound `thread_id`.
        let updated_bot = store.get_shared_bot(&bot.id).unwrap().unwrap();
        assert_eq!(updated_bot.status, "error");
        assert_eq!(updated_bot.thread_id, run.thread_id);
        assert!(updated_bot.last_run_at.is_some());
    }

    #[tokio::test]
    async fn scheduler_background_loop_starts_and_stops_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        let scheduler = DesktopBotScheduler::with_interval(
            store,
            acp,
            sink,
            Duration::from_millis(60),
        );
        assert!(!scheduler.status().running);

        scheduler.start();
        assert!(scheduler.status().running);
        tokio::time::sleep(Duration::from_millis(140)).await;
        assert!(scheduler.status().total_ticks >= 1);

        scheduler.stop();
        assert!(!scheduler.status().running);
    }

    #[tokio::test]
    async fn execute_bot_with_acp_succeeds_over_real_acp_stdio_and_reuses_thread() {
        let Ok(python_bin) = which::which("python3") else {
            return;
        };

        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("mock_bot_acp.py");
        std::fs::write(
            &script_path,
            r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {},
                "agentInfo": {"name": "BotMockACP", "version": "1.0"}
            }
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "bot-sess-1"}})
    elif method == "session/prompt":
        blocks = params.get("prompt") or []
        text = blocks[0].get("text", "") if blocks else ""
        has_soul = "Check cluster pods" in text
        has_skill = "k8s-triage" in text
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "bot-sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {
                        "type": "text",
                        "text": f"ACP_OK soul={has_soul} skill={has_skill}"
                    }
                }
            }
        })
        send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
"#,
        )
        .unwrap();

        let store = Arc::new(Store::open_in_dir(dir.path().to_path_buf()).unwrap());
        let mut settings = store.get_settings().unwrap();
        settings.acp_overrides.insert(
            "CDX".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Cdx,
                enabled: true,
                binary_path: python_bin.to_string_lossy().to_string(),
                extra_args: vec![script_path.to_string_lossy().to_string()],
                env: HashMap::new(),
            },
        );
        store.update_settings(settings).unwrap();

        let desc = r#"Cluster watcher
<!--keel-orca-bot:v1:{"purpose":"Check cluster pods","does":"Inspect pod health","instructions":"Be concise","memoryEnabled":false,"memoryScope":"off","boundRepos":[],"skills":["k8s-triage"]}-->"#;
        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-live-acp".to_string()),
                name: "Cluster Watcher".to_string(),
                handle: "@cluster-watcher".to_string(),
                description: Some(desc.to_string()),
                host_node_id: Some("local".to_string()),
                host_node_name: Some("Local Mac".to_string()),
                engine: "CDX".to_string(),
                model_id: None,
                effort: None,
                schedule_cron: Some("*/5 * * * *".to_string()),
                status: Some("online".to_string()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let sink = Arc::new(RecordingSink::new());
        let acp = Arc::new(AcpRouter::new(store.clone(), sink.clone()));

        let run1 = execute_bot_with_acp(
            store.clone(),
            acp.clone(),
            sink.clone(),
            &bot.id,
            Some("Check cluster pods now".to_string()),
            "manual",
        )
        .await
        .unwrap();

        assert_eq!(run1.status, "ok");
        assert!(run1.output_summary.contains("ACP_OK soul=True skill=True"));
        assert!(run1.thread_id.is_some());

        // Second execution triggered via DesktopBotScheduler::tick_at must reuse the exact same thread_id.
        let scheduler = DesktopBotScheduler::new(store.clone(), acp, sink.clone());
        let due_runs = scheduler
            .tick_at(local_dt(2026, 12, 11, 14, 20, 0))
            .await;
        assert_eq!(due_runs.len(), 1);
        assert_eq!(due_runs[0].status, "ok");
        assert_eq!(due_runs[0].trigger_kind, "cron");
        assert_eq!(due_runs[0].thread_id, run1.thread_id);

        let all_runs = list_bot_runs_from_db(store.data_dir(), Some(&bot.id), Some(10)).unwrap();
        assert_eq!(all_runs.len(), 2);

        let completed_events = sink
            .snapshot()
            .into_iter()
            .filter(|(ev, _)| ev == "bot:run_completed")
            .count();
        assert_eq!(completed_events, 2);
    }

    #[test]
    fn test_build_bot_chat_context_injects_soul_memory_and_bound_workspace() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let repo_dir = tmp.path().join("ops-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let store = Store::open_in_dir(data_dir.clone()).unwrap();
        let repo = store
            .add_repo("ops-repo".into(), repo_dir.display().to_string())
            .unwrap();
        let desc = format!(
            "运维巡检助手\n<!--keel-orca-bot:v1:{}-->",
            serde_json::json!({
                "purpose": "负责巡检线上服务与磁盘告警",
                "instructions": "回答保持简洁，先给结论再给排查命令。",
                "boundRepos": [repo.id],
                "skills": ["systemd-triage"],
                "memoryEnabled": true,
                "memoryScope": "global",
            })
        );
        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-ops-chat".into()),
                handle: "@opsbot".into(),
                name: "运维值守助手".into(),
                description: Some(desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("Local Mac".into()),
                engine: "CLAUDE".into(),
                model_id: Some("claude-sonnet-4-5".into()),
                effort: Some("medium".into()),
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("bot-chat-ops".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .unwrap();

        let bot_dir = data_dir.join("bots").join("opsbot");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::write(bot_dir.join("SOUL.md"), "# 运维原则\n严禁在生产环境执行破坏性命令。").unwrap();
        std::fs::write(bot_dir.join("MEMORY.md"), "- 核心网关运行在 HK-Tyyun 2222 端口").unwrap();

        let repos = store.list_repos().unwrap();
        let ctx = build_bot_chat_context(Some(store.data_dir()), &bot, None, &repos);
        assert!(ctx.memory_enabled);
        assert_eq!(ctx.memory_scope, "global");
        assert_eq!(ctx.bound_repo_id.as_deref(), Some(repo.id.as_str()));
        assert_eq!(ctx.bound_cwd.as_deref(), Some(repo.path.as_str()));
        assert!(ctx.persona_prompt.contains("运维值守助手"));
        assert!(ctx.persona_prompt.contains("严禁在生产环境执行破坏性命令"));
        assert!(ctx.persona_prompt.contains("HK-Tyyun 2222"));
        assert!(ctx.persona_prompt.contains("systemd-triage"));
    }

    #[test]
    fn test_build_bot_chat_context_treats_custom_keel_bot_as_normal_bot() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let store = Store::open_in_dir(data_dir).unwrap();
        let custom_keel = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: None,
                name: "Keel Chief".into(),
                handle: "@keel".into(),
                description: Some("用户自建的 @keel 主管 Bot".into()),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: Some("online".into()),
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(true),
            })
            .unwrap();
        assert!(!custom_keel.is_native);
        assert!(custom_keel.is_supervisor);

        let repos = store.list_repos().unwrap();
        let ctx = build_bot_chat_context(Some(store.data_dir()), &custom_keel, None, &repos);
        assert!(ctx.persona_prompt.contains("Supervisor Bot"));
        assert!(!ctx.persona_prompt.contains("keel_user_profile_snapshot"));
        assert!(!ctx.persona_prompt.contains("keel_apply_adaptation"));
        assert!(!ctx.persona_prompt.contains("Live Keel User Habit Profile"));
    }

    #[test]
    fn test_cron_timezone_parity_and_silent_ok_markers() {
        use chrono::TimeZone;
        let utc_dt = Utc.with_ymd_and_hms(2026, 12, 22, 1, 30, 0).unwrap();
        assert!(cron_matches_in_timezone("30 1 * * *", utc_dt, "UTC"));
        assert!(!cron_matches_in_timezone("30 9 * * *", utc_dt, "UTC"));
        assert!(cron_matches_in_timezone("30 9 * * *", utc_dt, "Asia/Shanghai"));
        assert!(!cron_matches_in_timezone("30 1 * * *", utc_dt, "Asia/Shanghai"));

        assert!(is_silent_ok_reply("[SILENT_OK]"));
        assert!(is_silent_ok_reply("NO_REPLY"));
        assert!(is_silent_ok_reply("  `[silent_ok]` \n"));
        assert!(!is_silent_ok_reply("[SILENT_OK] 发现异常容器"));
        assert!(!is_silent_ok_reply("发现 1 个异常容器"));
    }

    #[tokio::test]
    async fn test_bounded_precheck_exit_codes_and_secret_scrubbing() {
        let ok = run_bounded_precheck("exit 0", None).await;
        assert!(ok.passed, "expected exit 0 precheck to pass: {}", ok.summary);
        assert_eq!(ok.exit_code, Some(0));

        let fail = run_bounded_precheck("exit 7", None).await;
        assert!(!fail.passed);
        assert_eq!(fail.exit_code, Some(7));

        // Verify secret env vars are scrubbed inside precheck subprocess
        let secret_check = run_bounded_precheck(
            "test -z \"${ANTHROPIC_API_KEY:-}\" && test -z \"${OPENAI_API_KEY:-}\"",
            None,
        )
        .await;
        assert!(secret_check.passed, "expected scrubbed env precheck to pass");
    }

    #[test]
    fn test_disk_soul_single_source_migration_and_circuit_breaker_state() {
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let store = Store::open_in_dir(data_dir.clone()).unwrap();

        let legacy_desc = format!(
            "定时巡检官\n<!--keel-orca-bot:v1:{}-->",
            serde_json::json!({
                "purpose": "定时巡检官",
                "instructions": "LEGACY_SQLITE_SOUL_ONLY_ONCE",
                "timezone": "Asia/Shanghai",
                "precheckCmd": "exit 0",
                "runsIn": "new_chat",
            })
        );
        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-patrol-migrate".into()),
                name: "巡检官".into(),
                handle: "@patrol-mig".into(),
                description: Some(legacy_desc),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: Some("*/15 * * * *".into()),
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("bot-chat-patrol".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();

        let migrated = sync_legacy_bots_to_disk_and_config_json(&data_dir).unwrap();
        assert!(migrated >= 1);

        let soul_path = data_dir.join("bots").join("patrol-mig").join("SOUL.md");
        let soul_disk = std::fs::read_to_string(&soul_path).expect("migrated SOUL.md on disk");
        assert!(soul_disk.contains("LEGACY_SQLITE_SOUL_ONLY_ONCE"));

        // Overwrite disk SOUL.md -> disk is authoritative & SQLite instructions are NOT double-concatenated
        std::fs::write(&soul_path, "# 权威磁盘人设\nDISK_AUTHORITATIVE_RULES").unwrap();
        let repos = store.list_repos().unwrap();
        let ctx = build_bot_chat_context(Some(&data_dir), &bot, None, &repos);
        assert!(ctx.persona_prompt.contains("DISK_AUTHORITATIVE_RULES"));
        assert!(
            !ctx.persona_prompt.contains("LEGACY_SQLITE_SOUL_ONLY_ONCE"),
            "disk SOUL.md must supersede legacy SQLite instructions without double concatenation"
        );

        // Circuit breaker persistence in DB
        update_bot_extra_db_state(
            &data_dir,
            &bot.id,
            None,
            Some("Asia/Shanghai"),
            Some(3),
            Some("circuit_open"),
        )
        .unwrap();
        let extra = read_bot_extra_db_state(&data_dir, &bot.id);
        assert_eq!(extra.timezone, "Asia/Shanghai");
        assert_eq!(extra.consecutive_failures, 3);
        assert_eq!(
            store.get_shared_bot(&bot.id).unwrap().unwrap().status,
            "circuit_open"
        );
    }

    #[test]
    fn test_round1_regressions_fixed_offset_utf8_posix_dst_config_precedence_and_circuit_skip() {
        use chrono::TimeZone;

        // P1-1: Non-ASCII 4-byte offset string must return None without panicking on slice boundary
        assert_eq!(parse_fixed_offset_secs("+东8"), None);
        assert_eq!(parse_fixed_offset_secs("+0800"), Some(8 * 3600));

        // P1-6: RFC 8536 v2/v3 POSIX TZ footer DST evaluation (Northern & Southern Hemisphere)
        let jan_ts = Utc.with_ymd_and_hms(2039, 1, 15, 12, 0, 0).unwrap().timestamp();
        let jul_ts = Utc.with_ymd_and_hms(2039, 7, 15, 12, 0, 0).unwrap().timestamp();
        assert_eq!(evaluate_posix_tz_footer("EST5EDT,M3.2.0,M11.1.0", jan_ts), Some(-5 * 3600));
        assert_eq!(evaluate_posix_tz_footer("EST5EDT,M3.2.0,M11.1.0", jul_ts), Some(-4 * 3600));
        assert_eq!(evaluate_posix_tz_footer("AEST-10AEDT,M10.1.0,M4.1.0/3", jan_ts), Some(11 * 3600));
        assert_eq!(evaluate_posix_tz_footer("AEST-10AEDT,M10.1.0,M4.1.0/3", jul_ts), Some(10 * 3600));

        // P0-4: Fresh embedded description metadata takes precedence over stale config_json
        let fresh_desc = format!(
            "新说明\n<!--keel-orca-bot:v1:{}-->",
            serde_json::json!({ "precheckCmd": "exit 0", "timezone": "Asia/Tokyo", "runsIn": "new_chat" })
        );
        let stale_cfg = serde_json::json!({ "precheckCmd": "exit 1", "timezone": "UTC", "runsIn": "home_chat" }).to_string();
        let parsed = parse_bot_metadata_with_config(&fresh_desc, Some(&stale_cfg), None);
        assert_eq!(parsed.precheck_cmd, "exit 0");
        assert_eq!(parsed.timezone, "Asia/Tokyo");
        assert_eq!(parsed.runs_in, "new_chat");

        // P0-3: claim_due_bots_inner skips bots with consecutive_failures >= 3 even if status was normalized to "online"
        let tmp = tempfile::TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let store = Store::open_in_dir(data_dir.clone()).unwrap();
        let bot = store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: Some("bot-breaker-test".into()),
                name: "熔断测试".into(),
                handle: "@breaker".into(),
                description: Some("巡检".into()),
                host_node_id: Some("local".into()),
                host_node_name: Some("本机".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: Some("* * * * *".into()),
                status: Some("online".into()),
                scope_summary: None,
                thread_id: Some("thr-breaker".into()),
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(false),
            })
            .unwrap();
        update_bot_extra_db_state(&data_dir, &bot.id, None, None, Some(3), None).unwrap();

        let runtime = Mutex::new(SchedulerRuntimeState::new());
        let ticks = AtomicU64::new(0);
        let triggered = AtomicU64::new(0);
        let claimed = claim_due_bots_inner(&store, &runtime, &ticks, &triggered, &Local::now());
        assert!(
            claimed.is_empty(),
            "bot with consecutive_failures >= 3 must be skipped by scheduler even if status is online"
        );

        // Round 2 P1-2: `truncate_utf8_exact` NEVER overflows max_bytes (including "..." suffix),
        // and `build_bot_chat_context` redacts secrets & bounds oversized MEMORY.md.
        assert!(truncate_utf8_exact("abcdefghij", 6).len() <= 6);
        assert_eq!(truncate_utf8_exact("abcdefghij", 6), "abc...");
        assert!(truncate_utf8_exact("中文字节超长测试内容", 8).len() <= 8);

        let bot_dir = data_dir.join("bots").join("breaker");
        std::fs::create_dir_all(&bot_dir).unwrap();
        let synthetic_token = ["sk", "ant", "api03", &"A".repeat(60)].join("-");
        let synthetic_prefix = ["sk", "ant", "api03", "AAAA"].join("-");
        let big_mem = format!("token {synthetic_token}\n{}", "A".repeat(7000));
        std::fs::write(bot_dir.join("MEMORY.md"), &big_mem).unwrap();
        let repos = store.list_repos().unwrap();
        let ctx = build_bot_chat_context(Some(&data_dir), &bot, None, &repos);
        assert!(
            !ctx.persona_prompt.contains(&synthetic_prefix),
            "MEMORY.md secret token must be redacted before injection"
        );
        assert!(
            ctx.persona_prompt.len() < 5500,
            "oversized MEMORY.md must be strictly bounded, got {} bytes",
            ctx.persona_prompt.len()
        );
    }
}

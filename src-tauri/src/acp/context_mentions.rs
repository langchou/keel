//! Deterministic, confined send-time expansion for Composer `@` context mentions.
//!
//! Security & memory invariants:
//! - Every `@file` / `@folder` / `@diff:<path>` path is verified with `canonicalize` +
//!   `starts_with(canonical_workspace_root)` (blocking `..`, absolute escapes, sibling-prefix
//!   collisions, and symlinks pointing outside the workspace).
//! - Unnumbered `@file:<path>` and `@folder:<path>` attach ONLY local paths (0 token bloat),
//!   matching owner's Path-Only-by-Default policy.
//! - Explicit line ranges (`@file:<path>:L1-L2`), `@diff` (<= 32KB + `--stat`), `@commit:<sha>`
//!   (<= 24KB), `@terminal` (<= 200 lines / <= 16KB, ANSI stripped), and `@todo:<seq>` (<= 4KB)
//!   expand into a bounded `<keel_context_snapshot>` block injected ONLY into the in-memory ACP
//!   RPC prompt (never persisted into SQLite `threads.stream_json`).

use crate::traits::StoreApi;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub const MAX_FILE_RANGE_BYTES: usize = 16 * 1024;
pub const MAX_FILE_RANGE_LINES: usize = 500;
/// Maximum total file bytes scanned when slicing `:L1-L2` (prevents 500MB RAM/CPU DoS).
const MAX_FILE_SCAN_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum bytes buffered for any single line when slicing `:L1-L2`.
const MAX_SINGLE_LINE_BYTES: usize = 64 * 1024;
/// Upfront binary sniff size (checks for NUL bytes before reading lines).
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
pub const MAX_DIFF_BYTES: usize = 32 * 1024;
const MAX_DIFF_STAT_BYTES: usize = 6 * 1024;
const MAX_DIFF_PATCH_WHEN_TRUNCATED: usize = 24 * 1024;
pub const MAX_COMMIT_BYTES: usize = 24 * 1024;
pub const MAX_TERMINAL_BYTES: usize = 16 * 1024;
pub const MAX_TERMINAL_LINES: usize = 200;
pub const MAX_TODO_BYTES: usize = 4 * 1024;
/// Maximum total mentions expanded in a single prompt (prevents subprocess/prompt fan-out DoS).
pub const MAX_MENTIONS_PER_PROMPT: usize = 12;
/// Maximum aggregate byte size of all entries inside `<keel_context_snapshot>`.
pub const MAX_TOTAL_SNAPSHOT_BYTES: usize = 64 * 1024;
/// Maximum wall-clock duration for a single git snapshot subprocess.
const GIT_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum stdout bytes buffered from a git subprocess before killing it early.
const MAX_GIT_DIFF_STDOUT_BYTES: usize = MAX_DIFF_BYTES + 16 * 1024;
const MAX_GIT_STAT_STDOUT_BYTES: usize = MAX_DIFF_STAT_BYTES + 4 * 1024;
const MAX_GIT_COMMIT_STDOUT_BYTES: usize = MAX_COMMIT_BYTES + 8 * 1024;

const GIT_LOCKFILE_EXCLUDES: &[&str] = &[
    // Monorepo-safe glob pathspecs: match both repo root and arbitrarily nested subdirectories
    ":(exclude,glob)**/pnpm-lock.yaml",
    ":(exclude,glob)**/Cargo.lock",
    ":(exclude,glob)**/package-lock.json",
    ":(exclude,glob)**/yarn.lock",
    ":(exclude,glob)**/bun.lockb",
    ":(exclude,glob)**/composer.lock",
    ":(exclude,glob)**/Gemfile.lock",
    ":(exclude,glob)**/poetry.lock",
    ":(exclude,glob)**/*.min.js",
    ":(exclude,glob)**/*.min.css",
    // Security baseline: never inline secrets via broad `@diff` / `@commit` (root or nested)
    ":(exclude,glob)**/.env",
    ":(exclude,glob)**/.env.*",
    ":(exclude,glob)**/.envrc",
    ":(exclude,glob)**/*.pem",
    ":(exclude,glob)**/*.key",
    ":(exclude,glob)**/*.p12",
    ":(exclude,glob)**/*.pfx",
    ":(exclude,glob)**/.npmrc",
    ":(exclude,glob)**/.netrc",
    ":(exclude,glob)**/.git-credentials",
    ":(exclude,glob)**/secrets.*",
    ":(exclude,glob)**/id_rsa",
    ":(exclude,glob)**/id_ed25519",
    ":(exclude,glob)**/id_ecdsa",
    ":(exclude,glob)**/id_dsa",
    ":(exclude,glob)**/.ssh/**",
    ":(exclude,glob)**/.keel/mesh-vault/**",
];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ParsedMention {
    File {
        path: String,
        line_range: Option<(usize, usize)>,
    },
    Folder {
        path: String,
    },
    Diff {
        /// `None` = working tree; `Some("staged")` = staged; `Some(path)` = specific file
        scope: Option<String>,
        staged: bool,
    },
    Commit {
        reference: String,
    },
    Terminal {
        id: Option<String>,
    },
    Todo {
        seq: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedMentionPath {
    pub path: String,
    pub is_directory: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpandedContextMentions {
    /// Unnumbered `@file:<path>` and `@folder:<path>` resolved cleanly inside workspace root.
    pub attached_paths: Vec<AttachedMentionPath>,
    /// Bounded `<keel_context_snapshot>...</keel_context_snapshot>` XML block for in-memory RPC.
    pub snapshot_block: Option<String>,
    /// Count of mention targets rejected by path-confinement or argument-safety checks.
    pub blocked_count: usize,
}

pub struct ExpandMentionsContext<'a> {
    pub text: &'a str,
    pub workspace_root: Option<&'a Path>,
    pub thread_id: &'a str,
    /// Optional repo ID of the current thread (used for cross-firewall `@todo` enforcement).
    pub current_repo_id: Option<&'a str>,
    pub thread_pty_logs: Option<&'a HashMap<String, Vec<String>>>,
    pub store: Option<&'a Arc<dyn StoreApi>>,
}

/// Floor a byte index to a valid UTF-8 character boundary `<= max_bytes`.
pub fn floor_utf8_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Ceil a byte index to a valid UTF-8 character boundary `>= min_bytes`.
fn ceil_utf8_boundary(s: &str, min_bytes: usize) -> usize {
    if min_bytes == 0 {
        return 0;
    }
    if min_bytes >= s.len() {
        return s.len();
    }
    let mut idx = min_bytes;
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Truncate `s` from the end so `result.len() <= max_bytes`, appending `suffix` when truncated.
fn truncate_head_utf8(s: &str, max_bytes: usize, suffix: &str) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    if max_bytes <= suffix.len() {
        let end = floor_utf8_boundary(s, max_bytes);
        return s[..end].to_string();
    }
    let keep = floor_utf8_boundary(s, max_bytes - suffix.len());
    let mut out = String::with_capacity(keep + suffix.len());
    out.push_str(&s[..keep]);
    out.push_str(suffix);
    out
}

/// Truncate `s` from the start (keeping the newest tail) so `result.len() <= max_bytes`.
fn truncate_tail_utf8(s: &str, max_bytes: usize, prefix: &str) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    if max_bytes <= prefix.len() {
        let start = ceil_utf8_boundary(s, s.len().saturating_sub(max_bytes));
        return s[start..].to_string();
    }
    let budget = max_bytes - prefix.len();
    let start = ceil_utf8_boundary(s, s.len().saturating_sub(budget));
    let mut out = String::with_capacity(prefix.len() + (s.len() - start));
    out.push_str(prefix);
    out.push_str(&s[start..]);
    out
}

fn is_email_local_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')
}

fn is_token_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            ',' | '，'
                | '。'
                | ';'
                | '；'
                | ')'
                | '）'
                | ']'
                | '】'
                | '}'
                | '》'
                | '」'
                | '?'
                | '？'
                | '!'
                | '！'
                | '、'
        )
}

/// Parse optional `:L1-L2`, `:10-30`, `:L42`, or `:42` suffix from a path string.
fn split_optional_line_range(raw: &str) -> (&str, Option<(usize, usize)>) {
    let bytes = raw.as_bytes();
    let Some(colon_idx) = raw.rfind(':') else {
        return (raw, None);
    };
    // Avoid mistaking Windows drive prefix `C:\...` for a line range
    if colon_idx <= 1 {
        return (raw, None);
    }
    let suffix = &raw[colon_idx + 1..];
    if let Some(range) = parse_line_range_spec(suffix) {
        let path_part = &raw[..colon_idx];
        if !path_part.is_empty() && bytes[colon_idx] == b':' {
            return (path_part, Some(range));
        }
    }
    (raw, None)
}

fn parse_line_range_spec(spec: &str) -> Option<(usize, usize)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.split('-');
    let first = parts.next()?;
    let second = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let parse_one = |s: &str| -> Option<usize> {
        let digits = s.strip_prefix('L').or_else(|| s.strip_prefix('l')).unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = digits.parse::<usize>().ok()?;
        (n >= 1).then_some(n)
    };
    let start = parse_one(first)?;
    let end = match second {
        Some(s) => parse_one(s)?,
        None => start,
    };
    Some(if start <= end { (start, end) } else { (end, start) })
}

/// Read either a `"quoted path"` (with optional immediate `:L1-L2` suffix) or an unquoted token.
fn read_path_argument(s: &str) -> Option<(String, Option<(usize, usize)>, usize)> {
    if let Some(rest) = s.strip_prefix('"') {
        let mut path = String::new();
        let mut chars = rest.char_indices().peekable();
        let mut closed_at = None;
        while let Some((idx, ch)) = chars.next() {
            if ch == '\\' {
                if let Some((_, next_ch)) = chars.next() {
                    path.push(next_ch);
                    continue;
                }
            }
            if ch == '"' {
                closed_at = Some(idx + 1); // relative to `rest`
                break;
            }
            path.push(ch);
        }
        let close_offset = closed_at?;
        let mut consumed = 1 + close_offset; // leading `"` + content + closing `"`
        let trailing = &s[consumed..];
        let mut line_range = None;
        if let Some(after_colon) = trailing.strip_prefix(':') {
            let range_len = after_colon
                .char_indices()
                .take_while(|&(_, c)| !is_token_delimiter(c))
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            if range_len > 0 {
                if let Some(parsed) = parse_line_range_spec(&after_colon[..range_len]) {
                    line_range = Some(parsed);
                    consumed += 1 + range_len;
                }
            }
        }
        if line_range.is_none() {
            let (stripped, inner_range) = split_optional_line_range(&path);
            if let Some(r) = inner_range {
                return Some((stripped.to_string(), Some(r), consumed));
            }
        }
        if path.trim().is_empty() {
            return None;
        }
        return Some((path, line_range, consumed));
    }

    let end = s
        .char_indices()
        .take_while(|&(_, c)| !is_token_delimiter(c))
        .last()
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    if end == 0 {
        return None;
    }
    let raw = &s[..end];
    let (path, line_range) = split_optional_line_range(raw);
    if path.trim().is_empty() {
        return None;
    }
    Some((path.to_string(), line_range, end))
}

/// Strictly O(N) parser extracting supported `@` context mentions outside code spans.
pub fn parse_context_mentions(text: &str) -> Vec<ParsedMention> {
    if !text.contains('@') {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut seen: HashSet<ParsedMention> = HashSet::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    let mut push_unique = |m: ParsedMention| {
        if seen.insert(m.clone()) {
            results.push(m);
        }
    };

    while i < len {
        // 1. Skip fenced ```...``` and inline `...` code spans verbatim
        if bytes[i] == b'`' {
            let mut ticks = 1;
            while i + ticks < len && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            let fence = &text[i..i + ticks];
            if ticks >= 3 {
                // Multi-line fenced code block
                if let Some(rel_close) = text[i + ticks..].find(fence) {
                    i = i + ticks + rel_close + ticks;
                    continue;
                }
                // Unclosed fenced block runs to EOF
                break;
            } else {
                // Single-line inline code span: NEVER cross a newline (strict O(N) & no bleed)
                let rest = &text[i + ticks..];
                let line_end = rest.find('\n').unwrap_or(rest.len());
                if let Some(rel_close) = rest[..line_end].find(fence) {
                    i = i + ticks + rel_close + ticks;
                    continue;
                }
                i += ticks;
                continue;
            }
        }

        if bytes[i] != b'@' {
            i += 1;
            continue;
        }

        // 2. Left boundary check (reject emails like `dev@file:x` or `foo@diff`)
        if i > 0 && is_email_local_char(bytes[i - 1]) {
            i += 1;
            continue;
        }

        let after_at = &text[i + 1..];

        // 3. `@#<seq>` shorthand for `@todo:<seq>`
        if let Some(rest) = after_at.strip_prefix('#') {
            let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_len > 0 {
                let end_idx = i + 2 + digits_len;
                let boundary_ok = text[end_idx..]
                    .chars()
                    .next()
                    .map(is_token_delimiter)
                    .unwrap_or(true);
                if boundary_ok {
                    if let Ok(seq) = rest[..digits_len].parse::<i64>() {
                        if seq >= 1 {
                            push_unique(ParsedMention::Todo { seq });
                            i = end_idx;
                            continue;
                        }
                    }
                }
            }
        }

        // 4. Read ASCII keyword immediately after `@`
        let kw_len = after_at
            .bytes()
            .take_while(|b| b.is_ascii_alphabetic())
            .count();
        if kw_len == 0 {
            i += 1;
            continue;
        }
        let kw = &after_at[..kw_len];
        let kw_lower = kw.to_ascii_lowercase();
        let after_kw = &after_at[kw_len..];
        let has_colon = after_kw.starts_with(':');
        let boundary_after_kw = after_kw
            .chars()
            .next()
            .map(is_token_delimiter)
            .unwrap_or(true);

        match kw_lower.as_str() {
            "file" if has_colon => {
                if let Some((path, line_range, consumed)) = read_path_argument(&after_kw[1..]) {
                    push_unique(ParsedMention::File { path, line_range });
                    i = i + 1 + kw_len + 1 + consumed;
                    continue;
                }
            }
            "folder" | "dir" if has_colon => {
                if let Some((path, _range, consumed)) = read_path_argument(&after_kw[1..]) {
                    let clean = path.trim_end_matches('/').to_string();
                    if !clean.is_empty() {
                        push_unique(ParsedMention::Folder { path: clean });
                    }
                    i = i + 1 + kw_len + 1 + consumed;
                    continue;
                }
            }
            "diff" => {
                if has_colon {
                    if let Some((arg, _range, consumed)) = read_path_argument(&after_kw[1..]) {
                        let staged = arg.eq_ignore_ascii_case("staged")
                            || arg.eq_ignore_ascii_case("cached");
                        push_unique(ParsedMention::Diff {
                            scope: if staged { None } else { Some(arg) },
                            staged,
                        });
                        i = i + 1 + kw_len + 1 + consumed;
                        continue;
                    }
                } else if boundary_after_kw {
                    push_unique(ParsedMention::Diff {
                        scope: None,
                        staged: false,
                    });
                    i = i + 1 + kw_len;
                    continue;
                }
            }
            "commit" => {
                if has_colon {
                    let arg_slice = &after_kw[1..];
                    let arg_len = arg_slice
                        .char_indices()
                        .take_while(|&(_, c)| !is_token_delimiter(c))
                        .last()
                        .map(|(idx, c)| idx + c.len_utf8())
                        .unwrap_or(0);
                    if arg_len > 0 {
                        push_unique(ParsedMention::Commit {
                            reference: arg_slice[..arg_len].to_string(),
                        });
                        i = i + 1 + kw_len + 1 + arg_len;
                        continue;
                    }
                } else if boundary_after_kw {
                    push_unique(ParsedMention::Commit {
                        reference: "HEAD".to_string(),
                    });
                    i = i + 1 + kw_len;
                    continue;
                }
            }
            "terminal" | "term" | "pty" => {
                if has_colon {
                    let arg_slice = &after_kw[1..];
                    let arg_len = arg_slice
                        .char_indices()
                        .take_while(|&(_, c)| !is_token_delimiter(c))
                        .last()
                        .map(|(idx, c)| idx + c.len_utf8())
                        .unwrap_or(0);
                    if arg_len > 0 {
                        push_unique(ParsedMention::Terminal {
                            id: Some(arg_slice[..arg_len].to_string()),
                        });
                        i = i + 1 + kw_len + 1 + arg_len;
                        continue;
                    }
                } else if boundary_after_kw {
                    push_unique(ParsedMention::Terminal { id: None });
                    i = i + 1 + kw_len;
                    continue;
                }
            }
            "todo" if has_colon => {
                let arg_slice = &after_kw[1..];
                let trimmed_hash = arg_slice.strip_prefix('#').unwrap_or(arg_slice);
                let hash_offset = usize::from(arg_slice.starts_with('#'));
                let digits_len = trimmed_hash
                    .bytes()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if digits_len > 0 {
                    let rest_after = &trimmed_hash[digits_len..];
                    let boundary_ok = rest_after
                        .chars()
                        .next()
                        .map(is_token_delimiter)
                        .unwrap_or(true);
                    if boundary_ok {
                        if let Ok(seq) = trimmed_hash[..digits_len].parse::<i64>() {
                            if seq >= 1 {
                                push_unique(ParsedMention::Todo { seq });
                                i = i + 1 + kw_len + 1 + hash_offset + digits_len;
                                continue;
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        i += 1;
    }

    results
}

fn is_sensitive_workspace_path(canonical_path: &Path) -> bool {
    // 1. Reuse crate-wide sensitive credential & TCC guard (`.ssh`, `.aws`, `.gnupg`, `.kube`,
    //    `.env` except `.env.example/.sample/.template`, `id_rsa`, `*.pem`, `*.key`, etc.)
    if crate::workspace::path_guard::check_sensitive_path(canonical_path).is_err() {
        return true;
    }

    // 2. Additionally block `.git` directory & internal credentials (`.git/config`, `.git-credentials`,
    //    `.npmrc`, `.netrc`, `.envrc`, `.keel/mesh-vault`, `secrets.*`)
    let mut prev_was_keel = false;
    for comp in canonical_path.components() {
        if let Component::Normal(seg) = comp {
            let Some(name) = seg.to_str() else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower == ".git"
                || lower == ".git-credentials"
                || lower == ".npmrc"
                || lower == ".netrc"
                || lower == ".envrc"
            {
                return true;
            }
            if prev_was_keel && lower == "mesh-vault" {
                return true;
            }
            prev_was_keel = lower == ".keel";
        } else {
            prev_was_keel = false;
        }
    }

    if let Some(name) = canonical_path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower == ".env" || lower.starts_with(".env.") {
            return !matches!(
                lower.as_str(),
                ".env.example" | ".env.sample" | ".env.template"
            );
        }
        if lower.starts_with("secrets.")
            || matches!(
                lower.as_str(),
                "id_rsa"
                    | "id_ed25519"
                    | "id_ecdsa"
                    | "id_dsa"
                    | ".npmrc"
                    | ".netrc"
                    | ".git-credentials"
                    | ".envrc"
            )
            || lower.ends_with(".pem")
            || lower.ends_with(".key")
            || lower.ends_with(".p12")
            || lower.ends_with(".pfx")
        {
            return true;
        }
    }
    false
}

/// Strictly confine `raw_path` within `canonical_root` using `canonicalize` + prefix check
/// + centralized sensitive-path enforcement.
/// Rejects NUL bytes, `..` traversal components, absolute escapes, sibling-prefix collisions,
/// symlinks pointing outside `canonical_root`, and sensitive credential files/dirs (`.env`,
/// `.git/config`, `.ssh/`, private keys, etc.) across ALL mention types (`@file`, `@folder`,
/// `:L1-L2`, and `@diff:<path>`).
pub fn resolve_confined_workspace_path(
    canonical_root: &Path,
    raw_path: &str,
) -> Result<PathBuf, &'static str> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    let rel_or_abs = Path::new(trimmed);
    if rel_or_abs
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("parent_traversal_blocked");
    }
    let candidate = if rel_or_abs.is_absolute() {
        rel_or_abs.to_path_buf()
    } else {
        canonical_root.join(rel_or_abs)
    };
    let canonical_target = std::fs::canonicalize(&candidate).map_err(|_| "not_found")?;
    if !canonical_target.starts_with(canonical_root) {
        return Err("outside_workspace_root");
    }
    if is_sensitive_workspace_path(&canonical_target) {
        return Err("sensitive_path_blocked");
    }
    Ok(canonical_target)
}

fn is_safe_git_commit_ref(reference: &str) -> bool {
    let r = reference.trim();
    if r.is_empty() || r.starts_with('-') || r.len() > 64 {
        return false;
    }
    if r == "HEAD" || r == "HEAD^" {
        return true;
    }
    if let Some(n) = r.strip_prefix("HEAD~") {
        return !n.is_empty()
            && n.len() <= 3
            && n.bytes().all(|b| b.is_ascii_digit());
    }
    r.len() >= 4 && r.len() <= 40 && r.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Run a read-only `git` command with strict stdout byte cap and wall-clock timeout.
/// Immediately kills and reaps the subprocess if output exceeds `max_bytes` or timeout elapses,
/// guaranteeing bounded RAM and bounded latency even on massive repositories.
fn run_git_command_bounded(
    canonical_root: &Path,
    args: &[&str],
    max_bytes: usize,
) -> Option<(String, bool)> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(canonical_root)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let read_limit = max_bytes.saturating_add(1) as u64;
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
        let _ = stdout.take(read_limit).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + GIT_SUBPROCESS_TIMEOUT;
    let mut bytes = match rx.recv_timeout(GIT_SUBPROCESS_TIMEOUT) {
        Ok(b) => b,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader_handle.join();
            return None;
        }
    };

    let truncated_on_read = bytes.len() > max_bytes;
    if truncated_on_read {
        bytes.truncate(max_bytes);
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader_handle.join();
        return Some((String::from_utf8_lossy(&bytes).into_owned(), true));
    }

    // Output fit within cap: wait up to remaining deadline for clean exit status
    let exit_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let _ = reader_handle.join();

    if !exit_ok {
        return None;
    }
    Some((String::from_utf8_lossy(&bytes).into_owned(), false))
}

fn read_bounded_file_line_range(
    canonical_file: &Path,
    start_line: usize,
    end_line: usize,
) -> Option<String> {
    if !canonical_file.is_file() || is_sensitive_workspace_path(canonical_file) {
        return None;
    }
    let clamped_start = start_line.max(1);
    let clamped_end = end_line
        .max(clamped_start)
        .min(clamped_start.saturating_add(MAX_FILE_RANGE_LINES - 1));

    // 1. Upfront binary sniff on first 8KB before scanning lines
    let mut sniff_file = File::open(canonical_file).ok()?;
    let mut sniff_buf = [0u8; BINARY_SNIFF_BYTES];
    let sniff_n = sniff_file.read(&mut sniff_buf).ok()?;
    if sniff_buf[..sniff_n].contains(&0) {
        return None;
    }
    drop(sniff_file);

    // 2. Bounded scan budget (<= 4MB total read) + bounded per-line allocation (<= 64KB)
    let file = File::open(canonical_file).ok()?;
    let limited_file = file.take(MAX_FILE_SCAN_BYTES);
    let mut reader = BufReader::new(limited_file);
    let mut raw_buf = Vec::new();
    let mut out = String::new();
    let mut line_no: usize = 0;
    let mut truncated = false;

    loop {
        raw_buf.clear();
        let read = (&mut reader)
            .take((MAX_SINGLE_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut raw_buf)
            .ok()?;
        if read == 0 {
            break;
        }
        // Reject binary files cleanly
        if raw_buf.contains(&0) {
            return None;
        }
        let line_hit_cap = raw_buf.len() > MAX_SINGLE_LINE_BYTES && !raw_buf.ends_with(b"\n");
        if line_hit_cap {
            raw_buf.truncate(MAX_SINGLE_LINE_BYTES);
        }
        line_no += 1;
        if line_no < clamped_start {
            if line_hit_cap {
                // Skip remainder of oversized line (still bounded by MAX_FILE_SCAN_BYTES)
                loop {
                    let mut drain = Vec::new();
                    let drained = (&mut reader)
                        .take(MAX_SINGLE_LINE_BYTES as u64)
                        .read_until(b'\n', &mut drain)
                        .ok()?;
                    if drained == 0 || drain.ends_with(b"\n") {
                        break;
                    }
                }
            }
            continue;
        }
        if line_no > clamped_end {
            break;
        }
        let line_str = String::from_utf8_lossy(&raw_buf);
        let clean_line = line_str.trim_end_matches(['\r', '\n']);
        let formatted = if line_hit_cap {
            format!("{line_no:>4} | {clean_line} ... [line truncated]\n")
        } else {
            format!("{line_no:>4} | {clean_line}\n")
        };
        if out.len().saturating_add(formatted.len()) > MAX_FILE_RANGE_BYTES {
            let remaining = MAX_FILE_RANGE_BYTES.saturating_sub(out.len());
            if out.is_empty() && remaining > 64 {
                let cut = floor_utf8_boundary(&formatted, remaining);
                out.push_str(&formatted[..cut]);
            }
            truncated = true;
            break;
        }
        out.push_str(&formatted);
        if line_hit_cap {
            truncated = true;
            break;
        }
    }

    if out.is_empty() {
        return None;
    }
    if truncated {
        let note = "... [truncated at 16KB line-range limit]\n";
        out = truncate_head_utf8(&out, MAX_FILE_RANGE_BYTES, note);
    }
    Some(out)
}

fn expand_diff_snapshot(
    canonical_root: &Path,
    scope_rel: Option<&str>,
    staged: bool,
) -> Option<String> {
    let mut stat_args: Vec<&str> = vec!["diff", "--stat"];
    let mut patch_args: Vec<&str> = vec!["diff", "--no-color"];
    if staged {
        stat_args.push("--cached");
        patch_args.push("--cached");
    }
    stat_args.push("--");
    patch_args.push("--");
    let literal_spec = scope_rel.map(|rel| format!(":(literal){rel}"));
    if let Some(ref spec) = literal_spec {
        stat_args.push(spec.as_str());
        patch_args.push(spec.as_str());
    } else {
        stat_args.push(".");
        patch_args.push(".");
        for ex in GIT_LOCKFILE_EXCLUDES {
            stat_args.push(ex);
            patch_args.push(ex);
        }
    }

    let (stat_raw, _stat_cut) =
        run_git_command_bounded(canonical_root, &stat_args, MAX_GIT_STAT_STDOUT_BYTES)
            .unwrap_or_default();
    let (patch_raw, patch_cut_early) =
        run_git_command_bounded(canonical_root, &patch_args, MAX_GIT_DIFF_STDOUT_BYTES)
            .unwrap_or_default();
    let stat_trim = stat_raw.trim();
    let patch_trim = patch_raw.trim();

    if stat_trim.is_empty() && patch_trim.is_empty() {
        return Some("(no uncommitted changes)".to_string());
    }

    let combined = if stat_trim.is_empty() {
        patch_trim.to_string()
    } else if patch_trim.is_empty() {
        stat_trim.to_string()
    } else {
        format!("# git diff --stat\n{stat_trim}\n\n# patch\n{patch_trim}")
    };

    if !patch_cut_early && combined.len() <= MAX_DIFF_BYTES {
        return Some(combined);
    }

    // Over 32KB (or early-capped stdout): preserve full `--stat` (<=6KB) + <=24KB patch + footer
    let bounded_stat = truncate_head_utf8(
        stat_trim,
        MAX_DIFF_STAT_BYTES,
        "\n... [stat truncated]",
    );
    let footer = "\n... [diff truncated to <= 32KB limit; inspect remaining files on demand]";
    let header = format!("# git diff --stat\n{bounded_stat}\n\n# patch (truncated)\n");
    let remaining_budget = MAX_DIFF_BYTES
        .saturating_sub(header.len())
        .saturating_sub(footer.len())
        .min(MAX_DIFF_PATCH_WHEN_TRUNCATED);
    let patch_cut = floor_utf8_boundary(patch_trim, remaining_budget);
    let mut out = String::with_capacity(header.len() + patch_cut + footer.len());
    out.push_str(&header);
    out.push_str(&patch_trim[..patch_cut]);
    out.push_str(footer);
    Some(out)
}

fn expand_commit_snapshot(canonical_root: &Path, reference: &str) -> Option<String> {
    if !is_safe_git_commit_ref(reference) {
        return None;
    }
    let mut args: Vec<&str> = vec!["show", "--no-color", "--stat", "--patch", reference, "--", "."];
    for ex in GIT_LOCKFILE_EXCLUDES {
        args.push(ex);
    }
    let (raw, cut_early) =
        run_git_command_bounded(canonical_root, &args, MAX_GIT_COMMIT_STDOUT_BYTES)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let footer = "\n... [commit patch truncated to <= 24KB limit]";
    if cut_early && trimmed.len() <= MAX_COMMIT_BYTES {
        let max_body = MAX_COMMIT_BYTES.saturating_sub(footer.len());
        let cut = floor_utf8_boundary(trimmed, max_body);
        return Some(format!("{}{footer}", &trimmed[..cut]));
    }
    Some(truncate_head_utf8(trimmed, MAX_COMMIT_BYTES, footer))
}

/// Strip ANSI CSI (`\x1b[...`), OSC (`\x1b]...`), and 2-byte escape sequences cleanly.
pub fn strip_ansi_escapes(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == 0x1b {
            if i + 1 >= len {
                break;
            }
            match bytes[i + 1] {
                // CSI sequence: ESC [ params intermediate final (0x40..=0x7E)
                b'[' => {
                    i += 2;
                    while i < len && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < len {
                        i += 1;
                    }
                    continue;
                }
                // OSC sequence: ESC ] ... BEL or ESC \
                b']' => {
                    i += 2;
                    while i < len {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < len && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                // Character set / simple 2-byte escape
                b'(' | b')' | b'*' | b'+' => {
                    i = (i + 3).min(len);
                    continue;
                }
                _ => {
                    i += 2;
                    continue;
                }
            }
        }
        // Decode full UTF-8 char from current position
        let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
        if ch == '\r' {
            // Normalize CRLF -> LF; bare CR overwrite resets current line cleanly
            if i + 1 < len && bytes[i + 1] == b'\n' {
                i += 1;
                continue;
            }
            if let Some(last_nl) = out.rfind('\n') {
                out.truncate(last_nl + 1);
            } else {
                out.clear();
            }
            i += 1;
            continue;
        }
        if !ch.is_control() || ch == '\n' || ch == '\t' {
            out.push(ch);
        }
        i += ch.len_utf8();
    }

    out
}

fn expand_terminal_snapshot(
    thread_id: &str,
    requested_id: Option<&str>,
    pty_logs: Option<&HashMap<String, Vec<String>>>,
) -> Option<(String, String)> {
    let logs = pty_logs?;
    if logs.is_empty() {
        return None;
    }

    let resolved_key: Option<String> = if let Some(req_id) = requested_id.map(str::trim).filter(|s| !s.is_empty()) {
        if logs.contains_key(req_id) {
            Some(req_id.to_string())
        } else {
            let scoped = format!("{thread_id}:{req_id}");
            if logs.contains_key(&scoped) {
                Some(scoped)
            } else {
                let suffix = format!(":{req_id}");
                logs.keys().find(|k| k.ends_with(&suffix)).cloned()
            }
        }
    } else {
        let primary = format!("{thread_id}:main");
        if logs.get(&primary).is_some_and(|v| !v.is_empty()) {
            Some(primary)
        } else if logs.get("main").is_some_and(|v| !v.is_empty()) {
            Some("main".to_string())
        } else {
            logs.iter()
                .find(|(_, v)| !v.is_empty())
                .map(|(k, _)| k.clone())
        }
    };

    let key = resolved_key?;
    let lines = logs.get(&key)?;
    if lines.is_empty() {
        return None;
    }

    let joined = lines.join("\n");
    let cleaned = strip_ansi_escapes(&joined);
    let tail_lines: Vec<&str> = cleaned.lines().collect();
    let slice_start = tail_lines.len().saturating_sub(MAX_TERMINAL_LINES);
    let bounded_lines = tail_lines[slice_start..].join("\n");
    let trimmed = bounded_lines.trim();
    if trimmed.is_empty() {
        return None;
    }
    let prefix = "... [earlier terminal output truncated to <= 16KB]\n";
    let final_text = truncate_tail_utf8(trimmed, MAX_TERMINAL_BYTES, prefix);
    Some((key, final_text))
}

fn expand_todo_snapshot(
    seq: i64,
    store: Option<&Arc<dyn StoreApi>>,
    current_thread_id: &str,
    current_repo_id: Option<&str>,
    firewalled_repo_ids: &HashSet<String>,
) -> Result<Option<String>, &'static str> {
    let Some(store) = store else {
        return Ok(None);
    };
    let Some(detail) = store.bot_todo_get_detail(&format!("#{seq}"), None).ok().flatten() else {
        return Ok(None);
    };
    let todo = detail.todo;

    // Cross-firewall protection: never leak a firewalled or firewall_tainted todo into a
    // different repository or unbound global thread.
    let todo_repo = todo
        .repo_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "__global__" && *s != "global");
    let cur_repo = current_repo_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "__global__" && *s != "global");
    let todo_in_firewalled_repo = todo_repo
        .map(|r| firewalled_repo_ids.contains(r))
        .unwrap_or(false);
    if todo.firewall_tainted || todo_in_firewalled_repo {
        let same_repo = todo_repo.is_some() && todo_repo == cur_repo;
        let same_thread_unscoped = todo_repo.is_none() && todo.thread_id == current_thread_id;
        if !same_repo && !same_thread_unscoped {
            return Err("firewall_todo_blocked");
        }
    }

    let priority_str = todo.priority.as_deref().unwrap_or("normal");
    let mut parts = vec![format!(
        "Todo #{}: {} [status={}, priority={}]",
        todo.seq, todo.title, todo.status, priority_str
    )];
    if !todo.acceptance_criteria.trim().is_empty() {
        parts.push(format!(
            "Acceptance Criteria:\n{}",
            todo.acceptance_criteria.trim()
        ));
    }
    if let Some(summary) = todo
        .resolution_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("Resolution Summary:\n{summary}"));
    }
    let body = parts.join("\n\n");
    Ok(Some(truncate_head_utf8(
        &body,
        MAX_TODO_BYTES,
        "\n... [todo truncated to <= 4KB]",
    )))
}

fn escape_xml_attr(val: &str) -> String {
    val.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Deterministically resolve all supported `@` context mentions in `ctx.text`.
/// Never panics, never reads outside `workspace_root`, and strictly bounds both per-mention
/// and aggregate snapshot sizes (`MAX_MENTIONS_PER_PROMPT` & `MAX_TOTAL_SNAPSHOT_BYTES`).
pub fn expand(ctx: ExpandMentionsContext<'_>) -> ExpandedContextMentions {
    let parsed = parse_context_mentions(ctx.text);
    if parsed.is_empty() {
        return ExpandedContextMentions::default();
    }

    let canonical_root = ctx
        .workspace_root
        .and_then(|root| std::fs::canonicalize(root).ok())
        .filter(|p| p.is_dir());

    let mut out = ExpandedContextMentions::default();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut snapshot_entries: Vec<String> = Vec::new();
    let mut snapshot_bytes: usize = 0;
    let mut snapshot_budget_hit = false;

    // Lazily populate firewalled repo IDs only if a `@todo` mention is present
    let firewalled_repo_ids: HashSet<String> = if parsed
        .iter()
        .take(MAX_MENTIONS_PER_PROMPT)
        .any(|m| matches!(m, ParsedMention::Todo { .. }))
    {
        ctx.store
            .and_then(|s| s.list_repos().ok())
            .map(|repos| {
                repos
                    .into_iter()
                    .filter(|r| r.firewall)
                    .map(|r| r.id)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        HashSet::new()
    };

    let push_snapshot_entry = |entry: String,
                               entries: &mut Vec<String>,
                               used_bytes: &mut usize,
                               hit_cap: &mut bool| {
        if *hit_cap {
            return;
        }
        let overhead = if entries.is_empty() { 0 } else { 2 };
        let remaining = MAX_TOTAL_SNAPSHOT_BYTES.saturating_sub(*used_bytes + overhead);
        if remaining < 96 {
            *hit_cap = true;
            return;
        }
        if entry.len() <= remaining {
            *used_bytes += entry.len() + overhead;
            entries.push(entry);
        } else {
            let truncated = truncate_head_utf8(
                &entry,
                remaining,
                "\n... [aggregate snapshot truncated to <= 64KB limit]",
            );
            *used_bytes += truncated.len() + overhead;
            entries.push(truncated);
            *hit_cap = true;
        }
    };

    for (idx, mention) in parsed.into_iter().enumerate() {
        if idx >= MAX_MENTIONS_PER_PROMPT {
            break;
        }
        match mention {
            ParsedMention::File { path, line_range } => {
                let Some(root) = canonical_root.as_deref() else {
                    out.blocked_count += 1;
                    continue;
                };
                match resolve_confined_workspace_path(root, &path) {
                    Ok(canonical_file) => {
                        if let Some((start_line, end_line)) = line_range {
                            if snapshot_budget_hit {
                                continue;
                            }
                            if let Some(snippet) =
                                read_bounded_file_line_range(&canonical_file, start_line, end_line)
                            {
                                let rel_display = canonical_file
                                    .strip_prefix(root)
                                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                                    .unwrap_or_else(|_| canonical_file.display().to_string());
                                push_snapshot_entry(
                                    format!(
                                        "<referenced_file path=\"{}\" lines=\"L{}-L{}\">\n{}</referenced_file>",
                                        escape_xml_attr(&rel_display),
                                        start_line,
                                        end_line,
                                        snippet
                                    ),
                                    &mut snapshot_entries,
                                    &mut snapshot_bytes,
                                    &mut snapshot_budget_hit,
                                );
                            } else {
                                out.blocked_count += 1;
                            }
                        } else {
                            // Owner's policy: unnumbered `@file:<path>` -> lightweight path attachment only (0 content bloat)
                            let path_str = canonical_file.display().to_string();
                            if seen_paths.insert(path_str.clone()) {
                                out.attached_paths.push(AttachedMentionPath {
                                    path: path_str,
                                    is_directory: canonical_file.is_dir(),
                                });
                            }
                        }
                    }
                    Err(_) => {
                        out.blocked_count += 1;
                    }
                }
            }
            ParsedMention::Folder { path } => {
                let Some(root) = canonical_root.as_deref() else {
                    out.blocked_count += 1;
                    continue;
                };
                match resolve_confined_workspace_path(root, &path) {
                    Ok(canonical_dir) if canonical_dir.is_dir() => {
                        let path_str = canonical_dir.display().to_string();
                        if seen_paths.insert(path_str.clone()) {
                            out.attached_paths.push(AttachedMentionPath {
                                path: path_str,
                                is_directory: true,
                            });
                        }
                    }
                    _ => {
                        out.blocked_count += 1;
                    }
                }
            }
            ParsedMention::Diff { scope, staged } => {
                if snapshot_budget_hit {
                    continue;
                }
                let Some(root) = canonical_root.as_deref() else {
                    continue;
                };
                let rel_scope: Option<String> = if let Some(ref raw_scope) = scope {
                    match resolve_confined_workspace_path(root, raw_scope) {
                        Ok(canonical_target) => canonical_target
                            .strip_prefix(root)
                            .ok()
                            .map(|p| p.to_string_lossy().replace('\\', "/")),
                        Err(_) => {
                            out.blocked_count += 1;
                            continue;
                        }
                    }
                } else {
                    None
                };
                if let Some(diff_text) = expand_diff_snapshot(root, rel_scope.as_deref(), staged) {
                    let scope_attr = if staged {
                        "staged"
                    } else {
                        rel_scope.as_deref().unwrap_or("working-tree")
                    };
                    push_snapshot_entry(
                        format!(
                            "<git_diff scope=\"{}\">\n{}\n</git_diff>",
                            escape_xml_attr(scope_attr),
                            diff_text
                        ),
                        &mut snapshot_entries,
                        &mut snapshot_bytes,
                        &mut snapshot_budget_hit,
                    );
                }
            }
            ParsedMention::Commit { reference } => {
                if snapshot_budget_hit {
                    continue;
                }
                let Some(root) = canonical_root.as_deref() else {
                    continue;
                };
                if !is_safe_git_commit_ref(&reference) {
                    out.blocked_count += 1;
                    continue;
                }
                if let Some(commit_text) = expand_commit_snapshot(root, &reference) {
                    push_snapshot_entry(
                        format!(
                            "<git_commit ref=\"{}\">\n{}\n</git_commit>",
                            escape_xml_attr(&reference),
                            commit_text
                        ),
                        &mut snapshot_entries,
                        &mut snapshot_bytes,
                        &mut snapshot_budget_hit,
                    );
                }
            }
            ParsedMention::Terminal { id } => {
                if snapshot_budget_hit {
                    continue;
                }
                if let Some((key, term_text)) =
                    expand_terminal_snapshot(ctx.thread_id, id.as_deref(), ctx.thread_pty_logs)
                {
                    push_snapshot_entry(
                        format!(
                            "<terminal_output session=\"{}\">\n{}\n</terminal_output>",
                            escape_xml_attr(&key),
                            term_text
                        ),
                        &mut snapshot_entries,
                        &mut snapshot_bytes,
                        &mut snapshot_budget_hit,
                    );
                }
            }
            ParsedMention::Todo { seq } => {
                if snapshot_budget_hit {
                    continue;
                }
                match expand_todo_snapshot(
                    seq,
                    ctx.store,
                    ctx.thread_id,
                    ctx.current_repo_id,
                    &firewalled_repo_ids,
                ) {
                    Ok(Some(todo_text)) => {
                        push_snapshot_entry(
                            format!(
                                "<bot_todo seq=\"{}\">\n{}\n</bot_todo>",
                                seq, todo_text
                            ),
                            &mut snapshot_entries,
                            &mut snapshot_bytes,
                            &mut snapshot_budget_hit,
                        );
                    }
                    Ok(None) => {}
                    Err(_) => {
                        out.blocked_count += 1;
                    }
                }
            }
        }
    }

    if !snapshot_entries.is_empty() {
        out.snapshot_block = Some(format!(
            "<keel_context_snapshot>\n{}\n</keel_context_snapshot>",
            snapshot_entries.join("\n\n")
        ));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        AgentMemoryItem, AppSettings, BotTodoDetail, BotTodoRecord, CreateGlobalAgentRequest,
        GlobalAgent, LivingArtifact, MemoryQueryRequest, MemoryUpsertRequest, ProjectRun,
        RepoWorkspace, StreamItem, SwarmBoardPost, UpdateGlobalAgentRequest, WorkerNode,
    };
    use std::fs;
    use tempfile::TempDir;

    struct MockTodoStore {
        todo: BotTodoRecord,
        repos: Vec<RepoWorkspace>,
    }

    impl StoreApi for MockTodoStore {
        fn get_settings(&self) -> anyhow::Result<AppSettings> {
            anyhow::bail!("unused")
        }
        fn list_repos(&self) -> anyhow::Result<Vec<RepoWorkspace>> {
            Ok(self.repos.clone())
        }
        fn get_thread(&self, _thread_id: &str) -> anyhow::Result<Option<ProjectRun>> {
            Ok(None)
        }
        fn list_child_threads(&self, _parent_thread_id: &str) -> anyhow::Result<Vec<ProjectRun>> {
            Ok(vec![])
        }
        fn save_thread(&self, _thread: &ProjectRun) -> anyhow::Result<()> {
            Ok(())
        }
        fn append_stream_item(&self, _thread_id: &str, _item: StreamItem) -> anyhow::Result<()> {
            Ok(())
        }
        fn publish_artifact(
            &self,
            _thread_id: &str,
            artifact: LivingArtifact,
        ) -> anyhow::Result<LivingArtifact> {
            Ok(artifact)
        }
        fn post_swarm_board(
            &self,
            _thread_id: &str,
            post: SwarmBoardPost,
        ) -> anyhow::Result<SwarmBoardPost> {
            Ok(post)
        }
        fn list_swarm_board(&self, _thread_id: &str) -> anyhow::Result<Vec<SwarmBoardPost>> {
            Ok(vec![])
        }
        fn upsert_worker(&self, _thread_id: &str, _worker: WorkerNode) -> anyhow::Result<()> {
            Ok(())
        }
        fn list_global_agents(&self) -> anyhow::Result<Vec<GlobalAgent>> {
            Ok(vec![])
        }
        fn get_global_agent_by_handle(
            &self,
            _handle: &str,
        ) -> anyhow::Result<Option<GlobalAgent>> {
            Ok(None)
        }
        fn create_global_agent(
            &self,
            _req: CreateGlobalAgentRequest,
        ) -> anyhow::Result<GlobalAgent> {
            anyhow::bail!("unused")
        }
        fn update_global_agent(
            &self,
            _req: UpdateGlobalAgentRequest,
        ) -> anyhow::Result<GlobalAgent> {
            anyhow::bail!("unused")
        }
        fn delete_global_agent(&self, _agent_id: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn query_memories(&self, _req: &MemoryQueryRequest) -> anyhow::Result<Vec<AgentMemoryItem>> {
            Ok(vec![])
        }
        fn upsert_memory(&self, _req: &MemoryUpsertRequest) -> anyhow::Result<AgentMemoryItem> {
            anyhow::bail!("unused")
        }
        fn bot_todo_get_detail(
            &self,
            todo_ref: &str,
            _bot_id_hint: Option<&str>,
        ) -> anyhow::Result<Option<BotTodoDetail>> {
            if todo_ref == format!("#{}", self.todo.seq) {
                Ok(Some(BotTodoDetail {
                    todo: self.todo.clone(),
                    activities: vec![],
                    active_question_set: None,
                }))
            } else {
                Ok(None)
            }
        }
    }

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .expect("git spawn failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn test_parse_mentions_handles_quoted_paths_ranges_and_skips_code_spans() {
        let input = concat!(
            "请看@file:src/App.tsx 和 @file:\"src/My File.tsx\":L10-L25 ",
            "以及 @folder:\"src/sub dir\" @diff:staged @commit:a1b2c3d @terminal:main @#42 ",
            "忽略 `@file:src/Ignored.tsx` 与 ```\n@diff\n@todo:99\n``` 及邮箱 dev@diff.com"
        );
        let parsed = parse_context_mentions(input);
        assert_eq!(
            parsed,
            vec![
                ParsedMention::File {
                    path: "src/App.tsx".into(),
                    line_range: None,
                },
                ParsedMention::File {
                    path: "src/My File.tsx".into(),
                    line_range: Some((10, 25)),
                },
                ParsedMention::Folder {
                    path: "src/sub dir".into(),
                },
                ParsedMention::Diff {
                    scope: None,
                    staged: true,
                },
                ParsedMention::Commit {
                    reference: "a1b2c3d".into(),
                },
                ParsedMention::Terminal {
                    id: Some("main".into()),
                },
                ParsedMention::Todo { seq: 42 },
            ]
        );
    }

    #[test]
    fn test_path_confinement_blocks_traversal_absolute_sibling_and_symlink_escapes() {
        let base = TempDir::new().unwrap();
        let workspace = base.path().join("workspace");
        let outside = base.path().join("outside");
        let sibling = base.path().join("workspace-evil");
        fs::create_dir_all(workspace.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let secret = outside.join("secret.txt");
        fs::write(&secret, "TOP_SECRET_VALUE_12345\nline2\n").unwrap();
        let sibling_file = sibling.join("leak.txt");
        fs::write(&sibling_file, "SIBLING_LEAK_999\n").unwrap();
        let env_file = workspace.join(".env");
        fs::write(&env_file, "SECRET_KEY=should_not_inline\n").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&secret, workspace.join("src/escape_link.txt")).unwrap();
        }

        let prompt = format!(
            "@file:../outside/secret.txt:1-2 @file:{}:1-2 @file:{}:1-2 @file:src/escape_link.txt:1-2 @file:.env:1-2 @folder:../outside @diff:../outside/secret.txt @commit:--exec=evil",
            secret.display(),
            sibling_file.display()
        );
        let expanded = expand(ExpandMentionsContext {
            text: &prompt,
            workspace_root: Some(&workspace),
            thread_id: "t-sec",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });

        assert!(expanded.attached_paths.is_empty());
        assert!(expanded.snapshot_block.is_none());
        assert!(expanded.blocked_count >= 7);
    }

    #[test]
    fn test_unnumbered_file_is_path_only_while_line_range_inlines_exact_lines() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::write(
            ws.join("src/demo.rs"),
            "line1\nline2\nline3\nline4\nline5\n",
        )
        .unwrap();
        fs::write(ws.join("src/My File.rs"), "alpha\nbeta\ngamma\n").unwrap();

        let expanded = expand(ExpandMentionsContext {
            text: "看 @file:src/demo.rs 以及 @file:\"src/My File.rs\":L2-L3 和 @folder:src",
            workspace_root: Some(ws),
            thread_id: "t-1",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });

        // Unnumbered @file and @folder go strictly into attached_paths (0 inline bloat)
        assert_eq!(expanded.attached_paths.len(), 2);
        assert!(!expanded.attached_paths[0].is_directory);
        assert!(expanded.attached_paths[0].path.ends_with("src/demo.rs"));
        assert!(expanded.attached_paths[1].is_directory);

        // Numbered range goes into <keel_context_snapshot> with exact requested lines only
        let snap = expanded.snapshot_block.expect("expected snapshot block");
        assert!(snap.contains("<keel_context_snapshot>"));
        assert!(snap.contains("lines=\"L2-L3\""));
        assert!(snap.contains("2 | beta"));
        assert!(snap.contains("3 | gamma"));
        assert!(!snap.contains("alpha"));
        assert!(!snap.contains("line1"));
    }

    #[test]
    fn test_giant_diff_is_strictly_bounded_at_32kb_with_stat_and_lockfile_excluded() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        git_ok(repo, &["init", "-q"]);
        git_ok(repo, &["config", "user.email", "test@keel.local"]);
        git_ok(repo, &["config", "user.name", "Keel Test"]);

        fs::write(repo.join("big.txt"), "initial\n").unwrap();
        fs::write(repo.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        git_ok(repo, &["add", "."]);
        git_ok(repo, &["commit", "-q", "-m", "initial commit"]);

        // Create >200KB diff in big.txt + lockfile churn
        let huge_payload: String = (0..3200)
            .map(|i| format!("line-{i:04}-abcdefghijklmnopqrstuvwxyz0123456789-payload-data\n"))
            .collect();
        assert!(huge_payload.len() > 180_000);
        fs::write(repo.join("big.txt"), &huge_payload).unwrap();
        fs::write(repo.join("pnpm-lock.yaml"), "LOCKFILE_NOISE_MARKER\n".repeat(500)).unwrap();

        let expanded = expand(ExpandMentionsContext {
            text: "请审查 @diff 与 @commit",
            workspace_root: Some(repo),
            thread_id: "t-git",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });

        let snap = expanded.snapshot_block.expect("expected git snapshot");
        // Verify diff inner section is strictly <= 32KB + XML wrapper
        let diff_start = snap.find("<git_diff").unwrap();
        let diff_end = snap.find("</git_diff>").unwrap();
        let diff_inner_start = snap[diff_start..].find('\n').unwrap() + diff_start + 1;
        let diff_inner = &snap[diff_inner_start..diff_end];
        assert!(
            diff_inner.len() <= MAX_DIFF_BYTES + 2,
            "diff inner exceeded 32KB: {}",
            diff_inner.len()
        );
        assert!(diff_inner.contains("# git diff --stat"));
        assert!(diff_inner.contains("big.txt"));
        assert!(diff_inner.contains("truncated to <= 32KB"));
        assert!(!diff_inner.contains("LOCKFILE_NOISE_MARKER"));

        // Verify @commit expanded
        assert!(snap.contains("<git_commit ref=\"HEAD\">"));
        assert!(snap.contains("initial commit"));
    }

    #[test]
    fn test_terminal_strips_ansi_and_caps_200_lines_16kb_tail() {
        let mut logs = HashMap::new();
        let mut lines = Vec::new();
        for i in 1..=260 {
            lines.push(format!("\x1b[31mERROR line #{i:03}\x1b[0m: {}", "x".repeat(90)));
        }
        logs.insert("t-term:main".to_string(), lines);

        let expanded = expand(ExpandMentionsContext {
            text: "排查 @terminal",
            workspace_root: None,
            thread_id: "t-term",
            current_repo_id: None,
            thread_pty_logs: Some(&logs),
            store: None,
        });

        let snap = expanded.snapshot_block.expect("expected terminal snapshot");
        let term_start = snap.find("<terminal_output").unwrap();
        let term_end = snap.find("</terminal_output>").unwrap();
        let inner_start = snap[term_start..].find('\n').unwrap() + term_start + 1;
        let inner = &snap[inner_start..term_end];

        assert!(inner.len() <= MAX_TERMINAL_BYTES + 2);
        assert!(!inner.contains('\x1b'), "ANSI escape must be stripped");
        assert!(inner.contains("ERROR line #260"), "newest tail line must be kept");
        assert!(!inner.contains("ERROR line #001"), "lines beyond 200-line tail must be dropped");
    }

    #[test]
    fn test_todo_mention_expands_from_store_within_4kb() {
        let store: Arc<dyn StoreApi> = Arc::new(MockTodoStore {
            repos: vec![],
            todo: BotTodoRecord {
                id: "todo-42".into(),
                seq: 42,
                bot_id: "chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "研发主管".into(),
                thread_id: "t-1".into(),
                thread_title: None,
                repo_id: None,
                child_thread_id: None,
                linked_subtasks: vec![],
                question_set_id: None,
                has_pending_decision: false,
                title: "UI 对标 t3code".into(),
                acceptance_criteria: "AC: 0 装饰 Emoji，静态 lucide-react".into(),
                status: "in_progress".into(),
                priority: Some("high".into()),
                resolution_summary: Some("Wave 1 & 2 已合入".into()),
                created_by: "user".into(),
                created_at: "2026-12-22T00:00:00Z".into(),
                updated_at: "2026-12-22T00:00:00Z".into(),
                closed_at: None,
                firewall_tainted: false,
                deliverable_unread: false,
                deliverable: None,
                version: 1,
                dedup_key: None,
                waiting_note: None,
                closed_by: None,
                activity_count: Some(0),
            },
        });

        let expanded = expand(ExpandMentionsContext {
            text: "继续推进 @#42",
            workspace_root: None,
            thread_id: "t-1",
            current_repo_id: None,
            thread_pty_logs: None,
            store: Some(&store),
        });

        let snap = expanded.snapshot_block.expect("expected todo snapshot");
        assert!(snap.contains("Todo #42: UI 对标 t3code"));
        assert!(snap.contains("Wave 1 & 2 已合入"));
        assert!(snap.len() <= MAX_TODO_BYTES + 128);
    }

    #[test]
    fn test_enriched_prompt_injects_attached_paths_and_snapshot_without_mutating_stream() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::write(ws.join("src/app.ts"), "export const a = 1;\nexport const b = 2;\n").unwrap();

        let original_user_text = "请看 @file:src/app.ts 和 @file:src/app.ts:L1-L2";
        let expanded = expand(ExpandMentionsContext {
            text: original_user_text,
            workspace_root: Some(ws),
            thread_id: "t-rpc",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });
        let rpc_prompt = crate::acp::compose_enriched_prompt_with_loaded_images_and_snapshot(
            original_user_text,
            None,
            &[],
            &[],
            None,
            None,
            &expanded.attached_paths,
            expanded.snapshot_block.as_deref(),
        );

        // In-memory RPC prompt carries both [Attached Local Paths] and <keel_context_snapshot>
        assert!(rpc_prompt.contains("[Attached Local Paths"));
        assert!(rpc_prompt.contains("src/app.ts"));
        assert!(rpc_prompt.contains("<keel_context_snapshot>"));
        assert!(rpc_prompt.contains("1 | export const a = 1;"));
        // Persisted StreamItem::User keeps strictly the short original text (zero snapshot bloat)
        let persisted_user_item = StreamItem::User {
            id: "u-1".into(),
            time: "12:00".into(),
            text: original_user_text.to_string(),
            mention: None,
            attachments: vec![],
        };
        let stream_json = serde_json::to_string(&persisted_user_item).unwrap();
        assert!(!stream_json.contains("<keel_context_snapshot>"));
        assert!(!stream_json.contains("export const a = 1;"));
    }

    #[test]
    fn test_sensitive_paths_blocked_centrally_for_file_folder_diff_while_env_example_allowed() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        git_ok(ws, &["init", "-q"]);
        git_ok(ws, &["config", "user.email", "test@keel.local"]);
        git_ok(ws, &["config", "user.name", "Keel Test"]);
        fs::create_dir_all(ws.join(".ssh")).unwrap();
        fs::create_dir_all(ws.join("packages/api")).unwrap();
        fs::write(ws.join(".env"), "API_TOKEN=super_secret_env\n").unwrap();
        fs::write(ws.join(".env.example"), "API_TOKEN=replace_me\n").unwrap();
        fs::write(ws.join("packages/api/.env"), "NESTED_DB_PASS=nested_secret_v1\n").unwrap();
        fs::write(ws.join("packages/api/Cargo.lock"), "lock = 1\n").unwrap();
        fs::write(ws.join("app.txt"), "hello_v1\n").unwrap();
        fs::write(ws.join(".ssh/id_rsa"), "PRIVATE KEY CONTENT\n").unwrap();
        fs::write(ws.join("cert.pem"), "PEM SECRET\n").unwrap();
        fs::write(ws.join(".envrc"), "export SECRET=1\n").unwrap();
        git_ok(
            ws,
            &[
                "add",
                "-f",
                ".env",
                ".env.example",
                "packages/api/.env",
                "packages/api/Cargo.lock",
                "app.txt",
            ],
        );
        git_ok(ws, &["commit", "-q", "-m", "seed"]);
        fs::write(ws.join(".env"), "API_TOKEN=changed_secret_value\n").unwrap();
        fs::write(ws.join(".env.example"), "API_TOKEN=updated_template\n").unwrap();
        fs::write(ws.join("packages/api/.env"), "NESTED_DB_PASS=nested_secret_v2\n").unwrap();
        fs::write(
            ws.join("packages/api/Cargo.lock"),
            "NESTED_LOCKFILE_CHURN\n".repeat(40),
        )
        .unwrap();
        fs::write(ws.join("app.txt"), "hello_v2\n").unwrap();

        // Central confinement blocks unnumbered @file, @folder, :L1-L2, and @diff:<sensitive>
        let blocked_prompt = "@file:.env @file:.git/config @folder:.git @folder:.ssh @file:cert.pem @file:.envrc @diff:.env @diff:.git/config @diff:packages/api/.env";
        let blocked = expand(ExpandMentionsContext {
            text: blocked_prompt,
            workspace_root: Some(ws),
            thread_id: "t-sens",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });
        assert!(blocked.attached_paths.is_empty());
        assert!(blocked.snapshot_block.is_none());
        assert_eq!(blocked.blocked_count, 9);

        // Broad @diff excludes root & nested .env + nested Cargo.lock while keeping normal changes & safe .env.example
        let diff_expanded = expand(ExpandMentionsContext {
            text: "@diff @diff:.env.example @file:.env.example",
            workspace_root: Some(ws),
            thread_id: "t-sens-2",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });
        assert_eq!(diff_expanded.attached_paths.len(), 1);
        assert!(diff_expanded.attached_paths[0].path.ends_with(".env.example"));
        let snap = diff_expanded.snapshot_block.expect("expected diff snapshot");
        assert!(snap.contains("hello_v2"));
        assert!(snap.contains("updated_template"));
        assert!(!snap.contains("changed_secret_value"));
        assert!(!snap.contains("nested_secret_v2"));
        assert!(!snap.contains("NESTED_LOCKFILE_CHURN"));
    }

    #[test]
    fn test_cross_firewall_todo_is_blocked_and_unclosed_backtick_stays_single_line() {
        let store: Arc<dyn StoreApi> = Arc::new(MockTodoStore {
            repos: vec![RepoWorkspace {
                id: "repo-secret".into(),
                short: "sec".into(),
                name: "Secret Corp".into(),
                path: "/tmp/secret".into(),
                accent: "#ff0000".into(),
                default_branch: None,
                firewall: true,
                created_at: None,
            }],
            todo: BotTodoRecord {
                id: "todo-77".into(),
                seq: 77,
                bot_id: "chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "主管".into(),
                thread_id: "t-corp".into(),
                thread_title: None,
                repo_id: Some("repo-secret".into()),
                child_thread_id: None,
                linked_subtasks: vec![],
                question_set_id: None,
                has_pending_decision: false,
                title: "Confidential Corp Roadmap".into(),
                acceptance_criteria: "CONFIDENTIAL_SECRET_AC".into(),
                status: "in_progress".into(),
                priority: None,
                resolution_summary: None,
                created_by: "user".into(),
                created_at: "2026-12-22T00:00:00Z".into(),
                updated_at: "2026-12-22T00:00:00Z".into(),
                closed_at: None,
                firewall_tainted: true,
                deliverable_unread: false,
                deliverable: None,
                version: 1,
                dedup_key: None,
                waiting_note: None,
                closed_by: None,
                activity_count: Some(0),
            },
        });

        // Different repo cannot read firewalled todo
        let blocked = expand(ExpandMentionsContext {
            text: "查看 @todo:77",
            workspace_root: None,
            thread_id: "t-other",
            current_repo_id: Some("repo-public"),
            thread_pty_logs: None,
            store: Some(&store),
        });
        assert!(blocked.snapshot_block.is_none());
        assert_eq!(blocked.blocked_count, 1);

        // Same firewalled repo CAN read its own todo
        let allowed = expand(ExpandMentionsContext {
            text: "查看 @todo:77",
            workspace_root: None,
            thread_id: "t-corp-2",
            current_repo_id: Some("repo-secret"),
            thread_pty_logs: None,
            store: Some(&store),
        });
        assert!(allowed
            .snapshot_block
            .as_deref()
            .unwrap_or("")
            .contains("Confidential Corp Roadmap"));

        // Single unclosed backtick on line 1 must NOT swallow mention on line 2
        let parsed = parse_context_mentions("unclosed `tick on line 1\n@todo:77 on line 2\n");
        assert_eq!(parsed, vec![ParsedMention::Todo { seq: 77 }]);
    }

    #[test]
    fn test_bounded_file_scan_rejects_binary_and_caps_giant_single_line() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        fs::write(ws.join("bin.dat"), b"PNG\x00\x01\x02\x03rest\n").unwrap();
        // Huge 200KB single line without newline
        fs::write(ws.join("minified.js"), "a".repeat(200_000)).unwrap();

        let bin_res = expand(ExpandMentionsContext {
            text: "@file:bin.dat:L1-L2",
            workspace_root: Some(ws),
            thread_id: "t-bin",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });
        assert!(bin_res.snapshot_block.is_none());
        assert_eq!(bin_res.blocked_count, 1);

        let min_res = expand(ExpandMentionsContext {
            text: "@file:minified.js:L1-L1",
            workspace_root: Some(ws),
            thread_id: "t-min",
            current_repo_id: None,
            thread_pty_logs: None,
            store: None,
        });
        let snap = min_res.snapshot_block.expect("expected bounded minified snippet");
        assert!(snap.len() <= MAX_FILE_RANGE_BYTES + 256);
    }
}

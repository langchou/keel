use crate::security::redact_secrets;
use crate::workspace::gitignore::GitIgnoreMatcher;
use crate::workspace::path_guard::{
    TccPathFilter, WalkTccGuard, MACOS_TCC_MEDIA_BUNDLE_EXTENSIONS,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_MAX_RESULTS: usize = 200;
pub const MAX_ALLOWED_RESULTS: usize = 500;
pub const MAX_MATCHES_PER_FILE: usize = 50;
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);
pub const BINARY_PROBE_BYTES: usize = 4096;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB
pub const MAX_SCAN_FILES: usize = 25_000;
pub const MAX_SCAN_DEPTH: usize = 24;
const MAX_LINE_PREVIEW_CHARS: usize = 320;
const MAX_RAW_LINE_BYTES: usize = 64 * 1024;
const MAX_SYMBOLS_PER_FILE: usize = 500;
const MAX_SYMBOL_DETAIL_CHARS: usize = 120;

/// Directories always skipped during workspace code search (matches file_explorer + credential dirs).
pub const SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    "node_modules",
    "target",
    "dist",
    ".next",
    ".turbo",
    ".keel-worktrees",
    "__pycache__",
    ".venv",
];

/// Sensitive file globs passed as trailing negative `--glob` guards to ripgrep (defense-in-depth
/// alongside `check_sensitive_path`).
const SENSITIVE_RG_EXCLUDE_GLOBS: &[&str] = &[
    "!.env",
    "!.env.local",
    "!.env.development*",
    "!.env.production*",
    "!.env.staging*",
    "!.env.test*",
    "!.env.secret*",
    "!*.pem",
    "!*.key",
    "!*.p12",
    "!*.pfx",
    "!id_rsa",
    "!id_ed25519",
    "!id_ecdsa",
    "!id_dsa",
];

/* =========================================================================
 * Public DTOs (camelCase JSON)
 * ========================================================================= */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeSearchRequest {
    pub root_path: String,
    pub query: String,
    #[serde(default)]
    pub case_sensitive: Option<bool>,
    #[serde(default)]
    pub use_regex: Option<bool>,
    #[serde(default)]
    pub file_glob: Option<String>,
    #[serde(default)]
    pub max_results: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeSearchMatch {
    pub line: usize,
    pub column: usize,
    pub line_text: String,
    pub match_start: usize,
    pub match_end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeSearchFileGroup {
    pub path: String,
    pub relative_path: String,
    pub match_count: usize,
    pub matches: Vec<CodeSearchMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeSearchResponse {
    pub root_path: String,
    pub query: String,
    /// `"ripgrep"` | `"builtin"`
    pub engine: String,
    pub total_matches: usize,
    pub truncated: bool,
    pub duration_ms: u64,
    pub files: Vec<CodeSearchFileGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeSymbolItem {
    pub name: String,
    /// One of `"function" | "class" | "struct" | "enum" | "trait" | "interface" | "type" | "const" | "heading"`
    pub kind: String,
    pub line: usize,
    pub detail: String,
}

/* =========================================================================
 * Public Entrypoints
 * ========================================================================= */

/// Returns `true` if `bytes` contains a NUL byte within the first 4 KiB (`BINARY_PROBE_BYTES`).
pub fn is_probably_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(BINARY_PROBE_BYTES).any(|&b| b == 0)
}

/// Executes full-text code search within an already-validated canonical workspace root.
///
/// Automatically uses system `rg` (`which::which("rg")`) with safe argv-only invocation,
/// `--` query terminator, sensitive-path filtering, secret redaction, and an 8-second timeout.
/// Falls back transparently to the zero-dependency pure-Rust engine if `rg` is absent or
/// cannot be spawned.
pub fn search_workspace_content(
    canonical_root: &Path,
    req: &CodeSearchRequest,
) -> Result<CodeSearchResponse, String> {
    let started = Instant::now();
    validate_request_inputs(req)?;

    let tcc_filter = TccPathFilter::from_system();
    if tcc_filter.is_unsafe_scan_root(canonical_root) {
        return Err(format!(
            "拒绝在系统根目录、用户主目录 ($HOME) 或 macOS 隐私媒体库目录执行全文搜索：{}",
            canonical_root.display()
        ));
    }

    let max_results = req
        .max_results
        .unwrap_or(DEFAULT_MAX_RESULTS)
        .clamp(1, MAX_ALLOWED_RESULTS);

    let rg_path = which::which("rg").ok();
    if req.query.trim().is_empty() {
        return Ok(CodeSearchResponse {
            root_path: canonical_root.to_string_lossy().into_owned(),
            query: req.query.clone(),
            engine: if rg_path.is_some() {
                "ripgrep".to_string()
            } else {
                "builtin".to_string()
            },
            total_matches: 0,
            truncated: false,
            duration_ms: elapsed_ms(started),
            files: Vec::new(),
        });
    }

    if let Some(rg_bin) = rg_path {
        match search_with_ripgrep(&rg_bin, canonical_root, req, max_results, started, &tcc_filter) {
            Ok(resp) => return Ok(resp),
            Err(RgRunError::QuerySyntax(msg)) => return Err(msg),
            Err(RgRunError::SpawnUnavailable(reason)) => {
                tracing::debug!(
                    "ripgrep unavailable ({reason}); falling back to pure-Rust code search engine"
                );
            }
        }
    }

    search_with_builtin(canonical_root, req, max_results, started, &tcc_filter)
}

/// Runs the zero-dependency pure-Rust workspace code search engine directly (also used as
/// automatic fallback when `rg` is unavailable).
pub fn search_workspace_content_builtin(
    canonical_root: &Path,
    req: &CodeSearchRequest,
) -> Result<CodeSearchResponse, String> {
    let started = Instant::now();
    validate_request_inputs(req)?;

    let tcc_filter = TccPathFilter::from_system();
    if tcc_filter.is_unsafe_scan_root(canonical_root) {
        return Err(format!(
            "拒绝在系统根目录、用户主目录 ($HOME) 或 macOS 隐私媒体库目录执行全文搜索：{}",
            canonical_root.display()
        ));
    }

    let max_results = req
        .max_results
        .unwrap_or(DEFAULT_MAX_RESULTS)
        .clamp(1, MAX_ALLOWED_RESULTS);

    if req.query.trim().is_empty() {
        return Ok(CodeSearchResponse {
            root_path: canonical_root.to_string_lossy().into_owned(),
            query: req.query.clone(),
            engine: "builtin".to_string(),
            total_matches: 0,
            truncated: false,
            duration_ms: elapsed_ms(started),
            files: Vec::new(),
        });
    }

    search_with_builtin(canonical_root, req, max_results, started, &tcc_filter)
}

fn validate_request_inputs(req: &CodeSearchRequest) -> Result<(), String> {
    if req.query.contains('\0') {
        return Err("搜索关键字包含非法空字节".to_string());
    }
    if req.query.contains('\n') || req.query.contains('\r') {
        return Err("暂不支持跨行换行符搜索".to_string());
    }
    if let Some(glob) = req.file_glob.as_deref() {
        if glob.contains('\0') || glob.contains('\n') || glob.contains('\r') {
            return Err("文件过滤 glob 包含非法字符".to_string());
        }
    }
    Ok(())
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

fn should_skip_dir(name: &str) -> bool {
    SKIPPED_DIRS.contains(&name)
}

fn to_relative_slash_path(root: &Path, entry: &Path) -> String {
    let rel = entry.strip_prefix(root).unwrap_or(entry);
    let mut parts = Vec::new();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    parts.join("/")
}

fn normalize_rg_rel_path(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches("./")
        .trim_start_matches(".\\");
    let mut parts = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        parts.push(seg);
    }
    parts.join("/")
}

fn parse_glob_patterns(raw_glob: Option<&str>) -> Vec<String> {
    let Some(raw) = raw_glob else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut current = String::new();
    let mut brace_depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '{' => {
                brace_depth += 1;
                current.push(ch);
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                current.push(ch);
            }
            ',' | ';' if brace_depth == 0 => {
                let pat = current.trim();
                if !pat.is_empty() {
                    out.push(pat.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let pat = current.trim();
    if !pat.is_empty() {
        out.push(pat.to_string());
    }
    out
}

/* =========================================================================
 * Line Redaction, Cropping & UTF-16 Match Highlight Span Mapping
 * ========================================================================= */

fn byte_to_utf16_offset(s: &str, byte_idx: usize) -> usize {
    let clamped = clamp_to_char_boundary(s, byte_idx);
    s[..clamped].encode_utf16().count()
}

fn clamp_to_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn build_code_search_match(
    line_num: usize,
    raw_line: &str,
    raw_match_start: usize,
    raw_match_end: usize,
    matcher: &LineMatcher,
) -> CodeSearchMatch {
    let stripped = raw_line.trim_end_matches(['\r', '\n']);
    let bounded_raw = if stripped.len() > MAX_RAW_LINE_BYTES {
        &stripped[..clamp_to_char_boundary(stripped, MAX_RAW_LINE_BYTES)]
    } else {
        stripped
    };

    let safe_raw_start = clamp_to_char_boundary(bounded_raw, raw_match_start);
    let safe_raw_end = clamp_to_char_boundary(bounded_raw, raw_match_end).max(safe_raw_start);
    let column = bounded_raw[..safe_raw_start].chars().count() + 1;

    // Always redact live secrets before returning snippets.
    let redaction = redact_secrets(bounded_raw);
    let (working_line, m_start, m_end) = if redaction.findings_count == 0 {
        (redaction.redacted_text, safe_raw_start, safe_raw_end)
    } else {
        let re_found = matcher.find_first(&redaction.redacted_text);
        match re_found {
            Some((s, e)) => (redaction.redacted_text, s, e),
            None => (redaction.redacted_text, 0, 0),
        }
    };

    let (display_line, disp_start_b, disp_end_b) =
        format_preview_line(&working_line, m_start, m_end);

    let match_start = byte_to_utf16_offset(&display_line, disp_start_b);
    let match_end = byte_to_utf16_offset(&display_line, disp_end_b).max(match_start);

    CodeSearchMatch {
        line: line_num.max(1),
        column,
        line_text: display_line,
        match_start,
        match_end,
    }
}

fn format_preview_line(line: &str, m_start: usize, m_end: usize) -> (String, usize, usize) {
    // Trim leading indentation without ever slicing into the match span.
    let leading_ws = line
        .char_indices()
        .find(|&(_, ch)| !matches!(ch, ' ' | '\t'))
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let trim_left = leading_ws.min(m_start);
    let trimmed = &line[trim_left..];
    let adj_start = m_start.saturating_sub(trim_left);
    let adj_end = m_end.saturating_sub(trim_left).min(trimmed.len());

    let char_count = trimmed.chars().count();
    if char_count <= MAX_LINE_PREVIEW_CHARS {
        return (trimmed.to_string(), adj_start, adj_end);
    }

    // Window around the match for very long/minified lines.
    let char_offsets: Vec<usize> = trimmed.char_indices().map(|(i, _)| i).collect();
    let match_char_start = trimmed[..clamp_to_char_boundary(trimmed, adj_start)]
        .chars()
        .count();
    let context_before = MAX_LINE_PREVIEW_CHARS / 3;
    let win_char_start = match_char_start.saturating_sub(context_before);
    let win_char_end = (win_char_start + MAX_LINE_PREVIEW_CHARS).min(char_offsets.len());

    let byte_start = char_offsets.get(win_char_start).copied().unwrap_or(0);
    let byte_end = if win_char_end >= char_offsets.len() {
        trimmed.len()
    } else {
        char_offsets[win_char_end]
    };

    let mut out = String::with_capacity(byte_end - byte_start + 8);
    let mut prefix_len = 0usize;
    if win_char_start > 0 {
        out.push('…');
        prefix_len = '…'.len_utf8();
    }
    out.push_str(&trimmed[byte_start..byte_end]);
    if win_char_end < char_offsets.len() {
        out.push('…');
    }

    let final_start = if adj_start >= byte_start && adj_start <= byte_end {
        prefix_len + (adj_start - byte_start)
    } else {
        0
    };
    let final_end = if adj_end >= byte_start && adj_end <= byte_end && adj_end >= adj_start {
        prefix_len + (adj_end - byte_start)
    } else if final_start > 0 {
        prefix_len + (byte_end - byte_start)
    } else {
        0
    };

    (out, final_start, final_end)
}

/* =========================================================================
 * Ripgrep (`rg`) Engine
 * ========================================================================= */

enum RgRunError {
    SpawnUnavailable(String),
    QuerySyntax(String),
}

fn search_with_ripgrep(
    rg_bin: &Path,
    canonical_root: &Path,
    req: &CodeSearchRequest,
    max_results: usize,
    started: Instant,
    tcc_filter: &TccPathFilter,
) -> Result<CodeSearchResponse, RgRunError> {
    let case_sensitive = req.case_sensitive.unwrap_or(false);
    let use_regex = req.use_regex.unwrap_or(false);
    let user_globs = parse_glob_patterns(req.file_glob.as_deref());

    // Build a helper LineMatcher strictly for re-locating match spans if `redact_secrets` modifies a line.
    // For regex queries, fall back gracefully to literal re-match if an advanced PCRE construct isn't in MiniRegex.
    let redact_rematcher = LineMatcher::compile(&req.query, case_sensitive, use_regex)
        .unwrap_or_else(|_| LineMatcher::literal(&req.query, case_sensitive));

    let mut cmd = Command::new(rg_bin);
    cmd.current_dir(canonical_root)
        .env_remove("RIPGREP_CONFIG_PATH")
        .arg("--json")
        .arg("--no-heading")
        .arg("--line-number")
        .arg("--column")
        .arg("--max-count")
        .arg(MAX_MATCHES_PER_FILE.to_string())
        .arg("--max-filesize")
        .arg("2M")
        .arg("--no-require-git");

    if case_sensitive {
        cmd.arg("--case-sensitive");
    } else {
        cmd.arg("--ignore-case");
    }

    if !use_regex {
        cmd.arg("--fixed-strings");
    }

    // User file globs first (`--glob=<value>` prevents leading `-` injection).
    for pat in &user_globs {
        cmd.arg(format!("--glob={pat}"));
    }

    // Trailing security & noisy directory exclusions always override user globs.
    // Note: `--iglob=!*.<ext>` (WITHOUT trailing `/**`) compiles as `**/[^/]*\.<ext>`,
    // pruning macOS media library bundle directories BEFORE `opendir()` at BOTH root and
    // arbitrarily nested subdirectories.
    for dir in SKIPPED_DIRS {
        cmd.arg(format!("--glob=!{dir}/**"));
    }
    for bundle_ext in MACOS_TCC_MEDIA_BUNDLE_EXTENSIONS {
        cmd.arg(format!("--iglob=!*.{bundle_ext}"));
    }
    for sens in SENSITIVE_RG_EXCLUDE_GLOBS {
        cmd.arg(format!("--glob={sens}"));
    }

    // Strict `--` terminator before query so leading `-` queries can NEVER inject flags.
    cmd.arg("--")
        .arg(&req.query)
        .arg(".")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| RgRunError::SpawnUnavailable(format!("spawn rg failed: {e}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RgRunError::SpawnUnavailable("rg stdout unavailable".to_string()))?;
    let stderr = child.stderr.take();

    // Drain stderr on a helper thread (capped to 8 KiB) so pipe buffers never deadlock.
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(8192).read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    // Stream stdout lines through a bounded channel so we can enforce SEARCH_TIMEOUT & early exit.
    let (tx, rx) = mpsc::sync_channel::<String>(256);
    let stdout_handle = thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let deadline = started + SEARCH_TIMEOUT;
    let mut grouped: BTreeMap<String, (PathBuf, Vec<CodeSearchMatch>)> = BTreeMap::new();
    let mut allowed_file_cache: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut total_matches = 0usize;
    let mut truncated = false;
    let mut timed_out = false;
    let mut hit_cap = false;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            timed_out = true;
            truncated = true;
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(json_line) => {
                let Ok(val) = serde_json::from_str::<Value>(&json_line) else {
                    continue;
                };
                if val.get("type").and_then(Value::as_str) != Some("match") {
                    continue;
                }
                let Some(data) = val.get("data") else {
                    continue;
                };
                let Some(raw_rel) = data
                    .get("path")
                    .and_then(|p| p.get("text"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let rel_path = normalize_rg_rel_path(raw_rel);
                if rel_path.is_empty() {
                    continue;
                }

                // Verify sensitive-path & root confinement once per file.
                let abs_path = match allowed_file_cache.get(&rel_path) {
                    Some(Some(p)) => p.clone(),
                    Some(None) => continue,
                    None => {
                        let resolved = verify_candidate_file(canonical_root, &rel_path, tcc_filter);
                        allowed_file_cache.insert(rel_path.clone(), resolved.clone());
                        match resolved {
                            Some(p) => p,
                            None => continue,
                        }
                    }
                };

                let Some(line_num) = data
                    .get("line_number")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                else {
                    continue;
                };
                let Some(raw_line) = data
                    .get("lines")
                    .and_then(|l| l.get("text"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };

                if total_matches >= max_results {
                    truncated = true;
                    hit_cap = true;
                    break;
                }

                let (sub_start, sub_end) = data
                    .get("submatches")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .map(|sub| {
                        let s = sub.get("start").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let e = sub.get("end").and_then(Value::as_u64).unwrap_or(s as u64) as usize;
                        (s, e)
                    })
                    .unwrap_or((0, 0));

                let item = build_code_search_match(
                    line_num,
                    raw_line,
                    sub_start,
                    sub_end,
                    &redact_rematcher,
                );

                let entry = grouped
                    .entry(rel_path)
                    .or_insert_with(|| (abs_path, Vec::new()));
                if entry.1.len() >= MAX_MATCHES_PER_FILE {
                    truncated = true;
                    continue;
                }
                entry.1.push(item);
                total_matches += 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                truncated = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // Drop receiver before joining stdout thread so it never blocks if child is still writing.
    drop(rx);

    let exit_code = if timed_out || hit_cap {
        let _ = child.kill();
        let _ = child.wait();
        None
    } else {
        child.wait().ok().and_then(|s| s.code())
    };

    let _ = stdout_handle.join();
    let stderr_text = stderr_handle.join().unwrap_or_default();

    // ripgrep exit code 2 indicates a syntax/runtime error; surface regex errors clearly.
    if exit_code == Some(2) && total_matches == 0 {
        let trimmed_err = stderr_text.trim();
        if use_regex && !trimmed_err.is_empty() {
            return Err(RgRunError::QuerySyntax(format!(
                "正则表达式无效：{}",
                trimmed_err.lines().take(3).collect::<Vec<_>>().join(" ")
            )));
        }
        if !trimmed_err.is_empty() && trimmed_err.to_ascii_lowercase().contains("glob") {
            return Err(RgRunError::QuerySyntax(format!(
                "文件过滤 glob 无效：{}",
                trimmed_err.lines().next().unwrap_or(trimmed_err)
            )));
        }
    }

    let files = grouped
        .into_iter()
        .map(|(relative_path, (abs_path, mut matches))| {
            matches.sort_by_key(|m| (m.line, m.column));
            CodeSearchFileGroup {
                path: abs_path.to_string_lossy().into_owned(),
                relative_path,
                match_count: matches.len(),
                matches,
            }
        })
        .collect();

    Ok(CodeSearchResponse {
        root_path: canonical_root.to_string_lossy().into_owned(),
        query: req.query.clone(),
        engine: "ripgrep".to_string(),
        total_matches,
        truncated,
        duration_ms: elapsed_ms(started),
        files,
    })
}

fn verify_candidate_file(
    canonical_root: &Path,
    rel_path: &str,
    tcc_filter: &TccPathFilter,
) -> Option<PathBuf> {
    if tcc_filter.check_sensitive_path(Path::new(rel_path)).is_err() {
        return None;
    }
    let joined = canonical_root.join(rel_path);
    if tcc_filter.check_sensitive_path(&joined).is_err() {
        return None;
    }
    let canonical_file = std::fs::canonicalize(&joined).ok()?;
    if !canonical_file.starts_with(canonical_root) {
        return None;
    }
    if tcc_filter.check_sensitive_path(&canonical_file).is_err() {
        return None;
    }
    Some(canonical_file)
}

/* =========================================================================
 * Pure-Rust Fallback Engine (GitIgnoreMatcher + Binary Detection + SKIPPED_DIRS)
 * ========================================================================= */

fn search_with_builtin(
    canonical_root: &Path,
    req: &CodeSearchRequest,
    max_results: usize,
    started: Instant,
    tcc_filter: &TccPathFilter,
) -> Result<CodeSearchResponse, String> {
    let case_sensitive = req.case_sensitive.unwrap_or(false);
    let use_regex = req.use_regex.unwrap_or(false);
    let matcher = LineMatcher::compile(&req.query, case_sensitive, use_regex)?;
    let glob_filter = FileGlobFilter::parse(req.file_glob.as_deref());

    let walk_guard = tcc_filter.for_walk(canonical_root);
    let mut gitignore = GitIgnoreMatcher::from_root(canonical_root);
    let deadline = started + SEARCH_TIMEOUT;

    let mut ctx = BuiltinWalkCtx {
        canonical_root,
        tcc_filter,
        walk_guard: &walk_guard,
        matcher: &matcher,
        glob_filter: &glob_filter,
        max_results,
        deadline,
        scanned_files: 0,
        total_matches: 0,
        truncated: false,
        files: Vec::new(),
    };

    walk_builtin_dir(canonical_root, 0, &mut gitignore, &mut ctx);

    ctx.files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));

    Ok(CodeSearchResponse {
        root_path: canonical_root.to_string_lossy().into_owned(),
        query: req.query.clone(),
        engine: "builtin".to_string(),
        total_matches: ctx.total_matches,
        truncated: ctx.truncated,
        duration_ms: elapsed_ms(started),
        files: ctx.files,
    })
}

struct BuiltinWalkCtx<'a> {
    canonical_root: &'a Path,
    tcc_filter: &'a TccPathFilter,
    walk_guard: &'a WalkTccGuard<'a>,
    matcher: &'a LineMatcher,
    glob_filter: &'a FileGlobFilter,
    max_results: usize,
    deadline: Instant,
    scanned_files: usize,
    total_matches: usize,
    truncated: bool,
    files: Vec<CodeSearchFileGroup>,
}

fn walk_builtin_dir(
    dir: &Path,
    depth: usize,
    gitignore: &mut GitIgnoreMatcher,
    ctx: &mut BuiltinWalkCtx<'_>,
) {
    if depth > MAX_SCAN_DEPTH || ctx.truncated {
        return;
    }
    if Instant::now() >= ctx.deadline {
        ctx.truncated = true;
        return;
    }

    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };

    let mut entries: Vec<(String, PathBuf, bool, bool)> = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let path = entry.path();
        if ctx.walk_guard.should_skip_entry(&path, &name) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_symlink = ft.is_symlink();
        if is_symlink && ctx.walk_guard.is_symlink_target_tcc_protected(&path) {
            continue;
        }
        let is_dir = if is_symlink {
            match std::fs::metadata(&path) {
                Ok(m) if m.is_dir() => continue, // Never recurse into symlinked directories (prevents cycles & escape)
                Ok(_) => false,
                Err(_) => continue, // Dangling symlink
            }
        } else {
            ft.is_dir()
        };
        if is_dir && should_skip_dir(&name) {
            continue;
        }
        entries.push((name, path, is_dir, is_symlink));
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (_name, path, is_dir, is_symlink) in entries {
        if ctx.truncated {
            return;
        }
        if Instant::now() >= ctx.deadline {
            ctx.truncated = true;
            return;
        }

        let relative_path = to_relative_slash_path(ctx.canonical_root, &path);
        if relative_path.is_empty() {
            continue;
        }

        if ctx.tcc_filter.check_sensitive_path(&path).is_err() {
            continue;
        }
        if gitignore.is_ignored(Path::new(&relative_path), is_dir) {
            continue;
        }

        if is_dir {
            gitignore.enter_dir(&path, Path::new(&relative_path));
            walk_builtin_dir(&path, depth + 1, gitignore, ctx);
            continue;
        }

        if !ctx.glob_filter.matches(&relative_path) {
            continue;
        }

        // Verify symlinked files stay confined inside canonical_root and aren't sensitive.
        let effective_path = if is_symlink {
            match std::fs::canonicalize(&path) {
                Ok(canon)
                    if canon.starts_with(ctx.canonical_root)
                        && ctx.tcc_filter.check_sensitive_path(&canon).is_ok() =>
                {
                    canon
                }
                _ => continue,
            }
        } else {
            path
        };

        ctx.scanned_files += 1;
        if ctx.scanned_files > MAX_SCAN_FILES {
            ctx.truncated = true;
            return;
        }

        let Ok(meta) = std::fs::metadata(&effective_path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
            continue;
        }

        let Ok(mut file) = File::open(&effective_path) else {
            continue;
        };

        // Fast binary probe on the first 4 KiB before reading full file contents.
        let mut probe = [0u8; BINARY_PROBE_BYTES];
        let Ok(probe_len) = file.read(&mut probe) else {
            continue;
        };
        if probe_len == 0 || is_probably_binary(&probe[..probe_len]) {
            continue;
        }

        let mut raw_bytes = Vec::with_capacity(meta.len() as usize);
        raw_bytes.extend_from_slice(&probe[..probe_len]);
        if file.read_to_end(&mut raw_bytes).is_err() {
            continue;
        }

        let content = String::from_utf8_lossy(&raw_bytes);
        let mut file_matches = Vec::new();
        for (idx, line) in content.lines().enumerate() {
            if let Some((start, end)) = ctx.matcher.find_first(line) {
                if ctx.total_matches >= ctx.max_results {
                    ctx.truncated = true;
                    break;
                }
                if file_matches.len() >= MAX_MATCHES_PER_FILE {
                    ctx.truncated = true;
                    break;
                }
                let item = build_code_search_match(idx + 1, line, start, end, ctx.matcher);
                file_matches.push(item);
                ctx.total_matches += 1;
            }
        }

        if !file_matches.is_empty() {
            ctx.files.push(CodeSearchFileGroup {
                path: effective_path.to_string_lossy().into_owned(),
                relative_path,
                match_count: file_matches.len(),
                matches: file_matches,
            });
        }
    }
}

/* =========================================================================
 * Builtin File Glob Filter (supports `*`, `?`, `**`, `{a,b}`, `[a-z]`, `!neg`)
 * ========================================================================= */

struct GlobRule {
    negated: bool,
    match_full_path: bool,
    pattern: String,
}

struct FileGlobFilter {
    has_positive: bool,
    rules: Vec<GlobRule>,
}

impl FileGlobFilter {
    fn parse(raw_glob: Option<&str>) -> Self {
        let mut rules = Vec::new();
        let mut has_positive = false;
        for raw_pat in parse_glob_patterns(raw_glob) {
            let (negated, body) = match raw_pat.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, raw_pat.as_str()),
            };
            if body.is_empty() {
                continue;
            }
            for expanded in expand_braces(body) {
                let normalized = expanded.replace('\\', "/").trim_start_matches('/').to_string();
                if normalized.is_empty() {
                    continue;
                }
                let match_full_path = normalized.contains('/');
                if !negated {
                    has_positive = true;
                }
                rules.push(GlobRule {
                    negated,
                    match_full_path,
                    pattern: normalized,
                });
            }
        }
        Self {
            has_positive,
            rules,
        }
    }

    fn matches(&self, relative_path: &str) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        let basename = relative_path.rsplit('/').next().unwrap_or(relative_path);
        let mut matched = !self.has_positive;
        for rule in &self.rules {
            let target = if rule.match_full_path {
                relative_path
            } else {
                basename
            };
            if wildcard_match_path(&rule.pattern, target) {
                matched = !rule.negated;
            }
        }
        matched
    }
}

fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_string()];
    };
    let Some(close_rel) = pattern[open + 1..].find('}') else {
        return vec![pattern.to_string()];
    };
    let close = open + 1 + close_rel;
    let prefix = &pattern[..open];
    let body = &pattern[open + 1..close];
    let suffix = &pattern[close + 1..];

    let mut out = Vec::new();
    for alt in body.split(',') {
        let candidate = format!("{prefix}{}{suffix}", alt.trim());
        out.push(candidate);
    }
    if out.is_empty() {
        vec![pattern.to_string()]
    } else {
        out
    }
}

fn wildcard_match_path(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (pn, tn) = (p.len(), t.len());
    // DP over pattern chars x text chars: O(P * T), zero exponential backtracking.
    let mut dp = vec![false; tn + 1];
    dp[0] = true;

    let mut pi = 0usize;
    while pi < pn {
        let mut next = vec![false; tn + 1];
        if p[pi] == '*' && pi + 1 < pn && p[pi + 1] == '*' {
            // `**` matches 0 or more chars including `/`
            let mut seen = false;
            for ti in 0..=tn {
                if dp[ti] {
                    seen = true;
                }
                next[ti] = seen;
            }
            pi += 2;
            // Optional trailing `/` after `**` (so `**/foo.rs` also matches `foo.rs`)
            if pi < pn && p[pi] == '/' {
                let mut slash_dp = vec![false; tn + 1];
                for ti in 0..=tn {
                    if dp[ti] || (ti > 0 && t[ti - 1] == '/' && next[ti - 1]) {
                        slash_dp[ti] = true;
                    }
                }
                dp = slash_dp;
                pi += 1;
                continue;
            }
        } else if p[pi] == '*' {
            // Single `*` matches 0 or more non-`/` characters
            for ti in 0..=tn {
                if dp[ti] || (ti > 0 && next[ti - 1] && t[ti - 1] != '/') {
                    next[ti] = true;
                }
            }
            pi += 1;
        } else if p[pi] == '?' {
            for ti in 0..tn {
                if dp[ti] && t[ti] != '/' {
                    next[ti + 1] = true;
                }
            }
            pi += 1;
        } else {
            let ch = p[pi];
            for ti in 0..tn {
                if dp[ti] && t[ti] == ch {
                    next[ti + 1] = true;
                }
            }
            pi += 1;
        }
        dp = next;
    }

    dp[tn]
}

/* =========================================================================
 * LineMatcher (Literal + Zero-Dependency Linear-Time Thompson NFA Regex)
 * ========================================================================= */

enum LineMatcher {
    LiteralSensitive(String),
    LiteralAsciiInsensitive(Vec<u8>),
    LiteralUnicodeInsensitive(String),
    Regex(MiniRegex),
}

impl LineMatcher {
    fn literal(query: &str, case_sensitive: bool) -> Self {
        if case_sensitive {
            Self::LiteralSensitive(query.to_string())
        } else if query.is_ascii() {
            Self::LiteralAsciiInsensitive(query.as_bytes().iter().map(u8::to_ascii_lowercase).collect())
        } else {
            Self::LiteralUnicodeInsensitive(query.to_lowercase())
        }
    }

    fn compile(query: &str, case_sensitive: bool, use_regex: bool) -> Result<Self, String> {
        if !use_regex {
            return Ok(Self::literal(query, case_sensitive));
        }
        Ok(Self::Regex(MiniRegex::compile(query, case_sensitive)?))
    }

    fn find_first(&self, line: &str) -> Option<(usize, usize)> {
        match self {
            Self::LiteralSensitive(needle) => {
                if needle.is_empty() {
                    return None;
                }
                let start = line.find(needle.as_str())?;
                Some((start, start + needle.len()))
            }
            Self::LiteralAsciiInsensitive(needle_lower) => {
                if needle_lower.is_empty() {
                    return None;
                }
                let hay = line.as_bytes();
                let n = needle_lower.len();
                if hay.len() < n {
                    return None;
                }
                let first = needle_lower[0];
                for i in 0..=(hay.len() - n) {
                    if hay[i].to_ascii_lowercase() == first
                        && hay[i..i + n]
                            .iter()
                            .zip(needle_lower.iter())
                            .all(|(a, b)| a.to_ascii_lowercase() == *b)
                    {
                        return Some((i, i + n));
                    }
                }
                None
            }
            Self::LiteralUnicodeInsensitive(needle_lower) => {
                if needle_lower.is_empty() {
                    return None;
                }
                // Track char-by-char lowercased mapping so we always return exact valid byte bounds on `line`.
                let mut lowered = String::with_capacity(line.len());
                let mut orig_start_for_lower_byte: Vec<usize> = Vec::with_capacity(line.len() + 1);
                let mut orig_end_for_lower_byte: Vec<usize> = Vec::with_capacity(line.len() + 1);
                for (orig_idx, ch) in line.char_indices() {
                    let orig_end = orig_idx + ch.len_utf8();
                    for lch in ch.to_lowercase() {
                        let start_len = lowered.len();
                        lowered.push(lch);
                        for _ in start_len..lowered.len() {
                            orig_start_for_lower_byte.push(orig_idx);
                            orig_end_for_lower_byte.push(orig_end);
                        }
                    }
                }
                let found = lowered.find(needle_lower.as_str())?;
                let found_end = found + needle_lower.len();
                let orig_s = *orig_start_for_lower_byte.get(found)?;
                let orig_e = *orig_end_for_lower_byte.get(found_end.saturating_sub(1))?;
                Some((orig_s, orig_e))
            }
            Self::Regex(re) => re.find_first(line),
        }
    }
}

/* ── Compact Linear-Time Thompson NFA Regex Engine (Zero External Crates) ── */

const MAX_REGEX_QUANTIFIER_REPEAT: usize = 64;
const MAX_NFA_STATES: usize = 4096;

#[derive(Debug, Clone)]
enum CharMatcher {
    Any,
    Literal(char),
    Class {
        negated: bool,
        singles: Vec<char>,
        ranges: Vec<(char, char)>,
        shorthands: Vec<CharShorthand>,
    },
}

#[derive(Debug, Clone, Copy)]
enum CharShorthand {
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

impl CharMatcher {
    fn matches(&self, ch: char, case_sensitive: bool) -> bool {
        match self {
            Self::Any => ch != '\n' && ch != '\r',
            Self::Literal(target) => eq_char(ch, *target, case_sensitive),
            Self::Class {
                negated,
                singles,
                ranges,
                shorthands,
            } => {
                let mut hit = singles.iter().any(|&c| eq_char(ch, c, case_sensitive));
                if !hit {
                    hit = ranges.iter().any(|&(lo, hi)| {
                        if case_sensitive {
                            ch >= lo && ch <= hi
                        } else {
                            let lc = ch.to_ascii_lowercase();
                            let llo = lo.to_ascii_lowercase();
                            let lhi = hi.to_ascii_lowercase();
                            (ch >= lo && ch <= hi) || (lc >= llo && lc <= lhi)
                        }
                    });
                }
                if !hit {
                    hit = shorthands.iter().any(|s| s.matches(ch));
                }
                if *negated { !hit } else { hit }
            }
        }
    }
}

impl CharShorthand {
    fn matches(self, ch: char) -> bool {
        match self {
            Self::Digit => ch.is_ascii_digit(),
            Self::NotDigit => !ch.is_ascii_digit(),
            Self::Word => ch.is_alphanumeric() || ch == '_',
            Self::NotWord => !(ch.is_alphanumeric() || ch == '_'),
            Self::Space => ch.is_whitespace(),
            Self::NotSpace => !ch.is_whitespace(),
        }
    }
}

fn eq_char(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive || a == b {
        return a == b;
    }
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(&b);
    }
    a.to_lowercase().eq(b.to_lowercase())
}

#[derive(Debug, Clone)]
enum RegexAst {
    Empty,
    Atom(CharMatcher),
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
    Seq(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        inner: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
}

#[derive(Debug, Clone)]
enum NfaInst {
    Match,
    Char(CharMatcher, usize),
    AnchorStart(usize),
    AnchorEnd(usize),
    WordBoundary(bool, usize),
    Jump(usize),
    Split(usize, usize),
}

struct MiniRegex {
    insts: Vec<NfaInst>,
    case_sensitive: bool,
}

impl MiniRegex {
    fn compile(pattern: &str, mut case_sensitive: bool) -> Result<Self, String> {
        let mut pat = pattern;
        if let Some(rest) = pat.strip_prefix("(?i)") {
            case_sensitive = false;
            pat = rest;
        } else if let Some(rest) = pat.strip_prefix("(?-i)") {
            case_sensitive = true;
            pat = rest;
        }
        let chars: Vec<char> = pat.chars().collect();
        let mut parser = RegexParser { chars, pos: 0 };
        let ast = parser.parse_alt()?;
        if parser.pos < parser.chars.len() {
            return Err(format!(
                "正则表达式语法错误：意外字符 '{}'",
                parser.chars[parser.pos]
            ));
        }
        let mut compiler = NfaCompiler { insts: Vec::new() };
        compiler.emit(&ast)?;
        compiler.push(NfaInst::Match)?;
        Ok(Self {
            insts: compiler.insts,
            case_sensitive,
        })
    }

    fn find_first(&self, line: &str) -> Option<(usize, usize)> {
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let n_chars = chars.len();
        let n_states = self.insts.len();

        // Try starting from each character index (leftmost match first), running linear-time NFA.
        for start_ci in 0..=n_chars {
            let start_byte = if start_ci < n_chars {
                chars[start_ci].0
            } else {
                line.len()
            };
            if let Some(end_byte) = self.run_from(line, &chars, start_ci, n_states) {
                return Some((start_byte, end_byte));
            }
        }
        None
    }

    fn run_from(
        &self,
        line: &str,
        chars: &[(usize, char)],
        start_ci: usize,
        n_states: usize,
    ) -> Option<usize> {
        let mut current: Vec<usize> = Vec::new();
        let mut next: Vec<usize> = Vec::new();
        let mut gen_marks = vec![0usize; n_states];
        let mut gen = 1usize;

        let mut best_end: Option<usize> = None;

        self.add_epsilon(0, start_ci, chars, &mut current, &mut gen_marks, gen);

        for ci in start_ci..=chars.len() {
            let cur_byte = if ci < chars.len() {
                chars[ci].0
            } else {
                line.len()
            };
            let mut matched_here = false;
            for &pc in &current {
                if matches!(self.insts[pc], NfaInst::Match) {
                    best_end = Some(cur_byte);
                    matched_here = true;
                    break;
                }
            }
            // If a lazy branch already matched at highest priority, stop expanding lower-priority threads.
            if matched_here && current.first().is_some_and(|&pc| matches!(self.insts[pc], NfaInst::Match)) {
                return best_end;
            }
            if ci == chars.len() || current.is_empty() {
                break;
            }

            let ch = chars[ci].1;
            gen += 1;
            next.clear();
            for &pc in &current {
                match &self.insts[pc] {
                    NfaInst::Char(cm, target) => {
                        if cm.matches(ch, self.case_sensitive) {
                            self.add_epsilon(*target, ci + 1, chars, &mut next, &mut gen_marks, gen);
                        }
                    }
                    NfaInst::Match => {
                        // Prefer leftmost-longest unless Match was already priority 0 above.
                        break;
                    }
                    _ => {}
                }
            }
            std::mem::swap(&mut current, &mut next);
        }

        best_end
    }

    fn add_epsilon(
        &self,
        pc: usize,
        ci: usize,
        chars: &[(usize, char)],
        out: &mut Vec<usize>,
        gen_marks: &mut [usize],
        gen: usize,
    ) {
        let mut stack = vec![pc];
        while let Some(cur) = stack.pop() {
            if cur >= self.insts.len() || gen_marks[cur] == gen {
                continue;
            }
            gen_marks[cur] = gen;
            match self.insts[cur] {
                NfaInst::Jump(t) => stack.push(t),
                NfaInst::Split(a, b) => {
                    // Push b first so a is popped first (preserves greedy/lazy priority!).
                    stack.push(b);
                    stack.push(a);
                }
                NfaInst::AnchorStart(t) => {
                    if ci == 0 {
                        stack.push(t);
                    }
                }
                NfaInst::AnchorEnd(t) => {
                    if ci == chars.len() {
                        stack.push(t);
                    }
                }
                NfaInst::WordBoundary(is_boundary, t) => {
                    let prev_word = ci > 0 && CharShorthand::Word.matches(chars[ci - 1].1);
                    let next_word = ci < chars.len() && CharShorthand::Word.matches(chars[ci].1);
                    if (prev_word != next_word) == is_boundary {
                        stack.push(t);
                    }
                }
                NfaInst::Char(_, _) | NfaInst::Match => out.push(cur),
            }
        }
    }
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
}

impl RegexParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse_alt(&mut self) -> Result<RegexAst, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.next();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.remove(0))
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<RegexAst, String> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == ')' || ch == '|' {
                break;
            }
            let atom = self.parse_atom()?;
            let quantified = self.parse_quantifier(atom)?;
            items.push(quantified);
        }
        match items.len() {
            0 => Ok(RegexAst::Empty),
            1 => Ok(items.remove(0)),
            _ => Ok(RegexAst::Seq(items)),
        }
    }

    fn parse_atom(&mut self) -> Result<RegexAst, String> {
        let ch = self
            .next()
            .ok_or_else(|| "正则表达式意外结束".to_string())?;
        match ch {
            '*' | '+' | '?' => Err(format!("正则表达式语法错误：量词 '{ch}' 缺少作用目标")),
            '^' => Ok(RegexAst::AnchorStart),
            '$' => Ok(RegexAst::AnchorEnd),
            '.' => Ok(RegexAst::Atom(CharMatcher::Any)),
            '(' => {
                // Support `(?:...)` non-capturing groups
                if self.peek() == Some('?')
                    && self.chars.get(self.pos + 1) == Some(&':')
                {
                    self.pos += 2;
                }
                let inner = self.parse_alt()?;
                if self.next() != Some(')') {
                    return Err("正则表达式语法错误：缺少右括号 ')'".to_string());
                }
                Ok(inner)
            }
            '[' => self.parse_char_class(),
            '\\' => self.parse_escape_atom(),
            lit => Ok(RegexAst::Atom(CharMatcher::Literal(lit))),
        }
    }

    fn parse_escape_atom(&mut self) -> Result<RegexAst, String> {
        let esc = self
            .next()
            .ok_or_else(|| "正则表达式语法错误：末尾存在孤立的反斜杠 '\\'".to_string())?;
        match esc {
            'b' => Ok(RegexAst::WordBoundary(true)),
            'B' => Ok(RegexAst::WordBoundary(false)),
            'd' => Ok(RegexAst::Atom(shorthand_class(CharShorthand::Digit))),
            'D' => Ok(RegexAst::Atom(shorthand_class(CharShorthand::NotDigit))),
            'w' => Ok(RegexAst::Atom(shorthand_class(CharShorthand::Word))),
            'W' => Ok(RegexAst::Atom(shorthand_class(CharShorthand::NotWord))),
            's' => Ok(RegexAst::Atom(shorthand_class(CharShorthand::Space))),
            'S' => Ok(RegexAst::Atom(shorthand_class(CharShorthand::NotSpace))),
            't' => Ok(RegexAst::Atom(CharMatcher::Literal('\t'))),
            'n' => Ok(RegexAst::Atom(CharMatcher::Literal('\n'))),
            'r' => Ok(RegexAst::Atom(CharMatcher::Literal('\r'))),
            other => Ok(RegexAst::Atom(CharMatcher::Literal(other))),
        }
    }

    fn parse_char_class(&mut self) -> Result<RegexAst, String> {
        let mut negated = false;
        if self.peek() == Some('^') {
            negated = true;
            self.next();
        }
        let mut singles = Vec::new();
        let mut ranges = Vec::new();
        let mut shorthands = Vec::new();
        let mut first = true;

        while let Some(ch) = self.next() {
            if ch == ']' && !first {
                return Ok(RegexAst::Atom(CharMatcher::Class {
                    negated,
                    singles,
                    ranges,
                    shorthands,
                }));
            }
            first = false;

            let item_char = if ch == '\\' {
                let esc = self
                    .next()
                    .ok_or_else(|| "正则表达式语法错误：字符类中的转义未闭合".to_string())?;
                match esc {
                    'd' => {
                        shorthands.push(CharShorthand::Digit);
                        continue;
                    }
                    'D' => {
                        shorthands.push(CharShorthand::NotDigit);
                        continue;
                    }
                    'w' => {
                        shorthands.push(CharShorthand::Word);
                        continue;
                    }
                    'W' => {
                        shorthands.push(CharShorthand::NotWord);
                        continue;
                    }
                    's' => {
                        shorthands.push(CharShorthand::Space);
                        continue;
                    }
                    'S' => {
                        shorthands.push(CharShorthand::NotSpace);
                        continue;
                    }
                    't' => '\t',
                    'n' => '\n',
                    'r' => '\r',
                    other => other,
                }
            } else {
                ch
            };

            if self.peek() == Some('-') && self.chars.get(self.pos + 1) != Some(&']') {
                self.next(); // consume '-'
                let end_ch = match self.next() {
                    Some('\\') => self
                        .next()
                        .ok_or_else(|| "正则表达式语法错误：字符范围转义未闭合".to_string())?,
                    Some(c) => c,
                    None => return Err("正则表达式语法错误：字符类 '[' 未闭合".to_string()),
                };
                if item_char > end_ch {
                    return Err(format!(
                        "正则表达式语法错误：字符范围 '{item_char}-{end_ch}' 无效"
                    ));
                }
                ranges.push((item_char, end_ch));
            } else {
                singles.push(item_char);
            }
        }

        Err("正则表达式语法错误：字符类 '[' 未闭合".to_string())
    }

    fn parse_quantifier(&mut self, atom: RegexAst) -> Result<RegexAst, String> {
        let Some(ch) = self.peek() else {
            return Ok(atom);
        };
        let (min, max) = match ch {
            '*' => {
                self.next();
                (0, None)
            }
            '+' => {
                self.next();
                (1, None)
            }
            '?' => {
                self.next();
                (0, Some(1))
            }
            '{' => {
                if let Some(bounds) = self.try_parse_brace_quantifier()? {
                    bounds
                } else {
                    return Ok(atom);
                }
            }
            _ => return Ok(atom),
        };

        let lazy = if self.peek() == Some('?') {
            self.next();
            true
        } else {
            false
        };

        Ok(RegexAst::Repeat {
            inner: Box::new(atom),
            min,
            max,
            lazy,
        })
    }

    fn try_parse_brace_quantifier(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let saved = self.pos;
        self.next(); // '{'
        let Some(min) = self.read_uint() else {
            self.pos = saved;
            return Ok(None);
        };
        let max = if self.peek() == Some(',') {
            self.next();
            if self.peek() == Some('}') {
                None
            } else {
                let Some(m) = self.read_uint() else {
                    self.pos = saved;
                    return Ok(None);
                };
                if m < min {
                    return Err(format!("正则表达式语法错误：量词 {{{min},{m}}} 下界大于上界"));
                }
                Some(m)
            }
        } else {
            Some(min)
        };
        if self.peek() != Some('}') {
            self.pos = saved;
            return Ok(None);
        }
        self.next(); // '}'
        if min > MAX_REGEX_QUANTIFIER_REPEAT
            || max.is_some_and(|m| m > MAX_REGEX_QUANTIFIER_REPEAT)
        {
            return Err("正则表达式语法错误：量词重复次数超过安全上限".to_string());
        }
        Ok(Some((min, max)))
    }

    fn read_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val = 0usize;
        while let Some(c) = self.peek() {
            if let Some(d) = c.to_digit(10) {
                self.next();
                val = val.saturating_mul(10).saturating_add(d as usize);
            } else {
                break;
            }
        }
        if self.pos == start { None } else { Some(val) }
    }
}

fn shorthand_class(s: CharShorthand) -> CharMatcher {
    CharMatcher::Class {
        negated: false,
        singles: Vec::new(),
        ranges: Vec::new(),
        shorthands: vec![s],
    }
}

struct NfaCompiler {
    insts: Vec<NfaInst>,
}

impl NfaCompiler {
    fn push(&mut self, inst: NfaInst) -> Result<usize, String> {
        if self.insts.len() >= MAX_NFA_STATES {
            return Err("正则表达式过于复杂，超过状态机上限".to_string());
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn emit(&mut self, ast: &RegexAst) -> Result<(), String> {
        match ast {
            RegexAst::Empty => Ok(()),
            RegexAst::Atom(cm) => {
                let next = self.insts.len() + 1;
                self.push(NfaInst::Char(cm.clone(), next))?;
                Ok(())
            }
            RegexAst::AnchorStart => {
                let next = self.insts.len() + 1;
                self.push(NfaInst::AnchorStart(next))?;
                Ok(())
            }
            RegexAst::AnchorEnd => {
                let next = self.insts.len() + 1;
                self.push(NfaInst::AnchorEnd(next))?;
                Ok(())
            }
            RegexAst::WordBoundary(b) => {
                let next = self.insts.len() + 1;
                self.push(NfaInst::WordBoundary(*b, next))?;
                Ok(())
            }
            RegexAst::Seq(items) => {
                for item in items {
                    self.emit(item)?;
                }
                Ok(())
            }
            RegexAst::Alt(branches) => {
                if branches.is_empty() {
                    return Ok(());
                }
                let mut jump_ends = Vec::with_capacity(branches.len());
                for (i, branch) in branches.iter().enumerate() {
                    if i + 1 < branches.len() {
                        let split_idx = self.push(NfaInst::Split(0, 0))?;
                        let branch_start = self.insts.len();
                        self.emit(branch)?;
                        let jump_idx = self.push(NfaInst::Jump(0))?;
                        jump_ends.push(jump_idx);
                        let next_branch = self.insts.len();
                        self.insts[split_idx] = NfaInst::Split(branch_start, next_branch);
                    } else {
                        self.emit(branch)?;
                    }
                }
                let end = self.insts.len();
                for j in jump_ends {
                    self.insts[j] = NfaInst::Jump(end);
                }
                Ok(())
            }
            RegexAst::Repeat {
                inner,
                min,
                max,
                lazy,
            } => {
                for _ in 0..*min {
                    self.emit(inner)?;
                }
                match max {
                    Some(max_n) => {
                        for _ in *min..*max_n {
                            let split_idx = self.push(NfaInst::Split(0, 0))?;
                            let body_start = self.insts.len();
                            self.emit(inner)?;
                            let after = self.insts.len();
                            self.insts[split_idx] = if *lazy {
                                NfaInst::Split(after, body_start)
                            } else {
                                NfaInst::Split(body_start, after)
                            };
                        }
                    }
                    None => {
                        let split_idx = self.push(NfaInst::Split(0, 0))?;
                        let body_start = self.insts.len();
                        self.emit(inner)?;
                        self.push(NfaInst::Jump(split_idx))?;
                        let after = self.insts.len();
                        self.insts[split_idx] = if *lazy {
                            NfaInst::Split(after, body_start)
                        } else {
                            NfaInst::Split(body_start, after)
                        };
                    }
                }
                Ok(())
            }
        }
    }
}

/* =========================================================================
 * Fast Zero-Dependency File Symbol Outline Extractor
 * ========================================================================= */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymbolLang {
    TypeScript,
    Rust,
    Python,
    Go,
    Swift,
    Markdown,
    Unknown,
}

fn detect_symbol_lang(path: &Path) -> SymbolLang {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs") => SymbolLang::TypeScript,
        Some("rs") => SymbolLang::Rust,
        Some("py" | "pyi") => SymbolLang::Python,
        Some("go") => SymbolLang::Go,
        Some("swift") => SymbolLang::Swift,
        Some("md" | "mdx" | "markdown") => SymbolLang::Markdown,
        _ => SymbolLang::Unknown,
    }
}

/// Extracts top-level / structural code symbols from source files with zero external parsers.
///
/// Supports TypeScript/JavaScript, Rust, Python, Go, Swift, and Markdown (`#`..`####` headings).
pub fn extract_file_symbols(path: &Path, content: &str) -> Vec<CodeSymbolItem> {
    let lang = detect_symbol_lang(path);
    let mut out = match lang {
        SymbolLang::TypeScript => extract_ts_js_symbols(content),
        SymbolLang::Rust => extract_rust_symbols(content),
        SymbolLang::Python => extract_python_symbols(content),
        SymbolLang::Go => extract_go_symbols(content),
        SymbolLang::Swift => extract_swift_symbols(content),
        SymbolLang::Markdown => extract_markdown_symbols(content),
        SymbolLang::Unknown => Vec::new(),
    };
    out.truncate(MAX_SYMBOLS_PER_FILE);
    out
}

fn sanitize_detail(raw: &str) -> String {
    let single_line = raw.trim().replace('\t', " ");
    let redacted = redact_secrets(&single_line).redacted_text;
    let char_count = redacted.chars().count();
    if char_count <= MAX_SYMBOL_DETAIL_CHARS {
        redacted
    } else {
        let mut s: String = redacted.chars().take(MAX_SYMBOL_DETAIL_CHARS - 1).collect();
        s.push('…');
        s
    }
}

fn is_ident_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_' || ch == '$'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

fn take_ident(s: &str) -> Option<&str> {
    let trimmed = s.trim_start();
    let mut chars = trimmed.char_indices();
    let (_, first) = chars.next()?;
    if !is_ident_start(first) {
        return None;
    }
    let mut end = first.len_utf8();
    for (idx, ch) in chars {
        if is_ident_continue(ch) {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    Some(&trimmed[..end])
}

fn strip_keyword<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    match rest.chars().next() {
        Some(ch) if is_ident_continue(ch) => None,
        _ => Some(rest.trim_start()),
    }
}

/// Tracks C-style `/* ... */` block comments across lines and strips single-line comments.
fn strip_c_line_comment_stateful(line: &str, in_block_comment: &mut bool) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    while i < bytes.len() {
        if *in_block_comment {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        let b = bytes[i];
        if in_single || in_double {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if (in_single && b == b'\'') || (in_double && b == b'"') {
                in_single = false;
                in_double = false;
            }
            let ch = line[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block_comment = true;
            i += 2;
            continue;
        }
        if b == b'\'' {
            in_single = true;
        } else if b == b'"' {
            in_double = true;
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn push_symbol(out: &mut Vec<CodeSymbolItem>, name: &str, kind: &str, line: usize, detail: &str) {
    if out.len() >= MAX_SYMBOLS_PER_FILE || name.is_empty() {
        return;
    }
    out.push(CodeSymbolItem {
        name: name.to_string(),
        kind: kind.to_string(),
        line,
        detail: sanitize_detail(detail),
    });
}

fn extract_ts_js_symbols(content: &str) -> Vec<CodeSymbolItem> {
    let mut out = Vec::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let code = strip_c_line_comment_stateful(raw_line, &mut in_block_comment);
        let indent = code.len() - code.trim_start().len();
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut rest = trimmed;
        let mut is_exported = false;
        if let Some(after) = strip_keyword(rest, "export") {
            is_exported = true;
            rest = after;
        }
        if let Some(after) = strip_keyword(rest, "default") {
            rest = after;
        }
        if let Some(after) = strip_keyword(rest, "declare") {
            rest = after;
        }
        if let Some(after) = strip_keyword(rest, "abstract") {
            rest = after;
        }
        if let Some(after) = strip_keyword(rest, "async") {
            rest = after;
        }

        // `function name(...)` or `function* name(...)`
        if let Some(after_fn) = strip_keyword(rest, "function") {
            let after_star = after_fn.trim_start_matches('*').trim_start();
            if let Some(name) = take_ident(after_star) {
                push_symbol(&mut out, name, "function", line_num, trimmed);
                continue;
            }
        }

        // `class Name`
        if let Some(after_cls) = strip_keyword(rest, "class") {
            if let Some(name) = take_ident(after_cls) {
                push_symbol(&mut out, name, "class", line_num, trimmed);
                continue;
            }
        }

        // `interface Name`
        if let Some(after_iface) = strip_keyword(rest, "interface") {
            if let Some(name) = take_ident(after_iface) {
                push_symbol(&mut out, name, "interface", line_num, trimmed);
                continue;
            }
        }

        // `type Name = ...`
        if let Some(after_type) = strip_keyword(rest, "type") {
            if let Some(name) = take_ident(after_type) {
                let after_name = after_type[name.len()..].trim_start();
                if after_name.starts_with('=') || after_name.starts_with('<') {
                    push_symbol(&mut out, name, "type", line_num, trimmed);
                    continue;
                }
            }
        }

        // `const enum Name` or `enum Name`
        if let Some(after_const) = strip_keyword(rest, "const") {
            if let Some(after_enum) = strip_keyword(after_const, "enum") {
                if let Some(name) = take_ident(after_enum) {
                    push_symbol(&mut out, name, "enum", line_num, trimmed);
                    continue;
                }
            }
        }
        if let Some(after_enum) = strip_keyword(rest, "enum") {
            if let Some(name) = take_ident(after_enum) {
                push_symbol(&mut out, name, "enum", line_num, trimmed);
                continue;
            }
        }

        // Top-level or exported `const Name = ...` (distinguishes arrow/function components vs constants)
        if (is_exported || indent == 0) && strip_keyword(rest, "const").is_some() {
            if let Some(after_const) = strip_keyword(rest, "const") {
                if let Some(name) = take_ident(after_const) {
                    let after_name = after_const[name.len()..].trim_start();
                    if after_name.starts_with('=') || after_name.starts_with(':') {
                        let is_fn_expr = trimmed.contains("=>")
                            || trimmed.contains("= function")
                            || trimmed.contains("= async function")
                            || trimmed.contains("React.memo(")
                            || trimmed.contains("React.forwardRef(")
                            || trimmed.contains("forwardRef(");
                        let kind = if is_fn_expr { "function" } else { "const" };
                        push_symbol(&mut out, name, kind, line_num, trimmed);
                        continue;
                    }
                }
            }
        }
    }

    out
}

fn strip_rust_visibility(mut s: &str) -> &str {
    if let Some(after_pub) = strip_keyword(s, "pub") {
        s = after_pub;
        if s.starts_with('(') {
            if let Some(close) = s.find(')') {
                s = s[close + 1..].trim_start();
            }
        }
    }
    s
}

fn extract_rust_symbols(content: &str) -> Vec<CodeSymbolItem> {
    let mut out = Vec::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let code = strip_c_line_comment_stateful(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let mut rest = strip_rust_visibility(trimmed);
        // Strip optional Rust modifiers before item keyword
        let mut had_const_modifier = false;
        loop {
            if let Some(after) = strip_keyword(rest, "default") {
                rest = after;
            } else if let Some(after) = strip_keyword(rest, "async") {
                rest = after;
            } else if let Some(after) = strip_keyword(rest, "unsafe") {
                rest = after;
            } else if let Some(after) = strip_keyword(rest, "const") {
                // Distinguish `const fn foo` vs `const FOO: Type`
                if strip_keyword(after, "fn").is_some()
                    || strip_keyword(after, "unsafe").is_some()
                    || strip_keyword(after, "extern").is_some()
                {
                    had_const_modifier = true;
                    rest = after;
                } else {
                    break;
                }
            } else if let Some(after) = strip_keyword(rest, "extern") {
                // Skip optional ABI literal `"C"`
                let mut cur = after;
                if cur.starts_with('"') {
                    if let Some(end_q) = cur[1..].find('"') {
                        cur = cur[end_q + 2..].trim_start();
                    }
                }
                rest = cur;
            } else {
                break;
            }
        }

        if let Some(after_fn) = strip_keyword(rest, "fn") {
            if let Some(name) = take_ident(after_fn) {
                push_symbol(&mut out, name, "function", line_num, trimmed);
                continue;
            }
        }

        if had_const_modifier {
            continue;
        }

        if let Some(after_struct) = strip_keyword(rest, "struct") {
            if let Some(name) = take_ident(after_struct) {
                push_symbol(&mut out, name, "struct", line_num, trimmed);
                continue;
            }
        }

        if let Some(after_enum) = strip_keyword(rest, "enum") {
            if let Some(name) = take_ident(after_enum) {
                push_symbol(&mut out, name, "enum", line_num, trimmed);
                continue;
            }
        }

        if let Some(after_trait) = strip_keyword(rest, "trait") {
            if let Some(name) = take_ident(after_trait) {
                push_symbol(&mut out, name, "trait", line_num, trimmed);
                continue;
            }
        }

        if let Some(after_type) = strip_keyword(rest, "type") {
            if let Some(name) = take_ident(after_type) {
                push_symbol(&mut out, name, "type", line_num, trimmed);
                continue;
            }
        }

        if let Some(after_impl) = strip_keyword(rest, "impl") {
            let sig = after_impl
                .split(['{', ';'])
                .next()
                .unwrap_or("")
                .split(" where ")
                .next()
                .unwrap_or("")
                .trim();
            if !sig.is_empty() {
                let impl_name = format!("impl {}", compact_generics_prefix(sig));
                push_symbol(&mut out, &impl_name, "type", line_num, trimmed);
                continue;
            }
        }

        if let Some(after_mod) = strip_keyword(rest, "mod") {
            if let Some(name) = take_ident(after_mod) {
                let mod_name = format!("mod {name}");
                push_symbol(&mut out, &mod_name, "type", line_num, trimmed);
                continue;
            }
        }

        // Top-level `const` / `static`
        let indent = code.len() - code.trim_start().len();
        if indent == 0 {
            if let Some(after_const) = strip_keyword(rest, "const") {
                if let Some(name) = take_ident(after_const) {
                    push_symbol(&mut out, name, "const", line_num, trimmed);
                    continue;
                }
            }
            if let Some(after_static) = strip_keyword(rest, "static") {
                let after_mut = strip_keyword(after_static, "mut").unwrap_or(after_static);
                if let Some(name) = take_ident(after_mut) {
                    push_symbol(&mut out, name, "const", line_num, trimmed);
                    continue;
                }
            }
        }
    }

    out
}

fn compact_generics_prefix(sig: &str) -> &str {
    let trimmed = sig.trim();
    if !trimmed.starts_with('<') {
        return trimmed;
    }
    let mut depth = 0usize;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let rest = trimmed[idx + 1..].trim();
                    return if rest.is_empty() { trimmed } else { rest };
                }
            }
            _ => {}
        }
    }
    trimmed
}

fn extract_python_symbols(content: &str) -> Vec<CodeSymbolItem> {
    let mut out = Vec::new();
    let mut in_triple_quote: Option<&'static str> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Basic triple-quoted docstring skip so doc examples aren't parsed as defs.
        if let Some(delim) = in_triple_quote {
            if trimmed.contains(delim) {
                in_triple_quote = None;
            }
            continue;
        }
        for delim in ["\"\"\"", "'''"] {
            if trimmed.starts_with(delim) {
                let rest = &trimmed[3..];
                if !rest.contains(delim) {
                    in_triple_quote = Some(delim);
                }
                break;
            }
        }
        if in_triple_quote.is_some() || trimmed.starts_with("\"\"\"") || trimmed.starts_with("'''") {
            continue;
        }

        let rest = strip_keyword(trimmed, "async").unwrap_or(trimmed);
        if let Some(after_def) = strip_keyword(rest, "def") {
            if let Some(name) = take_ident(after_def) {
                push_symbol(&mut out, name, "function", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_cls) = strip_keyword(trimmed, "class") {
            if let Some(name) = take_ident(after_cls) {
                push_symbol(&mut out, name, "class", line_num, trimmed);
                continue;
            }
        }

        // Top-level UPPER_CASE constants
        let indent = raw_line.len() - raw_line.trim_start().len();
        if indent == 0 {
            if let Some(name) = take_ident(trimmed) {
                if name.len() >= 2
                    && name
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                    && name.chars().any(|c| c.is_ascii_uppercase())
                {
                    let after_name = trimmed[name.len()..].trim_start();
                    if (after_name.starts_with('=') && !after_name.starts_with("=="))
                        || after_name.starts_with(':')
                    {
                        push_symbol(&mut out, name, "const", line_num, trimmed);
                    }
                }
            }
        }
    }

    out
}

fn extract_go_symbols(content: &str) -> Vec<CodeSymbolItem> {
    let mut out = Vec::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let code = strip_c_line_comment_stateful(raw_line, &mut in_block_comment);
        let indent = code.len() - code.trim_start().len();
        let trimmed = code.trim();
        if trimmed.is_empty() || indent > 0 {
            continue;
        }

        if let Some(after_func) = strip_keyword(trimmed, "func") {
            if after_func.starts_with('(') {
                // Method with receiver: `func (s *Server) Handle(...)`
                if let Some(close) = after_func.find(')') {
                    let recv = after_func[1..close].trim();
                    let recv_type = recv
                        .split_whitespace()
                        .last()
                        .unwrap_or("")
                        .trim_start_matches('*');
                    let rest = after_func[close + 1..].trim_start();
                    if let Some(method_name) = take_ident(rest) {
                        let full = if recv_type.is_empty() {
                            method_name.to_string()
                        } else {
                            format!("{recv_type}.{method_name}")
                        };
                        push_symbol(&mut out, &full, "function", line_num, trimmed);
                        continue;
                    }
                }
            } else if let Some(name) = take_ident(after_func) {
                push_symbol(&mut out, name, "function", line_num, trimmed);
                continue;
            }
        }

        if let Some(after_type) = strip_keyword(trimmed, "type") {
            if let Some(name) = take_ident(after_type) {
                let after_name = after_type[name.len()..].trim_start();
                let kind = if strip_keyword(after_name, "struct").is_some() {
                    "struct"
                } else if strip_keyword(after_name, "interface").is_some() {
                    "interface"
                } else {
                    "type"
                };
                push_symbol(&mut out, name, kind, line_num, trimmed);
                continue;
            }
        }

        if let Some(after_const) = strip_keyword(trimmed, "const") {
            if !after_const.starts_with('(') {
                if let Some(name) = take_ident(after_const) {
                    push_symbol(&mut out, name, "const", line_num, trimmed);
                    continue;
                }
            }
        }
    }

    out
}

fn extract_swift_symbols(content: &str) -> Vec<CodeSymbolItem> {
    let mut out = Vec::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let code = strip_c_line_comment_stateful(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut rest = trimmed;
        // Strip leading attributes like `@MainActor`, `@objc`, `@available(...)`
        while rest.starts_with('@') {
            if let Some(after_at) = rest.strip_prefix('@') {
                if let Some(attr) = take_ident(after_at) {
                    let mut next = after_at[attr.len()..].trim_start();
                    if next.starts_with('(') {
                        if let Some(close) = next.find(')') {
                            next = next[close + 1..].trim_start();
                        } else {
                            break;
                        }
                    }
                    rest = next;
                    continue;
                }
            }
            break;
        }

        // Strip Swift modifiers
        loop {
            let mut advanced = false;
            for kw in [
                "public",
                "private",
                "fileprivate",
                "internal",
                "open",
                "final",
                "static",
                "override",
                "mutating",
                "nonmutating",
                "indirect",
                "convenience",
                "required",
                "nonisolated",
            ] {
                if let Some(after) = strip_keyword(rest, kw) {
                    rest = after;
                    advanced = true;
                    break;
                }
            }
            if !advanced {
                break;
            }
        }

        if let Some(after_func) = strip_keyword(rest, "func") {
            if let Some(name) = take_ident(after_func) {
                push_symbol(&mut out, name, "function", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_struct) = strip_keyword(rest, "struct") {
            if let Some(name) = take_ident(after_struct) {
                push_symbol(&mut out, name, "struct", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_class) = strip_keyword(rest, "class") {
            if let Some(name) = take_ident(after_class) {
                push_symbol(&mut out, name, "class", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_actor) = strip_keyword(rest, "actor") {
            if let Some(name) = take_ident(after_actor) {
                push_symbol(&mut out, name, "class", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_enum) = strip_keyword(rest, "enum") {
            if let Some(name) = take_ident(after_enum) {
                push_symbol(&mut out, name, "enum", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_proto) = strip_keyword(rest, "protocol") {
            if let Some(name) = take_ident(after_proto) {
                push_symbol(&mut out, name, "interface", line_num, trimmed);
                continue;
            }
        }
        if let Some(after_ta) = strip_keyword(rest, "typealias") {
            if let Some(name) = take_ident(after_ta) {
                push_symbol(&mut out, name, "type", line_num, trimmed);
                continue;
            }
        }
    }

    out
}

fn extract_markdown_symbols(content: &str) -> Vec<CodeSymbolItem> {
    let mut out = Vec::new();
    let mut in_fence: Option<char> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_num = idx + 1;
        let trimmed = raw_line.trim();
        if let Some(fence_ch) = in_fence {
            if (fence_ch == '`' && trimmed.starts_with("```"))
                || (fence_ch == '~' && trimmed.starts_with("~~~"))
            {
                in_fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = Some('`');
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = Some('~');
            continue;
        }

        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=4).contains(&hashes) {
            let rest = &trimmed[hashes..];
            if rest.starts_with(' ') || rest.starts_with('\t') {
                let heading = rest.trim().trim_end_matches('#').trim();
                if !heading.is_empty() {
                    let level = format!("H{hashes}");
                    push_symbol(&mut out, heading, "heading", line_num, &level);
                }
            }
        }
    }

    out
}

/* =========================================================================
 * Comprehensive Unit Tests
 * ========================================================================= */

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn setup_fixture_workspace() -> TempDir {
        let tmp = TempDir::new().expect("tempdir");
        let root = tmp.path();

        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join(".ssh")).unwrap();
        fs::create_dir_all(root.join("ignored_dir")).unwrap();

        fs::write(root.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
        fs::write(
            root.join("src/app.ts"),
            concat!(
                "export interface SearchConfig { query: string }\n",
                "export async function runSearch(query: string) {\n",
                "  const flag = \"--version\";\n",
                "  // 中文匹配测试 target_token\n",
                "  return query + flag;\n",
                "}\n",
            ),
        )
        .unwrap();
        let fake_ant_key = [
            "sk-ant-",
            "api03-",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ]
        .concat();
        fs::write(
            root.join("src/engine.rs"),
            format!(
                "pub struct SearchEngine;\npub async fn run_search(input: &str) -> bool {{\n    let api_key = \"{fake_ant_key}\";\n    input.contains(\"target_token\") && !api_key.is_empty()\n}}\n",
            ),
        )
        .unwrap();
        fs::write(root.join("debug.log"), "target_token in gitignored log\n").unwrap();
        fs::write(
            root.join("ignored_dir/cache.ts"),
            "export const x = 'target_token';\n",
        )
        .unwrap();
        fs::write(
            root.join("node_modules/pkg/index.js"),
            "const a = 'target_token';\n",
        )
        .unwrap();
        fs::write(
            root.join(".env"),
            "SECRET_KEY=target_token_env_secret_value\n",
        )
        .unwrap();
        fs::write(
            root.join(".env.local"),
            "LOCAL_TOKEN=target_token_local_secret\n",
        )
        .unwrap();
        fs::write(root.join("private.pem"), "target_token_pem_key\n").unwrap();
        fs::write(root.join("tls.key"), "target_token_tls_key\n").unwrap();
        fs::write(root.join(".ssh/id_rsa"), "target_token_ssh_key\n").unwrap();

        // Binary file containing NUL byte within first 4 KiB
        let mut bin = b"header\0binary_payload_target_token\n".to_vec();
        bin.extend_from_slice(&[0u8; 64]);
        fs::write(root.join("src/blob.bin"), bin).unwrap();

        tmp
    }

    fn assert_search_invariants(resp: &CodeSearchResponse) {
        assert_eq!(resp.total_matches, 2, "expected matches only in src/app.ts & src/engine.rs, got: {resp:?}");
        let rels: Vec<&str> = resp.files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(rels, vec!["src/app.ts", "src/engine.rs"]);

        // Ensure gitignored, node_modules, binary, .env, .pem, .key, .ssh never surface
        for f in &resp.files {
            assert!(!f.relative_path.contains(".env"));
            assert!(!f.relative_path.contains(".pem"));
            assert!(!f.relative_path.contains(".key"));
            assert!(!f.relative_path.contains(".ssh"));
            assert!(!f.relative_path.contains("node_modules"));
            assert!(!f.relative_path.contains("ignored_dir"));
            assert!(!f.relative_path.ends_with(".log"));
            assert!(!f.relative_path.ends_with(".bin"));
        }

        // Verify UTF-16 highlight span matches exact substring in UTF-8 / CJK line
        let ts_match = &resp.files[0].matches[0];
        let u16_units: Vec<u16> = ts_match.line_text.encode_utf16().collect();
        let highlighted = String::from_utf16(&u16_units[ts_match.match_start..ts_match.match_end])
            .expect("valid utf16 slice");
        assert_eq!(highlighted, "target_token");
    }

    #[test]
    fn test_builtin_search_gitignore_binary_sensitive_and_secrets() {
        let tmp = setup_fixture_workspace();
        let root = fs::canonicalize(tmp.path()).unwrap();

        let resp = search_workspace_content_builtin(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "target_token".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: None,
                max_results: Some(50),
            },
        )
        .expect("builtin search should succeed");

        assert_eq!(resp.engine, "builtin");
        assert_search_invariants(&resp);

        // Secret redaction on live token inside ordinary source file
        let secret_resp = search_workspace_content_builtin(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "api_key".to_string(),
                case_sensitive: Some(false),
                use_regex: Some(false),
                file_glob: Some("*.rs".to_string()),
                max_results: Some(20),
            },
        )
        .expect("secret redaction search");
        assert_eq!(secret_resp.files.len(), 1);
        let snippet = &secret_resp.files[0].matches[0].line_text;
        let ant_prefix = ["sk-ant-", "api03-", "AAAA"].concat();
        assert!(
            !snippet.contains(&ant_prefix),
            "live secret leaked in preview: {snippet}"
        );
        assert!(
            snippet.contains("[REDACTED:"),
            "expected redaction marker in preview: {snippet}"
        );
    }

    #[test]
    fn test_ripgrep_search_if_installed_and_flag_injection_safety() {
        let tmp = setup_fixture_workspace();
        let root = fs::canonicalize(tmp.path()).unwrap();

        let resp = search_workspace_content(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "target_token".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: None,
                max_results: Some(50),
            },
        )
        .expect("search_workspace_content should succeed");

        if which::which("rg").is_ok() {
            assert_eq!(resp.engine, "ripgrep");
        } else {
            assert_eq!(resp.engine, "builtin");
        }
        assert_search_invariants(&resp);

        // Leading `-` flag injection test (`--version` must search literally, never execute --version!)
        let flag_resp = search_workspace_content(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "--version".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: Some("*.ts, *.rs".to_string()),
                max_results: Some(20),
            },
        )
        .expect("leading dash query must not inject flags");
        assert_eq!(flag_resp.total_matches, 1);
        assert_eq!(flag_resp.files[0].relative_path, "src/app.ts");
        assert!(flag_resp.files[0].matches[0].line_text.contains("--version"));

        // Attempting to force `.pem` via file_glob must still return 0 results
        let pem_attempt = search_workspace_content(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "target_token_pem_key".to_string(),
                case_sensitive: Some(false),
                use_regex: Some(false),
                file_glob: Some("*.pem".to_string()),
                max_results: Some(20),
            },
        )
        .expect("pem glob search should succeed cleanly with zero matches");
        assert_eq!(pem_attempt.total_matches, 0);

        // Secret redaction in ripgrep path too
        let secret_resp = search_workspace_content(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "api_key".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: Some("*.rs".to_string()),
                max_results: Some(20),
            },
        )
        .expect("rg secret redaction search");
        assert!(!secret_resp.files.is_empty());
        let snippet = &secret_resp.files[0].matches[0].line_text;
        let ant_prefix = ["sk-ant-", "api03-", "AAAA"].concat();
        assert!(!snippet.contains(&ant_prefix));
        assert!(snippet.contains("[REDACTED:"));
    }

    #[test]
    fn test_builtin_regex_and_glob_filtering_and_max_results_cap() {
        let tmp = setup_fixture_workspace();
        let root = fs::canonicalize(tmp.path()).unwrap();

        // Regex search across TS & Rust via builtin engine
        let re_resp = search_workspace_content_builtin(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: r"(async\s+)?(fn|function)\s+run_?[sS]earch".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(true),
                file_glob: Some("*.{ts,rs}".to_string()),
                max_results: Some(10),
            },
        )
        .expect("builtin regex search");
        assert_eq!(re_resp.total_matches, 2);

        // Invalid regex returns clear error
        assert!(
            search_workspace_content_builtin(
                &root,
                &CodeSearchRequest {
                    root_path: root.to_string_lossy().into_owned(),
                    query: "[unclosed(".to_string(),
                    case_sensitive: Some(true),
                    use_regex: Some(true),
                    file_glob: None,
                    max_results: Some(10),
                },
            )
            .is_err()
        );

        // ReDoS pattern finishes fast without hanging
        let redos_re = MiniRegex::compile("(a+)+b", true).unwrap();
        let evil = "a".repeat(200);
        assert_eq!(redos_re.find_first(&evil), None);

        // Capping via max_results sets truncated = true
        let capped = search_workspace_content_builtin(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "target_token".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: None,
                max_results: Some(1),
            },
        )
        .expect("capped search");
        assert_eq!(capped.total_matches, 1);
        assert!(capped.truncated);
    }

    #[test]
    fn test_extract_symbols_ts_rust_python_go_swift_markdown() {
        // TypeScript
        let ts = r#"
/* export function CommentedOut() {} */
export interface CodeSearchProps {
  rootPath: string;
}
export type SymbolKind = 'function' | 'class';
export enum EngineKind { Ripgrep, Builtin }
export class SearchController {}
export async function executeSearch(q: string) {}
export const PanelView = () => null;
export const MAX_ITEMS = 200;
"#;
        let ts_syms = extract_file_symbols(Path::new("Panel.tsx"), ts);
        let ts_pairs: Vec<(&str, &str)> = ts_syms
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            ts_pairs,
            vec![
                ("CodeSearchProps", "interface"),
                ("SymbolKind", "type"),
                ("EngineKind", "enum"),
                ("SearchController", "class"),
                ("executeSearch", "function"),
                ("PanelView", "function"),
                ("MAX_ITEMS", "const"),
            ]
        );

        // Rust
        let rs = r#"
pub mod nested;
pub const MAX_LIMIT: usize = 500;
pub struct Engine<T>(T);
pub enum Mode { Fast, Safe }
pub trait Searchable {
    fn run(&self);
}
impl<T> Engine<T> {
    pub async fn search(&self) {}
}
"#;
        let rs_syms = extract_file_symbols(Path::new("code_search.rs"), rs);
        let rs_pairs: Vec<(&str, &str)> = rs_syms
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            rs_pairs,
            vec![
                ("mod nested", "type"),
                ("MAX_LIMIT", "const"),
                ("Engine", "struct"),
                ("Mode", "enum"),
                ("Searchable", "trait"),
                ("run", "function"),
                ("impl Engine<T>", "type"),
                ("search", "function"),
            ]
        );

        // Python
        let py = r#"
"""
def fake_in_docstring():
    pass
"""
MAX_RETRIES = 3

class Indexer:
    async def build(self):
        pass

def helper():
    return 1
"#;
        let py_syms = extract_file_symbols(Path::new("indexer.py"), py);
        let py_pairs: Vec<(&str, &str)> = py_syms
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            py_pairs,
            vec![
                ("MAX_RETRIES", "const"),
                ("Indexer", "class"),
                ("build", "function"),
                ("helper", "function"),
            ]
        );

        // Go
        let go = r#"
package search

const DefaultLimit = 200
type Config struct { Limit int }
type Runner interface { Run() error }
func (c *Config) Validate() error { return nil }
func NewConfig() *Config { return nil }
"#;
        let go_syms = extract_file_symbols(Path::new("search.go"), go);
        let go_pairs: Vec<(&str, &str)> = go_syms
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            go_pairs,
            vec![
                ("DefaultLimit", "const"),
                ("Config", "struct"),
                ("Runner", "interface"),
                ("Config.Validate", "function"),
                ("NewConfig", "function"),
            ]
        );

        // Swift
        let swift = r#"
@MainActor
public final class SearchModel {}
struct QueryToken {}
enum MatchState { case idle }
protocol SearchEngineProtocol {}
public func runQuery() async {}
"#;
        let swift_syms = extract_file_symbols(Path::new("Search.swift"), swift);
        let swift_pairs: Vec<(&str, &str)> = swift_syms
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            swift_pairs,
            vec![
                ("SearchModel", "class"),
                ("QueryToken", "struct"),
                ("MatchState", "enum"),
                ("SearchEngineProtocol", "interface"),
                ("runQuery", "function"),
            ]
        );

        // Markdown (ignores `#` inside fenced code blocks!)
        let md = r#"
# Top Title
## Architecture
```bash
# not a heading
```
### Symbol Outline
#### Edge Cases
##### Level 5 ignored
"#;
        let md_syms = extract_file_symbols(Path::new("README.md"), md);
        let md_pairs: Vec<(&str, &str, &str)> = md_syms
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str(), s.detail.as_str()))
            .collect();
        assert_eq!(
            md_pairs,
            vec![
                ("Top Title", "heading", "H1"),
                ("Architecture", "heading", "H2"),
                ("Symbol Outline", "heading", "H3"),
                ("Edge Cases", "heading", "H4"),
            ]
        );

        // Secret value in a `const` declaration is redacted in symbol detail
        let fake_prod_key = [
            "sk-ant-",
            "api03-",
            "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        ]
        .concat();
        let secret_ts = format!("export const PROD_KEY = \"{fake_prod_key}\";\n");
        let secret_syms = extract_file_symbols(Path::new("keys.ts"), &secret_ts);
        assert_eq!(secret_syms.len(), 1);
        assert_eq!(secret_syms[0].name, "PROD_KEY");
        let ant_b_prefix = ["sk-ant-", "api03-", "BBBB"].concat();
        assert!(!secret_syms[0].detail.contains(&ant_b_prefix));
        assert!(secret_syms[0].detail.contains("[REDACTED:"));
    }

    #[test]
    fn test_glob_double_star_unicode_and_symlink_escape_blocked() {
        let base = TempDir::new().unwrap();
        let ws = base.path().join("ws");
        let outside = base.path().join("outside");
        fs::create_dir_all(ws.join("src/nested/deep")).unwrap();
        fs::create_dir_all(&outside).unwrap();

        fs::write(
            ws.join("src/nested/deep/module.ts"),
            "export const label = '中文搜索关键字Alpha';\n",
        )
        .unwrap();
        fs::write(outside.join("leak.ts"), "export const x = '中文搜索关键字Alpha';\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(outside.join("leak.ts"), ws.join("src/link_leak.ts")).unwrap();
        }

        let root = fs::canonicalize(&ws).unwrap();

        // Builtin engine: unicode case-insensitive + `**` glob + symlink escape blocked
        let builtin = search_workspace_content_builtin(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "中文搜索关键字alpha".to_string(),
                case_sensitive: Some(false),
                use_regex: Some(false),
                file_glob: Some("src/**/module.ts".to_string()),
                max_results: Some(20),
            },
        )
        .expect("builtin double-star + unicode search");
        assert_eq!(builtin.total_matches, 1);
        assert_eq!(builtin.files[0].relative_path, "src/nested/deep/module.ts");

        // Full engine (ripgrep or builtin): symlink pointing outside root must NEVER leak
        let full = search_workspace_content(
            &root,
            &CodeSearchRequest {
                root_path: root.to_string_lossy().into_owned(),
                query: "中文搜索关键字".to_string(),
                case_sensitive: Some(true),
                use_regex: Some(false),
                file_glob: None,
                max_results: Some(20),
            },
        )
        .expect("full search should block symlink escape");
        assert_eq!(full.total_matches, 1);
        assert_eq!(full.files[0].relative_path, "src/nested/deep/module.ts");
    }

    #[test]
    fn test_code_search_blocks_home_root_and_skips_macos_media_bundles() {
        let base = TempDir::new().unwrap();
        let ws = base.path().join("ws");
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::create_dir_all(ws.join("Apple.musiclibrary")).unwrap();
        fs::create_dir_all(ws.join("Photos Library.PhotosLibrary")).unwrap();
        fs::create_dir_all(ws.join("TV.tvlibrary")).unwrap();
        fs::create_dir_all(ws.join("sub/nested/Photos Library.photoslibrary")).unwrap();
        fs::create_dir_all(ws.join("sub/nested/Deep.musiclibrary")).unwrap();

        fs::write(ws.join("src/app.rs"), "pub const TCC_NEEDLE: &str = \"ok\";\n").unwrap();
        fs::write(ws.join("Apple.musiclibrary/meta.txt"), "TCC_NEEDLE in music\n").unwrap();
        fs::write(
            ws.join("Photos Library.PhotosLibrary/meta.txt"),
            "TCC_NEEDLE in photos\n",
        )
        .unwrap();
        fs::write(ws.join("TV.tvlibrary/meta.txt"), "TCC_NEEDLE in tv\n").unwrap();
        fs::write(
            ws.join("sub/nested/Photos Library.photoslibrary/database.txt"),
            "TCC_NEEDLE nested photos\n",
        )
        .unwrap();
        fs::write(
            ws.join("sub/nested/Deep.musiclibrary/meta.txt"),
            "TCC_NEEDLE nested music\n",
        )
        .unwrap();

        let root = fs::canonicalize(&ws).unwrap();
        let req = CodeSearchRequest {
            root_path: root.to_string_lossy().into_owned(),
            query: "TCC_NEEDLE".to_string(),
            case_sensitive: Some(true),
            use_regex: Some(false),
            file_glob: None,
            max_results: Some(20),
        };

        let builtin = search_workspace_content_builtin(&root, &req).expect("builtin search ok");
        assert_eq!(builtin.total_matches, 1);
        assert_eq!(builtin.files[0].relative_path, "src/app.rs");

        let full = search_workspace_content(&root, &req).expect("full search ok");
        assert_eq!(full.total_matches, 1);
        assert_eq!(full.files[0].relative_path, "src/app.rs");

        // Real `$HOME` and `/` roots must be rejected immediately
        assert!(search_workspace_content_builtin(Path::new("/"), &req).is_err());
        if let Some(real_home) = dirs::home_dir() {
            assert!(search_workspace_content(&real_home, &req).is_err());
            assert!(search_workspace_content_builtin(&real_home, &req).is_err());
        }
    }
}

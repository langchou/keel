#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
use crate::workspace::gitignore::GitIgnoreMatcher;
use crate::workspace::path_guard::{TccPathFilter, WalkTccGuard};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
#[cfg(feature = "desktop-gui")]
use tauri::State;

const DEFAULT_MAX_DEPTH: usize = 5;
const MAX_ALLOWED_DEPTH: usize = 32;
const DEFAULT_MAX_ENTRIES: usize = 1500;
const MAX_ALLOWED_ENTRIES: usize = 20_000;
const DEFAULT_SEARCH_LIMIT: usize = 40;
const MAX_SEARCH_LIMIT: usize = 500;
const SEARCH_SCAN_MAX_DEPTH: usize = 12;
const SEARCH_SCAN_MAX_FILES: usize = 25_000;
const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const TREE_CACHE_TTL: Duration = Duration::from_secs(3);
const TREE_CACHE_CAPACITY: usize = 32;

const SKIPPED_DIRS: &[&str] = &[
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTreeNode {
    pub name: String,
    pub path: String,
    pub relative_path: String,
    pub is_directory: bool,
    pub size: u64,
    pub depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTreeResponse {
    pub root_path: String,
    pub nodes: Vec<WorkspaceTreeNode>,
    pub truncated: bool,
}

fn should_skip_dir(name: &str) -> bool {
    SKIPPED_DIRS.contains(&name)
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            let suffix = trimmed
                .trim_start_matches('~')
                .trim_start_matches(['/', '\\']);
            return if suffix.is_empty() {
                PathBuf::from(home)
            } else {
                Path::new(&home).join(suffix)
            };
        }
    }
    PathBuf::from(trimmed)
}

fn canonicalize_root_dir(root_path: &str) -> Result<PathBuf, String> {
    let trimmed = root_path.trim();
    if trimmed.is_empty() {
        return Err("工作区路径不能为空".to_string());
    }
    let expanded = expand_tilde(trimmed);
    let canonical = std::fs::canonicalize(&expanded)
        .map_err(|e| format!("无法访问工作区目录 {}：{e}", expanded.display()))?;
    if !canonical.is_dir() {
        return Err(format!("路径不是有效目录：{}", canonical.display()));
    }
    Ok(canonical)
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

struct DirChildEntry {
    name: String,
    name_lower: String,
    path: PathBuf,
    is_dir: bool,
    is_symlink: bool,
    size: u64,
}

fn read_sorted_children(dir: &Path, walk_guard: &WalkTccGuard<'_>) -> Vec<DirChildEntry> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() {
            continue;
        }
        let path = entry.path();
        if walk_guard.should_skip_entry(&path, &name) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_symlink = file_type.is_symlink();
        if is_symlink && walk_guard.is_symlink_target_tcc_protected(&path) {
            continue;
        }
        let is_dir = if is_symlink {
            std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            file_type.is_dir()
        };
        if is_dir && should_skip_dir(&name) {
            continue;
        }
        let size = if is_dir {
            0
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        let name_lower = name.to_lowercase();
        items.push(DirChildEntry {
            name,
            name_lower,
            path,
            is_dir,
            is_symlink,
            size,
        });
    }

    items.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name_lower.cmp(&b.name_lower))
            .then_with(|| a.name.cmp(&b.name))
    });
    items
}

type TreeCacheKey = (PathBuf, usize, usize);

struct TreeLruCache {
    capacity: usize,
    ttl: Duration,
    entries: VecDeque<(TreeCacheKey, Instant, WorkspaceTreeResponse)>,
}

impl TreeLruCache {
    fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            capacity: capacity.max(1),
            ttl,
            entries: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        self.entries
            .retain(|(_, inserted_at, _)| now.saturating_duration_since(*inserted_at) < self.ttl);
    }

    fn get(&mut self, key: &TreeCacheKey) -> Option<WorkspaceTreeResponse> {
        let now = Instant::now();
        self.prune_expired(now);
        let pos = self.entries.iter().position(|(k, _, _)| k == key)?;
        let entry = self.entries.remove(pos)?;
        let resp = entry.2.clone();
        self.entries.push_back(entry);
        Some(resp)
    }

    fn insert(&mut self, key: TreeCacheKey, response: WorkspaceTreeResponse) {
        let now = Instant::now();
        self.prune_expired(now);
        if let Some(pos) = self.entries.iter().position(|(k, _, _)| k == &key) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((key, now, response));
    }

    fn invalidate_for_path(&mut self, target: &Path) {
        self.entries
            .retain(|((root, _, _), _, _)| !target.starts_with(root) && !root.starts_with(target));
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

static WORKSPACE_TREE_CACHE: OnceLock<Mutex<TreeLruCache>> = OnceLock::new();

fn tree_cache() -> &'static Mutex<TreeLruCache> {
    WORKSPACE_TREE_CACHE
        .get_or_init(|| Mutex::new(TreeLruCache::new(TREE_CACHE_CAPACITY, TREE_CACHE_TTL)))
}

pub(crate) fn invalidate_workspace_tree_cache(target_path: Option<&Path>) {
    if let Ok(mut guard) = tree_cache().lock() {
        match target_path {
            Some(path) => guard.invalidate_for_path(path),
            None => guard.clear(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_tree_recursive(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_entries: usize,
    gitignore: &mut GitIgnoreMatcher,
    walk_guard: &WalkTccGuard<'_>,
    nodes: &mut Vec<WorkspaceTreeNode>,
    truncated: &mut bool,
) {
    let children = read_sorted_children(dir, walk_guard);
    for child in children {
        let relative_path = to_relative_slash_path(root, &child.path);
        if gitignore.is_ignored(Path::new(&relative_path), child.is_dir) {
            continue;
        }
        if nodes.len() >= max_entries {
            *truncated = true;
            return;
        }
        nodes.push(WorkspaceTreeNode {
            name: child.name,
            path: child.path.display().to_string(),
            relative_path: relative_path.clone(),
            is_directory: child.is_dir,
            size: child.size,
            depth,
        });
        if child.is_dir && !child.is_symlink && depth + 1 < max_depth {
            gitignore.enter_dir(&child.path, Path::new(&relative_path));
            walk_tree_recursive(
                root,
                &child.path,
                depth + 1,
                max_depth,
                max_entries,
                gitignore,
                walk_guard,
                nodes,
                truncated,
            );
            if *truncated {
                return;
            }
        }
    }
}

pub(crate) fn list_workspace_tree_sync(
    root_path: &str,
    max_depth: Option<usize>,
    max_entries: Option<usize>,
) -> Result<WorkspaceTreeResponse, String> {
    let tcc_filter = TccPathFilter::from_system();
    list_workspace_tree_sync_with_filter(root_path, max_depth, max_entries, &tcc_filter)
}

fn list_workspace_tree_sync_with_filter(
    root_path: &str,
    max_depth: Option<usize>,
    max_entries: Option<usize>,
    tcc_filter: &TccPathFilter,
) -> Result<WorkspaceTreeResponse, String> {
    let canonical_root = canonicalize_root_dir(root_path)?;
    if tcc_filter.is_unsafe_scan_root(&canonical_root) {
        return Err(format!(
            "拒绝扫描系统根目录、用户主目录 ($HOME) 或 macOS 隐私媒体库目录：{}",
            canonical_root.display()
        ));
    }
    let depth_limit = max_depth
        .unwrap_or(DEFAULT_MAX_DEPTH)
        .clamp(1, MAX_ALLOWED_DEPTH);
    let entry_limit = max_entries
        .unwrap_or(DEFAULT_MAX_ENTRIES)
        .clamp(1, MAX_ALLOWED_ENTRIES);

    let cache_key = (canonical_root.clone(), depth_limit, entry_limit);
    if let Ok(mut cache) = tree_cache().lock() {
        if let Some(cached) = cache.get(&cache_key) {
            return Ok(cached);
        }
    }

    let walk_guard = tcc_filter.for_walk(&canonical_root);
    let mut gitignore = GitIgnoreMatcher::from_root(&canonical_root);
    let mut nodes = Vec::new();
    let mut truncated = false;
    walk_tree_recursive(
        &canonical_root,
        &canonical_root,
        0,
        depth_limit,
        entry_limit,
        &mut gitignore,
        &walk_guard,
        &mut nodes,
        &mut truncated,
    );

    let response = WorkspaceTreeResponse {
        root_path: canonical_root.display().to_string(),
        nodes,
        truncated,
    };

    if let Ok(mut cache) = tree_cache().lock() {
        cache.insert(cache_key, response.clone());
    }

    Ok(response)
}

#[allow(clippy::too_many_arguments)]
fn collect_files_for_search(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_files: usize,
    gitignore: &mut GitIgnoreMatcher,
    walk_guard: &WalkTccGuard<'_>,
    out: &mut Vec<WorkspaceTreeNode>,
) {
    if out.len() >= max_files {
        return;
    }
    let children = read_sorted_children(dir, walk_guard);
    for child in children {
        if out.len() >= max_files {
            return;
        }
        let relative_path = to_relative_slash_path(root, &child.path);
        if gitignore.is_ignored(Path::new(&relative_path), child.is_dir) {
            continue;
        }
        if child.is_dir {
            if !child.is_symlink && depth + 1 < max_depth {
                gitignore.enter_dir(&child.path, Path::new(&relative_path));
                collect_files_for_search(
                    root,
                    &child.path,
                    depth + 1,
                    max_depth,
                    max_files,
                    gitignore,
                    walk_guard,
                    out,
                );
            }
        } else {
            out.push(WorkspaceTreeNode {
                name: child.name,
                path: child.path.display().to_string(),
                relative_path,
                is_directory: false,
                size: child.size,
                depth,
            });
        }
    }
}

fn is_word_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = chars[idx - 1];
    let curr = chars[idx];
    matches!(prev, '/' | '\\' | '_' | '-' | '.' | ' ')
        || (prev.is_lowercase() && curr.is_uppercase())
}

fn subsequence_score(text_orig: &str, text_lower: &str, needle: &str) -> Option<i64> {
    let orig_chars: Vec<char> = text_orig.chars().collect();
    let hay_chars: Vec<char> = text_lower.chars().collect();
    let needle_chars: Vec<char> = needle.chars().collect();
    if needle_chars.is_empty() || needle_chars.len() > hay_chars.len() {
        return None;
    }

    let mut score: i64 = 120;
    let mut prev_match: Option<usize> = None;
    let mut hi = 0usize;
    for &nc in &needle_chars {
        let mut found = None;
        while hi < hay_chars.len() {
            if hay_chars[hi] == nc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let pos = found?;
        if let Some(prev) = prev_match {
            let gap = pos.saturating_sub(prev + 1);
            if gap == 0 {
                score += 24;
            } else {
                score -= (gap as i64).min(18) * 2;
            }
        } else {
            score -= (pos as i64).min(24);
        }
        if pos < orig_chars.len() && is_word_boundary(&orig_chars, pos) {
            score += 28;
        }
        prev_match = Some(pos);
    }

    Some(score.max(1))
}

fn score_single_token(node: &WorkspaceTreeNode, token: &str) -> Option<i64> {
    let name_lower = node.name.to_lowercase();
    let rel_lower = node.relative_path.to_lowercase();
    let stem_lower = Path::new(&node.name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| name_lower.clone());

    let mut best: Option<i64> = None;
    let update_best = |slot: &mut Option<i64>, candidate: i64| {
        *slot = Some(slot.map_or(candidate, |cur| cur.max(candidate)));
    };

    if name_lower == token {
        update_best(&mut best, 1200);
    } else if stem_lower == token {
        update_best(&mut best, 1050);
    }

    if name_lower.starts_with(token) {
        let len_penalty = (name_lower.len().saturating_sub(token.len()) as i64).min(120);
        update_best(&mut best, 880 - len_penalty);
    }

    if let Some(byte_idx) = name_lower.find(token) {
        let char_idx = name_lower[..byte_idx].chars().count();
        let orig_chars: Vec<char> = node.name.chars().collect();
        let boundary_bonus = if char_idx < orig_chars.len() && is_word_boundary(&orig_chars, char_idx)
        {
            120
        } else {
            0
        };
        update_best(&mut best, 640 + boundary_bonus - (char_idx as i64).min(60) * 4);
    }

    // Path segment matching
    for (seg_idx, seg) in rel_lower.split('/').enumerate() {
        if seg == token {
            update_best(&mut best, 760 - (seg_idx as i64) * 12);
        } else if seg.starts_with(token) {
            update_best(
                &mut best,
                560 - (seg_idx as i64) * 12 - (seg.len().saturating_sub(token.len()) as i64).min(40),
            );
        }
    }

    if let Some(byte_idx) = rel_lower.find(token) {
        let char_idx = rel_lower[..byte_idx].chars().count();
        let orig_chars: Vec<char> = node.relative_path.chars().collect();
        let boundary_bonus = if char_idx < orig_chars.len() && is_word_boundary(&orig_chars, char_idx)
        {
            90
        } else {
            0
        };
        update_best(&mut best, 420 + boundary_bonus - (char_idx as i64).min(80) * 2);
    }

    if best.is_none() {
        if let Some(sub) = subsequence_score(&node.name, &name_lower, token) {
            update_best(&mut best, sub + 140);
        }
        if let Some(sub) = subsequence_score(&node.relative_path, &rel_lower, token) {
            update_best(&mut best, sub);
        }
    }

    best
}

fn score_file_match(node: &WorkspaceTreeNode, query_lower: &str) -> Option<i64> {
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    if tokens.is_empty() {
        return Some(0);
    }
    if tokens.len() == 1 {
        let base = score_single_token(node, tokens[0])?;
        let depth_penalty = (node.depth as i64) * 6;
        let path_len_penalty = (node.relative_path.len() as i64).min(120) / 3;
        return Some(base - depth_penalty - path_len_penalty);
    }

    let mut total: i64 = 0;
    for tok in tokens {
        total += score_single_token(node, tok)?;
    }
    let depth_penalty = (node.depth as i64) * 6;
    let path_len_penalty = (node.relative_path.len() as i64).min(120) / 3;
    Some(total - depth_penalty - path_len_penalty)
}

pub(crate) fn search_workspace_files_sync(
    root_path: &str,
    query: &str,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceTreeNode>, String> {
    let tcc_filter = TccPathFilter::from_system();
    search_workspace_files_sync_with_filter(root_path, query, limit, &tcc_filter)
}

fn search_workspace_files_sync_with_filter(
    root_path: &str,
    query: &str,
    limit: Option<usize>,
    tcc_filter: &TccPathFilter,
) -> Result<Vec<WorkspaceTreeNode>, String> {
    let canonical_root = canonicalize_root_dir(root_path)?;
    if tcc_filter.is_unsafe_scan_root(&canonical_root) {
        return Err(format!(
            "拒绝搜索系统根目录、用户主目录 ($HOME) 或 macOS 隐私媒体库目录：{}",
            canonical_root.display()
        ));
    }
    let max_results = limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);

    let walk_guard = tcc_filter.for_walk(&canonical_root);
    let mut gitignore = GitIgnoreMatcher::from_root(&canonical_root);
    let mut all_files = Vec::new();
    collect_files_for_search(
        &canonical_root,
        &canonical_root,
        0,
        SEARCH_SCAN_MAX_DEPTH,
        SEARCH_SCAN_MAX_FILES,
        &mut gitignore,
        &walk_guard,
        &mut all_files,
    );

    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        all_files.sort_by(|a, b| {
            a.depth
                .cmp(&b.depth)
                .then_with(|| a.relative_path.to_lowercase().cmp(&b.relative_path.to_lowercase()))
        });
        all_files.truncate(max_results);
        return Ok(all_files);
    }

    let mut scored: Vec<(i64, WorkspaceTreeNode)> = all_files
        .into_iter()
        .filter_map(|node| score_file_match(&node, &query_lower).map(|s| (s, node)))
        .collect();

    scored.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then_with(|| a.relative_path.len().cmp(&b.relative_path.len()))
            .then_with(|| a.depth.cmp(&b.depth))
            .then_with(|| a.relative_path.to_lowercase().cmp(&b.relative_path.to_lowercase()))
    });

    Ok(scored
        .into_iter()
        .take(max_results)
        .map(|(_, node)| node)
        .collect())
}

/// Prefix returned when `workspace_write_file` rejects a stale `expected_etag`.
pub const ERR_ETAG_MISMATCH_PREFIX: &str = "ERR_ETAG_MISMATCH:";

/// Structured write response carrying bytes written and post-write `"<mtime_ns>-<size>"` ETag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceWriteResult {
    pub bytes_written: u64,
    pub etag: String,
}

/// Compute `"<mtime_ns>-<size>"` optimistic-concurrency ETag from file metadata.
pub fn compute_file_etag(meta: &std::fs::Metadata) -> String {
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{mtime_ns}-{}", meta.len())
}

pub(crate) fn write_workspace_file_confined_with_etag(
    path: &str,
    content: &str,
    allowed_roots: &[PathBuf],
    expected_etag: Option<&str>,
) -> Result<WorkspaceWriteResult, String> {
    let bytes = content.as_bytes();
    if bytes.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "写入内容过大（{} 字节），超过安全上限 2 MiB（{} 字节）",
            bytes.len(),
            MAX_WRITE_BYTES
        ));
    }

    let target = crate::workspace::path_guard::validate_workspace_path(allowed_roots, path, true)?;
    if target.is_dir() {
        return Err(format!("拒绝写入：目标是目录而非文件：{}", target.display()));
    }
    let parent = target
        .parent()
        .ok_or_else(|| "无法确定目标文件的父目录".to_string())?;
    if !parent.is_dir() {
        return Err(format!("父目录不存在或不是目录：{}", parent.display()));
    }

    if let Some(expected) = expected_etag.map(str::trim).filter(|s| !s.is_empty()) {
        match std::fs::metadata(&target) {
            Ok(meta) => {
                let actual = compute_file_etag(&meta);
                if actual != expected {
                    return Err(format!(
                        "{ERR_ETAG_MISMATCH_PREFIX} file modified concurrently (expected={expected}, actual={actual})"
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "{ERR_ETAG_MISMATCH_PREFIX} target file does not exist on disk (expected={expected})"
                ));
            }
            Err(err) => {
                return Err(format!(
                    "无法读取目标文件元数据 {}：{err}",
                    target.display()
                ));
            }
        }
    }

    std::fs::write(&target, bytes)
        .map_err(|e| format!("写入文件失败 {}：{e}", target.display()))?;
    invalidate_workspace_tree_cache(Some(&target));
    crate::workspace::git_cache::invalidate_git_read_cache(parent);

    let etag = std::fs::metadata(&target)
        .map(|m| compute_file_etag(&m))
        .unwrap_or_else(|_| format!("0-{}", bytes.len()));
    Ok(WorkspaceWriteResult {
        bytes_written: bytes.len() as u64,
        etag,
    })
}

#[cfg(test)]
pub(crate) fn write_workspace_file_confined(
    path: &str,
    content: &str,
    allowed_roots: &[PathBuf],
) -> Result<u64, String> {
    write_workspace_file_confined_with_etag(path, content, allowed_roots, None)
        .map(|r| r.bytes_written)
}

#[cfg(test)]
pub(crate) fn write_workspace_file_sync(
    path: &str,
    content: &str,
    repo_root: Option<&str>,
) -> Result<u64, String> {
    let raw_root = repo_root
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "拒绝写入：未指定受信任的工作区根目录（path traversal blocked）".to_string())?;
    let canonical_root = canonicalize_root_dir(raw_root)?;
    write_workspace_file_confined(path, content, &[canonical_root])
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn workspace_list_tree(
    state: State<'_, AppState>,
    root_path: String,
    max_depth: Option<usize>,
    max_entries: Option<usize>,
) -> Result<WorkspaceTreeResponse, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_git_files::workspace_list_tree_cmd(
        kernel,
        root_path,
        max_depth,
        max_entries,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn workspace_search_files(
    state: State<'_, AppState>,
    root_path: String,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<WorkspaceTreeNode>, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_git_files::workspace_search_files_cmd(
        kernel,
        root_path,
        query,
        limit,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn workspace_write_file(
    state: State<'_, AppState>,
    path: String,
    content: String,
    repo_root: Option<String>,
    expected_etag: Option<String>,
) -> Result<u64, String> {
    workspace_write_file_with_etag(state, path, content, repo_root, expected_etag)
        .await
        .map(|r| r.bytes_written)
}

/// Structured sibling of `workspace_write_file` returning both `bytesWritten` and the post-write
/// `"<mtime_ns>-<size>"` `etag` so callers using `expectedEtag` can chain consecutive saves
/// without an extra racy re-read.
#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn workspace_write_file_with_etag(
    state: State<'_, AppState>,
    path: String,
    content: String,
    repo_root: Option<String>,
    expected_etag: Option<String>,
) -> Result<WorkspaceWriteResult, String> {
    let kernel = state.embedded_kernel()?;
    crate::control_plane::dispatch_git_files::workspace_write_file_with_etag_cmd(
        kernel,
        path,
        content,
        repo_root,
        expected_etag,
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn make_temp_dir(label: &str) -> PathBuf {
        let unique = format!(
            "keel-file-explorer-test-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn test_workspace_list_tree_skips_ignored_dirs_and_sorts() {
        let root = make_temp_dir("tree");

        // Ignored heavy/noisy directories
        for ignored in [
            ".git",
            "node_modules",
            "target",
            "dist",
            ".next",
            ".turbo",
            ".keel-worktrees",
            "__pycache__",
            ".venv",
        ] {
            let dir = root.join(ignored);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("hidden.txt"), "skip me").unwrap();
        }

        // Valid directories and files
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("zeta.txt"), "z").unwrap();
        fs::write(root.join("alpha.txt"), "abc").unwrap();
        fs::write(root.join("docs/guide.md"), "# Guide").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src/nested/deep.rs"), "pub fn deep() {}").unwrap();

        let resp = list_workspace_tree_sync(&root.display().to_string(), Some(5), Some(100))
            .expect("list tree succeeds");

        assert!(!resp.truncated);
        let rels: Vec<&str> = resp.nodes.iter().map(|n| n.relative_path.as_str()).collect();

        // No ignored directories or their children should appear
        for rel in &rels {
            assert!(
                !rel.contains(".git")
                    && !rel.contains("node_modules")
                    && !rel.contains("target")
                    && !rel.contains("dist")
                    && !rel.contains(".next")
                    && !rel.contains(".turbo")
                    && !rel.contains(".keel-worktrees")
                    && !rel.contains("__pycache__")
                    && !rel.contains(".venv"),
                "unexpected ignored path in tree: {rel}"
            );
        }

        // Directories sorted before files alphabetically (DFS pre-order)
        assert_eq!(
            rels,
            vec![
                "docs",
                "docs/guide.md",
                "src",
                "src/nested",
                "src/nested/deep.rs",
                "src/main.rs",
                "alpha.txt",
                "zeta.txt",
            ]
        );
        assert_eq!(resp.nodes[0].depth, 0);
        assert!(resp.nodes[0].is_directory);
        assert_eq!(resp.nodes[4].relative_path, "src/nested/deep.rs");
        assert_eq!(resp.nodes[4].depth, 2);

        // Truncation check
        let trunc = list_workspace_tree_sync(&root.display().to_string(), Some(5), Some(3))
            .expect("truncated tree succeeds");
        assert!(trunc.truncated);
        assert_eq!(trunc.nodes.len(), 3);

        // Depth limit check (max_depth = 1 -> only direct children)
        let shallow = list_workspace_tree_sync(&root.display().to_string(), Some(1), Some(100))
            .expect("shallow tree succeeds");
        let shallow_rels: Vec<&str> = shallow
            .nodes
            .iter()
            .map(|n| n.relative_path.as_str())
            .collect();
        assert_eq!(shallow_rels, vec!["docs", "src", "alpha.txt", "zeta.txt"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_workspace_search_files_fuzzy_and_segment_ordering() {
        let root = make_temp_dir("search");

        fs::create_dir_all(root.join("src/components")).unwrap();
        fs::create_dir_all(root.join("src-tauri/src/commands")).unwrap();
        fs::create_dir_all(root.join("docs/notes")).unwrap();
        fs::create_dir_all(root.join("node_modules/file_explorer")).unwrap();

        fs::write(root.join("README.md"), "# Keel").unwrap();
        fs::write(
            root.join("src/components/FilePreviewPanel.tsx"),
            "export function FilePreviewPanel() {}",
        )
        .unwrap();
        fs::write(
            root.join("src-tauri/src/commands/file_explorer.rs"),
            "pub fn workspace_list_tree() {}",
        )
        .unwrap();
        fs::write(
            root.join("docs/notes/file_explorer_design_notes.md"),
            "notes",
        )
        .unwrap();
        fs::write(
            root.join("node_modules/file_explorer/index.js"),
            "module.exports = {};",
        )
        .unwrap();

        // Exact filename stem match ranks above longer filename substring match
        let hits = search_workspace_files_sync(
            &root.display().to_string(),
            "file_explorer",
            Some(10),
        )
        .expect("search succeeds");
        let hit_rels: Vec<&str> = hits.iter().map(|h| h.relative_path.as_str()).collect();
        assert_eq!(
            hit_rels.first().copied(),
            Some("src-tauri/src/commands/file_explorer.rs")
        );
        assert!(hit_rels.contains(&"docs/notes/file_explorer_design_notes.md"));
        assert!(!hit_rels.iter().any(|p| p.contains("node_modules")));

        // Case-insensitive exact stem match
        let readme_hits =
            search_workspace_files_sync(&root.display().to_string(), "readme", Some(5))
                .expect("readme search succeeds");
        assert_eq!(
            readme_hits.first().map(|h| h.relative_path.as_str()),
            Some("README.md")
        );

        // Fuzzy subsequence + camelCase match ("fpp" -> FilePreviewPanel.tsx)
        let fuzzy_hits =
            search_workspace_files_sync(&root.display().to_string(), "fpp", Some(5))
                .expect("fuzzy search succeeds");
        assert_eq!(
            fuzzy_hits.first().map(|h| h.relative_path.as_str()),
            Some("src/components/FilePreviewPanel.tsx")
        );

        // Limit enforcement
        let limited = search_workspace_files_sync(&root.display().to_string(), "", Some(2))
            .expect("limited search succeeds");
        assert_eq!(limited.len(), 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_workspace_write_file_rejects_path_traversal_and_oversized() {
        let base = make_temp_dir("write");
        let repo = base.join("repo");
        let sibling = base.join("repo-evil");
        let outside = base.join("outside");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let repo_str = repo.display().to_string();

        // 1. Valid write inside repo (existing & new file)
        let ok_file = repo.join("src/hello.txt");
        let written = write_workspace_file_sync(
            &ok_file.display().to_string(),
            "hello keel!",
            Some(&repo_str),
        )
        .expect("in-repo write succeeds");
        assert_eq!(written, 11);
        assert_eq!(fs::read_to_string(&ok_file).unwrap(), "hello keel!");

        // Relative path inside repo also works
        let rel_written =
            write_workspace_file_sync("src/hello.txt", "updated", Some(&repo_str))
                .expect("relative in-repo write succeeds");
        assert_eq!(rel_written, 7);
        assert_eq!(fs::read_to_string(&ok_file).unwrap(), "updated");

        // 2. Reject relative `../` traversal outside repo
        let err_rel = write_workspace_file_sync(
            "../outside/escape.txt",
            "pwn",
            Some(&repo_str),
        )
        .expect_err("relative traversal must fail");
        assert!(err_rel.contains("path traversal") || err_rel.contains("超出工作区"));
        assert!(!outside.join("escape.txt").exists());

        // 3. Reject absolute path outside repo
        let outside_file = outside.join("abs_escape.txt");
        let err_abs = write_workspace_file_sync(
            &outside_file.display().to_string(),
            "pwn",
            Some(&repo_str),
        )
        .expect_err("absolute outside path must fail");
        assert!(err_abs.contains("path traversal") || err_abs.contains("超出工作区"));
        assert!(!outside_file.exists());

        // 4. Reject sibling prefix-collision path (`repo-evil`)
        let sibling_file = sibling.join("collision.txt");
        let err_prefix = write_workspace_file_sync(
            &sibling_file.display().to_string(),
            "pwn",
            Some(&repo_str),
        )
        .expect_err("sibling prefix collision must fail");
        assert!(err_prefix.contains("path traversal") || err_prefix.contains("超出工作区"));
        assert!(!sibling_file.exists());

        // 5. Reject symlink pointing outside repo
        #[cfg(unix)]
        {
            let target_outside = outside.join("secret.txt");
            fs::write(&target_outside, "secret").unwrap();
            let link_in_repo = repo.join("src/link.txt");
            if std::os::unix::fs::symlink(&target_outside, &link_in_repo).is_ok() {
                let err_sym = write_workspace_file_sync(
                    &link_in_repo.display().to_string(),
                    "overwrite",
                    Some(&repo_str),
                )
                .expect_err("symlink escape must fail");
                assert!(err_sym.contains("path traversal") || err_sym.contains("超出工作区"));
                assert_eq!(fs::read_to_string(&target_outside).unwrap(), "secret");
            }
        }

        // 6. Reject oversized (> 2 MiB) content
        let oversized = "a".repeat(MAX_WRITE_BYTES + 1);
        let err_big = write_workspace_file_sync(
            &ok_file.display().to_string(),
            &oversized,
            Some(&repo_str),
        )
        .expect_err("oversized payload must fail");
        assert!(err_big.contains("2 MiB"));

        // 7. Reject unconfined None repo_root
        let err_none = write_workspace_file_sync(&ok_file.display().to_string(), "pwn", None)
            .expect_err("unconfined write without root must fail");
        assert!(err_none.contains("path traversal") || err_none.contains("根目录"));

        // 8. Reject sensitive files even inside an allowed workspace root
        for sensitive in [".env", ".env.local", "id_rsa", "id_ed25519", "server.key", "cert.pem"] {
            let err_sens = write_workspace_file_sync(sensitive, "SECRET=1", Some(&repo_str))
                .expect_err("sensitive file write must be blocked");
            assert!(
                err_sens.contains("access denied") || err_sens.contains("blocked"),
                "unexpected error for {sensitive}: {err_sens}"
            );
            assert!(!repo.join(sensitive).exists());
        }

        // Allow non-secret `.env.example` template inside workspace
        let env_example_written =
            write_workspace_file_sync(".env.example", "PORT=3000\n", Some(&repo_str))
                .expect(".env.example should be writable inside workspace");
        assert_eq!(env_example_written, 10);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_workspace_tree_and_search_respect_gitignore_and_nested_negation() {
        let root = make_temp_dir("gitignore");
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::create_dir_all(root.join("src/generated")).unwrap();
        fs::create_dir_all(root.join("pkg")).unwrap();

        fs::write(root.join(".git/info/exclude"), "*.scratch\n").unwrap();
        fs::write(root.join(".gitignore"), "*.log\n!keep.log\nsrc/generated/\n").unwrap();
        fs::write(root.join("pkg/.gitignore"), "*.tmp\n!important.tmp\n").unwrap();

        fs::write(root.join("debug.log"), "drop").unwrap();
        fs::write(root.join("keep.log"), "keep").unwrap();
        fs::write(root.join("notes.scratch"), "drop").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src/generated/out.rs"), "// gen").unwrap();
        fs::write(root.join("pkg/drop.tmp"), "drop").unwrap();
        fs::write(root.join("pkg/important.tmp"), "keep").unwrap();

        let tree = list_workspace_tree_sync(&root.display().to_string(), Some(6), Some(200))
            .expect("tree succeeds");
        let rels: Vec<&str> = tree.nodes.iter().map(|n| n.relative_path.as_str()).collect();

        assert!(rels.contains(&"src/main.rs"));
        assert!(rels.contains(&"keep.log"));
        assert!(rels.contains(&"pkg/important.tmp"));
        assert!(!rels.contains(&"debug.log"));
        assert!(!rels.contains(&"notes.scratch"));
        assert!(!rels.contains(&"src/generated"));
        assert!(!rels.contains(&"src/generated/out.rs"));
        assert!(!rels.contains(&"pkg/drop.tmp"));

        let hits = search_workspace_files_sync(&root.display().to_string(), "tmp", Some(20))
            .expect("search succeeds");
        let hit_rels: Vec<&str> = hits.iter().map(|n| n.relative_path.as_str()).collect();
        assert_eq!(hit_rels, vec!["pkg/important.tmp"]);

        let gen_hits = search_workspace_files_sync(&root.display().to_string(), "out", Some(20))
            .expect("search succeeds");
        assert!(gen_hits.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_workspace_tree_lru_cache_hits_and_invalidates_on_write() {
        let root = make_temp_dir("cache");
        fs::write(root.join("a.txt"), "hello").unwrap();

        let root_str = root.display().to_string();
        let first = list_workspace_tree_sync(&root_str, Some(5), Some(100))
            .expect("initial tree succeeds");
        assert_eq!(first.nodes.len(), 1);
        assert_eq!(first.nodes[0].relative_path, "a.txt");

        // Out-of-band fs creation is served from the 3s TTL cache until invalidated
        fs::write(root.join("b_out_of_band.txt"), "cached").unwrap();
        let cached = list_workspace_tree_sync(&root_str, Some(5), Some(100))
            .expect("cached tree succeeds");
        assert_eq!(cached.nodes.len(), 1);

        // Writing via `write_workspace_file_confined` invalidates the root's cached tree
        let canonical = canonicalize_root_dir(&root_str).unwrap();
        write_workspace_file_confined("c_written.txt", "fresh", &[canonical])
            .expect("confined write succeeds");

        let refreshed = list_workspace_tree_sync(&root_str, Some(5), Some(100))
            .expect("refreshed tree succeeds");
        let rels: Vec<&str> = refreshed
            .nodes
            .iter()
            .map(|n| n.relative_path.as_str())
            .collect();
        assert!(rels.contains(&"a.txt"));
        assert!(rels.contains(&"b_out_of_band.txt"));
        assert!(rels.contains(&"c_written.txt"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_file_explorer_rejects_home_root_and_skips_macos_tcc_bundles() {
        let base = make_temp_dir("tcc-guard");
        let fake_home = base.join("Users/carol");
        let music = fake_home.join("Music");
        let pictures = fake_home.join("Pictures");
        let repo = fake_home.join("code/app");
        let music_bundle = repo.join("My.musiclibrary");
        let photos_bundle = repo.join("Photos Library.photoslibrary");
        let tv_bundle = repo.join("Shows.tvlibrary");

        for d in [
            &music,
            &pictures,
            &repo.join("src/Music"),
            &music_bundle,
            &photos_bundle,
            &tv_bundle,
        ] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(music.join("song.mp3"), "x").unwrap();
        fs::write(music_bundle.join("db.bin"), "x").unwrap();
        fs::write(photos_bundle.join("db.bin"), "x").unwrap();
        fs::write(tv_bundle.join("db.bin"), "x").unwrap();
        fs::write(repo.join("src/Music/audio.rs"), "pub fn audio() {}").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let _ = symlink(&music, repo.join("linked_music"));
            let _ = symlink("../../Music", repo.join("rel_linked_music"));
            let _ = symlink("../..", repo.join("rel_linked_home"));
        }

        let tcc_filter = TccPathFilter::for_home(Some(&fake_home));

        // Home root, ~/Music, ~/Pictures, and media bundles are rejected as tree/search roots
        for forbidden in [&fake_home, &music, &pictures, &photos_bundle] {
            let p = forbidden.display().to_string();
            assert!(
                list_workspace_tree_sync_with_filter(&p, Some(3), Some(100), &tcc_filter).is_err(),
                "tree must reject {p}"
            );
            assert!(
                search_workspace_files_sync_with_filter(&p, "song", Some(20), &tcc_filter).is_err(),
                "file search must reject {p}"
            );
        }

        // Valid repo skips embedded media bundles and symlinks to ~/Music/$HOME, while keeping src/Music/audio.rs
        let repo_str = repo.display().to_string();
        let tree = list_workspace_tree_sync_with_filter(&repo_str, Some(5), Some(100), &tcc_filter)
            .expect("valid repo tree succeeds");
        let rels: Vec<&str> = tree.nodes.iter().map(|n| n.relative_path.as_str()).collect();
        assert!(rels.contains(&"src/Music/audio.rs"));
        assert!(!rels.iter().any(|r| r.contains("musiclibrary")));
        assert!(!rels.iter().any(|r| r.contains("photoslibrary")));
        assert!(!rels.iter().any(|r| r.contains("tvlibrary")));
        assert!(!rels.iter().any(|r| r.contains("linked_music")));
        assert!(!rels.iter().any(|r| r.contains("rel_linked_home")));

        let hits = search_workspace_files_sync_with_filter(&repo_str, "db", Some(20), &tcc_filter)
            .expect("valid repo file search succeeds");
        assert!(
            hits.is_empty(),
            "media bundle internals must never appear in file search: {hits:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_workspace_write_file_etag_optimistic_lock_and_backwards_compat() {
        let base = make_temp_dir("etag-lock");
        let repo = base.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let file = repo.join("notes.md");
        fs::write(&file, "v1 content").unwrap();

        let canonical_root = canonicalize_root_dir(&repo.display().to_string()).unwrap();
        let roots = vec![canonical_root];
        let file_str = file.display().to_string();

        // 1. read_local_file_preview returns `<mtime_ns>-<size>` ETag
        let preview =
            crate::commands::store_workspace::read_local_file_preview(&file_str, None, &roots)
                .expect("preview succeeds");
        let etag_v1 = preview.etag.expect("file preview must include etag");
        assert!(
            etag_v1.ends_with(&format!("-{}", "v1 content".len())),
            "unexpected etag format: {etag_v1}"
        );

        // 2. Write with matching expected_etag succeeds and advances etag
        let res_v2 = write_workspace_file_confined_with_etag(
            &file_str,
            "v2 updated content",
            &roots,
            Some(&etag_v1),
        )
        .expect("matching etag write succeeds");
        assert_eq!(res_v2.bytes_written, "v2 updated content".len() as u64);
        assert_ne!(res_v2.etag, etag_v1);
        assert_eq!(fs::read_to_string(&file).unwrap(), "v2 updated content");

        // 3. Write with stale expected_etag fails with ERR_ETAG_MISMATCH: and leaves file untouched
        let stale_err = write_workspace_file_confined_with_etag(
            &file_str,
            "stale overwrite attempt",
            &roots,
            Some(&etag_v1),
        )
        .expect_err("stale etag must be rejected");
        assert!(
            stale_err.starts_with(ERR_ETAG_MISMATCH_PREFIX),
            "error must start with ERR_ETAG_MISMATCH:, got: {stale_err}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "v2 updated content");

        // 4. Write with expected_etag = None remains 100% backwards-compatible
        let res_v3 = write_workspace_file_confined_with_etag(
            &file_str,
            "v3 unconditional",
            &roots,
            None,
        )
        .expect("unconditional write without expected_etag succeeds");
        assert_eq!(res_v3.bytes_written, "v3 unconditional".len() as u64);
        assert_eq!(fs::read_to_string(&file).unwrap(), "v3 unconditional");

        let _ = fs::remove_dir_all(&base);
    }
}

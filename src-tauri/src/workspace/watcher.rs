use crate::state::AppState;
use crate::traits::EventSink;
use crate::workspace::gitignore::GitIgnoreMatcher;
use crate::workspace::path_guard;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::State;
use tokio::sync::watch;

/// Event name emitted via [`EventSink`] whenever debounced workspace or git changes are detected.
pub const WORKSPACE_FILES_CHANGED_EVENT: &str = "workspace:files_changed";

/// Default background poll interval (600ms) for low-CPU cross-platform workspace watching.
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 600;

/// Default debounce window (350ms) to coalesce bursts of edits/saves into one IPC event.
pub const DEFAULT_DEBOUNCE_MS: u64 = 350;

/// Maximum coalesce cap so sustained continuous writes still flush periodically.
const MAX_DEBOUNCE_COALESCE_MS: u64 = 1_500;

/// Hard cap on watched files per repository scan to guarantee <0.5% idle CPU usage.
pub const MAX_WATCHED_FILES: usize = 6_000;

/// Maximum changed relative paths included in a single emitted event payload.
const MAX_CHANGED_PATHS_PER_EVENT: usize = 200;

/// Maximum simultaneous watched repositories to keep background overhead bounded.
const MAX_CONCURRENT_WATCHES: usize = 16;

/// Directories always skipped during workspace watching (mirrors `file_explorer.rs`).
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

/// Debounced change notification payload emitted on `"workspace:files_changed"`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFilesChangedEvent {
    pub repo_path: String,
    pub changed_paths: Vec<String>,
    pub git_changed: bool,
    pub detected_at: String,
}

/// Live telemetry for a single watched workspace root.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WatchedRepoInfo {
    pub repo_path: String,
    pub started_at: String,
    pub scanned_files: usize,
    pub truncated: bool,
    pub events_emitted: u64,
    pub last_event_at: Option<String>,
}

/// Aggregate status returned by `workspace_watch_start` / `workspace_watch_stop` / `workspace_watch_status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceWatchStatus {
    pub active: bool,
    pub watched_paths: Vec<String>,
    pub poll_interval_ms: u64,
    pub debounce_ms: u64,
    pub max_watched_files: usize,
    pub total_events_emitted: u64,
    pub repos: Vec<WatchedRepoInfo>,
}

/* ── 1. Fast Bounded Directory & Git Metadata Snapshotter ── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified_ns: Option<u128>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct GitMetaStamp {
    head: Option<FileStamp>,
    index: Option<FileStamp>,
}

#[derive(Debug, Clone)]
struct WorkspaceSnapshot {
    files: HashMap<String, FileStamp>,
    git: GitMetaStamp,
    truncated: bool,
}

fn read_file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    Some(stamp_from_metadata(&meta))
}

fn stamp_from_metadata(meta: &fs::Metadata) -> FileStamp {
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    FileStamp {
        len: meta.len(),
        modified_ns,
    }
}

/// Resolves `<root>/.git` for both standard repositories and linked git worktrees
/// (where `.git` is a `gitdir: <path>` pointer file) so only `HEAD` and `index` are checked.
fn resolve_git_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let raw = fs::read_to_string(&dot_git).ok()?;
        let gitdir_str = raw
            .lines()
            .next()
            .and_then(|line| line.trim().strip_prefix("gitdir:"))?
            .trim();
        if gitdir_str.is_empty() {
            return None;
        }
        let candidate = PathBuf::from(gitdir_str);
        return Some(if candidate.is_absolute() {
            candidate
        } else {
            root.join(candidate)
        });
    }
    None
}

fn read_git_meta_stamp(root: &Path) -> GitMetaStamp {
    let Some(git_dir) = resolve_git_dir(root) else {
        return GitMetaStamp::default();
    };
    GitMetaStamp {
        head: read_file_stamp(&git_dir.join("HEAD")),
        index: read_file_stamp(&git_dir.join("index")),
    }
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

/// Performs a bounded, `.gitignore`-aware iterative scan of `root` (skipping `SKIPPED_DIRS`,
/// macOS TCC-protected directories/media bundles, and directory symlinks) plus `.git/HEAD` &
/// `.git/index` metadata checks.
#[cfg(test)]
fn scan_workspace_snapshot(root: &Path, max_files: usize) -> WorkspaceSnapshot {
    let tcc_filter = path_guard::TccPathFilter::from_system();
    scan_workspace_snapshot_with_filter(root, max_files, &tcc_filter)
}

fn scan_workspace_snapshot_with_filter(
    root: &Path,
    max_files: usize,
    tcc_filter: &path_guard::TccPathFilter,
) -> WorkspaceSnapshot {
    if tcc_filter.is_unsafe_scan_root(root) {
        return WorkspaceSnapshot {
            files: HashMap::new(),
            git: GitMetaStamp::default(),
            truncated: false,
        };
    }

    let walk_guard = tcc_filter.for_walk(root);
    let mut gitignore = GitIgnoreMatcher::from_root(root);
    let mut files: HashMap<String, FileStamp> = HashMap::new();
    let mut truncated = false;

    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(root.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        if files.len() >= max_files {
            truncated = true;
            break;
        }

        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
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
            let is_dir = if is_symlink {
                // Never descend into symlinked directories to avoid loops or root escapes.
                false
            } else {
                file_type.is_dir()
            };

            if is_dir && should_skip_dir(&name) {
                continue;
            }

            let rel_str = to_relative_slash_path(root, &path);
            if rel_str.is_empty() {
                continue;
            }
            let rel_path = Path::new(&rel_str);
            if gitignore.is_ignored(rel_path, is_dir) {
                continue;
            }

            if is_dir {
                gitignore.enter_dir(&path, rel_path);
                queue.push_back(path);
            } else if !is_symlink {
                if files.len() >= max_files {
                    truncated = true;
                    break;
                }
                if let Ok(meta) = entry.metadata() {
                    files.insert(rel_str, stamp_from_metadata(&meta));
                }
            }
        }
    }

    WorkspaceSnapshot {
        files,
        git: read_git_meta_stamp(root),
        truncated,
    }
}

fn diff_snapshots(prev: &WorkspaceSnapshot, curr: &WorkspaceSnapshot) -> (Vec<String>, bool) {
    let mut changed: BTreeSet<String> = BTreeSet::new();

    for (rel, stamp) in &curr.files {
        match prev.files.get(rel) {
            None => {
                changed.insert(rel.clone());
            }
            Some(old) if old != stamp => {
                changed.insert(rel.clone());
            }
            _ => {}
        }
    }

    for rel in prev.files.keys() {
        if !curr.files.contains_key(rel) {
            changed.insert(rel.clone());
        }
    }

    let git_changed = prev.git != curr.git;
    let paths: Vec<String> = changed
        .into_iter()
        .take(MAX_CHANGED_PATHS_PER_EVENT)
        .collect();
    (paths, git_changed)
}

/* ── 2. WorkspaceWatcherManager & Global Singleton ── */

struct ActiveWatchHandle {
    repo_path_display: String,
    started_at: String,
    cancel_tx: watch::Sender<bool>,
    scanned_files: Arc<AtomicUsize>,
    truncated: Arc<AtomicBool>,
    events_emitted: Arc<AtomicU64>,
    last_event_at: Arc<Mutex<Option<String>>>,
}

/// Zero-new-crate cross-platform debounced workspace file watcher manager.
pub struct WorkspaceWatcherManager {
    poll_interval: Duration,
    debounce_window: Duration,
    max_files: usize,
    watches: Mutex<HashMap<PathBuf, ActiveWatchHandle>>,
}

impl Default for WorkspaceWatcherManager {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkspaceWatcherManager {
    pub fn new() -> Self {
        Self::with_timing(
            Duration::from_millis(DEFAULT_POLL_INTERVAL_MS),
            Duration::from_millis(DEFAULT_DEBOUNCE_MS),
            MAX_WATCHED_FILES,
        )
    }

    pub fn with_timing(
        poll_interval: Duration,
        debounce_window: Duration,
        max_files: usize,
    ) -> Self {
        Self {
            poll_interval: poll_interval.max(Duration::from_millis(10)),
            debounce_window: debounce_window.max(Duration::from_millis(10)),
            max_files: max_files.max(1),
            watches: Mutex::new(HashMap::new()),
        }
    }

    /// Validates `raw_repo_path` against `allowed_roots` via `path_guard::validate_workspace_scan_root`
    /// (blocking `$HOME`, `/`, and macOS TCC media/library directories) and starts (or reuses) a
    /// lightweight debounced background watcher task.
    pub async fn start_confined(
        &self,
        allowed_roots: &[PathBuf],
        raw_repo_path: &str,
        events: Arc<dyn EventSink>,
    ) -> Result<WorkspaceWatchStatus, String> {
        let canonical = path_guard::validate_workspace_scan_root(allowed_roots, raw_repo_path)?;
        self.start_validated_root(canonical, events).await
    }

    #[cfg(test)]
    async fn start_confined_with_home(
        &self,
        allowed_roots: &[PathBuf],
        raw_repo_path: &str,
        home_dir: Option<&Path>,
        events: Arc<dyn EventSink>,
    ) -> Result<WorkspaceWatchStatus, String> {
        let canonical = path_guard::validate_workspace_scan_root_with_home(
            allowed_roots,
            raw_repo_path,
            home_dir,
        )?;
        self.start_validated_root(canonical, events).await
    }

    async fn start_validated_root(
        &self,
        canonical: PathBuf,
        events: Arc<dyn EventSink>,
    ) -> Result<WorkspaceWatchStatus, String> {

        // Fast-path idempotent check before taking a baseline filesystem scan.
        {
            let guard = self
                .watches
                .lock()
                .map_err(|_| "workspace watcher mutex poisoned".to_string())?;
            if guard.contains_key(&canonical) {
                return Ok(self.build_status_locked(&guard));
            }
        }

        // Precompute `TccPathFilter` once per watched root and reuse across all poll ticks.
        let tcc_filter = Arc::new(path_guard::TccPathFilter::from_system());

        // Capture initial baseline snapshot off the async runtime thread before returning so any
        // subsequent file writes are guaranteed to be observed on the very next poll tick.
        let root_for_init = canonical.clone();
        let filter_for_init = tcc_filter.clone();
        let max_files = self.max_files;
        let baseline = tokio::task::spawn_blocking(move || {
            scan_workspace_snapshot_with_filter(&root_for_init, max_files, &filter_for_init)
        })
        .await
        .map_err(|e| format!("failed to scan initial workspace snapshot: {e}"))?;

        let scanned_files = Arc::new(AtomicUsize::new(baseline.files.len()));
        let truncated = Arc::new(AtomicBool::new(baseline.truncated));
        let events_emitted = Arc::new(AtomicU64::new(0));
        let last_event_at: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let repo_path_display = canonical.to_string_lossy().into_owned();
        let started_at = Utc::now().to_rfc3339();

        let status = {
            let mut guard = self
                .watches
                .lock()
                .map_err(|_| "workspace watcher mutex poisoned".to_string())?;
            if guard.contains_key(&canonical) {
                return Ok(self.build_status_locked(&guard));
            }
            if guard.len() >= MAX_CONCURRENT_WATCHES {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, h)| h.started_at.clone())
                    .map(|(k, _)| k.clone())
                {
                    if let Some(evicted) = guard.remove(&oldest_key) {
                        let _ = evicted.cancel_tx.send(true);
                    }
                }
            }
            guard.insert(
                canonical.clone(),
                ActiveWatchHandle {
                    repo_path_display: repo_path_display.clone(),
                    started_at,
                    cancel_tx,
                    scanned_files: scanned_files.clone(),
                    truncated: truncated.clone(),
                    events_emitted: events_emitted.clone(),
                    last_event_at: last_event_at.clone(),
                },
            );
            self.build_status_locked(&guard)
        };

        let poll_interval = self.poll_interval;
        let debounce_window = self.debounce_window;
        let max_coalesce = Duration::from_millis(MAX_DEBOUNCE_COALESCE_MS).max(debounce_window * 2);

        tokio::spawn(async move {
            run_watch_loop(
                canonical,
                repo_path_display,
                baseline,
                tcc_filter,
                poll_interval,
                debounce_window,
                max_coalesce,
                max_files,
                cancel_rx,
                events,
                scanned_files,
                truncated,
                events_emitted,
                last_event_at,
            )
            .await;
        });

        Ok(status)
    }

    /// Stops watching a specific repository path, or stops all active watchers if `repo_path` is `None`.
    pub fn stop(&self, repo_path: Option<&str>) -> Result<WorkspaceWatchStatus, String> {
        let mut guard = self
            .watches
            .lock()
            .map_err(|_| "workspace watcher mutex poisoned".to_string())?;

        match repo_path.map(str::trim).filter(|s| !s.is_empty()) {
            None => {
                for (_, handle) in guard.drain() {
                    let _ = handle.cancel_tx.send(true);
                }
            }
            Some(raw) => {
                let expanded = path_guard::expand_tilde(raw);
                let canon = fs::canonicalize(&expanded).ok();
                let target_key = if let Some(ref c) = canon {
                    guard.contains_key(c).then(|| c.clone())
                } else {
                    None
                }
                .or_else(|| {
                    guard
                        .iter()
                        .find(|(k, h)| {
                            h.repo_path_display == raw
                                || *k == &expanded
                                || k.to_string_lossy() == raw
                        })
                        .map(|(k, _)| k.clone())
                });

                if let Some(key) = target_key {
                    if let Some(handle) = guard.remove(&key) {
                        let _ = handle.cancel_tx.send(true);
                    }
                }
            }
        }

        Ok(self.build_status_locked(&guard))
    }

    /// Returns the current aggregate watcher status.
    pub fn status(&self) -> Result<WorkspaceWatchStatus, String> {
        let guard = self
            .watches
            .lock()
            .map_err(|_| "workspace watcher mutex poisoned".to_string())?;
        Ok(self.build_status_locked(&guard))
    }

    fn build_status_locked(
        &self,
        watches: &HashMap<PathBuf, ActiveWatchHandle>,
    ) -> WorkspaceWatchStatus {
        let mut repos: Vec<WatchedRepoInfo> = watches
            .values()
            .map(|h| WatchedRepoInfo {
                repo_path: h.repo_path_display.clone(),
                started_at: h.started_at.clone(),
                scanned_files: h.scanned_files.load(Ordering::Relaxed),
                truncated: h.truncated.load(Ordering::Relaxed),
                events_emitted: h.events_emitted.load(Ordering::Relaxed),
                last_event_at: h.last_event_at.lock().ok().and_then(|g| g.clone()),
            })
            .collect();
        repos.sort_by(|a, b| a.repo_path.cmp(&b.repo_path));

        let watched_paths: Vec<String> = repos.iter().map(|r| r.repo_path.clone()).collect();
        let total_events_emitted: u64 = repos.iter().map(|r| r.events_emitted).sum();

        WorkspaceWatchStatus {
            active: !repos.is_empty(),
            watched_paths,
            poll_interval_ms: self.poll_interval.as_millis() as u64,
            debounce_ms: self.debounce_window.as_millis() as u64,
            max_watched_files: self.max_files,
            total_events_emitted,
            repos,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_watch_loop(
    canonical_root: PathBuf,
    repo_path_display: String,
    mut prev_snapshot: WorkspaceSnapshot,
    tcc_filter: Arc<path_guard::TccPathFilter>,
    poll_interval: Duration,
    debounce_window: Duration,
    max_coalesce: Duration,
    max_files: usize,
    mut cancel_rx: watch::Receiver<bool>,
    events: Arc<dyn EventSink>,
    scanned_files: Arc<AtomicUsize>,
    truncated: Arc<AtomicBool>,
    events_emitted: Arc<AtomicU64>,
    last_event_at: Arc<Mutex<Option<String>>>,
) {
    let mut pending_paths: BTreeSet<String> = BTreeSet::new();
    let mut pending_git_changed = false;
    let mut first_pending_at: Option<Instant> = None;
    let mut last_pending_at: Option<Instant> = None;

    loop {
        if *cancel_rx.borrow() {
            break;
        }

        // Sleep until either the next poll tick or the pending debounce deadline, whichever is sooner.
        let wait_duration = if let Some(last_at) = last_pending_at {
            let elapsed = last_at.elapsed();
            let remaining = debounce_window.saturating_sub(elapsed);
            remaining.min(poll_interval)
        } else {
            poll_interval
        };

        tokio::select! {
            _ = tokio::time::sleep(wait_duration) => {}
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    break;
                }
            }
        }

        if *cancel_rx.borrow() {
            break;
        }

        let scan_root = canonical_root.clone();
        let scan_filter = tcc_filter.clone();
        let Ok(curr_snapshot) = tokio::task::spawn_blocking(move || {
            scan_workspace_snapshot_with_filter(&scan_root, max_files, &scan_filter)
        })
        .await
        else {
            break;
        };

        scanned_files.store(curr_snapshot.files.len(), Ordering::Relaxed);
        truncated.store(curr_snapshot.truncated, Ordering::Relaxed);

        let (changed_paths, git_changed) = diff_snapshots(&prev_snapshot, &curr_snapshot);
        prev_snapshot = curr_snapshot;

        let now = Instant::now();
        if !changed_paths.is_empty() || git_changed {
            for p in changed_paths {
                if pending_paths.len() < MAX_CHANGED_PATHS_PER_EVENT {
                    pending_paths.insert(p);
                }
            }
            pending_git_changed |= git_changed;
            first_pending_at.get_or_insert(now);
            last_pending_at = Some(now);
        }

        let should_flush = match (first_pending_at, last_pending_at) {
            (Some(first_at), Some(last_at)) => {
                now.saturating_duration_since(last_at) >= debounce_window
                    || now.saturating_duration_since(first_at) >= max_coalesce
            }
            _ => false,
        };

        if should_flush {
            let flushed_paths: Vec<String> = std::mem::take(&mut pending_paths)
                .into_iter()
                .take(MAX_CHANGED_PATHS_PER_EVENT)
                .collect();
            let flushed_git = std::mem::take(&mut pending_git_changed);
            first_pending_at = None;
            last_pending_at = None;

            // Invalidate the file-explorer LRU tree cache before notifying the UI so immediate
            // refresh queries always read fresh disk state.
            crate::commands::file_explorer::invalidate_workspace_tree_cache(Some(&canonical_root));

            let detected_at = Utc::now().to_rfc3339();
            let payload = WorkspaceFilesChangedEvent {
                repo_path: repo_path_display.clone(),
                changed_paths: flushed_paths,
                git_changed: flushed_git,
                detected_at: detected_at.clone(),
            };
            events.emit_json(
                WORKSPACE_FILES_CHANGED_EVENT,
                serde_json::to_value(&payload).unwrap_or_default(),
            );

            events_emitted.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut slot) = last_event_at.lock() {
                *slot = Some(detected_at);
            }
        }
    }
}

static GLOBAL_WATCHER: OnceLock<WorkspaceWatcherManager> = OnceLock::new();

/// Process-wide singleton workspace watcher (requires zero changes to `AppState`).
pub fn global_watcher() -> &'static WorkspaceWatcherManager {
    GLOBAL_WATCHER.get_or_init(WorkspaceWatcherManager::new)
}

/// Stops all active watchers cleanly (suitable for application shutdown hooks).
pub fn stop_all_workspace_watchers() {
    let _ = global_watcher().stop(None);
}

/* ── 3. Tauri Commands ── */

#[tauri::command]
pub async fn workspace_watch_start(
    state: State<'_, AppState>,
    repo_path: String,
) -> Result<WorkspaceWatchStatus, String> {
    let active_cwds: Vec<String> = state
        .acp
        .list_sessions()
        .await
        .into_iter()
        .filter(|s| s.status != "closed" && !s.cwd.trim().is_empty())
        .map(|s| s.cwd)
        .collect();
    let allowed_roots = path_guard::collect_store_allowed_roots(&state.store, &active_cwds);
    let sink: Arc<dyn EventSink> = state.events.clone();
    global_watcher()
        .start_confined(&allowed_roots, &repo_path, sink)
        .await
}

#[tauri::command]
pub async fn workspace_watch_stop(
    repo_path: Option<String>,
) -> Result<WorkspaceWatchStatus, String> {
    global_watcher().stop(repo_path.as_deref())
}

#[tauri::command]
pub async fn workspace_watch_status() -> Result<WorkspaceWatchStatus, String> {
    global_watcher().status()
}

/* ── 4. Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tempfile::TempDir;

    struct RecordingEventSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl RecordingEventSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }

        fn snapshot(&self) -> Vec<(String, Value)> {
            self.events.lock().unwrap().clone()
        }
    }

    impl EventSink for RecordingEventSink {
        fn emit_json(&self, event: &str, payload: Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    async fn wait_for_events(
        sink: &RecordingEventSink,
        min_count: usize,
        timeout: Duration,
    ) -> Vec<(String, Value)> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            let current = sink.snapshot();
            if current.len() >= min_count {
                return current;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        sink.snapshot()
    }

    #[tokio::test]
    async fn watcher_detects_create_modify_delete_and_git_changes_while_respecting_gitignore() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::write(root.join(".gitignore"), "*.log\nbuild/\n").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(root.join(".git/index"), "idx-v1").unwrap();

        let sink = Arc::new(RecordingEventSink::new());
        let manager = WorkspaceWatcherManager::with_timing(
            Duration::from_millis(35),
            Duration::from_millis(45),
            MAX_WATCHED_FILES,
        );

        let allowed_roots = vec![root.clone()];
        let status = manager
            .start_confined(
                &allowed_roots,
                &root.display().to_string(),
                sink.clone(),
            )
            .await
            .unwrap();
        assert!(status.active);
        assert_eq!(status.watched_paths.len(), 1);

        // 1. Write ignored files, SKIPPED_DIRS noise, and `.git/objects` internal noise -> must NOT emit!
        fs::write(root.join("debug.log"), "ignored log line\n").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/out.js"), "ignored build artifact").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "skipped dir").unwrap();
        fs::write(root.join(".git/objects/loose_blob"), "internal git noise").unwrap();

        tokio::time::sleep(Duration::from_millis(180)).await;
        assert!(
            sink.snapshot().is_empty(),
            "ignored, skipped-dir, or .git internal writes must not emit watcher events: {:?}",
            sink.snapshot()
        );

        // 2. Create a tracked file and modify an existing tracked file -> debounced event emitted!
        fs::write(root.join("src/lib.rs"), "pub fn hello() {}\n").unwrap();
        fs::write(
            root.join("src/main.rs"),
            "fn main() { println!(\"updated\"); }\n",
        )
        .unwrap();

        let captured = wait_for_events(&sink, 1, Duration::from_secs(2)).await;
        assert!(
            !captured.is_empty(),
            "expected workspace:files_changed event after file creation/modification"
        );
        let (ev_name, payload) = &captured[0];
        assert_eq!(ev_name, WORKSPACE_FILES_CHANGED_EVENT);
        let parsed: WorkspaceFilesChangedEvent = serde_json::from_value(payload.clone()).unwrap();
        assert!(
            parsed.changed_paths.iter().any(|p| p == "src/lib.rs"),
            "expected src/lib.rs in {:?}",
            parsed.changed_paths
        );
        assert!(
            parsed.changed_paths.iter().any(|p| p == "src/main.rs"),
            "expected src/main.rs in {:?}",
            parsed.changed_paths
        );
        assert!(
            !parsed.changed_paths.iter().any(|p| p.contains("debug.log")),
            "gitignored debug.log must never appear"
        );

        // 3. Updating `.git/HEAD` triggers gitChanged = true!
        let count_before_git = sink.snapshot().len();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/feat/watcher-test\n").unwrap();
        let after_git = wait_for_events(&sink, count_before_git + 1, Duration::from_secs(2)).await;
        assert!(after_git.len() > count_before_git);
        let git_ev: WorkspaceFilesChangedEvent =
            serde_json::from_value(after_git.last().unwrap().1.clone()).unwrap();
        assert!(git_ev.git_changed, "expected gitChanged=true on .git/HEAD update");

        // 4. Deleting a tracked file triggers change detection & invalidates file_explorer cache!
        let tree_before =
            crate::commands::file_explorer::list_workspace_tree_sync(&root.display().to_string(), None, None)
                .unwrap();
        assert!(tree_before.nodes.iter().any(|n| n.relative_path == "src/lib.rs"));

        let count_before_del = sink.snapshot().len();
        fs::remove_file(root.join("src/lib.rs")).unwrap();
        let after_del = wait_for_events(&sink, count_before_del + 1, Duration::from_secs(2)).await;
        assert!(after_del.len() > count_before_del);
        let del_ev: WorkspaceFilesChangedEvent =
            serde_json::from_value(after_del.last().unwrap().1.clone()).unwrap();
        assert!(
            del_ev.changed_paths.iter().any(|p| p == "src/lib.rs"),
            "expected deleted src/lib.rs in {:?}",
            del_ev.changed_paths
        );

        // Immediately querying list_workspace_tree_sync (well within 3s TTL) sees the deletion
        // because watcher called `invalidate_workspace_tree_cache`.
        let tree_after =
            crate::commands::file_explorer::list_workspace_tree_sync(&root.display().to_string(), None, None)
                .unwrap();
        assert!(
            !tree_after.nodes.iter().any(|n| n.relative_path == "src/lib.rs"),
            "file_explorer tree cache should have been invalidated by watcher"
        );

        // 5. Stop watcher cleanly
        let stopped = manager.stop(Some(&root.display().to_string())).unwrap();
        assert!(!stopped.active);
        assert!(stopped.watched_paths.is_empty());
    }

    #[test]
    fn linked_worktree_gitdir_pointer_tracks_head_and_index() {
        let tmp = TempDir::new().unwrap();
        let real_git = tmp.path().join("common-git/worktrees/wt1");
        let wt_root = tmp.path().join("wt1");
        fs::create_dir_all(&real_git).unwrap();
        fs::create_dir_all(&wt_root).unwrap();
        fs::write(
            wt_root.join(".git"),
            format!("gitdir: {}\n", real_git.display()),
        )
        .unwrap();
        fs::write(real_git.join("HEAD"), "ref: refs/heads/feat-a\n").unwrap();
        fs::write(real_git.join("index"), "v1").unwrap();

        let snap1 = scan_workspace_snapshot(&wt_root, MAX_WATCHED_FILES);
        fs::write(real_git.join("index"), "v2-updated-index").unwrap();
        let snap2 = scan_workspace_snapshot(&wt_root, MAX_WATCHED_FILES);

        let (_, git_changed) = diff_snapshots(&snap1, &snap2);
        assert!(git_changed, "linked worktree index change must set git_changed");
    }

    #[tokio::test]
    async fn watcher_denies_paths_outside_allowed_roots_via_path_guard() {
        let tmp = TempDir::new().unwrap();
        let allowed = tmp.path().join("allowed-repo");
        let outside = tmp.path().join("outside-secret");
        fs::create_dir_all(&allowed).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let sink = Arc::new(RecordingEventSink::new());
        let manager = WorkspaceWatcherManager::new();

        let err = manager
            .start_confined(
                std::slice::from_ref(&allowed),
                &outside.display().to_string(),
                sink.clone(),
            )
            .await
            .expect_err("path outside allowed roots must be denied");
        assert!(
            err.to_ascii_lowercase().contains("denied")
                || err.to_ascii_lowercase().contains("escape"),
            "unexpected error: {err}"
        );

        // Traversal via `..` must also be denied.
        let traversal = format!("{}/../outside-secret", allowed.display());
        assert!(manager
            .start_confined(&[allowed], &traversal, sink)
            .await
            .is_err());
        assert!(!manager.status().unwrap().active);
    }

    #[test]
    fn snapshot_respects_max_watched_files_cap() {
        let tmp = TempDir::new().unwrap();
        for i in 0..25 {
            fs::write(tmp.path().join(format!("f_{i:02}.txt")), "x").unwrap();
        }
        let snap = scan_workspace_snapshot(tmp.path(), 10);
        assert_eq!(snap.files.len(), 10);
        assert!(snap.truncated);
    }

    #[tokio::test]
    async fn watcher_refuses_home_root_and_skips_macos_tcc_media_bundles() {
        let tmp = TempDir::new().unwrap();
        let fake_home = tmp.path().join("Users/bob");
        let music = fake_home.join("Music");
        let pictures = fake_home.join("Pictures");
        let movies = fake_home.join("Movies");
        let library = fake_home.join("Library");
        let repo = fake_home.join("code/project");
        let music_bundle = repo.join("Apple.musiclibrary");
        let photos_bundle = repo.join("Photos.PhotosLibrary");
        let tv_bundle = repo.join("Shows.tvlibrary");

        for d in [
            &music,
            &pictures,
            &movies,
            &library,
            &repo.join("src/Music"),
            &music_bundle,
            &photos_bundle,
            &tv_bundle,
        ] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(music.join("track.mp3"), "audio").unwrap();
        fs::write(pictures.join("img.jpg"), "photo").unwrap();
        fs::write(music_bundle.join("Library.musicdb"), "secret").unwrap();
        fs::write(photos_bundle.join("database.sqlite"), "secret").unwrap();
        fs::write(tv_bundle.join("library.tvdb"), "secret").unwrap();
        fs::write(repo.join("src/Music/synth.rs"), "pub fn synth() {}\n").unwrap();

        let sink = Arc::new(RecordingEventSink::new());
        let manager = WorkspaceWatcherManager::new();
        let roots = vec![
            fake_home.clone(),
            music.clone(),
            pictures.clone(),
            movies.clone(),
            library.clone(),
            repo.clone(),
        ];

        for forbidden in [
            fake_home.display().to_string(),
            music.display().to_string(),
            pictures.display().to_string(),
            movies.display().to_string(),
            library.display().to_string(),
            music_bundle.display().to_string(),
            photos_bundle.display().to_string(),
            tv_bundle.display().to_string(),
        ] {
            assert!(
                manager
                    .start_confined_with_home(&roots, &forbidden, Some(&fake_home), sink.clone())
                    .await
                    .is_err(),
                "watcher must refuse home/TCC path: {forbidden}"
            );
        }
        assert!(!manager.status().unwrap().active);

        // Direct snapshot on `$HOME` returns empty without scanning anything.
        let tcc_filter = path_guard::TccPathFilter::for_home(Some(&fake_home));
        let home_snap = scan_workspace_snapshot_with_filter(&fake_home, MAX_WATCHED_FILES, &tcc_filter);
        assert!(home_snap.files.is_empty());

        // Snapshot on legitimate repo skips media bundles while tracking `src/Music/synth.rs`.
        let repo_snap = scan_workspace_snapshot_with_filter(&repo, MAX_WATCHED_FILES, &tcc_filter);
        assert!(repo_snap.files.contains_key("src/Music/synth.rs"));
        assert!(!repo_snap.files.keys().any(|k| k.contains("musiclibrary")));
        assert!(!repo_snap.files.keys().any(|k| k.contains("PhotosLibrary")));
        assert!(!repo_snap.files.keys().any(|k| k.contains("tvlibrary")));
    }
}

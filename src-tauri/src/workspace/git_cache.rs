use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::types::GitDiffResponse;
use crate::workspace::git::WorktreeRichStatus;

/// Default TTL for lightweight Git read caches (`git_diff_summary`, `worktree_rich_status`).
pub const GIT_READ_CACHE_TTL: Duration = Duration::from_millis(1500);

/// Hard cap on cached repository entries to prevent unbounded memory growth.
const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    mtime_ns: u128,
    size: u64,
}

/// Zero-subprocess metadata fingerprint of a Git repository's control files so external
/// `git add`/`git commit`/`git checkout` operations invalidate cached results immediately
/// without waiting for the 1500ms TTL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GitMetaStamp {
    head: Option<FileStamp>,
    index: Option<FileStamp>,
    head_log: Option<FileStamp>,
    packed_refs: Option<FileStamp>,
    worktrees_dir: Option<FileStamp>,
}

fn stat_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(FileStamp {
        mtime_ns,
        size: meta.len(),
    })
}

/// Resolve `(worktree_root, git_dir, common_git_dir)` by walking `repo_path.ancestors()` using
/// pure filesystem inspection (zero subprocesses). Handles repository subdirectories and external
/// linked worktrees cleanly.
fn resolve_git_dirs(repo_path: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    for ancestor in repo_path.ancestors() {
        let dot_git = ancestor.join(".git");
        let Ok(meta) = std::fs::metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            return Some((ancestor.to_path_buf(), dot_git.clone(), dot_git));
        }
        if meta.is_file() {
            let raw = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir_line = raw
                .lines()
                .find_map(|l| l.trim().strip_prefix("gitdir:"))
                .map(str::trim)?;
            let git_dir = if Path::new(gitdir_line).is_absolute() {
                PathBuf::from(gitdir_line)
            } else {
                ancestor.join(gitdir_line)
            };
            let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(|rel| {
                    let p = PathBuf::from(&rel);
                    if p.is_absolute() {
                        p
                    } else {
                        git_dir.join(p)
                    }
                })
                .unwrap_or_else(|| git_dir.clone());
            return Some((ancestor.to_path_buf(), git_dir, common_dir));
        }
    }
    None
}

fn compute_git_meta_stamp(canonical_repo: &Path) -> GitMetaStamp {
    let Some((_, git_dir, common_dir)) = resolve_git_dirs(canonical_repo) else {
        return GitMetaStamp {
            head: None,
            index: None,
            head_log: None,
            packed_refs: None,
            worktrees_dir: None,
        };
    };
    GitMetaStamp {
        head: stat_stamp(&git_dir.join("HEAD")),
        index: stat_stamp(&git_dir.join("index")),
        head_log: stat_stamp(&git_dir.join("logs").join("HEAD")),
        packed_refs: stat_stamp(&common_dir.join("packed-refs")),
        worktrees_dir: stat_stamp(&common_dir.join("worktrees")),
    }
}

/// Resolve canonical key path for a repository or worktree path.
/// If `repo_path` no longer exists (for example right after `git worktree remove`),
/// canonicalize the nearest existing ancestor and re-append the remaining path tail
/// so symlinked parents (such as `/tmp` -> `/private/tmp` or `/var` -> `/private/var`)
/// still match cached canonical keys.
pub fn canonical_repo_key(repo_path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(repo_path) {
        return canon;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = repo_path;
    while let Some(parent) = cursor.parent() {
        let Some(name) = cursor.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        if let Ok(mut canon_parent) = std::fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                canon_parent.push(part);
            }
            return canon_parent;
        }
        cursor = parent;
    }
    repo_path.to_path_buf()
}

/// Resolve both the worktree root (if `canonical_path` is a nested subdir) and the owning main
/// repository root (when `canonical_path` is inside an external linked worktree) so file writes
/// inside any subdirectory immediately invalidate both worktree and main-repo read caches.
fn resolve_invalidation_roots(canonical_path: &Path) -> Vec<PathBuf> {
    let mut roots = vec![canonical_path.to_path_buf()];
    if let Some((wt_root, _, common_dir)) = resolve_git_dirs(canonical_path) {
        let canon_wt = std::fs::canonicalize(&wt_root).unwrap_or(wt_root);
        if !roots.contains(&canon_wt) {
            roots.push(canon_wt);
        }
        let canon_common = std::fs::canonicalize(&common_dir).unwrap_or(common_dir);
        if canon_common.file_name().and_then(|s| s.to_str()) == Some(".git") {
            if let Some(main_root) = canon_common.parent().map(Path::to_path_buf) {
                if !roots.contains(&main_root) {
                    roots.push(main_root);
                }
            }
        }
    }
    roots
}

struct CacheEntry<T> {
    value: T,
    stamp: GitMetaStamp,
    inserted_at: Instant,
}

struct InFlightSlot<T> {
    stamp: GitMetaStamp,
    condvar: Condvar,
    result: Mutex<Option<std::result::Result<T, String>>>,
}

struct CacheState<T> {
    entries: HashMap<PathBuf, CacheEntry<T>>,
    in_flight: HashMap<PathBuf, Arc<InFlightSlot<T>>>,
}

impl<T> CacheState<T> {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            in_flight: HashMap::new(),
        }
    }

    fn invalidate_matching(&mut self, targets: &[PathBuf]) {
        let matches_any = |candidate: &Path| -> bool {
            targets.iter().any(|t| {
                candidate == t || candidate.starts_with(t) || t.starts_with(candidate)
            })
        };

        // Evict both cached entries AND in-flight slots so post-invalidation callers never
        // coalesce onto pre-mutation reads, and evicted leaders fail `Arc::ptr_eq` on
        // completion so they never overwrite fresh cache entries with stale results.
        self.entries.retain(|k, _| !matches_any(k));
        self.in_flight.retain(|k, _| !matches_any(k));
    }
}

/// Panic-safe guard ensuring an in-flight singleflight slot is always removed and all waiting
/// threads are notified even if the leader computation unwinds.
struct InFlightGuard<'a, T: Clone> {
    state: &'a Mutex<CacheState<T>>,
    key: PathBuf,
    slot: Arc<InFlightSlot<T>>,
    completed: bool,
}

impl<T: Clone> Drop for InFlightGuard<'_, T> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        if let Ok(mut st) = self.state.lock() {
            if let Some(current) = st.in_flight.get(&self.key) {
                if Arc::ptr_eq(current, &self.slot) {
                    st.in_flight.remove(&self.key);
                }
            }
        }
        if let Ok(mut res) = self.slot.result.lock() {
            if res.is_none() {
                *res = Some(Err("git singleflight computation aborted".to_string()));
            }
        }
        self.slot.condvar.notify_all();
    }
}

/// Process-local singleflight coalescer + short-TTL cache indexed by `canonical_repo_path`.
pub struct SingleflightTtlCache<T: Clone> {
    ttl: Duration,
    state: Mutex<CacheState<T>>,
}

impl<T: Clone> SingleflightTtlCache<T> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            state: Mutex::new(CacheState::new()),
        }
    }

    pub fn get_or_compute<F>(&self, repo_path: &Path, compute: F) -> Result<T>
    where
        F: FnOnce() -> Result<T>,
    {
        let key = canonical_repo_key(repo_path);
        let stamp = compute_git_meta_stamp(&key);

        let slot = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| anyhow!("git cache mutex poisoned"))?;

            if let Some(entry) = st.entries.get(&key) {
                if entry.inserted_at.elapsed() < self.ttl && entry.stamp == stamp {
                    return Ok(entry.value.clone());
                }
            }

            if let Some(existing_slot) = st.in_flight.get(&key).cloned() {
                // Only coalesce onto an in-flight leader observing the exact same repo stamp;
                // if external git metadata mutated mid-flight, supersede the slot cleanly.
                if existing_slot.stamp == stamp {
                    drop(st);
                    return Self::wait_for_slot(&existing_slot);
                }
            }

            let new_slot = Arc::new(InFlightSlot {
                stamp: stamp.clone(),
                condvar: Condvar::new(),
                result: Mutex::new(None),
            });
            st.in_flight.insert(key.clone(), new_slot.clone());
            new_slot
        };

        let mut guard = InFlightGuard {
            state: &self.state,
            key: key.clone(),
            slot: slot.clone(),
            completed: false,
        };

        let outcome = compute();

        // Compute post-run metadata stamp BEFORE acquiring the cache mutex (zero disk I/O under lock).
        let post_stamp = if outcome.is_ok() {
            Some(compute_git_meta_stamp(&key))
        } else {
            None
        };

        let waiter_result: std::result::Result<T, String> = match &outcome {
            Ok(val) => Ok(val.clone()),
            Err(err) => Err(err.to_string()),
        };

        if let Ok(mut st) = self.state.lock() {
            let still_current_slot = st
                .in_flight
                .get(&key)
                .is_some_and(|current| Arc::ptr_eq(current, &slot));
            if still_current_slot {
                st.in_flight.remove(&key);
            }
            if still_current_slot {
                if let (Ok(ref value), Some(post_stamp)) = (&outcome, post_stamp) {
                    // Only cache if neither explicit invalidation/supersession (`still_current_slot`)
                    // nor external git metadata mutation (`post_stamp == stamp`) occurred mid-flight.
                    if post_stamp == stamp {
                        let ttl = self.ttl;
                        st.entries.retain(|_, e| e.inserted_at.elapsed() < ttl);
                        if st.entries.len() >= MAX_CACHE_ENTRIES && !st.entries.contains_key(&key) {
                            if let Some(oldest_key) = st
                                .entries
                                .iter()
                                .min_by_key(|(_, e)| e.inserted_at)
                                .map(|(k, _)| k.clone())
                            {
                                st.entries.remove(&oldest_key);
                            }
                        }
                        st.entries.insert(
                            key.clone(),
                            CacheEntry {
                                value: value.clone(),
                                stamp: post_stamp,
                                inserted_at: Instant::now(),
                            },
                        );
                    }
                }
            }
        }

        if let Ok(mut res) = slot.result.lock() {
            *res = Some(waiter_result);
        }
        guard.completed = true;
        slot.condvar.notify_all();

        outcome
    }

    fn wait_for_slot(slot: &Arc<InFlightSlot<T>>) -> Result<T> {
        let mut res = slot
            .result
            .lock()
            .map_err(|_| anyhow!("git singleflight slot poisoned"))?;
        while res.is_none() {
            res = slot
                .condvar
                .wait(res)
                .map_err(|_| anyhow!("git singleflight wait poisoned"))?;
        }
        match res.as_ref().expect("slot populated after wait") {
            Ok(v) => Ok(v.clone()),
            Err(msg) => Err(anyhow!("{msg}")),
        }
    }

    pub fn invalidate_paths(&self, targets: &[PathBuf]) {
        if let Ok(mut st) = self.state.lock() {
            st.invalidate_matching(targets);
        }
    }

    #[cfg(test)]
    pub fn clear_all(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.entries.clear();
            st.in_flight.clear();
        }
    }
}

static GIT_DIFF_SUMMARY_CACHE: OnceLock<SingleflightTtlCache<GitDiffResponse>> = OnceLock::new();
static WORKTREE_RICH_STATUS_CACHE: OnceLock<SingleflightTtlCache<Vec<WorktreeRichStatus>>> =
    OnceLock::new();

pub fn git_diff_summary_cache() -> &'static SingleflightTtlCache<GitDiffResponse> {
    GIT_DIFF_SUMMARY_CACHE.get_or_init(|| SingleflightTtlCache::new(GIT_READ_CACHE_TTL))
}

pub fn worktree_rich_status_cache() -> &'static SingleflightTtlCache<Vec<WorktreeRichStatus>> {
    WORKTREE_RICH_STATUS_CACHE.get_or_init(|| SingleflightTtlCache::new(GIT_READ_CACHE_TTL))
}

/// Invalidate cached `git_diff_summary` and `worktree_rich_status` results for `path` (including
/// its enclosing worktree root and owning main repository) after any write or Git mutation.
pub fn invalidate_git_read_cache(path: &Path) {
    let key = canonical_repo_key(path);
    let targets = resolve_invalidation_roots(&key);
    git_diff_summary_cache().invalidate_paths(&targets);
    worktree_rich_status_cache().invalidate_paths(&targets);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{diff, git};
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Barrier;
    use tempfile::TempDir;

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
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn test_ac04_singleflight_coalescing_ttl_and_write_invalidation() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path().join("sf-repo");
        std::fs::create_dir_all(&repo)?;
        let cache: Arc<SingleflightTtlCache<usize>> =
            Arc::new(SingleflightTtlCache::new(Duration::from_millis(1500)));

        let executions = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::with_capacity(8);

        for _ in 0..8 {
            let c = cache.clone();
            let r = repo.clone();
            let exec = executions.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                c.get_or_compute(&r, || {
                    let n = exec.fetch_add(1, Ordering::SeqCst) + 1;
                    std::thread::sleep(Duration::from_millis(40));
                    Ok(n)
                })
                .unwrap()
            }));
        }

        let results: Vec<usize> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            executions.load(Ordering::SeqCst),
            1,
            "8 concurrent callers must coalesce into 1 singleflight execution"
        );
        assert!(results.iter().all(|&v| v == 1));

        // Immediate follow-up within 1500ms hits cache (zero extra executions).
        let cached = cache.get_or_compute(&repo, || {
            executions.fetch_add(1, Ordering::SeqCst);
            Ok(999)
        })?;
        assert_eq!(cached, 1);
        assert_eq!(executions.load(Ordering::SeqCst), 1);

        // Write invalidation forces fresh recomputation on next call.
        cache.invalidate_paths(&[canonical_repo_key(&repo)]);
        let refreshed = cache.get_or_compute(&repo, || {
            let n = executions.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(n)
        })?;
        assert_eq!(refreshed, 2);
        assert_eq!(executions.load(Ordering::SeqCst), 2);

        Ok(())
    }

    #[test]
    fn test_ac04_midflight_invalidation_does_not_coalesce_stale_or_poison_cache() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path().join("midflight-repo");
        std::fs::create_dir_all(&repo)?;
        let cache: Arc<SingleflightTtlCache<usize>> =
            Arc::new(SingleflightTtlCache::new(Duration::from_millis(1500)));

        let leader_started = Arc::new(Barrier::new(2));
        let release_leader = Arc::new(Barrier::new(2));

        let c1 = cache.clone();
        let r1 = repo.clone();
        let started_bg = leader_started.clone();
        let release_bg = release_leader.clone();
        let leader = std::thread::spawn(move || {
            c1.get_or_compute(&r1, || {
                started_bg.wait();
                release_bg.wait();
                Ok(100) // stale v1 result
            })
            .unwrap()
        });

        leader_started.wait();
        // A write occurs mid-flight and invalidates the cache.
        cache.invalidate_paths(&[canonical_repo_key(&repo)]);

        // A caller arriving AFTER invalidation must NOT coalesce onto stale leader (100).
        let fresh = cache.get_or_compute(&repo, || Ok(200))?;
        assert_eq!(fresh, 200);

        // Let the stale leader complete; it must NOT overwrite the fresh cached value (200).
        release_leader.wait();
        assert_eq!(leader.join().unwrap(), 100);

        let after_leader = cache.get_or_compute(&repo, || Ok(300))?;
        assert_eq!(after_leader, 200);
        Ok(())
    }

    #[test]
    fn test_ac04_midflight_invalidation_after_many_subdir_invalidations() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path().join("many-inval-repo");
        std::fs::create_dir_all(&repo)?;
        let cache: Arc<SingleflightTtlCache<usize>> =
            Arc::new(SingleflightTtlCache::new(Duration::from_millis(1500)));

        // Simulate > 512 historical subdirectory invalidations in a large monorepo.
        let repo_canon = canonical_repo_key(&repo);
        for i in 0..600 {
            cache.invalidate_paths(&[repo_canon.join(format!("dir_{i}"))]);
        }

        let leader_started = Arc::new(Barrier::new(2));
        let release_leader = Arc::new(Barrier::new(2));

        let c1 = cache.clone();
        let r1 = repo.clone();
        let started_bg = leader_started.clone();
        let release_bg = release_leader.clone();
        let leader = std::thread::spawn(move || {
            c1.get_or_compute(&r1, || {
                started_bg.wait();
                release_bg.wait();
                Ok(101) // stale pre-write read
            })
            .unwrap()
        });

        leader_started.wait();
        // Trigger invalidation on a subdir of `repo` mid-flight.
        cache.invalidate_paths(&[repo_canon.join("dir_601")]);

        // Post-invalidation caller populates fresh value `202`.
        let fresh = cache.get_or_compute(&repo, || Ok(202))?;
        assert_eq!(fresh, 202);

        // Stale leader finishes and must NOT overwrite `202` in cache.
        release_leader.wait();
        assert_eq!(leader.join().unwrap(), 101);

        let after_leader = cache.get_or_compute(&repo, || Ok(303))?;
        assert_eq!(after_leader, 202);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn test_ac04_canonical_repo_key_and_invalidation_after_deleted_symlinked_dir() -> Result<()> {
        let tmp = TempDir::new()?;
        let real_parent = tmp.path().join("real-parent");
        let link_parent = tmp.path().join("link-parent");
        let real_wt = real_parent.join("ext-wt");
        std::fs::create_dir_all(&real_wt)?;
        std::os::unix::fs::symlink(&real_parent, &link_parent)?;

        let symlinked_wt = link_parent.join("ext-wt");
        let canon_before = canonical_repo_key(&symlinked_wt);
        assert_eq!(canon_before, std::fs::canonicalize(&real_wt)?);

        let cache: SingleflightTtlCache<usize> =
            SingleflightTtlCache::new(Duration::from_millis(1500));
        assert_eq!(cache.get_or_compute(&symlinked_wt, || Ok(1))?, 1);

        // Simulate `git worktree remove` deleting the directory before invalidation runs.
        std::fs::remove_dir_all(&real_wt)?;
        assert!(!symlinked_wt.exists());

        let canon_after = canonical_repo_key(&symlinked_wt);
        assert_eq!(
            canon_after, canon_before,
            "canonical_repo_key must resolve symlinked parents even after leaf deletion"
        );

        cache.invalidate_paths(&[canon_after]);
        assert_eq!(
            cache.get_or_compute(&symlinked_wt, || Ok(2))?,
            2,
            "cache entry keyed by canonical path must be evicted after post-delete invalidation"
        );
        Ok(())
    }

    #[test]
    fn test_ac04_external_linked_worktree_subdir_invalidates_main_repo_cache() -> Result<()> {
        let tmp = TempDir::new()?;
        let main_repo = tmp.path().join("main-repo");
        let ext_wt = tmp.path().join("external-wt");
        std::fs::create_dir_all(&main_repo)?;
        git_ok(&main_repo, &["init", "-b", "main"]);
        git_ok(&main_repo, &["config", "user.name", "Keel Test"]);
        git_ok(&main_repo, &["config", "user.email", "test@keel.local"]);
        std::fs::write(main_repo.join("README.md"), "init\n")?;
        git_ok(&main_repo, &["add", "."]);
        git_ok(&main_repo, &["commit", "-m", "init"]);
        git_ok(
            &main_repo,
            &["worktree", "add", "-b", "feat/ext", ext_wt.to_str().unwrap()],
        );

        let nested_dir = ext_wt.join("src").join("nested");
        std::fs::create_dir_all(&nested_dir)?;

        // Warm main repo's worktree_rich_status cache while worktree is clean.
        let s1 = git::worktree_rich_status(&main_repo.display().to_string())?;
        let wt1 = s1.iter().find(|w| w.branch == "feat/ext").expect("ext wt");
        assert_eq!(wt1.dirty_count, 0);

        // Write a file inside a deeply nested subdir of the external worktree and invalidate that subdir.
        std::fs::write(nested_dir.join("new.rs"), "pub fn x() {}\n")?;
        invalidate_git_read_cache(&nested_dir);

        // Main repo status must reflect the dirty file immediately without waiting 1500ms.
        let s2 = git::worktree_rich_status(&main_repo.display().to_string())?;
        let wt2 = s2.iter().find(|w| w.branch == "feat/ext").expect("ext wt");
        assert_eq!(wt2.dirty_count, 1);
        Ok(())
    }

    #[test]
    fn test_ac04_readonly_git_zero_index_lock_under_concurrent_diff_and_status() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path().join("repo-lock-test");
        std::fs::create_dir_all(&repo)?;
        git_ok(&repo, &["init", "-b", "main"]);
        git_ok(&repo, &["config", "user.name", "Keel Test"]);
        git_ok(&repo, &["config", "user.email", "test@keel.local"]);
        std::fs::write(repo.join("app.rs"), "fn main() { println!(\"v1\"); }\n")?;
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "initial"]);

        // Create dirty state (modified tracked + untracked) so git status/diff must inspect index.
        std::fs::write(repo.join("app.rs"), "fn main() { println!(\"v2\"); }\n")?;
        std::fs::write(repo.join("new_file.txt"), "untracked line\n")?;

        let index_lock = repo.join(".git").join("index.lock");
        assert!(!index_lock.exists());

        // Watcher thread continuously checks `.git/index.lock` while 8 concurrent threads call
        // `git_diff_summary` and `worktree_rich_status` repeatedly (clearing cache between rounds).
        let stop = Arc::new(AtomicBool::new(false));
        let lock_seen = Arc::new(AtomicUsize::new(0));
        let lock_path = index_lock.clone();
        let watcher_stop = stop.clone();
        let watcher_seen = lock_seen.clone();
        let watcher = std::thread::spawn(move || {
            while !watcher_stop.load(Ordering::Relaxed) {
                if lock_path.exists() {
                    watcher_seen.fetch_add(1, Ordering::Relaxed);
                }
                std::thread::yield_now();
            }
        });

        for _round in 0..4 {
            invalidate_git_read_cache(&repo);
            let barrier = Arc::new(Barrier::new(8));
            let mut handles = Vec::with_capacity(8);
            for idx in 0..8 {
                let r = repo.clone();
                let b = barrier.clone();
                handles.push(std::thread::spawn(move || -> Result<()> {
                    b.wait();
                    if idx % 2 == 0 {
                        let d = diff::git_diff_summary(&r)?;
                        assert!(d.is_dirty);
                        assert_eq!(d.files.len(), 2);
                    } else {
                        let st = git::worktree_rich_status(&r.display().to_string())?;
                        assert_eq!(st.len(), 1);
                        assert_eq!(st[0].dirty_count, 2);
                    }
                    Ok(())
                }));
            }
            for h in handles {
                h.join().expect("git worker joined")?;
            }
        }

        stop.store(true, Ordering::Relaxed);
        watcher.join().expect("watcher joined");
        assert_eq!(
            lock_seen.load(Ordering::Relaxed),
            0,
            "read-only git_diff_summary / worktree_rich_status must NEVER create .git/index.lock"
        );
        assert!(!index_lock.exists());

        // Stronger proof: even when an external writer holds `.git/index.lock`, read-only
        // `git_diff_summary` and `worktree_rich_status` still succeed because GIT_OPTIONAL_LOCKS=0.
        std::fs::write(&index_lock, "simulated external commit lock")?;
        invalidate_git_read_cache(&repo);
        let diff_while_locked = diff::git_diff_summary(&repo)?;
        assert!(diff_while_locked.is_dirty);
        assert_eq!(diff_while_locked.files.len(), 2);
        let status_while_locked = git::worktree_rich_status(&repo.display().to_string())?;
        assert_eq!(status_while_locked.len(), 1);
        assert_eq!(status_while_locked[0].dirty_count, 2);
        let _ = std::fs::remove_file(&index_lock);

        Ok(())
    }
}

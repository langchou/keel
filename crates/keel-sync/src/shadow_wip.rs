use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::error::SyncError;
use crate::event::{NodeId, SkipReason, SkippedFile};
use crate::lease::sanitize_ref_component;

/// Default maximum per-file size allowed into Shadow WIP snapshots (5 MiB).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// Default maximum total dirty delta size allowed per Shadow WIP snapshot (50 MiB).
pub const DEFAULT_MAX_TOTAL_DELTA_BYTES: u64 = 50 * 1024 * 1024;

/// Configuration for `ShadowWipEngine` size guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowWipConfig {
    pub max_file_bytes: u64,
    pub max_total_delta_bytes: u64,
}

impl Default for ShadowWipConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_total_delta_bytes: DEFAULT_MAX_TOTAL_DELTA_BYTES,
        }
    }
}

/// Metadata produced when capturing a non-polluting 2-Tree Shadow WIP snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowWipSnapshot {
    pub thread_id: String,
    pub ref_name: String,
    pub base_commit_oid: String,
    pub wip_commit_oid: String,
    pub wip_tree_oid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_commit_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_tree_oid: Option<String>,
    pub diff_stat: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_files: Vec<SkippedFile>,
}

/// Result of materializing a Shadow WIP snapshot into a clean isolated worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedWorktree {
    pub worktree_path: PathBuf,
    pub base_commit_oid: String,
    pub wip_commit_oid: String,
    pub staged_restored: bool,
}

/// Returns the canonical hidden Shadow WIP ref for a thread: `refs/keel/wip/<thread_id>`.
pub fn wip_ref_name(thread_id: &str) -> String {
    format!("refs/keel/wip/{}", sanitize_ref_component(thread_id))
}

/// Hardcoded Secret Guardlist preventing credentials and private keys from ever entering
/// Shadow WIP snapshots.
///
/// Blocks (case-insensitively):
/// - `.env`, `.env.*`
/// - `*.key`, `*.pem`, `*.p12`, `*.kdbx`
/// - `id_rsa*`, `id_ed25519*`
/// - `*.private.*`
/// - `credentials.json`
/// - anything under `.keel-worktrees/`
pub fn is_secret_guarded(rel_path: &str) -> bool {
    let normalized = rel_path.replace('\\', "/");
    let components: Vec<&str> = normalized
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    if components.is_empty() {
        return false;
    }

    for component in &components {
        if component.eq_ignore_ascii_case(".keel-worktrees") {
            return true;
        }
    }

    let file_name = components
        .last()
        .copied()
        .unwrap_or("")
        .to_ascii_lowercase();

    if file_name == ".env" || file_name.starts_with(".env.") {
        return true;
    }
    if file_name.ends_with(".key")
        || file_name.ends_with(".pem")
        || file_name.ends_with(".p12")
        || file_name.ends_with(".kdbx")
    {
        return true;
    }
    if file_name.starts_with("id_rsa") || file_name.starts_with("id_ed25519") {
        return true;
    }
    if file_name.contains(".private.") {
        return true;
    }
    if file_name == "credentials.json" {
        return true;
    }

    false
}

/// Non-polluting 2-Tree Shadow WIP Engine.
///
/// Captures BOTH staged and unstaged/untracked working tree state into a hidden commit under
/// `refs/keel/wip/<thread_id>` using temporary `GIT_INDEX_FILE`s so the user's real `.git/index`,
/// working tree, `HEAD`, `refs/stash`, and branches are NEVER mutated or polluted.
#[derive(Debug, Clone, Default)]
pub struct ShadowWipEngine {
    config: ShadowWipConfig,
}

impl ShadowWipEngine {
    pub fn new(config: ShadowWipConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> ShadowWipConfig {
        self.config
    }

    /// Captures a 2-Tree Shadow WIP snapshot into `refs/keel/wip/<thread_id>`.
    pub fn snapshot(
        &self,
        repo_path: &Path,
        thread_id: &str,
        lease_epoch: u64,
        origin_node_id: &NodeId,
    ) -> Result<ShadowWipSnapshot, SyncError> {
        let target_ref = wip_ref_name(thread_id);
        self.snapshot_to_ref(repo_path, thread_id, lease_epoch, origin_node_id, &target_ref)
    }

    /// Captures a 2-Tree Shadow WIP snapshot into an explicit hidden `refs/keel/...` ref
    /// (used both for `refs/keel/wip/<thread_id>` and `refs/keel/diverged/<thread_id>/<node_id>`).
    pub fn snapshot_to_ref(
        &self,
        repo_path: &Path,
        thread_id: &str,
        lease_epoch: u64,
        origin_node_id: &NodeId,
        target_ref: &str,
    ) -> Result<ShadowWipSnapshot, SyncError> {
        if !target_ref.starts_with("refs/keel/") {
            return Err(SyncError::ShadowWip(format!(
                "refusing to write shadow snapshot to non-hidden ref `{target_ref}` (must start with `refs/keel/`)"
            )));
        }

        let base_commit_oid = git_checked(repo_path, None, &["rev-parse", "HEAD"], None)?;
        let base_tree_oid = git_checked(repo_path, None, &["rev-parse", "HEAD^{tree}"], None)?;
        let git_dir = PathBuf::from(git_checked(
            repo_path,
            None,
            &["rev-parse", "--absolute-git-dir"],
            None,
        )?);

        let mut skipped_map: BTreeMap<String, SkippedFile> = BTreeMap::new();
        let mut running_delta_bytes = 0u64;

        // --------------------------------------------------------------------
        // Tree 1 (Parent 2 if dirty): Sanitized staged tree using temp index.
        // The user's real `.git/index` is ONLY copied, NEVER written!
        // --------------------------------------------------------------------
        let temp_staged_idx = TempIndexFile::new("staged");
        let real_index = git_dir.join("index");
        if real_index.exists() {
            fs::copy(real_index, temp_staged_idx.path())?;
        } else {
            git_checked(
                repo_path,
                Some(temp_staged_idx.path()),
                &["read-tree", "HEAD"],
                None,
            )?;
        }

        let staged_diff_raw = git_raw_stdout(
            repo_path,
            Some(temp_staged_idx.path()),
            &["diff", "--cached", "--no-renames", "--name-status", "-z", "HEAD"],
            None,
        )?;
        let staged_entries = parse_name_status_z(&staged_diff_raw);

        for (status, rel_path) in staged_entries {
            if status == 'D' {
                continue;
            }
            let mut should_revert_staged = false;
            if is_secret_guarded(&rel_path) {
                let sz = staged_blob_size(repo_path, temp_staged_idx.path(), &rel_path)?;
                skipped_map.entry(rel_path.clone()).or_insert(SkippedFile {
                    path: rel_path.clone(),
                    reason: SkipReason::SecretGuard,
                    size_bytes: sz,
                });
                should_revert_staged = true;
            } else if let Some(sz) = staged_blob_size(repo_path, temp_staged_idx.path(), &rel_path)?
            {
                if sz > self.config.max_file_bytes
                    || running_delta_bytes.saturating_add(sz) > self.config.max_total_delta_bytes
                {
                    skipped_map.entry(rel_path.clone()).or_insert(SkippedFile {
                        path: rel_path.clone(),
                        reason: SkipReason::SizeLimit,
                        size_bytes: Some(sz),
                    });
                    should_revert_staged = true;
                } else {
                    running_delta_bytes = running_delta_bytes.saturating_add(sz);
                }
            }

            if should_revert_staged {
                revert_path_in_temp_index(repo_path, temp_staged_idx.path(), &rel_path)?;
            }
        }

        let staged_tree_oid =
            git_checked(repo_path, Some(temp_staged_idx.path()), &["write-tree"], None)?;
        let (staged_commit_oid, staged_tree_opt) = if staged_tree_oid != base_tree_oid {
            let staged_msg = format!(
                "keel-shadow-staged: {thread_id}\n\nKeel-Thread: {thread_id}\nKeel-Lease-Epoch: {lease_epoch}\nKeel-Origin-Node: {origin_node_id}\nKeel-Tree-Role: staged"
            );
            let oid = git_checked(
                repo_path,
                None,
                &[
                    "commit-tree",
                    &staged_tree_oid,
                    "-p",
                    &base_commit_oid,
                    "-m",
                    &staged_msg,
                ],
                None,
            )?;
            (Some(oid), Some(staged_tree_oid.clone()))
        } else {
            (None, None)
        };

        // --------------------------------------------------------------------
        // Tree 2 (Main WIP tree): Full working tree (staged + unstaged + untracked)
        // built on a second temporary index file.
        // --------------------------------------------------------------------
        let temp_wip_idx = TempIndexFile::new("wip");
        fs::copy(temp_staged_idx.path(), temp_wip_idx.path())?;

        // Read-only diff of working tree against user's real index.
        let wt_diff_raw = git_raw_stdout(
            repo_path,
            None,
            &["diff", "--no-renames", "--name-status", "-z"],
            None,
        )?;
        let wt_entries = parse_name_status_z(&wt_diff_raw);

        let untracked_raw = git_raw_stdout(
            repo_path,
            None,
            &["ls-files", "--others", "--exclude-standard", "-z"],
            None,
        )?;
        let untracked_paths = parse_nul_paths(&untracked_raw);

        let mut paths_to_add: BTreeSet<String> = BTreeSet::new();
        let mut paths_to_remove: BTreeSet<String> = BTreeSet::new();

        for (status, rel_path) in wt_entries {
            if status == 'D' {
                paths_to_remove.insert(rel_path);
            } else {
                paths_to_add.insert(rel_path);
            }
        }
        for rel_path in untracked_paths {
            paths_to_add.insert(rel_path);
        }

        for rel_path in paths_to_remove {
            if is_secret_guarded(&rel_path) {
                continue;
            }
            git_checked(
                repo_path,
                Some(temp_wip_idx.path()),
                &["update-index", "--force-remove", "--", &rel_path],
                None,
            )?;
        }

        for rel_path in paths_to_add {
            let full_path = repo_path.join(&rel_path);
            let meta = match fs::symlink_metadata(&full_path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.is_dir() {
                continue;
            }
            let file_size = meta.len();

            if is_secret_guarded(&rel_path) {
                skipped_map.entry(rel_path.clone()).or_insert(SkippedFile {
                    path: rel_path,
                    reason: SkipReason::SecretGuard,
                    size_bytes: Some(file_size),
                });
                continue;
            }

            if file_size > self.config.max_file_bytes
                || running_delta_bytes.saturating_add(file_size) > self.config.max_total_delta_bytes
            {
                skipped_map.entry(rel_path.clone()).or_insert(SkippedFile {
                    path: rel_path,
                    reason: SkipReason::SizeLimit,
                    size_bytes: Some(file_size),
                });
                continue;
            }

            running_delta_bytes = running_delta_bytes.saturating_add(file_size);
            git_checked(
                repo_path,
                Some(temp_wip_idx.path()),
                &["update-index", "--add", "--replace", "--", &rel_path],
                None,
            )?;
        }

        let wip_tree_oid =
            git_checked(repo_path, Some(temp_wip_idx.path()), &["write-tree"], None)?;

        let staged_trailer = staged_tree_opt.as_deref().unwrap_or("none");
        let commit_msg = format!(
            "keel-shadow-wip: {thread_id}\n\nKeel-Thread: {thread_id}\nKeel-Lease-Epoch: {lease_epoch}\nKeel-Origin-Node: {origin_node_id}\nKeel-Base-Oid: {base_commit_oid}\nKeel-Staged-Tree: {staged_trailer}\nKeel-Wip-Tree: {wip_tree_oid}\nKeel-Quiescent: true"
        );

        let mut commit_args = vec!["commit-tree", wip_tree_oid.as_str(), "-p", &base_commit_oid];
        if let Some(ref sc) = staged_commit_oid {
            commit_args.push("-p");
            commit_args.push(sc.as_str());
        }
        commit_args.push("-m");
        commit_args.push(&commit_msg);

        let wip_commit_oid = git_checked(repo_path, None, &commit_args, None)?;
        git_checked(
            repo_path,
            None,
            &["update-ref", target_ref, &wip_commit_oid],
            None,
        )?;

        let diff_stat = git_checked(
            repo_path,
            None,
            &["diff", "--stat", &base_commit_oid, &wip_tree_oid],
            None,
        )?;

        Ok(ShadowWipSnapshot {
            thread_id: thread_id.to_string(),
            ref_name: target_ref.to_string(),
            base_commit_oid,
            wip_commit_oid,
            wip_tree_oid,
            staged_commit_oid,
            staged_tree_oid: staged_tree_opt,
            diff_stat,
            skipped_files: skipped_map.into_values().collect(),
        })
    }

    /// Losslessly materializes a 2-Tree Shadow WIP snapshot into a clean isolated worktree,
    /// preserving the exact boundary between staged index changes and unstaged/untracked changes.
    ///
    /// **Safety invariant**: NEVER executes destructive `git reset --hard` on unbacked local work.
    /// Refuses with `SyncError::DirtyWorktreeGuard` if `target_worktree_dir` already exists and is non-empty.
    pub fn materialize_wip(
        &self,
        repo_path: &Path,
        wip_ref_or_oid: &str,
        target_worktree_dir: &Path,
    ) -> Result<MaterializedWorktree, SyncError> {
        if target_worktree_dir.exists() {
            let mut entries = fs::read_dir(target_worktree_dir)?;
            if entries.next().is_some() {
                return Err(SyncError::DirtyWorktreeGuard {
                    path: target_worktree_dir.to_string_lossy().to_string(),
                });
            }
        }

        let wip_commit_oid = git_checked(
            repo_path,
            None,
            &["rev-parse", "--verify", &format!("{wip_ref_or_oid}^{{commit}}")],
            None,
        )?;
        let base_commit_oid = git_checked(
            repo_path,
            None,
            &["rev-parse", "--verify", &format!("{wip_commit_oid}^1")],
            None,
        )?;
        let base_tree_oid = git_checked(
            repo_path,
            None,
            &["rev-parse", &format!("{base_commit_oid}^{{tree}}")],
            None,
        )?;
        let wip_tree_oid = git_checked(
            repo_path,
            None,
            &["rev-parse", &format!("{wip_commit_oid}^{{tree}}")],
            None,
        )?;

        let staged_parent_out = git_raw(
            repo_path,
            None,
            &["rev-parse", "--verify", "--quiet", &format!("{wip_commit_oid}^2")],
            None,
        )?;
        let staged_tree_oid = if staged_parent_out.status.success() {
            let sc = String::from_utf8_lossy(&staged_parent_out.stdout)
                .trim()
                .to_string();
            let st = git_checked(
                repo_path,
                None,
                &["rev-parse", &format!("{sc}^{{tree}}")],
                None,
            )?;
            Some(st)
        } else {
            None
        };

        if let Some(parent) = target_worktree_dir.parent() {
            fs::create_dir_all(parent)?;
        }

        git_checked(
            repo_path,
            None,
            &[
                "worktree",
                "add",
                "--detach",
                target_worktree_dir.to_string_lossy().as_ref(),
                &base_commit_oid,
            ],
            None,
        )?;

        // Step 1: Restore staged tree into the new isolated worktree's index & working tree.
        let staged_restored = if let Some(ref st) = staged_tree_oid {
            git_checked(target_worktree_dir, None, &["read-tree", "--reset", "-u", st], None)?;
            true
        } else {
            false
        };

        // Step 2: Apply working-tree-only delta (`index_tree_oid -> wip_tree_oid`) to disk
        // using a temporary index so the isolated worktree's real index stays at `staged_tree_oid`!
        let index_tree_oid = staged_tree_oid.as_deref().unwrap_or(&base_tree_oid);
        if wip_tree_oid != index_tree_oid {
            let deleted_raw = git_raw_stdout(
                target_worktree_dir,
                None,
                &[
                    "diff-tree",
                    "-r",
                    "--diff-filter=D",
                    "--name-only",
                    "-z",
                    index_tree_oid,
                    &wip_tree_oid,
                ],
                None,
            )?;
            for rel_path in parse_nul_paths(&deleted_raw) {
                let target_file = target_worktree_dir.join(&rel_path);
                if target_file.exists() || target_file.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&target_file);
                    prune_empty_parents(target_file.parent(), target_worktree_dir);
                }
            }

            let changed_raw = git_raw_stdout(
                target_worktree_dir,
                None,
                &[
                    "diff-tree",
                    "-r",
                    "--diff-filter=AMCRT",
                    "--name-only",
                    "-z",
                    index_tree_oid,
                    &wip_tree_oid,
                ],
                None,
            )?;
            if !changed_raw.is_empty() {
                let temp_checkout_idx = TempIndexFile::new("hydrate");
                git_checked(
                    target_worktree_dir,
                    Some(temp_checkout_idx.path()),
                    &["read-tree", &wip_tree_oid],
                    None,
                )?;
                git_checked(
                    target_worktree_dir,
                    Some(temp_checkout_idx.path()),
                    &["checkout-index", "--force", "-z", "--stdin"],
                    Some(&changed_raw),
                )?;
            }
        }

        Ok(MaterializedWorktree {
            worktree_path: target_worktree_dir.to_path_buf(),
            base_commit_oid,
            wip_commit_oid,
            staged_restored,
        })
    }

    /// Pushes a hidden `refs/keel/*` ref from `repo_path` to `remote`.
    pub fn push_ref(
        &self,
        repo_path: &Path,
        remote: &str,
        ref_name: &str,
    ) -> Result<(), SyncError> {
        if !ref_name.starts_with("refs/keel/") {
            return Err(SyncError::ShadowWip(format!(
                "refusing to push non-hidden ref `{ref_name}` (must start with `refs/keel/`)"
            )));
        }
        let spec = format!("{ref_name}:{ref_name}");
        git_checked(repo_path, None, &["push", "--force", "--quiet", remote, &spec], None)?;
        Ok(())
    }

    /// Fetches a hidden `refs/keel/*` ref from `remote` into `repo_path`.
    pub fn fetch_ref(
        &self,
        repo_path: &Path,
        remote: &str,
        ref_name: &str,
    ) -> Result<(), SyncError> {
        if !ref_name.starts_with("refs/keel/") {
            return Err(SyncError::ShadowWip(format!(
                "refusing to fetch non-hidden ref `{ref_name}` (must start with `refs/keel/`)"
            )));
        }
        let spec = format!("+{ref_name}:{ref_name}");
        git_checked(repo_path, None, &["fetch", "--quiet", remote, &spec], None)?;
        Ok(())
    }

    /// Removes an isolated materialized worktree cleanly.
    pub fn remove_worktree(&self, repo_path: &Path, worktree_dir: &Path) -> Result<(), SyncError> {
        git_checked(
            repo_path,
            None,
            &[
                "worktree",
                "remove",
                "--force",
                worktree_dir.to_string_lossy().as_ref(),
            ],
            None,
        )?;
        Ok(())
    }
}

/// RAII temporary path for `GIT_INDEX_FILE` that cleans itself up on drop.
struct TempIndexFile {
    path: PathBuf,
}

impl TempIndexFile {
    fn new(label: &str) -> Self {
        let mut rand_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut rand_bytes);
        let name = format!("keel-shadow-{label}-{}.idx", hex::encode(rand_bytes));
        Self {
            path: std::env::temp_dir().join(name),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempIndexFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let lock_path = PathBuf::from(format!("{}.lock", self.path.to_string_lossy()));
        let _ = fs::remove_file(lock_path);
    }
}

fn revert_path_in_temp_index(
    repo_path: &Path,
    temp_index: &Path,
    rel_path: &str,
) -> Result<(), SyncError> {
    let head_spec = format!("HEAD:{rel_path}");
    let in_head = git_raw(repo_path, None, &["cat-file", "-e", &head_spec], None)?;
    if in_head.status.success() {
        git_checked(
            repo_path,
            Some(temp_index),
            &["reset", "--quiet", "HEAD", "--", rel_path],
            None,
        )?;
    } else {
        git_checked(
            repo_path,
            Some(temp_index),
            &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", rel_path],
            None,
        )?;
    }
    Ok(())
}

fn staged_blob_size(
    repo_path: &Path,
    temp_index: &Path,
    rel_path: &str,
) -> Result<Option<u64>, SyncError> {
    let stage_out = git_checked(
        repo_path,
        Some(temp_index),
        &["ls-files", "--stage", "--", rel_path],
        None,
    )?;
    let Some(first_line) = stage_out.lines().next() else {
        return Ok(None);
    };
    let Some(oid) = first_line.split_whitespace().nth(1) else {
        return Ok(None);
    };
    let size_str = git_checked(repo_path, None, &["cat-file", "-s", oid], None)?;
    Ok(size_str.parse::<u64>().ok())
}

fn parse_nul_paths(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).to_string())
        .collect()
}

fn parse_name_status_z(raw: &[u8]) -> Vec<(char, String)> {
    let tokens: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|s| !s.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        let status_str = String::from_utf8_lossy(tokens[i]);
        let status_ch = status_str.chars().next().unwrap_or('M');
        let path = String::from_utf8_lossy(tokens[i + 1]).to_string();
        out.push((status_ch, path));
        i += 2;
    }
    out
}

fn prune_empty_parents(mut dir: Option<&Path>, stop_at: &Path) {
    while let Some(current) = dir {
        if current == stop_at {
            break;
        }
        match fs::read_dir(current) {
            Ok(mut iter) => {
                if iter.next().is_some() || fs::remove_dir(current).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
        dir = current.parent();
    }
}

fn git_raw(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<Output, SyncError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo_path);
    cmd.args(args);
    cmd.env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Keel Sync")
        .env("GIT_AUTHOR_EMAIL", "sync@keel.local")
        .env("GIT_COMMITTER_NAME", "Keel Sync")
        .env("GIT_COMMITTER_EMAIL", "sync@keel.local")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(idx) = index_override {
        cmd.env("GIT_INDEX_FILE", idx);
    }

    if let Some(input) = stdin_bytes {
        cmd.stdin(Stdio::piped());
        let mut child = cmd.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input)?;
        }
        Ok(child.wait_with_output()?)
    } else {
        cmd.stdin(Stdio::null());
        Ok(cmd.output()?)
    }
}

fn git_raw_stdout(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<Vec<u8>, SyncError> {
    let out = git_raw(repo_path, index_override, args, stdin_bytes)?;
    if !out.status.success() {
        return Err(SyncError::GitCommandFailed {
            command: format!("git {}", args.join(" ")),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

fn git_checked(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<String, SyncError> {
    let stdout = git_raw_stdout(repo_path, index_override, args, stdin_bytes)?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

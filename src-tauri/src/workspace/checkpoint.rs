use crate::types::DiffFile;
use crate::workspace::diff::parse_unified_diff;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Prefix for all per-turn hidden checkpoint refs.
pub const CHECKPOINT_REF_PREFIX: &str = "refs/keel/checkpoints";

/// Git's universal empty tree object ID (SHA-1).
const EMPTY_TREE_OID: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Maximum per-file size captured in a checkpoint delta (5 MiB, matching `keel_sync`).
const MAX_CHECKPOINT_FILE_BYTES: u64 = keel_sync::DEFAULT_MAX_FILE_BYTES;

/// Maximum cumulative delta size captured in a single checkpoint (50 MiB, matching `keel_sync`).
const MAX_CHECKPOINT_TOTAL_DELTA_BYTES: u64 = keel_sync::DEFAULT_MAX_TOTAL_DELTA_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCheckpointRecord {
    pub checkpoint_id: String,
    pub thread_id: String,
    pub turn_id: String,
    pub ref_name: String,
    pub commit_oid: String,
    pub label: String,
    pub files_changed: usize,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointDiffPreview {
    pub checkpoint_id: String,
    pub summary: String,
    pub files: Vec<DiffFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRestoreResult {
    pub ok: bool,
    pub checkpoint_id: String,
    pub restored_files: Vec<String>,
    pub backup_checkpoint_id: String,
    pub message: String,
}

/// Returns the canonical hidden checkpoint ref:
/// `refs/keel/checkpoints/<sanitized_thread_id>/<sanitized_turn_id>`.
pub fn checkpoint_ref_name(thread_id: &str, turn_id: &str) -> String {
    let t = keel_sync::sanitize_ref_component(thread_id);
    let u = keel_sync::sanitize_ref_component(turn_id);
    format!("{CHECKPOINT_REF_PREFIX}/{t}/{u}")
}

/// Returns the canonical short checkpoint identifier `<sanitized_thread_id>/<sanitized_turn_id>`.
pub fn checkpoint_id_for(thread_id: &str, turn_id: &str) -> String {
    let t = keel_sync::sanitize_ref_component(thread_id);
    let u = keel_sync::sanitize_ref_component(turn_id);
    format!("{t}/{u}")
}

/// Captures a non-polluting per-turn 2-tree Git checkpoint under
/// `refs/keel/checkpoints/<sanitized_thread_id>/<sanitized_turn_id>`.
///
/// Safety invariants:
/// - NEVER mutates the user's real `.git/index`, working tree, `HEAD`, branches, or `refs/stash`.
/// - Excludes secret-guarded files matching [`keel_sync::is_secret_guarded`] (`.env`, `*.pem`,
///   `*.key`, `credentials.json`, `.keel-worktrees/`, etc.).
/// - Works cleanly on both normal repos and unborn repos without an initial commit.
pub fn create_turn_checkpoint(
    repo_path: &Path,
    thread_id: &str,
    turn_id: &str,
    label: Option<&str>,
) -> Result<TurnCheckpointRecord> {
    ensure_git_repo(repo_path)?;

    let clean_thread = thread_id.trim();
    let clean_turn = turn_id.trim();
    if clean_thread.is_empty() {
        bail!("thread_id cannot be empty");
    }
    if clean_turn.is_empty() {
        bail!("turn_id cannot be empty");
    }

    let ref_name = checkpoint_ref_name(clean_thread, clean_turn);
    let checkpoint_id = checkpoint_id_for(clean_thread, clean_turn);
    let label_clean = label
        .map(sanitize_trailer_value)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Turn {clean_turn}"));
    let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    let captured = capture_working_trees(repo_path)?;

    // Optional parent-2 commit for the staged index snapshot when staged differs from base.
    let staged_commit_oid = if captured.staged_differs_from_base {
        let staged_msg = format!(
            "keel-checkpoint-staged: {label_clean}\n\nKeel-Checkpoint-Id: {checkpoint_id}\nKeel-Thread-Id: {}\nKeel-Turn-Id: {}\nKeel-Tree-Role: staged",
            sanitize_trailer_value(clean_thread),
            sanitize_trailer_value(clean_turn),
        );
        let mut args = vec!["commit-tree", captured.staged_tree_oid.as_str()];
        if let Some(ref base) = captured.base_commit_oid {
            args.push("-p");
            args.push(base.as_str());
        }
        args.push("-m");
        args.push(&staged_msg);
        Some(git_checked(repo_path, None, &args, None)?)
    } else {
        None
    };

    let base_trailer = captured.base_commit_oid.as_deref().unwrap_or("none");
    let staged_trailer = if captured.staged_differs_from_base {
        captured.staged_tree_oid.as_str()
    } else {
        "none"
    };

    let commit_msg = format!(
        "keel-checkpoint: {label_clean}\n\n\
         Keel-Checkpoint-Id: {checkpoint_id}\n\
         Keel-Thread-Id: {}\n\
         Keel-Turn-Id: {}\n\
         Keel-Label: {label_clean}\n\
         Keel-Created-At: {created_at}\n\
         Keel-Base-Oid: {base_trailer}\n\
         Keel-Staged-Tree: {staged_trailer}\n\
         Keel-Wip-Tree: {}\n\
         Keel-Files-Changed: {}",
        sanitize_trailer_value(clean_thread),
        sanitize_trailer_value(clean_turn),
        captured.wip_tree_oid,
        captured.files_changed,
    );

    let mut commit_args = vec!["commit-tree", captured.wip_tree_oid.as_str()];
    if let Some(ref base) = captured.base_commit_oid {
        commit_args.push("-p");
        commit_args.push(base.as_str());
    }
    if let Some(ref sc) = staged_commit_oid {
        commit_args.push("-p");
        commit_args.push(sc.as_str());
    }
    commit_args.push("-m");
    commit_args.push(&commit_msg);

    let commit_oid = git_checked(repo_path, None, &commit_args, None)?;
    git_checked(repo_path, None, &["update-ref", &ref_name, &commit_oid], None)?;

    Ok(TurnCheckpointRecord {
        checkpoint_id,
        thread_id: clean_thread.to_string(),
        turn_id: clean_turn.to_string(),
        ref_name,
        commit_oid,
        label: label_clean,
        files_changed: captured.files_changed,
        created_at,
    })
}

/// Lists all recorded per-turn checkpoints for `thread_id`, sorted newest first.
pub fn list_turn_checkpoints(
    repo_path: &Path,
    thread_id: &str,
) -> Result<Vec<TurnCheckpointRecord>> {
    ensure_git_repo(repo_path)?;

    let clean_thread = thread_id.trim();
    if clean_thread.is_empty() {
        return Ok(Vec::new());
    }

    let sanitized_thread = keel_sync::sanitize_ref_component(clean_thread);
    let thread_prefix = format!("{CHECKPOINT_REF_PREFIX}/{sanitized_thread}/");
    let ref_pattern = format!("{CHECKPOINT_REF_PREFIX}/{sanitized_thread}");

    let raw = git_raw_stdout(
        repo_path,
        None,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname)%1f%(objectname)%1f%(creatordate:iso-strict)%1f%(contents)%1e",
            &ref_pattern,
        ],
        None,
    )?;

    let text = String::from_utf8_lossy(&raw);
    let mut records = Vec::new();

    for entry in text.split('\x1e') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut fields = trimmed.splitn(4, '\x1f');
        let ref_name = fields.next().unwrap_or("").trim().to_string();
        let commit_oid = fields.next().unwrap_or("").trim().to_string();
        let fallback_date = fields.next().unwrap_or("").trim().to_string();
        let body = fields.next().unwrap_or("");

        if !ref_name.starts_with(&thread_prefix) || commit_oid.is_empty() {
            continue;
        }

        let turn_suffix = ref_name
            .strip_prefix(&thread_prefix)
            .unwrap_or("")
            .to_string();

        let meta = parse_checkpoint_trailers(body);
        let checkpoint_id = meta
            .checkpoint_id
            .unwrap_or_else(|| format!("{sanitized_thread}/{turn_suffix}"));
        let parsed_thread = meta.thread_id.unwrap_or_else(|| clean_thread.to_string());
        let parsed_turn = meta.turn_id.unwrap_or(turn_suffix);
        let label = meta
            .label
            .unwrap_or_else(|| format!("Turn {parsed_turn}"));
        let created_at = meta.created_at.unwrap_or(fallback_date);
        let files_changed = meta.files_changed.unwrap_or(0);

        records.push(TurnCheckpointRecord {
            checkpoint_id,
            thread_id: parsed_thread,
            turn_id: parsed_turn,
            ref_name,
            commit_oid,
            label,
            files_changed,
            created_at,
        });
    }

    records.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.ref_name.cmp(&a.ref_name))
    });

    Ok(records)
}

/// Computes a non-destructive preview of the exact diff that restoring `checkpoint_ref`
/// will apply to the current working tree.
pub fn preview_checkpoint_restore(
    repo_path: &Path,
    checkpoint_ref: &str,
) -> Result<CheckpointDiffPreview> {
    ensure_git_repo(repo_path)?;
    let target = resolve_checkpoint(repo_path, checkpoint_ref)?;
    let current = capture_working_trees(repo_path)?;

    let raw_diff = git_checked_preserve_ws(
        repo_path,
        None,
        &[
            "diff",
            "--no-color",
            "--unified=3",
            &current.wip_tree_oid,
            &target.wip_tree_oid,
        ],
        None,
    )?;

    let files = parse_unified_diff(&raw_diff);
    let total_add: i64 = files.iter().map(|f| f.add).sum();
    let total_del: i64 = files.iter().map(|f| f.del).sum();

    let summary = if files.is_empty() {
        "当前工作区与该检查点内容一致，无需恢复改动".to_string()
    } else {
        format!(
            "将恢复 {} 个文件（+{} / -{}）",
            files.len(),
            total_add,
            total_del
        )
    };

    Ok(CheckpointDiffPreview {
        checkpoint_id: target.checkpoint_id,
        summary,
        files,
    })
}

/// Restores the working tree (and 2-tree staged index boundary when on the same base commit)
/// back to `checkpoint_ref`.
///
/// Safety invariants:
/// - Automatically creates a safety backup checkpoint BEFORE mutating any file so restore is
///   always 100% reversible.
/// - NEVER overwrites or deletes any file matching [`keel_sync::is_secret_guarded`].
/// - NEVER runs destructive `git reset --hard` or moves `HEAD`.
pub fn restore_turn_checkpoint(
    repo_path: &Path,
    thread_id: &str,
    checkpoint_ref: &str,
) -> Result<CheckpointRestoreResult> {
    ensure_git_repo(repo_path)?;

    let clean_thread = thread_id.trim();
    if clean_thread.is_empty() {
        bail!("thread_id cannot be empty");
    }

    let target = resolve_checkpoint(repo_path, checkpoint_ref)?;

    // 1. Always capture a safety backup checkpoint BEFORE touching the working tree.
    let backup_turn_id = format!(
        "backup-before-restore-{}-{}",
        Utc::now().format("%Y%m%dT%H%M%S"),
        &uuid::Uuid::new_v4().to_string()[..6]
    );
    let backup_label = format!("Auto-backup before restoring {}", target.checkpoint_id);
    let backup_record =
        create_turn_checkpoint(repo_path, clean_thread, &backup_turn_id, Some(&backup_label))
            .context("failed to create safety backup checkpoint before restore")?;

    let current_wip_tree_oid = git_checked(
        repo_path,
        None,
        &["rev-parse", &format!("{}^{{tree}}", backup_record.commit_oid)],
        None,
    )?;

    let mut restored_files: BTreeSet<String> = BTreeSet::new();

    // 2. Apply delta from `current_wip_tree_oid` -> `target.wip_tree_oid` to working tree.
    if current_wip_tree_oid != target.wip_tree_oid {
        // 2a. Remove files that exist now (including new untracked files) but did not exist in target.
        let deleted_raw = git_raw_stdout(
            repo_path,
            None,
            &[
                "diff-tree",
                "-r",
                "--diff-filter=D",
                "--name-only",
                "-z",
                &current_wip_tree_oid,
                &target.wip_tree_oid,
            ],
            None,
        )?;
        for rel_path in parse_nul_paths(&deleted_raw) {
            if keel_sync::is_secret_guarded(&rel_path) || !is_safe_rel_path(&rel_path) {
                continue;
            }
            let full_path = repo_path.join(&rel_path);
            if full_path.exists() || full_path.symlink_metadata().is_ok() {
                if full_path.is_dir() && !full_path.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                    continue;
                }
                fs::remove_file(&full_path)
                    .with_context(|| format!("remove file during checkpoint restore: {rel_path}"))?;
                prune_empty_parents(full_path.parent(), repo_path);
                restored_files.insert(rel_path);
            }
        }

        // 2b. Restore added/modified/copied/type-changed files via a temporary index so we never
        // corrupt the user's real index mid-operation.
        let changed_raw = git_raw_stdout(
            repo_path,
            None,
            &[
                "diff-tree",
                "-r",
                "--diff-filter=AMCRT",
                "--name-only",
                "-z",
                &current_wip_tree_oid,
                &target.wip_tree_oid,
            ],
            None,
        )?;

        let mut filtered_stdin = Vec::new();
        for rel_path in parse_nul_paths(&changed_raw) {
            if keel_sync::is_secret_guarded(&rel_path) || !is_safe_rel_path(&rel_path) {
                continue;
            }
            filtered_stdin.extend_from_slice(rel_path.as_bytes());
            filtered_stdin.push(0);
            restored_files.insert(rel_path);
        }

        if !filtered_stdin.is_empty() {
            let temp_restore_idx = TempIndexFile::new("ckpt-restore");
            git_checked(
                repo_path,
                Some(temp_restore_idx.path()),
                &["read-tree", &target.wip_tree_oid],
                None,
            )?;
            git_checked(
                repo_path,
                Some(temp_restore_idx.path()),
                &["checkout-index", "--force", "-z", "--stdin"],
                Some(&filtered_stdin),
            )?;
        }
    }

    // 3. Re-align the real `.git/index` staged boundary cleanly without mutating working tree files.
    let current_head = git_raw(repo_path, None, &["rev-parse", "--verify", "--quiet", "HEAD"], None)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let same_base = current_head == target.base_commit_oid;
    if same_base {
        if let Some(ref staged_tree) = target.staged_tree_oid {
            let _ = git_checked(repo_path, None, &["read-tree", staged_tree], None);
        } else if current_head.is_some() {
            let _ = git_checked(repo_path, None, &["read-tree", "HEAD"], None);
        } else {
            let _ = git_checked(repo_path, None, &["read-tree", "--empty"], None);
        }
        // Refresh stat cache cleanly (exit code 1 simply indicates unstaged diffs, which is normal).
        let _ = git_raw(repo_path, None, &["update-index", "-q", "--refresh"], None);
    }

    let restored_list: Vec<String> = restored_files.into_iter().collect();
    let message = if restored_list.is_empty() {
        format!(
            "工作区已与检查点 {} 一致（已保存安全备份 {}）",
            target.checkpoint_id, backup_record.checkpoint_id
        )
    } else {
        format!(
            "已回退 {} 个文件到检查点 {}（已自动保存回退前备份 {}）",
            restored_list.len(),
            target.checkpoint_id,
            backup_record.checkpoint_id
        )
    };

    crate::workspace::git_cache::invalidate_git_read_cache(repo_path);

    Ok(CheckpointRestoreResult {
        ok: true,
        checkpoint_id: target.checkpoint_id,
        restored_files: restored_list,
        backup_checkpoint_id: backup_record.checkpoint_id,
        message,
    })
}

/* ── Internal 2-Tree Snapshot & Resolution Helpers ── */

struct CapturedTrees {
    base_commit_oid: Option<String>,
    staged_tree_oid: String,
    staged_differs_from_base: bool,
    wip_tree_oid: String,
    files_changed: usize,
}

struct ResolvedCheckpoint {
    checkpoint_id: String,
    wip_tree_oid: String,
    staged_tree_oid: Option<String>,
    base_commit_oid: Option<String>,
}

#[derive(Default)]
struct ParsedTrailers {
    checkpoint_id: Option<String>,
    thread_id: Option<String>,
    turn_id: Option<String>,
    label: Option<String>,
    created_at: Option<String>,
    base_oid: Option<String>,
    staged_tree: Option<String>,
    files_changed: Option<usize>,
}

fn capture_working_trees(repo_path: &Path) -> Result<CapturedTrees> {
    let git_dir = PathBuf::from(git_checked(
        repo_path,
        None,
        &["rev-parse", "--absolute-git-dir"],
        None,
    )?);

    let head_out = git_raw(repo_path, None, &["rev-parse", "--verify", "--quiet", "HEAD"], None)?;
    let (base_commit_oid, base_tree_oid) = if head_out.status.success() {
        let oid = String::from_utf8_lossy(&head_out.stdout).trim().to_string();
        let tree = git_checked(repo_path, None, &["rev-parse", "HEAD^{tree}"], None)?;
        (Some(oid), tree)
    } else {
        (None, EMPTY_TREE_OID.to_string())
    };

    let mut running_delta_bytes = 0u64;

    // ------------------------------------------------------------------
    // Tree 1: Sanitized staged tree built on a temporary GIT_INDEX_FILE.
    // The user's real `.git/index` is ONLY copied, NEVER written.
    // ------------------------------------------------------------------
    let temp_staged_idx = TempIndexFile::new("ckpt-staged");
    let real_index = git_dir.join("index");
    if real_index.exists() {
        fs::copy(&real_index, temp_staged_idx.path())
            .context("copy git index to temporary checkpoint staged index")?;
    } else if base_commit_oid.is_some() {
        git_checked(
            repo_path,
            Some(temp_staged_idx.path()),
            &["read-tree", "HEAD"],
            None,
        )?;
    } else {
        git_checked(
            repo_path,
            Some(temp_staged_idx.path()),
            &["read-tree", "--empty"],
            None,
        )?;
    }

    let staged_entries: Vec<(char, String)> = if base_commit_oid.is_some() {
        let raw = git_raw_stdout(
            repo_path,
            Some(temp_staged_idx.path()),
            &["diff", "--cached", "--no-renames", "--name-status", "-z", "HEAD"],
            None,
        )?;
        parse_name_status_z(&raw)
    } else {
        let raw = git_raw_stdout(
            repo_path,
            Some(temp_staged_idx.path()),
            &["ls-files", "--cached", "-z"],
            None,
        )?;
        parse_nul_paths(&raw)
            .into_iter()
            .map(|p| ('A', p))
            .collect()
    };

    for (status, rel_path) in staged_entries {
        if status == 'D' {
            continue;
        }
        let mut should_revert = false;
        if keel_sync::is_secret_guarded(&rel_path) {
            should_revert = true;
        } else if let Some(sz) = staged_blob_size(repo_path, temp_staged_idx.path(), &rel_path)? {
            if sz > MAX_CHECKPOINT_FILE_BYTES
                || running_delta_bytes.saturating_add(sz) > MAX_CHECKPOINT_TOTAL_DELTA_BYTES
            {
                should_revert = true;
            } else {
                running_delta_bytes = running_delta_bytes.saturating_add(sz);
            }
        }
        if should_revert {
            revert_path_in_temp_index(
                repo_path,
                temp_staged_idx.path(),
                &rel_path,
                base_commit_oid.is_some(),
            )?;
        }
    }

    let staged_tree_oid =
        git_checked(repo_path, Some(temp_staged_idx.path()), &["write-tree"], None)?;
    let staged_differs_from_base = staged_tree_oid != base_tree_oid;

    // ------------------------------------------------------------------
    // Tree 2: Full working tree (staged + unstaged + untracked) built on
    // a second temporary GIT_INDEX_FILE.
    // ------------------------------------------------------------------
    let temp_wip_idx = TempIndexFile::new("ckpt-wip");
    if temp_staged_idx.path().exists() {
        fs::copy(temp_staged_idx.path(), temp_wip_idx.path())
            .context("copy staged temp index to wip temp index")?;
    } else {
        git_checked(
            repo_path,
            Some(temp_wip_idx.path()),
            &["read-tree", &staged_tree_oid],
            None,
        )?;
    }

    // Read-only diff of working tree against the user's real index.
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

    let mut remove_stdin: Vec<u8> = Vec::new();
    for rel_path in paths_to_remove {
        if keel_sync::is_secret_guarded(&rel_path) {
            continue;
        }
        remove_stdin.extend_from_slice(rel_path.as_bytes());
        remove_stdin.push(0);
    }
    if !remove_stdin.is_empty() {
        git_checked(
            repo_path,
            Some(temp_wip_idx.path()),
            &["update-index", "--force-remove", "-z", "--stdin"],
            Some(&remove_stdin),
        )?;
    }

    let mut add_stdin: Vec<u8> = Vec::new();
    for rel_path in paths_to_add {
        if keel_sync::is_secret_guarded(&rel_path) {
            continue;
        }
        let full_path = repo_path.join(&rel_path);
        let meta = match fs::symlink_metadata(&full_path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            continue;
        }
        let file_size = meta.len();
        if file_size > MAX_CHECKPOINT_FILE_BYTES
            || running_delta_bytes.saturating_add(file_size) > MAX_CHECKPOINT_TOTAL_DELTA_BYTES
        {
            continue;
        }
        running_delta_bytes = running_delta_bytes.saturating_add(file_size);
        add_stdin.extend_from_slice(rel_path.as_bytes());
        add_stdin.push(0);
    }
    if !add_stdin.is_empty() {
        git_checked(
            repo_path,
            Some(temp_wip_idx.path()),
            &["update-index", "--add", "--replace", "-z", "--stdin"],
            Some(&add_stdin),
        )?;
    }

    let wip_tree_oid =
        git_checked(repo_path, Some(temp_wip_idx.path()), &["write-tree"], None)?;

    let changed_raw = git_raw_stdout(
        repo_path,
        None,
        &["diff-tree", "-r", "--name-only", "-z", &base_tree_oid, &wip_tree_oid],
        None,
    )?;
    let files_changed = parse_nul_paths(&changed_raw).len();

    Ok(CapturedTrees {
        base_commit_oid,
        staged_tree_oid,
        staged_differs_from_base,
        wip_tree_oid,
        files_changed,
    })
}

fn resolve_checkpoint(repo_path: &Path, checkpoint_ref: &str) -> Result<ResolvedCheckpoint> {
    let raw = checkpoint_ref.trim();
    if raw.is_empty() || raw.starts_with('-') || raw.contains("..") || raw.contains('\0') {
        bail!("invalid checkpoint reference: {checkpoint_ref:?}");
    }

    let full_ref = if raw.starts_with(&format!("{CHECKPOINT_REF_PREFIX}/")) {
        raw.to_string()
    } else if raw.starts_with("refs/") {
        bail!("refusing to access non-checkpoint ref `{raw}` (must be under `{CHECKPOINT_REF_PREFIX}/`)");
    } else {
        format!("{CHECKPOINT_REF_PREFIX}/{raw}")
    };

    let verify_spec = format!("{full_ref}^{{commit}}");
    let commit_oid = git_checked(repo_path, None, &["rev-parse", "--verify", &verify_spec], None)
        .with_context(|| format!("checkpoint `{full_ref}` does not exist"))?;
    let wip_tree_oid = git_checked(
        repo_path,
        None,
        &["rev-parse", &format!("{commit_oid}^{{tree}}")],
        None,
    )?;

    let body = git_checked_preserve_ws(
        repo_path,
        None,
        &["show", "-s", "--format=%B", &commit_oid],
        None,
    )?;
    let trailers = parse_checkpoint_trailers(&body);

    let checkpoint_id = trailers.checkpoint_id.unwrap_or_else(|| {
        full_ref
            .strip_prefix(&format!("{CHECKPOINT_REF_PREFIX}/"))
            .unwrap_or(&full_ref)
            .to_string()
    });

    let base_commit_oid = trailers.base_oid.filter(|v| v != "none").or_else(|| {
        git_raw(
            repo_path,
            None,
            &["rev-parse", "--verify", "--quiet", &format!("{commit_oid}^1")],
            None,
        )
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
    });

    let staged_tree_oid = trailers.staged_tree.filter(|v| v != "none").or_else(|| {
        let p2 = git_raw(
            repo_path,
            None,
            &["rev-parse", "--verify", "--quiet", &format!("{commit_oid}^2")],
            None,
        )
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())?;
        git_checked(repo_path, None, &["rev-parse", &format!("{p2}^{{tree}}")], None).ok()
    });

    Ok(ResolvedCheckpoint {
        checkpoint_id,
        wip_tree_oid,
        staged_tree_oid,
        base_commit_oid,
    })
}

fn parse_checkpoint_trailers(body: &str) -> ParsedTrailers {
    let mut parsed = ParsedTrailers::default();
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("Keel-Checkpoint-Id:") {
            parsed.checkpoint_id = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Thread-Id:") {
            parsed.thread_id = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Turn-Id:") {
            parsed.turn_id = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Label:") {
            parsed.label = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Created-At:") {
            parsed.created_at = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Base-Oid:") {
            parsed.base_oid = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Staged-Tree:") {
            parsed.staged_tree = Some(v.trim().to_string());
        } else if let Some(v) = trimmed.strip_prefix("Keel-Files-Changed:") {
            parsed.files_changed = v.trim().parse::<usize>().ok();
        }
    }
    parsed
}

fn sanitize_trailer_value(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().to_string()
}

fn ensure_git_repo(repo_path: &Path) -> Result<()> {
    if !repo_path.exists() {
        bail!("repository path does not exist: {}", repo_path.display());
    }
    let out = git_raw(repo_path, None, &["rev-parse", "--git-dir"], None)?;
    if !out.status.success() {
        bail!(
            "directory is not a git repository: {} ({})",
            repo_path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn is_safe_rel_path(rel_path: &str) -> bool {
    if rel_path.is_empty() || rel_path.contains('\0') {
        return false;
    }
    let p = Path::new(rel_path);
    if p.is_absolute() {
        return false;
    }
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                if seg == ".git" {
                    return false;
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn revert_path_in_temp_index(
    repo_path: &Path,
    temp_index: &Path,
    rel_path: &str,
    has_head: bool,
) -> Result<()> {
    if has_head {
        let head_spec = format!("HEAD:{rel_path}");
        let in_head = git_raw(repo_path, None, &["cat-file", "-e", &head_spec], None)?;
        if in_head.status.success() {
            git_checked(
                repo_path,
                Some(temp_index),
                &["reset", "--quiet", "HEAD", "--", rel_path],
                None,
            )?;
            return Ok(());
        }
    }
    git_checked(
        repo_path,
        Some(temp_index),
        &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", rel_path],
        None,
    )?;
    Ok(())
}

fn staged_blob_size(repo_path: &Path, temp_index: &Path, rel_path: &str) -> Result<Option<u64>> {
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
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

fn parse_name_status_z(raw: &[u8]) -> Vec<(char, String)> {
    let tokens: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|s| !s.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        let status_str = String::from_utf8_lossy(tokens[i]);
        let status_ch = status_str.chars().next().unwrap_or('M');
        let path = String::from_utf8_lossy(tokens[i + 1]).into_owned();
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

/// RAII temporary path for `GIT_INDEX_FILE` that removes itself (and any `.lock`) on drop.
struct TempIndexFile {
    path: PathBuf,
}

impl TempIndexFile {
    fn new(label: &str) -> Self {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let name = format!("keel-{label}-{id}.idx");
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

fn git_raw(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_path)
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Keel Checkpoint")
        .env("GIT_AUTHOR_EMAIL", "checkpoint@keel.local")
        .env("GIT_COMMITTER_NAME", "Keel Checkpoint")
        .env("GIT_COMMITTER_EMAIL", "checkpoint@keel.local")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(idx) = index_override {
        cmd.env("GIT_INDEX_FILE", idx);
    }

    if let Some(input) = stdin_bytes {
        cmd.stdin(Stdio::piped());
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn git {}", args.join(" ")))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input)?;
        }
        Ok(child.wait_with_output()?)
    } else {
        cmd.stdin(Stdio::null());
        cmd.output()
            .with_context(|| format!("run git {}", args.join(" ")))
    }
}

fn git_raw_stdout(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let out = git_raw(repo_path, index_override, args, stdin_bytes)?;
    if !out.status.success() {
        return Err(anyhow!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn git_checked(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<String> {
    let stdout = git_raw_stdout(repo_path, index_override, args, stdin_bytes)?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

fn git_checked_preserve_ws(
    repo_path: &Path,
    index_override: Option<&Path>,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<String> {
    let stdout = git_raw_stdout(repo_path, index_override, args, stdin_bytes)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = git_raw(dir, None, args, None).expect("git spawn failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git_ok(dir, &["init", "-b", "main"]);
        git_ok(dir, &["config", "user.name", "Keel Test"]);
        git_ok(dir, &["config", "user.email", "test@keel.local"]);
        fs::write(dir.join("app.rs"), "fn main() {\n    println!(\"v1\");\n}\n").unwrap();
        fs::write(dir.join("keep.rs"), "pub const KEEP: bool = true;\n").unwrap();
        git_ok(dir, &["add", "."]);
        git_ok(dir, &["commit", "-m", "initial"]);
    }

    #[test]
    fn test_checkpoint_create_mutate_preview_restore_and_backup_reversibility() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        init_repo(repo);

        // Prepare realistic mixed state before Turn 1:
        // - staged edit to keep.rs
        // - unstaged edit to app.rs
        // - untracked source file notes.txt
        // - secret .env file that MUST be excluded from checkpoint & untouched on restore
        fs::write(repo.join("keep.rs"), "pub const KEEP: bool = false;\n")?;
        git_ok(repo, &["add", "keep.rs"]);
        fs::write(repo.join("app.rs"), "fn main() {\n    println!(\"v1-wip\");\n}\n")?;
        fs::write(repo.join("notes.txt"), "pre-turn note\n")?;
        fs::write(repo.join(".env"), "API_KEY=original-secret\n")?;

        let real_index_before = fs::read(repo.join(".git/index"))?;
        let head_before = git_checked(repo, None, &["rev-parse", "HEAD"], None)?;

        // 1. Create checkpoint
        let ckpt = create_turn_checkpoint(repo, "thread/alpha:1", "turn-001", Some("Before refactor"))?;
        assert_eq!(ckpt.ref_name, "refs/keel/checkpoints/thread_alpha_1/turn-001");
        assert_eq!(ckpt.checkpoint_id, "thread_alpha_1/turn-001");
        assert_eq!(ckpt.label, "Before refactor");
        assert_eq!(ckpt.files_changed, 3); // keep.rs, app.rs, notes.txt (NOT .env!)

        // Verify real .git/index and HEAD were NEVER mutated
        let real_index_after = fs::read(repo.join(".git/index"))?;
        assert_eq!(real_index_before, real_index_after);
        assert_eq!(head_before, git_checked(repo, None, &["rev-parse", "HEAD"], None)?);

        // Verify .env is NOT inside the checkpoint tree
        let tree_files = git_checked(
            repo,
            None,
            &["ls-tree", "-r", "--name-only", &ckpt.commit_oid],
            None,
        )?;
        assert!(tree_files.lines().any(|l| l == "notes.txt"));
        assert!(!tree_files.lines().any(|l| l == ".env"));

        // Verify list_turn_checkpoints returns it cleanly
        let list = list_turn_checkpoints(repo, "thread/alpha:1")?;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].checkpoint_id, ckpt.checkpoint_id);
        assert_eq!(list[0].files_changed, 3);

        // 2. Simulate agent mutating workspace destructively during the turn
        fs::write(repo.join("app.rs"), "fn main() {\n    panic!(\"broken\");\n}\n")?;
        fs::remove_file(repo.join("keep.rs"))?;
        fs::write(repo.join("agent_generated.rs"), "pub fn junk() {}\n")?;
        fs::write(repo.join(".env"), "API_KEY=updated-secret\n")?;

        // 3. Preview restore before executing
        let preview = preview_checkpoint_restore(repo, &ckpt.ref_name)?;
        assert_eq!(preview.checkpoint_id, ckpt.checkpoint_id);
        assert_eq!(preview.files.len(), 3); // app.rs, keep.rs, agent_generated.rs (NOT .env)
        assert!(preview.files.iter().any(|f| f.path == "app.rs"));
        assert!(preview.files.iter().any(|f| f.path == "keep.rs"));
        assert!(preview.files.iter().any(|f| f.path == "agent_generated.rs"));
        assert!(!preview.files.iter().any(|f| f.path == ".env"));

        // 4. Restore checkpoint (also verifies automatic safety backup creation!)
        let restored = restore_turn_checkpoint(repo, "thread/alpha:1", &ckpt.ref_name)?;
        assert!(restored.ok);
        assert_eq!(restored.checkpoint_id, ckpt.checkpoint_id);
        assert!(!restored.backup_checkpoint_id.is_empty());
        assert!(restored.restored_files.contains(&"app.rs".to_string()));
        assert!(restored.restored_files.contains(&"keep.rs".to_string()));
        assert!(restored
            .restored_files
            .contains(&"agent_generated.rs".to_string()));

        // Exact original contents recovered
        assert_eq!(
            fs::read_to_string(repo.join("app.rs"))?,
            "fn main() {\n    println!(\"v1-wip\");\n}\n"
        );
        assert_eq!(
            fs::read_to_string(repo.join("keep.rs"))?,
            "pub const KEEP: bool = false;\n"
        );
        assert_eq!(fs::read_to_string(repo.join("notes.txt"))?, "pre-turn note\n");
        assert!(!repo.join("agent_generated.rs").exists());
        // Secret file was untouched!
        assert_eq!(
            fs::read_to_string(repo.join(".env"))?,
            "API_KEY=updated-secret\n"
        );

        // Staged index boundary for keep.rs was faithfully restored
        let staged_after = git_checked(repo, None, &["diff", "--cached", "--name-only"], None)?;
        assert_eq!(staged_after, "keep.rs");

        // 5. Safety backup checkpoint exists in list & can reverse the restore!
        let list_after = list_turn_checkpoints(repo, "thread/alpha:1")?;
        assert_eq!(list_after.len(), 2);
        assert!(list_after
            .iter()
            .any(|c| c.checkpoint_id == restored.backup_checkpoint_id));

        let undo_restore =
            restore_turn_checkpoint(repo, "thread/alpha:1", &restored.backup_checkpoint_id)?;
        assert!(undo_restore.ok);
        assert_eq!(
            fs::read_to_string(repo.join("app.rs"))?,
            "fn main() {\n    panic!(\"broken\");\n}\n"
        );
        assert!(repo.join("agent_generated.rs").exists());
        assert!(!repo.join("keep.rs").exists());

        Ok(())
    }

    #[test]
    fn test_checkpoint_refuses_non_checkpoint_refs() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        init_repo(repo);

        let err = preview_checkpoint_restore(repo, "refs/heads/main")
            .expect_err("must reject non-checkpoint ref");
        assert!(err.to_string().contains("non-checkpoint"));
        Ok(())
    }

    #[test]
    fn test_checkpoint_unborn_repo_and_staged_secret_exclusion() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        git_ok(repo, &["init", "-b", "main"]);
        git_ok(repo, &["config", "user.name", "Keel Test"]);
        git_ok(repo, &["config", "user.email", "test@keel.local"]);

        fs::write(repo.join("init.rs"), "pub fn init() {}\n")?;
        fs::write(repo.join(".env.local"), "TOKEN=supersecret\n")?;
        git_ok(repo, &["add", "init.rs", ".env.local"]);

        let ckpt = create_turn_checkpoint(repo, "thr-unborn", "turn-0", Some("Unborn snapshot"))?;
        assert_eq!(ckpt.files_changed, 1); // init.rs only; .env.local excluded

        let tree_files = git_checked(
            repo,
            None,
            &["ls-tree", "-r", "--name-only", &ckpt.commit_oid],
            None,
        )?;
        assert_eq!(tree_files.trim(), "init.rs");

        // Mutate & restore
        fs::write(repo.join("init.rs"), "corrupted\n")?;
        fs::write(repo.join("extra.rs"), "extra\n")?;
        let restored = restore_turn_checkpoint(repo, "thr-unborn", &ckpt.checkpoint_id)?;
        assert!(restored.ok);
        assert_eq!(fs::read_to_string(repo.join("init.rs"))?, "pub fn init() {}\n");
        assert!(!repo.join("extra.rs").exists());
        assert_eq!(fs::read_to_string(repo.join(".env.local"))?, "TOKEN=supersecret\n");

        Ok(())
    }

    #[test]
    fn test_batched_checkpoint_handles_many_files_spaces_unicode_deletions_and_secrets() -> Result<()> {
        let tmp = TempDir::new()?;
        let repo = tmp.path();
        init_repo(repo);

        // Seed additional tracked files we will delete & modify
        fs::create_dir_all(repo.join("dir with spaces"))?;
        fs::write(repo.join("dir with spaces/to delete.txt"), "bye\n")?;
        fs::write(repo.join("delete_me_2.txt"), "bye2\n")?;
        git_ok(repo, &["add", "."]);
        git_ok(repo, &["commit", "-m", "seed extra tracked files"]);

        // Batch deletions, modifications, untracked files (spaces + CJK), and a guarded secret
        fs::remove_file(repo.join("dir with spaces/to delete.txt"))?;
        fs::remove_file(repo.join("delete_me_2.txt"))?;
        fs::write(repo.join("app.rs"), "fn main() { println!(\"batched\"); }\n")?;
        fs::write(repo.join("dir with spaces/new file 龙骨.txt"), "hello unicode\n")?;
        for i in 0..12 {
            fs::write(repo.join(format!("untracked_{i}.txt")), format!("content-{i}\n"))?;
        }
        fs::write(repo.join(".env"), "SHOULD_NOT_BE_CAPTURED=1\n")?;

        let ckpt = create_turn_checkpoint(repo, "thr-batch", "turn-batch-1", Some("Batched"))?;
        assert!(ckpt.files_changed >= 15);

        let tree_files = git_checked(
            repo,
            None,
            &["ls-tree", "-r", "--name-only", &ckpt.commit_oid],
            None,
        )?;
        assert!(tree_files.contains("dir with spaces/new file 龙骨.txt"));
        assert!(tree_files.contains("untracked_11.txt"));
        assert!(!tree_files.contains("to delete.txt"));
        assert!(!tree_files.contains("delete_me_2.txt"));
        assert!(!tree_files.contains(".env"));

        // Mutate workspace and restore from batched checkpoint
        fs::remove_file(repo.join("dir with spaces/new file 龙骨.txt"))?;
        fs::write(repo.join("app.rs"), "corrupted\n")?;
        let restored = restore_turn_checkpoint(repo, "thr-batch", &ckpt.checkpoint_id)?;
        assert!(restored.ok);
        assert_eq!(
            fs::read_to_string(repo.join("dir with spaces/new file 龙骨.txt"))?,
            "hello unicode\n"
        );
        assert_eq!(
            fs::read_to_string(repo.join("app.rs"))?,
            "fn main() { println!(\"batched\"); }\n"
        );
        assert!(!repo.join("delete_me_2.txt").exists());
        assert_eq!(
            fs::read_to_string(repo.join(".env"))?,
            "SHOULD_NOT_BE_CAPTURED=1\n"
        );

        Ok(())
    }
}

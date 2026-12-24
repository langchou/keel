#[cfg(feature = "desktop-gui")]
use crate::state::AppState;
#[cfg(feature = "desktop-gui")]
use crate::workspace::checkpoint;
use crate::workspace::diff;
use crate::workspace::git;
use std::path::{Path, PathBuf};
#[cfg(feature = "desktop-gui")]
use tauri::State;

pub use crate::workspace::checkpoint::{
    CheckpointDiffPreview, CheckpointRestoreResult, TurnCheckpointRecord,
};
pub use crate::workspace::diff::{DiffHunkMeta, ScopedDiffFileMeta, ScopedGitDiffResponse};
pub use crate::workspace::git::{
    GitBranchInfo, GitCommitResult, GitPushResult, WorktreeMergeResult, WorktreePruneResult,
    WorktreeRichStatus,
};

fn resolve_preferred_default_base_branch(data_dir: &Path) -> Option<String> {
    if !data_dir.join("keel.db").is_file() {
        return None;
    }
    crate::commands::permissions_mcp::load_extended_settings(data_dir)
        .ok()
        .map(|ext| ext.default_base_branch.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) async fn git_diff_scoped_in_dir(
    data_dir: Option<PathBuf>,
    repo_path: String,
    scope: String,
    base_branch: Option<String>,
) -> Result<ScopedGitDiffResponse, String> {
    tokio::task::spawn_blocking(move || {
        let preferred_default = if base_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            data_dir
                .as_deref()
                .and_then(resolve_preferred_default_base_branch)
        } else {
            None
        };
        let expanded = git::expand_tilde(&repo_path);
        diff::git_diff_scoped_detailed_with_default(
            &expanded,
            &scope,
            base_branch.as_deref(),
            preferred_default.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

pub(crate) async fn worktree_merge_back_in_dir(
    data_dir: Option<PathBuf>,
    repo_path: String,
    branch: String,
    target_branch: Option<String>,
) -> Result<WorktreeMergeResult, String> {
    tokio::task::spawn_blocking(move || {
        let preferred_default = if target_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            data_dir
                .as_deref()
                .and_then(resolve_preferred_default_base_branch)
        } else {
            None
        };
        git::worktree_merge_back_with_default(
            &repo_path,
            &branch,
            target_branch.as_deref(),
            preferred_default.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/* ── A. Per-Turn Hidden Git Checkpoints & Restore ── */

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn checkpoint_create(
    repo_path: String,
    thread_id: String,
    turn_id: String,
    label: Option<String>,
) -> Result<TurnCheckpointRecord, String> {
    tokio::task::spawn_blocking(move || {
        let expanded = git::expand_tilde(&repo_path);
        checkpoint::create_turn_checkpoint(&expanded, &thread_id, &turn_id, label.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn checkpoint_list(
    repo_path: String,
    thread_id: String,
) -> Result<Vec<TurnCheckpointRecord>, String> {
    tokio::task::spawn_blocking(move || {
        let expanded = git::expand_tilde(&repo_path);
        checkpoint::list_turn_checkpoints(&expanded, &thread_id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn checkpoint_preview_restore(
    repo_path: String,
    checkpoint_ref: String,
) -> Result<CheckpointDiffPreview, String> {
    tokio::task::spawn_blocking(move || {
        let expanded = git::expand_tilde(&repo_path);
        checkpoint::preview_checkpoint_restore(&expanded, &checkpoint_ref)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn checkpoint_restore(
    repo_path: String,
    thread_id: String,
    checkpoint_ref: String,
) -> Result<CheckpointRestoreResult, String> {
    tokio::task::spawn_blocking(move || {
        let expanded = git::expand_tilde(&repo_path);
        checkpoint::restore_turn_checkpoint(&expanded, &thread_id, &checkpoint_ref)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/* ── B. Scoped Git Diff, Stage/Unstage/Discard (File & Hunk), Commit, Branch & Push ── */

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_diff_scoped(
    state: State<'_, AppState>,
    repo_path: String,
    scope: String,
    base_branch: Option<String>,
) -> Result<ScopedGitDiffResponse, String> {
    let data_dir = state.data_dir.clone();
    git_diff_scoped_in_dir(Some(data_dir), repo_path, scope, base_branch).await
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_stage_file(repo_path: String, rel_path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || git::stage_file(&repo_path, &rel_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_unstage_file(repo_path: String, rel_path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || git::unstage_file(&repo_path, &rel_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_stage_hunk(repo_path: String, patch_text: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || git::stage_hunk(&repo_path, &patch_text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_unstage_hunk(repo_path: String, patch_text: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || git::unstage_hunk(&repo_path, &patch_text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_discard_file(
    repo_path: String,
    rel_path: String,
    is_untracked: Option<bool>,
) -> Result<(), String> {
    let untracked = is_untracked.unwrap_or(false);
    tokio::task::spawn_blocking(move || git::discard_file(&repo_path, &rel_path, untracked))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_discard_hunk(repo_path: String, patch_text: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || git::discard_hunk(&repo_path, &patch_text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_commit_staged(
    repo_path: String,
    message: String,
    stage_all: Option<bool>,
) -> Result<GitCommitResult, String> {
    let all = stage_all.unwrap_or(false);
    tokio::task::spawn_blocking(move || git::commit_staged(&repo_path, &message, all))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_list_branches(repo_path: String) -> Result<Vec<GitBranchInfo>, String> {
    tokio::task::spawn_blocking(move || git::list_branches(&repo_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_checkout_branch(
    repo_path: String,
    branch: String,
    create_new: Option<bool>,
) -> Result<GitBranchInfo, String> {
    let create = create_new.unwrap_or(false);
    tokio::task::spawn_blocking(move || git::checkout_branch(&repo_path, &branch, create))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn git_push_current_branch(
    repo_path: String,
    remote: Option<String>,
    set_upstream: Option<bool>,
) -> Result<GitPushResult, String> {
    let upstream = set_upstream.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        git::push_current_branch(&repo_path, remote.as_deref(), upstream)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/* ── G. Worktree Rich Status, Merge Back & Prune ── */

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn worktree_rich_status(repo_path: String) -> Result<Vec<WorktreeRichStatus>, String> {
    tokio::task::spawn_blocking(move || git::worktree_rich_status(&repo_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn worktree_merge_back(
    state: State<'_, AppState>,
    repo_path: String,
    branch: String,
    target_branch: Option<String>,
) -> Result<WorktreeMergeResult, String> {
    let data_dir = state.data_dir.clone();
    worktree_merge_back_in_dir(Some(data_dir), repo_path, branch, target_branch).await
}

#[cfg(feature = "desktop-gui")]
#[tauri::command]
pub async fn worktree_prune(repo_path: String) -> Result<WorktreePruneResult, String> {
    tokio::task::spawn_blocking(move || git::worktree_prune(&repo_path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;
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
            .expect("git spawn failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[cfg(feature = "desktop-gui")]
    #[test]
    fn test_tauri_generate_handler_compiles_for_all_git_checkpoint_commands() {
        let _builder = tauri::Builder::default().invoke_handler(tauri::generate_handler![
            checkpoint_create,
            checkpoint_list,
            checkpoint_preview_restore,
            checkpoint_restore,
            git_diff_scoped,
            git_stage_file,
            git_unstage_file,
            git_stage_hunk,
            git_unstage_hunk,
            git_discard_file,
            git_discard_hunk,
            git_commit_staged,
            git_list_branches,
            git_checkout_branch,
            git_push_current_branch,
            worktree_rich_status,
            worktree_merge_back,
            worktree_prune,
        ]);
    }

    #[tokio::test]
    async fn test_async_command_wrappers_end_to_end() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        let repo_str = repo.display().to_string();

        git_ok(repo, &["init", "-b", "main"]);
        git_ok(repo, &["config", "user.name", "Keel Test"]);
        git_ok(repo, &["config", "user.email", "test@keel.local"]);
        std::fs::write(repo.join("README.md"), "# Keel\n").unwrap();
        git_ok(repo, &["add", "."]);
        git_ok(repo, &["commit", "-m", "init"]);

        // Create checkpoint before changes
        let ckpt = checkpoint_create(
            repo_str.clone(),
            "thr-cmd".into(),
            "turn-1".into(),
            Some("Clean start".into()),
        )
        .await
        .unwrap();
        assert_eq!(ckpt.files_changed, 0);

        // Add untracked file & verify git_diff_scoped sees it
        std::fs::write(repo.join("added.rs"), "pub fn ok() {}\n").unwrap();
        let diff_res = git_diff_scoped_in_dir(None, repo_str.clone(), "unstaged".into(), None)
            .await
            .unwrap();
        assert_eq!(diff_res.diff.files.len(), 1);
        assert!(diff_res.file_meta[0].is_untracked);

        // Stage & commit via async command wrappers
        git_stage_file(repo_str.clone(), "added.rs".into())
            .await
            .unwrap();
        let commit_res = git_commit_staged(repo_str.clone(), "feat: added".into(), Some(false))
            .await
            .unwrap();
        assert_eq!(commit_res.files_changed, 1);

        // Restore back to pre-turn checkpoint and verify backup created
        let restored = checkpoint_restore(repo_str.clone(), "thr-cmd".into(), ckpt.ref_name)
            .await
            .unwrap();
        assert!(restored.ok);
        assert!(!restored.backup_checkpoint_id.is_empty());
        assert!(!repo.join("added.rs").exists());

        let ckpts = checkpoint_list(repo_str, "thr-cmd".into()).await.unwrap();
        assert_eq!(ckpts.len(), 2);
    }

    #[tokio::test]
    async fn test_git_diff_scoped_and_worktree_merge_back_honor_default_base_branch_setting() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join("keel-data");
        let _store = crate::store::Store::open_in_dir(data_dir.clone()).unwrap();
        crate::commands::permissions_mcp::update_extended_settings_in_dir(
            &data_dir,
            serde_json::json!({ "defaultBaseBranch": "develop" }),
        )
        .unwrap();

        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let repo_str = repo.display().to_string();

        git_ok(&repo, &["init", "-b", "main"]);
        git_ok(&repo, &["config", "user.name", "Keel Test"]);
        git_ok(&repo, &["config", "user.email", "test@keel.local"]);
        std::fs::write(repo.join("base.txt"), "main-line\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "main commit"]);

        // Create `develop` branch with an extra commit
        git_ok(&repo, &["checkout", "-b", "develop"]);
        std::fs::write(repo.join("dev.txt"), "develop-line\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "develop commit"]);

        // Create a worktree feature branch off `develop`
        let wt = git::create_worktree(&repo_str, "wt/feat-ext-base", Some("develop")).unwrap();
        let wt_path = Path::new(&wt.path);
        std::fs::write(wt_path.join("feature.txt"), "feature-line\n").unwrap();
        git_ok(wt_path, &["add", "."]);
        git_ok(wt_path, &["commit", "-m", "feature commit"]);

        // Switch main worktree back to `main` so `develop` is NOT current branch
        git_ok(&repo, &["checkout", "main"]);

        // 1. `git_diff_scoped_in_dir` with `scope = "branch"` & `base_branch = None` resolves `develop`!
        let diff_res =
            git_diff_scoped_in_dir(Some(data_dir.clone()), wt.path.clone(), "branch".into(), None)
                .await
                .unwrap();
        assert_eq!(diff_res.base_branch.as_deref(), Some("develop"));
        assert_eq!(diff_res.diff.files.len(), 1);
        assert_eq!(diff_res.diff.files[0].path, "feature.txt");

        // 2. `worktree_merge_back_in_dir` with `target_branch = None` merges into `develop` (not `main`)!
        let merge_res = worktree_merge_back_in_dir(
            Some(data_dir),
            repo_str.clone(),
            "wt/feat-ext-base".into(),
            None,
        )
        .await
        .unwrap();
        assert!(merge_res.ok);
        assert_eq!(merge_res.target_branch, "develop");

        git::remove_worktree(&repo_str, &wt.path, true).unwrap();
    }
}

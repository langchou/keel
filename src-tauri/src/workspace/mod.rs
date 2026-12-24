pub mod checkpoint;
pub mod code_search;
pub mod diff;
pub mod editor;
pub mod forge;
pub mod git;
pub mod git_cache;
pub mod gitignore;
pub mod ipc_batcher;
pub mod path_guard;
pub mod pty;
pub mod watcher;

use crate::traits::{EventSink, StoreApi};
use crate::types::{
    CreatePrRequest, CreatePrResponse, GitDiffResponse, InitLocalProjectRequest, PtyInfo,
    PtySpawnRequest, RepoWorkspace, WorktreeInfo,
};
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;

/// Git worktree manager, real git diff parser, external editor launcher,
/// `gh pr create` runner, and lazy-mounted `portable-pty` session manager.
pub struct WorkspaceManager {
    pty: pty::PtyManager,
}

impl WorkspaceManager {
    pub fn new(events: Arc<dyn EventSink>) -> Self {
        Self {
            pty: pty::PtyManager::new(events),
        }
    }

    pub fn with_sandbox_context(mut self, data_dir: PathBuf, store: Arc<dyn StoreApi>) -> Self {
        self.pty = self.pty.with_sandbox_context(data_dir, store);
        self
    }

    pub fn init_local_project(&self, req: InitLocalProjectRequest) -> Result<RepoWorkspace> {
        git::init_local_project(req)
    }

    pub fn list_worktrees(&self, repo_path: &str) -> Result<Vec<WorktreeInfo>> {
        git::list_worktrees(repo_path)
    }

    pub fn create_worktree(
        &self,
        repo_path: &str,
        branch: &str,
        base_ref: Option<&str>,
    ) -> Result<WorktreeInfo> {
        git::create_worktree(repo_path, branch, base_ref)
    }

    pub fn remove_worktree(&self, repo_path: &str, worktree_path: &str, force: bool) -> Result<()> {
        git::remove_worktree(repo_path, worktree_path, force)
    }

    pub fn git_diff(&self, repo_path: &str) -> Result<GitDiffResponse> {
        let expanded = git::expand_tilde(repo_path);
        diff::run_git_diff(&expanded)
    }

    pub fn create_pr(&self, req: CreatePrRequest) -> Result<CreatePrResponse> {
        git::create_pr(req)
    }

    pub fn open_in_editor(&self, path: &str, editor_name: &str) -> Result<String> {
        editor::open_in_editor(path, editor_name)
    }

    pub fn pty_spawn(&self, req: PtySpawnRequest) -> Result<PtyInfo> {
        self.pty.spawn(req)
    }

    pub fn pty_write(&self, session_key: &str, data: &str) -> Result<()> {
        self.pty.write(session_key, data)
    }

    pub fn pty_resize(&self, session_key: &str, cols: u16, rows: u16) -> Result<()> {
        self.pty.resize(session_key, cols, rows)
    }

    pub fn pty_kill(&self, session_key: &str) -> Result<()> {
        self.pty.kill(session_key)
    }

    pub fn pty_kill_all(&self) {
        self.pty.kill_all()
    }

    pub fn pty_is_alive(&self, session_key: &str) -> bool {
        self.pty.is_alive(session_key)
    }

    pub fn pty_snapshot(&self, session_key: &str) -> Option<String> {
        self.pty.snapshot(session_key)
    }

    pub fn pty_list(&self) -> Vec<PtyInfo> {
        self.pty.list()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::NoopEventSink;
    use serde_json::Value;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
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

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git command failed to spawn");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn test_git_worktree_diff_and_pr_fallback_full_cycle() -> Result<()> {
        let tmp = TempDir::new()?;
        let mgr = WorkspaceManager::new(Arc::new(NoopEventSink));

        // 1. Initialize local project with git + README.md
        let ws = mgr.init_local_project(InitLocalProjectRequest {
            slug: "demo-repo".into(),
            parent_dir: Some(tmp.path().display().to_string()),
            init_git: Some(true),
        })?;
        let repo_dir = Path::new(&ws.path);
        assert!(repo_dir.join(".git").exists());
        assert!(repo_dir.join("README.md").exists());
        assert_eq!(ws.default_branch.as_deref(), Some("main"));

        // Diff before initial commit (staged fallback path)
        git_ok(repo_dir, &["add", "README.md"]);
        let pre_commit_diff = mgr.git_diff(&ws.path)?;
        assert!(pre_commit_diff.is_dirty);
        assert_eq!(pre_commit_diff.files.len(), 1);
        assert_eq!(pre_commit_diff.files[0].path, "README.md");
        assert!(pre_commit_diff.total_add >= 2);

        // 2. Make initial commit
        git_ok(repo_dir, &["config", "user.name", "Keel Test"]);
        git_ok(repo_dir, &["config", "user.email", "test@keel.local"]);
        std::fs::write(
            repo_dir.join("app.rs"),
            "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n",
        )?;
        git_ok(repo_dir, &["add", "."]);
        git_ok(repo_dir, &["commit", "-m", "initial commit"]);

        let clean_diff = mgr.git_diff(&ws.path)?;
        assert!(!clean_diff.is_dirty);
        assert!(clean_diff.files.is_empty());

        // 3. Create isolated worktree on branch wt/feature-auth
        let wt = mgr.create_worktree(&ws.path, "wt/feature-auth", None)?;
        assert_eq!(wt.branch, "wt/feature-auth");
        assert!(!wt.is_main);
        assert!(Path::new(&wt.path).exists());
        assert!(wt.path.contains(".keel-worktrees"));
        let exclude = std::fs::read_to_string(repo_dir.join(".git/info/exclude"))?;
        assert!(exclude.lines().any(|l| l.trim() == ".keel-worktrees/"));

        // Re-invoking create_worktree on same branch reuses it cleanly
        let wt_reused = mgr.create_worktree(&ws.path, "wt/feature-auth", None)?;
        assert_eq!(wt_reused.branch, "wt/feature-auth");

        // 4. Modify file inside worktree & parse real unified diff
        let wt_dir = Path::new(&wt.path);
        std::fs::write(
            wt_dir.join("app.rs"),
            "fn main() {\n    let x = 42;\n    let y = x + 1;\n    println!(\"{y}\");\n}\n",
        )?;

        let diff_res = mgr.git_diff(&wt.path)?;
        assert!(diff_res.is_dirty);
        assert_eq!(diff_res.branch, "wt/feature-auth");
        assert_eq!(diff_res.files.len(), 1);
        let f = &diff_res.files[0];
        assert_eq!(f.path, "app.rs");
        assert_eq!(f.short, "app.rs");
        assert_eq!(f.add, 3);
        assert_eq!(f.del, 2);
        assert_eq!(diff_res.total_add, 3);
        assert_eq!(diff_res.total_del, 2);
        assert!(f.lines.iter().any(|l| l.kind == "del" && l.ln == 2));
        assert!(f.lines.iter().any(|l| l.kind == "add" && l.ln == 2 && l.code.contains("42")));
        assert!(f.lines.iter().any(|l| l.kind == "ctx" && l.ln == 1));
        assert!(!f.summary.is_empty());

        // 5. list_worktrees reports main + linked worktree
        let wts = mgr.list_worktrees(&ws.path)?;
        assert_eq!(wts.len(), 2);
        assert!(wts.iter().any(|w| w.is_main));
        assert!(wts.iter().any(|w| !w.is_main && w.branch == "wt/feature-auth"));

        // 6. create_pr returns an actionable real error when no remote exists (never silently simulates)
        let pr_err = mgr
            .create_pr(CreatePrRequest {
                repo_path: wt.path.clone(),
                title: "feat: demo".into(),
                body: "automated test".into(),
                base_branch: Some("main".into()),
                head_branch: Some("wt/feature-auth".into()),
                draft: Some(true),
            })
            .expect_err("create_pr without remote should return a real error");
        assert!(!pr_err.to_string().is_empty());

        // 7. remove_worktree cleans up (force = true because worktree has uncommitted edit)
        mgr.remove_worktree(&ws.path, &wt.path, true)?;
        let wts_after = mgr.list_worktrees(&ws.path)?;
        assert_eq!(wts_after.len(), 1);
        assert!(wts_after[0].is_main);

        // Verify PR URL parsing helper
        assert_eq!(
            git::extract_pr_url("https://github.com/acme/keel/pull/128\n").as_deref(),
            Some("https://github.com/acme/keel/pull/128")
        );
        assert_eq!(
            git::extract_pr_number("https://github.com/acme/keel/pull/128"),
            Some(128)
        );

        // Reuse an existing unattached branch in create_worktree
        git_ok(repo_dir, &["branch", "feat/existing"]);
        let wt_existing = mgr.create_worktree(&ws.path, "feat/existing", None)?;
        assert_eq!(wt_existing.branch, "feat/existing");
        mgr.remove_worktree(&ws.path, &wt_existing.path, true)?;

        Ok(())
    }

    #[test]
    fn test_unified_diff_parser_edge_cases_and_editor_validation() -> Result<()> {
        let sample = r#"diff --git a/src/new_file.rs b/src/new_file.rs
new file mode 100644
--- /dev/null
+++ b/src/new_file.rs
@@ -0,0 +1,2 @@
+pub fn hello() {}
+pub fn world() {}
diff --git a/src/old_file.rs b/src/old_file.rs
deleted file mode 100644
--- a/src/old_file.rs
+++ /dev/null
@@ -1,2 +0,0 @@
-fn legacy() {}
-fn drop_me() {}
\ No newline at end of file
diff --git a/assets/logo.png b/assets/logo.png
Binary files a/assets/logo.png and b/assets/logo.png differ
diff --git a/src/a.rs b/src/b.rs
similarity index 80%
rename from src/a.rs
rename to src/b.rs
--- a/src/a.rs
+++ b/src/b.rs
@@ -1 +1,2 @@ fn alpha()
-let v = 1;
+let v = 2;
+let w = 3;
"#;

        let files = diff::parse_unified_diff(sample);
        assert_eq!(files.len(), 4);

        assert_eq!(files[0].path, "src/new_file.rs");
        assert_eq!(files[0].add, 2);
        assert_eq!(files[0].del, 0);
        assert!(files[0].summary.contains("新增文件"));

        assert_eq!(files[1].path, "src/old_file.rs");
        assert_eq!(files[1].add, 0);
        assert_eq!(files[1].del, 2);
        assert!(files[1].summary.contains("删除文件"));

        assert_eq!(files[2].path, "assets/logo.png");
        assert!(files[2].summary.contains("二进制"));

        assert_eq!(files[3].path, "src/b.rs");
        assert_eq!(files[3].add, 2);
        assert_eq!(files[3].del, 1);
        assert!(files[3].summary.contains("重命名"));

        // Editor launch validation on missing path & custom CLI binary
        let mgr = WorkspaceManager::new(Arc::new(NoopEventSink));
        assert!(mgr.open_in_editor("/nonexistent/keel/path/xyz", "Zed").is_err());

        let tmp = TempDir::new()?;
        let ok_msg = mgr.open_in_editor(&tmp.path().display().to_string(), "true")?;
        assert!(ok_msg.contains("打开"));

        Ok(())
    }

    #[test]
    fn test_lazy_portable_pty_spawn_echo_and_kill() -> Result<()> {
        let tmp = TempDir::new()?;
        let sink = Arc::new(RecordingEventSink::new());
        let mgr = WorkspaceManager::new(sink.clone());

        // Idle: 0 processes mounted
        assert!(mgr.pty_list().is_empty());

        let info = mgr.pty_spawn(PtySpawnRequest {
            session_key: "test-pty-1".into(),
            cwd: tmp.path().display().to_string(),
            cols: Some(80),
            rows: Some(24),
            shell: Some("/bin/sh".into()),
            program: None,
            args: None,
            env: None,
            repo_id: None,
        })?;
        assert!(info.alive);
        assert_eq!(info.session_key, "test-pty-1");
        assert_eq!(mgr.pty_list().len(), 1);

        // Resize & write a deterministic marker command
        mgr.pty_resize("test-pty-1", 100, 30)?;
        mgr.pty_write("test-pty-1", "echo KEEL_PTY_MARKER_98765\n")?;

        // Wait up to 4 seconds for pty:output containing marker
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut saw_marker = false;
        while Instant::now() < deadline {
            let captured = sink.snapshot();
            let combined: String = captured
                .iter()
                .filter(|(ev, _)| ev == "pty:output")
                .filter_map(|(_, val)| val.get("data").and_then(|v| v.as_str()))
                .collect();
            if combined.contains("KEEL_PTY_MARKER_98765") {
                saw_marker = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(saw_marker, "expected pty:output to echo KEEL_PTY_MARKER_98765");

        // Snapshot replays buffered PTY bytes for live re-attach after tab switches
        let snap = mgr
            .pty_snapshot("test-pty-1")
            .expect("live pty should return scrollback snapshot");
        assert!(snap.contains("KEEL_PTY_MARKER_98765"));

        // Spawn a direct program + args (used by native agent TUIs like `agy --conversation <id>`)
        let direct = mgr.pty_spawn(PtySpawnRequest {
            session_key: "test-direct-prog".into(),
            cwd: tmp.path().display().to_string(),
            cols: Some(80),
            rows: Some(24),
            shell: None,
            program: Some("/bin/sh".into()),
            args: Some(vec![
                "-c".into(),
                "printf 'KEEL_DIRECT_TUI_OK_%s\\n' \"$TERM\"".into(),
            ]),
            env: None,
            repo_id: None,
        })?;
        assert_eq!(direct.shell, "/bin/sh");
        let direct_deadline = Instant::now() + Duration::from_secs(4);
        let mut saw_direct = false;
        while Instant::now() < direct_deadline {
            let captured = sink.snapshot();
            let combined: String = captured
                .iter()
                .filter(|(ev, val)| {
                    ev == "pty:output"
                        && val.get("sessionKey").and_then(|v| v.as_str()) == Some("test-direct-prog")
                })
                .filter_map(|(_, val)| val.get("data").and_then(|v| v.as_str()))
                .collect();
            if combined.contains("KEEL_DIRECT_TUI_OK_xterm-256color") {
                saw_direct = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(saw_direct, "expected direct program+args PTY to run with xterm-256color");

        // Kill & verify reclamation + pty:exit event
        mgr.pty_kill("test-pty-1")?;
        assert!(mgr.pty_list().is_empty());

        let exit_deadline = Instant::now() + Duration::from_secs(4);
        let mut saw_exit = false;
        while Instant::now() < exit_deadline {
            let captured = sink.snapshot();
            if captured.iter().any(|(ev, val)| {
                ev == "pty:exit"
                    && val.get("sessionKey").and_then(|v| v.as_str()) == Some("test-pty-1")
            }) {
                saw_exit = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(saw_exit, "expected pty:exit event after pty_kill");

        Ok(())
    }

    #[test]
    fn test_keel_worktrees_are_listed_reused_and_cleaned_up() -> Result<()> {
        let tmp = TempDir::new()?;
        let mgr = WorkspaceManager::new(Arc::new(NoopEventSink));

        let ws = mgr.init_local_project(InitLocalProjectRequest {
            slug: "keel-wt-repo".into(),
            parent_dir: Some(tmp.path().display().to_string()),
            init_git: Some(true),
        })?;
        let repo_dir = Path::new(&ws.path);
        git_ok(repo_dir, &["config", "user.name", "Keel Test"]);
        git_ok(repo_dir, &["config", "user.email", "test@keel.local"]);
        git_ok(repo_dir, &["add", "."]);
        git_ok(repo_dir, &["commit", "-m", "initial commit"]);

        let keel_wt = mgr.create_worktree(&ws.path, "wt/keel-feature", None)?;
        assert!(keel_wt.path.contains(".keel-worktrees"));

        let exclude = std::fs::read_to_string(repo_dir.join(".git/info/exclude"))?;
        assert!(exclude.lines().any(|l| l.trim() == ".keel-worktrees/"));

        let wts = mgr.list_worktrees(&ws.path)?;
        assert_eq!(wts.len(), 2);
        assert!(wts
            .iter()
            .any(|w| w.branch == "wt/keel-feature" && w.path.contains(".keel-worktrees")));

        let reused = mgr.create_worktree(&ws.path, "wt/keel-feature", None)?;
        assert_eq!(reused.path, keel_wt.path);

        mgr.remove_worktree(&ws.path, &keel_wt.path, true)?;
        assert!(!repo_dir.join(".keel-worktrees").exists());

        Ok(())
    }

    #[test]
    fn test_pty_spawn_honors_enabled_sandbox_policy() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join("keel-data");
        let repo_dir = tmp.path().join("sandboxed-repo");
        std::fs::create_dir_all(&repo_dir)?;

        let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone())?);
        let repo = store.add_repo("sandboxed-repo".into(), repo_dir.display().to_string())?;
        crate::security::upsert_sandbox_policy(
            &data_dir,
            crate::security::UpsertSandboxPolicyRequest {
                repo_id: repo.id.clone(),
                enabled: true,
                allow_network: false,
                extra_writable_dirs: Vec::new(),
                hard_block_destructive_in_full_access: true,
            },
        )
        .map_err(|e| anyhow::anyhow!(e))?;

        let sink = Arc::new(RecordingEventSink::new());
        let store_api: Arc<dyn StoreApi> = store.clone();
        let mgr = WorkspaceManager::new(sink.clone()).with_sandbox_context(data_dir.clone(), store_api);

        #[cfg(windows)]
        let (prog, prog_args) = (
            "cmd.exe".to_string(),
            vec!["/C".to_string(), "echo KEEL_SANDBOX_PTY_OK".to_string()],
        );
        #[cfg(not(windows))]
        let (prog, prog_args) = (
            "/bin/sh".to_string(),
            vec!["-c".to_string(), "echo KEEL_SANDBOX_PTY_OK".to_string()],
        );

        let info = mgr.pty_spawn(PtySpawnRequest {
            session_key: "test-sandboxed-pty".into(),
            cwd: repo_dir.display().to_string(),
            cols: Some(80),
            rows: Some(24),
            shell: None,
            program: Some(prog),
            args: Some(prog_args),
            env: None,
            repo_id: Some(repo.id.clone()),
        })?;
        assert!(info.alive);

        let deadline = Instant::now() + Duration::from_secs(4);
        let mut saw_marker = false;
        while Instant::now() < deadline {
            let combined: String = sink
                .snapshot()
                .into_iter()
                .filter(|(ev, val)| {
                    ev == "pty:output"
                        && val.get("sessionKey").and_then(|v| v.as_str())
                            == Some("test-sandboxed-pty")
                })
                .filter_map(|(_, val)| val.get("data").and_then(|v| v.as_str()).map(str::to_string))
                .collect();
            if combined.contains("KEEL_SANDBOX_PTY_OK") {
                saw_marker = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(saw_marker, "expected sandboxed PTY to emit KEEL_SANDBOX_PTY_OK");

        let cap = crate::security::probe_os_sandbox();
        if cap.supported {
            let audits = crate::security::list_tool_audit_log(
                &data_dir,
                None,
                Some(&repo.id),
                None,
                Some(10),
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            assert!(
                audits
                    .iter()
                    .any(|a| a.tool_name == "pty_spawn" && a.sandboxed && a.decision_source == "sandbox"),
                "expected sandboxed pty_spawn audit record when host OS sandbox is supported: {audits:?}"
            );
        }

        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    fn test_pty_spawn_honors_extended_settings_terminal_shell() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join("keel-data");
        let work_dir = tmp.path().join("repo");
        std::fs::create_dir_all(&work_dir)?;

        let store = Arc::new(crate::store::Store::open_in_dir(data_dir.clone())?);
        crate::commands::permissions_mcp::update_extended_settings_in_dir(
            &data_dir,
            serde_json::json!({ "terminalShell": "/bin/sh" }),
        )
        .map_err(|e| anyhow::anyhow!(e))?;

        let store_api: Arc<dyn StoreApi> = store.clone();
        let mgr = WorkspaceManager::new(Arc::new(NoopEventSink))
            .with_sandbox_context(data_dir, store_api);

        let info = mgr.pty_spawn(PtySpawnRequest {
            session_key: "test-ext-shell".into(),
            cwd: work_dir.display().to_string(),
            cols: Some(80),
            rows: Some(24),
            shell: None,
            program: None,
            args: None,
            env: None,
            repo_id: None,
        })?;
        assert_eq!(info.shell, "/bin/sh");
        mgr.pty_kill("test-ext-shell")?;
        Ok(())
    }
}

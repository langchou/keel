use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Duration as ChronoDuration, Utc};
use keel_sync::{
    decode_hub_json, decrypt_blob, decrypt_event_batch, dir_size_bytes, encode_hub_json,
    encrypt_blob, encrypt_event_batch, project_mirror_hash, validate_cas_transition,
    BorrowedExecRequest, CancelToken, DataEpochKey, DiskBudgetPolicy, EphemeralEntryKind,
    EphemeralWorkspaceManager, EventPayload, FederationError, GcEvictionReason, HubCasLeaseRequest,
    HubCasLeaseResponse, HubGetBlobResponse, HubPeerRecord, HubPullEventsRequest,
    HubPullEventsResponse, HubPushEventsRequest, HubPushEventsResponse, HubPutBlobRequest,
    HubWireFrame, HybridLogicalClock, LeaseCasOutcome, MeshId, NodeId, ProjectKey, PushReceipt,
    SingleWriterLease, SyncEvent, VectorFrontier, WorkspaceLifecycleState,
    MANDATORY_REDIRECTED_ENV_KEYS, MIB,
};
use tempfile::TempDir;

fn run_git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Keel Test")
        .env("GIT_AUTHOR_EMAIL", "test@keel.local")
        .env("GIT_COMMITTER_NAME", "Keel Test")
        .env("GIT_COMMITTER_EMAIL", "test@keel.local")
        .output()
        .expect("git command should spawn");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_sample_git_repo(dir: &Path) -> (String, String) {
    fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-b", "main"]);
    fs::write(dir.join("README.md"), "version-1\n").unwrap();
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "-m", "initial v1"]);
    let c1 = run_git(dir, &["rev-parse", "HEAD"]);

    fs::write(dir.join("README.md"), "version-2\n").unwrap();
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "-m", "second v2"]);
    let c2 = run_git(dir, &["rev-parse", "HEAD"]);

    (c1, c2)
}

fn write_filled_file(path: &Path, bytes: usize, fill: u8) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, vec![fill; bytes]).unwrap();
}

fn ample_host_free_provider() -> keel_sync::HostFreeBytesProvider {
    Arc::new(|_path| Ok(100 * keel_sync::GIB))
}

#[cfg(unix)]
fn shell_command(script: &str) -> (String, Vec<String>) {
    (
        "/bin/sh".to_string(),
        vec!["-c".to_string(), script.to_string()],
    )
}

#[cfg(windows)]
fn shell_command(script: &str) -> (String, Vec<String>) {
    (
        "powershell".to_string(),
        vec![
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-Command".to_string(),
            script.to_string(),
        ],
    )
}

// ============================================================================
// Required Test 1: SSD Circuit Breaker Kills Runaway Build & Cleans Cache (< 2s)
// ============================================================================

#[tokio::test]
async fn test_ssd_circuit_breaker_kills_runaway_build_and_cleans_cache() {
    let temp = TempDir::new().unwrap();
    let ephemeral_root = temp.path().join("ephemeral-repos");
    let primary_repo = temp.path().join("primary-repo");
    let (_c1, _c2) = init_sample_git_repo(&primary_repo);
    let primary_sentinel = primary_repo.join("UNCOMMITTED_WORK.txt");
    fs::write(&primary_sentinel, "do-not-ever-touch-primary-work").unwrap();

    let policy = DiskBudgetPolicy {
        total_budget_bytes: 16 * MIB,
        per_task_cap_bytes: 2 * MIB, // small 2 MiB per-task cap for fast circuit-breaker trigger
        host_free_floor_bytes: 1024 * 1024,
        warm_cache_ttl_secs: 3600,
        mirror_ttl_secs: 7200,
        watchdog_interval_ms: 40, // poll every 40ms
    };
    let manager = EphemeralWorkspaceManager::new(&ephemeral_root, policy)
        .unwrap()
        .with_host_free_provider(ample_host_free_provider());
    manager.register_primary_repo(&primary_repo).await.unwrap();

    // Spawn a real runaway process tree (parent + background grandchild) writing 512 KiB chunks into
    // `$CARGO_TARGET_DIR` well past the 2 MiB per-task cap.
    #[cfg(unix)]
    let (program, args) = shell_command(
        r#"
        set -eu
        (
            i=0
            while [ "$i" -lt 200 ]; do
                dd if=/dev/zero of="$CARGO_TARGET_DIR/runaway-$i.bin" bs=65536 count=8 2>/dev/null
                i=$((i + 1))
                sleep 0.02
            done
        ) &
        wait
        "#,
    );
    #[cfg(windows)]
    let (program, args) = shell_command(
        r#"
        $buf = New-Object byte[] (512 * 1024)
        for ($i = 0; $i -lt 200; $i++) {
            [System.IO.File]::WriteAllBytes((Join-Path $env:CARGO_TARGET_DIR "runaway-$i.bin"), $buf)
            Start-Sleep -Milliseconds 20
        }
        "#,
    );

    let req = BorrowedExecRequest {
        task_id: "task-runaway-01".to_string(),
        project_key: ProjectKey::from_git_remote("https://example.com/acme/runaway-app.git")
            .unwrap(),
        source_repo: Some(primary_repo.to_string_lossy().into_owned()),
        git_ref: None,
        program,
        args,
        env: BTreeMap::new(),
        estimated_bytes: 512 * 1024,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(15_000),
        max_output_bytes: None,
    };

    let started = Instant::now();
    let err = manager
        .execute_borrowed(req)
        .await
        .expect_err("runaway build must trip SSD circuit breaker");
    let elapsed = started.elapsed();

    assert!(
        matches!(err, FederationError::DiskBudgetExceeded { .. }),
        "expected DiskBudgetExceeded, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "circuit breaker took {elapsed:?}, expected < 2s"
    );

    let cache_dir = manager.cache_path("task-runaway-01").unwrap();
    assert!(
        !cache_dir.exists(),
        "caches/<task_id> must be removed immediately after circuit breaker kill"
    );

    // Wait briefly and verify no orphaned grandchild recreated files in `caches/<task_id>`.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !cache_dir.exists(),
        "killed process tree must not recreate files in caches/<task_id>"
    );

    // Sibling primary repo must be 100% untouched.
    assert_eq!(
        fs::read_to_string(&primary_sentinel).unwrap(),
        "do-not-ever-touch-primary-work"
    );
    assert_eq!(
        fs::read_to_string(primary_repo.join("README.md")).unwrap(),
        "version-2\n"
    );
}

// ============================================================================
// Required Test 2: Firewall Blocks Ephemeral Borrow Without Explicit Consent
// ============================================================================

#[tokio::test]
async fn test_firewall_blocks_ephemeral_borrow_without_consent() {
    let temp = TempDir::new().unwrap();
    let ephemeral_root = temp.path().join("ephemeral-repos");
    let primary_repo = temp.path().join("secret-corp-repo");
    init_sample_git_repo(&primary_repo);

    let sentinel_file = temp.path().join("command-ran.sentinel");
    let manager = EphemeralWorkspaceManager::new(&ephemeral_root, DiskBudgetPolicy::default())
        .unwrap()
        .with_host_free_provider(ample_host_free_provider());

    let project_key =
        ProjectKey::from_git_remote("https://git.internal.corp/secret/classified.git").unwrap();

    #[cfg(unix)]
    let (program, args) = shell_command(&format!("touch '{}'", sentinel_file.display()));
    #[cfg(windows)]
    let (program, args) = shell_command(&format!(
        "Set-Content -Path '{}' -Value 'ran'",
        sentinel_file.display()
    ));

    let blocked_req = BorrowedExecRequest {
        task_id: "task-fw-blocked".to_string(),
        project_key: project_key.clone(),
        source_repo: Some(primary_repo.to_string_lossy().into_owned()),
        git_ref: None,
        program: program.clone(),
        args: args.clone(),
        env: BTreeMap::new(),
        estimated_bytes: 1024,
        firewall: true,
        explicit_consent: false,
        timeout_ms: Some(5_000),
        max_output_bytes: None,
    };

    let err = manager
        .execute_borrowed(blocked_req)
        .await
        .expect_err("firewalled repo without explicit consent must be blocked");

    match err {
        FederationError::FirewallBlocked {
            project_key: blocked_key,
            ..
        } => assert_eq!(blocked_key, project_key),
        other => panic!("expected FirewallBlocked, got {other:?}"),
    }

    // Zero filesystem side effects: no mirror, no worktree, no cache, command never ran.
    assert!(!sentinel_file.exists(), "blocked command must never execute");
    assert!(!manager.mirror_path(&project_key).exists());
    assert!(!manager.worktree_path("task-fw-blocked").unwrap().exists());
    assert!(!manager.cache_path("task-fw-blocked").unwrap().exists());

    // With explicit_consent == true, the exact same firewalled repo is allowed.
    let consented_req = BorrowedExecRequest {
        task_id: "task-fw-consented".to_string(),
        project_key,
        source_repo: Some(primary_repo.to_string_lossy().into_owned()),
        git_ref: None,
        program,
        args,
        env: BTreeMap::new(),
        estimated_bytes: 1024,
        firewall: true,
        explicit_consent: true,
        timeout_ms: Some(5_000),
        max_output_bytes: None,
    };
    let result = manager.execute_borrowed(consented_req).await.unwrap();
    assert!(result.success);
    assert!(sentinel_file.exists());
}

// ============================================================================
// Required Test 3: LRU Auto-GC Evicts WarmCache & Preserves Pinned & Primary
// ============================================================================

#[tokio::test]
async fn test_lru_gc_evicts_warm_cache_and_preserves_pinned_and_primary() {
    let temp = TempDir::new().unwrap();
    let ephemeral_root = temp.path().join("ephemeral-repos");
    let primary_repo = temp.path().join("primary-workspace");
    init_sample_git_repo(&primary_repo);
    let primary_file = primary_repo.join("important.rs");
    fs::write(&primary_file, "pub fn critical() {}\n").unwrap();

    // Budget = 10 MiB -> 75% GC target watermark = 7.5 MiB (7_864_320 B).
    let policy = DiskBudgetPolicy {
        total_budget_bytes: 10 * MIB,
        per_task_cap_bytes: 4 * MIB,
        host_free_floor_bytes: MIB,
        warm_cache_ttl_secs: 24 * 3600,
        mirror_ttl_secs: 72 * 3600,
        watchdog_interval_ms: 100,
    };
    let manager = EphemeralWorkspaceManager::new(&ephemeral_root, policy)
        .unwrap()
        .with_host_free_provider(ample_host_free_provider());
    manager.register_primary_repo(&primary_repo).await.unwrap();

    let now = Utc::now();
    let pinned_project = ProjectKey::from_git_remote("https://example.com/team/active.git").unwrap();
    let pinned_mirror_hash = project_mirror_hash(&pinned_project);
    let idle_project = ProjectKey::from_git_remote("https://example.com/team/idle.git").unwrap();
    let idle_mirror_hash = project_mirror_hash(&idle_project);

    // Populate 1 Pinned task (3 MiB) + its mirror (128 KiB)
    let pinned_cache = manager.cache_path("task-pinned").unwrap();
    write_filled_file(&pinned_cache.join("cargo-target/pinned.bin"), 3 * MIB as usize, 0x11);
    write_filled_file(
        &manager.mirror_path(&pinned_project).join("pack.dat"),
        128 * 1024,
        0x22,
    );
    manager
        .pin_task("task-pinned", Some(&pinned_project), 3 * MIB)
        .await
        .unwrap();

    // Populate 1 idle mirror (128 KiB) with recent timestamp
    write_filled_file(
        &manager.mirror_path(&idle_project).join("pack.dat"),
        128 * 1024,
        0x33,
    );
    manager
        .touch_warm_entry(
            EphemeralEntryKind::Mirror,
            &idle_mirror_hash,
            now - ChronoDuration::hours(1),
        )
        .await
        .unwrap();

    // Populate 3 WarmCache tasks (3 MiB each = 9 MiB) with distinct LRU access times.
    // Total used = ~12.25 MiB > 10 MiB budget (75% target = 7.5 MiB).
    for (task_id, hours_ago) in [
        ("warm-oldest", 5i64),
        ("warm-middle", 3i64),
        ("warm-newest", 1i64),
    ] {
        let dir = manager.cache_path(task_id).unwrap();
        write_filled_file(&dir.join("cargo-target/blob.bin"), 3 * MIB as usize, 0xAA);
        manager
            .touch_warm_entry(
                EphemeralEntryKind::Cache,
                task_id,
                now - ChronoDuration::hours(hours_ago),
            )
            .await
            .unwrap();
    }

    let before_snap = manager.snapshot().await.unwrap();
    assert!(before_snap.total_used_bytes > policy.total_budget_bytes);
    assert!(before_snap.pinned_count >= 2); // pinned cache + pinned mirror

    // Run LRU Auto-GC at `now`: should evict `warm-oldest` then `warm-middle` to drop <= 75% budget,
    // while preserving `warm-newest`, `task-pinned`, `pinned_project` mirror, and `primary_repo`.
    let report = manager.run_gc_at(now, None).await.unwrap();
    assert_eq!(report.target_bytes, policy.gc_target_bytes());
    assert!(
        report.bytes_after <= policy.gc_target_bytes(),
        "post-GC usage {} B must be <= 75% target {} B",
        report.bytes_after,
        policy.gc_target_bytes()
    );
    assert_eq!(report.evicted.len(), 2);
    assert_eq!(report.evicted[0].id, "warm-oldest");
    assert_eq!(report.evicted[0].reason, GcEvictionReason::LruBudgetPressure);
    assert_eq!(report.evicted[1].id, "warm-middle");
    assert_eq!(report.evicted[1].reason, GcEvictionReason::LruBudgetPressure);

    assert!(!manager.cache_path("warm-oldest").unwrap().exists());
    assert!(!manager.cache_path("warm-middle").unwrap().exists());
    assert!(manager.cache_path("warm-newest").unwrap().exists());
    assert!(pinned_cache.exists(), "Pinned task cache MUST NEVER be evicted");
    assert!(
        manager.mirror_path(&pinned_project).exists(),
        "Mirror referenced by Pinned task MUST NEVER be evicted"
    );

    // Advance clock +75h (beyond both 24h warm cache TTL and 72h mirror TTL) and force target=0:
    // `warm-newest` and idle mirror expire, yet Pinned task + Pinned mirror + Primary repo stay intact!
    let future_report = manager
        .run_gc_at(now + ChronoDuration::hours(75), Some(0))
        .await
        .unwrap();
    assert!(future_report
        .evicted
        .iter()
        .any(|e| e.id == "warm-newest" && e.reason == GcEvictionReason::TtlExpired));
    assert!(future_report
        .evicted
        .iter()
        .any(|e| e.id == idle_mirror_hash && e.kind == EphemeralEntryKind::Mirror));
    assert!(pinned_cache.exists());
    assert!(manager.mirror_path(&pinned_project).exists());
    assert!(future_report.pinned_preserved >= 2);
    assert_eq!(
        manager
            .snapshot()
            .await
            .unwrap()
            .entries
            .iter()
            .find(|e| e.id == pinned_mirror_hash)
            .unwrap()
            .state,
        WorkspaceLifecycleState::Pinned
    );

    // Primary repository is completely untouched.
    assert_eq!(
        fs::read_to_string(&primary_file).unwrap(),
        "pub fn critical() {}\n"
    );
    assert_eq!(
        fs::read_to_string(primary_repo.join("README.md")).unwrap(),
        "version-2\n"
    );
}

// ============================================================================
// Required Test 4: Borrowed Exec Runs Isolated Worktree With Env Redirection
// ============================================================================

#[tokio::test]
async fn test_borrowed_exec_runs_isolated_worktree_with_env_redirection() {
    let temp = TempDir::new().unwrap();
    let ephemeral_root = temp.path().join("ephemeral-repos");
    let primary_repo = temp.path().join("primary-app");
    let (commit_v1, commit_v2) = init_sample_git_repo(&primary_repo);

    // Leave dirty uncommitted state in the primary repo to prove complete isolation.
    let dirty_primary_file = primary_repo.join("LOCAL_ONLY.txt");
    fs::write(&dirty_primary_file, "uncommitted-primary-state").unwrap();

    let manager = EphemeralWorkspaceManager::new(&ephemeral_root, DiskBudgetPolicy::default())
        .unwrap()
        .with_host_free_provider(ample_host_free_provider());
    manager.register_primary_repo(&primary_repo).await.unwrap();

    let project_key = ProjectKey::from_git_remote("https://example.com/keel/demo-app.git").unwrap();

    // Attempt to override mandatory redirected env vars via `req.env` — Iron Law 2 must win!
    let mut caller_env = BTreeMap::new();
    caller_env.insert("CARGO_TARGET_DIR".to_string(), "/tmp/escaped-target".to_string());
    caller_env.insert("TMPDIR".to_string(), "/tmp/escaped-tmp".to_string());
    caller_env.insert("CUSTOM_KEEL_VAR".to_string(), "hello-federation".to_string());

    #[cfg(unix)]
    let (program, args) = shell_command(
        r#"
        set -eu
        echo "PWD=$(pwd)"
        echo "HEAD=$(git rev-parse HEAD)"
        echo "README=$(cat README.md)"
        echo "CUSTOM=$CUSTOM_KEEL_VAR"
        echo "CARGO_TARGET_DIR=$CARGO_TARGET_DIR"
        echo "TMPDIR=$TMPDIR"
        echo "npm_config_cache=$npm_config_cache"
        echo "PNPM_STORE_DIR=$PNPM_STORE_DIR"
        echo "XDG_CACHE_HOME=$XDG_CACHE_HOME"
        echo "DERIVED_DATA_PATH=$DERIVED_DATA_PATH"
        printf "compiled-artifact" > "$CARGO_TARGET_DIR/out.bin"
        if [ -f LOCAL_ONLY.txt ]; then
            echo "LEAKED_PRIMARY_FILE" >&2
            exit 99
        fi
        "#,
    );
    #[cfg(windows)]
    let (program, args) = shell_command(
        r#"
        Write-Output "PWD=$((Get-Location).Path)"
        Write-Output "HEAD=$(git rev-parse HEAD)"
        Write-Output "README=$((Get-Content README.md -Raw).Trim())"
        Write-Output "CUSTOM=$env:CUSTOM_KEEL_VAR"
        Write-Output "CARGO_TARGET_DIR=$env:CARGO_TARGET_DIR"
        Write-Output "TMPDIR=$env:TMPDIR"
        Write-Output "npm_config_cache=$env:npm_config_cache"
        Write-Output "PNPM_STORE_DIR=$env:PNPM_STORE_DIR"
        Write-Output "XDG_CACHE_HOME=$env:XDG_CACHE_HOME"
        Write-Output "DERIVED_DATA_PATH=$env:DERIVED_DATA_PATH"
        Set-Content -Path (Join-Path $env:CARGO_TARGET_DIR "out.bin") -Value "compiled-artifact" -NoNewline
        if (Test-Path LOCAL_ONLY.txt) { exit 99 }
        "#,
    );

    let req = BorrowedExecRequest {
        task_id: "task-worktree-01".to_string(),
        project_key: project_key.clone(),
        source_repo: Some(primary_repo.to_string_lossy().into_owned()),
        git_ref: Some(commit_v1.clone()),
        program,
        args,
        env: caller_env,
        estimated_bytes: MIB,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(15_000),
        max_output_bytes: Some(64 * 1024),
    };

    let result = manager.execute_borrowed(req).await.unwrap();
    assert!(result.success, "stderr: {}", result.stderr);
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.checked_out_commit.as_deref(), Some(commit_v1.as_str()));
    assert_eq!(result.project_hash, project_mirror_hash(&project_key));

    let expected_mirror = manager.mirror_path(&project_key);
    let expected_worktree = manager.worktree_path("task-worktree-01").unwrap();
    let expected_cache = manager.cache_path("task-worktree-01").unwrap();
    assert!(expected_mirror.join("HEAD").exists());
    assert!(expected_worktree.exists());
    assert_ne!(
        expected_worktree.canonicalize().unwrap(),
        primary_repo.canonicalize().unwrap()
    );

    let mut parsed: BTreeMap<String, String> = BTreeMap::new();
    for line in result.stdout.lines() {
        if let Some((k, v)) = line.split_once('=') {
            parsed.insert(k.to_string(), v.to_string());
        }
    }

    assert_eq!(parsed.get("HEAD").map(String::as_str), Some(commit_v1.as_str()));
    assert_eq!(parsed.get("README").map(String::as_str), Some("version-1"));
    assert_eq!(
        parsed.get("CUSTOM").map(String::as_str),
        Some("hello-federation")
    );

    // Verify ALL 6 mandatory environment variables were redirected inside `caches/<task_id>/`
    // and caller's override attempt was ignored.
    let canonical_cache = expected_cache.canonicalize().unwrap();
    for key in MANDATORY_REDIRECTED_ENV_KEYS {
        let actual_val = parsed
            .get(key)
            .unwrap_or_else(|| panic!("missing redirected env var `{key}` in stdout"));
        let actual_path = PathBuf::from(actual_val).canonicalize().unwrap();
        assert!(
            actual_path.starts_with(&canonical_cache),
            "env var {key}={actual_val} must live inside {}",
            canonical_cache.display()
        );
        assert_eq!(result.redirected_env.get(key).map(String::as_str), Some(actual_val.as_str()));
    }

    // Artifact written to `$CARGO_TARGET_DIR/out.bin` is accounted in `final_cache_bytes`.
    assert!(expected_cache.join("cargo-target/out.bin").exists());
    assert!(result.final_cache_bytes >= "compiled-artifact".len() as u64);
    assert_eq!(dir_size_bytes(&expected_cache).unwrap(), result.final_cache_bytes);

    // Primary repo HEAD is still commit_v2 and uncommitted file is intact.
    assert_eq!(run_git(&primary_repo, &["rev-parse", "HEAD"]), commit_v2);
    assert_eq!(
        fs::read_to_string(&dirty_primary_file).unwrap(),
        "uncommitted-primary-state"
    );
}

// ============================================================================
// Additional Iron Law 1, 3, Timeout, Cancellation & Output Bounds Tests
// ============================================================================

#[tokio::test]
async fn test_preflight_auto_gc_and_host_free_floor_enforcement() {
    let temp = TempDir::new().unwrap();
    let ephemeral_root = temp.path().join("ephemeral-repos");

    let host_free_atomic = Arc::new(AtomicU64::new(50 * MIB));
    let host_free_clone = Arc::clone(&host_free_atomic);

    let policy = DiskBudgetPolicy {
        total_budget_bytes: 6 * MIB,
        per_task_cap_bytes: 4 * MIB,
        host_free_floor_bytes: 10 * MIB,
        warm_cache_ttl_secs: 3600,
        mirror_ttl_secs: 7200,
        watchdog_interval_ms: 50,
    };

    let manager = EphemeralWorkspaceManager::new(&ephemeral_root, policy)
        .unwrap()
        .with_host_free_provider(Arc::new(move |_p| Ok(host_free_clone.load(Ordering::SeqCst))));

    // Fill 5 MiB of WarmCache so only 1 MiB remains in the 6 MiB budget.
    let stale_cache = manager.cache_path("warm-stale").unwrap();
    write_filled_file(&stale_cache.join("cargo-target/old.bin"), 5 * MIB as usize, 0x55);

    #[cfg(unix)]
    let (program, args) = shell_command("echo ok");
    #[cfg(windows)]
    let (program, args) = shell_command("Write-Output ok");

    // Requesting 3 MiB triggers pre-flight auto-GC, evicting `warm-stale`, and succeeds!
    let req_ok = BorrowedExecRequest {
        task_id: "task-preflight-ok".to_string(),
        project_key: ProjectKey::local_from_seed("preflight"),
        source_repo: None,
        git_ref: None,
        program: program.clone(),
        args: args.clone(),
        env: BTreeMap::new(),
        estimated_bytes: 3 * MIB,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(5_000),
        max_output_bytes: None,
    };
    let res = manager.execute_borrowed(req_ok).await.unwrap();
    assert!(res.success);
    assert!(
        !stale_cache.exists(),
        "pre-flight auto-GC should have evicted warm-stale to satisfy 3 MiB reservation"
    );

    // Drop simulated host free space below `host_free_floor_bytes` (5 MiB < 10 MiB):
    // must reject with `DiskBudgetExceeded` even for a tiny request.
    host_free_atomic.store(5 * MIB, Ordering::SeqCst);
    let req_low_host = BorrowedExecRequest {
        task_id: "task-low-host".to_string(),
        project_key: ProjectKey::local_from_seed("preflight"),
        source_repo: None,
        git_ref: None,
        program,
        args,
        env: BTreeMap::new(),
        estimated_bytes: 1024,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(5_000),
        max_output_bytes: None,
    };
    let err = manager.execute_borrowed(req_low_host).await.unwrap_err();
    assert!(matches!(err, FederationError::DiskBudgetExceeded { .. }));
}

#[tokio::test]
async fn test_runtime_watchdog_trips_on_host_free_redline() {
    let temp = TempDir::new().unwrap();
    let ephemeral_root = temp.path().join("ephemeral-repos");

    // Start above floor (20 MiB >= 10 MiB), then drop below redline (5 MiB) mid-execution!
    let host_free = Arc::new(AtomicU64::new(20 * MIB));
    let host_free_probe = Arc::clone(&host_free);

    let policy = DiskBudgetPolicy {
        total_budget_bytes: 8 * MIB,
        per_task_cap_bytes: 4 * MIB,
        host_free_floor_bytes: 10 * MIB, // redline = 5 MiB
        warm_cache_ttl_secs: 3600,
        mirror_ttl_secs: 7200,
        watchdog_interval_ms: 40,
    };

    let manager = EphemeralWorkspaceManager::new(&ephemeral_root, policy)
        .unwrap()
        .with_host_free_provider(Arc::new(move |_p| Ok(host_free_probe.load(Ordering::SeqCst))));

    #[cfg(unix)]
    let (program, args) = shell_command("echo data > \"$CARGO_TARGET_DIR/tmp.txt\"; sleep 10");
    #[cfg(windows)]
    let (program, args) = shell_command(
        "Set-Content -Path (Join-Path $env:CARGO_TARGET_DIR 'tmp.txt') -Value 'data'; Start-Sleep -Seconds 10",
    );

    let dropper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        host_free.store(2 * MIB, Ordering::SeqCst);
    });

    let req = BorrowedExecRequest {
        task_id: "task-redline".to_string(),
        project_key: ProjectKey::local_from_seed("redline"),
        source_repo: None,
        git_ref: None,
        program,
        args,
        env: BTreeMap::new(),
        estimated_bytes: 512 * 1024,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(10_000),
        max_output_bytes: None,
    };

    let started = Instant::now();
    let err = manager.execute_borrowed(req).await.unwrap_err();
    dropper.await.unwrap();

    assert!(matches!(err, FederationError::DiskBudgetExceeded { .. }));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!manager.cache_path("task-redline").unwrap().exists());
}

#[tokio::test]
async fn test_timeout_cancellation_and_bounded_output() {
    let temp = TempDir::new().unwrap();
    let manager = EphemeralWorkspaceManager::new(
        temp.path().join("ephemeral"),
        DiskBudgetPolicy {
            watchdog_interval_ms: 100,
            ..DiskBudgetPolicy::default()
        },
    )
    .unwrap()
    .with_host_free_provider(ample_host_free_provider());

    // 1. CommandTimeout
    #[cfg(unix)]
    let (sleep_prog, sleep_args) = shell_command("sleep 10");
    #[cfg(windows)]
    let (sleep_prog, sleep_args) = shell_command("Start-Sleep -Seconds 10");

    let timeout_req = BorrowedExecRequest {
        task_id: "task-timeout".to_string(),
        project_key: ProjectKey::local_from_seed("timeout"),
        source_repo: None,
        git_ref: None,
        program: sleep_prog.clone(),
        args: sleep_args.clone(),
        env: BTreeMap::new(),
        estimated_bytes: 1024,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(150),
        max_output_bytes: None,
    };
    let err = manager.execute_borrowed(timeout_req).await.unwrap_err();
    assert!(matches!(err, FederationError::CommandTimeout { .. }));

    // 2. Cooperative cancellation via CancelToken
    let token = CancelToken::new();
    let token_trigger = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        token_trigger.cancel();
    });
    let cancel_req = BorrowedExecRequest {
        task_id: "task-cancel".to_string(),
        project_key: ProjectKey::local_from_seed("cancel"),
        source_repo: None,
        git_ref: None,
        program: sleep_prog,
        args: sleep_args,
        env: BTreeMap::new(),
        estimated_bytes: 1024,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(10_000),
        max_output_bytes: None,
    };
    let err = manager
        .execute_borrowed_with_cancel(cancel_req, Some(token))
        .await
        .unwrap_err();
    assert!(matches!(err, FederationError::Cancelled { .. }));

    // 3. Bounded stdout/stderr truncation without pipe deadlock
    #[cfg(unix)]
    let (spam_prog, spam_args) = shell_command(
        "yes AAAAAAAAAAAAAAAA | head -n 4000; yes BBBBBBBBBBBBBBBB | head -n 4000 >&2",
    );
    #[cfg(windows)]
    let (spam_prog, spam_args) = shell_command(
        "$s = 'A' * 65536; [Console]::Out.Write($s); [Console]::Error.Write($s)",
    );

    let bounded_req = BorrowedExecRequest {
        task_id: "task-bounded-out".to_string(),
        project_key: ProjectKey::local_from_seed("bounded"),
        source_repo: None,
        git_ref: None,
        program: spam_prog,
        args: spam_args,
        env: BTreeMap::new(),
        estimated_bytes: 1024,
        firewall: false,
        explicit_consent: false,
        timeout_ms: Some(10_000),
        max_output_bytes: Some(1024),
    };
    let res = manager.execute_borrowed(bounded_req).await.unwrap();
    assert!(res.success);
    assert_eq!(res.stdout.len(), 1024);
    assert_eq!(res.stderr.len(), 1024);
    assert!(res.stdout_truncated);
    assert!(res.stderr_truncated);
}

// ============================================================================
// Hub Wire Codecs: Zero-Knowledge E2EE Roundtrip & Validation Tests
// ============================================================================

#[test]
fn test_hub_wire_e2ee_roundtrip_and_zero_knowledge_invariants() {
    let mesh_id = MeshId::new("mesh-personal-01");
    let node_mac = NodeId::new("node-mac-m4");
    let node_win = NodeId::new("node-win-rtx");
    let key = DataEpochKey::generate();

    let mut clock = HybridLogicalClock::new(node_mac.clone());
    let secret_prompt = "TOP_SECRET_PROMPT_DO_NOT_LEAK_TO_HUB_42";
    let event = SyncEvent::new(
        mesh_id.clone(),
        node_mac.clone(),
        1,
        clock.tick(1_735_000_000_001),
        vec![],
        "thr-hub-01",
        Some(1),
        vec![],
        EventPayload::MessageAppended {
            thread_id: "thr-hub-01".to_string(),
            message_id: "msg-01".to_string(),
            role: "user".to_string(),
            content_inline: Some(secret_prompt.to_string()),
            content_blob: None,
            turn_index: 1,
        },
    )
    .unwrap();

    let batch = encrypt_event_batch(
        &key,
        &mesh_id,
        "batch-mac-001",
        &node_mac,
        std::slice::from_ref(&event),
    )
    .unwrap();

    // 1. HubPushEventsRequest & Response
    let push_req = HubPushEventsRequest {
        mesh_id: mesh_id.clone(),
        batch: batch.clone(),
    };
    push_req.validate().unwrap();
    let push_bytes = encode_hub_json(&push_req).unwrap();
    let push_json = String::from_utf8(push_bytes.clone()).unwrap();
    assert!(
        !push_json.contains(secret_prompt),
        "zero-knowledge wire frame MUST NOT contain plaintext prompt"
    );
    let push_decoded: HubPushEventsRequest = decode_hub_json(&push_bytes).unwrap();
    assert_eq!(push_decoded, push_req);
    let decrypted_events = decrypt_event_batch(&key, &push_decoded.batch).unwrap();
    assert_eq!(decrypted_events, vec![event.clone()]);

    let push_resp = HubPushEventsResponse {
        receipt: PushReceipt {
            batch_id: batch.batch_id.clone(),
            origin_node_id: node_mac.clone(),
            seq_start: batch.seq_start,
            seq_end: batch.seq_end,
        },
        deduplicated: false,
        server_time: Utc::now(),
    };
    let push_resp_dec: HubPushEventsResponse =
        decode_hub_json(&encode_hub_json(&push_resp).unwrap()).unwrap();
    assert_eq!(push_resp_dec, push_resp);

    // 2. HubPullEventsRequest & Response
    let frontier = VectorFrontier::new();
    let pull_req = HubPullEventsRequest {
        mesh_id: mesh_id.clone(),
        frontier: frontier.clone(),
        limit: 50,
    };
    pull_req.validate().unwrap();
    let pull_req_dec: HubPullEventsRequest =
        decode_hub_json(&encode_hub_json(&pull_req).unwrap()).unwrap();
    assert_eq!(pull_req_dec, pull_req);

    let mut hub_frontier = frontier;
    hub_frontier.observe(&event);
    let pull_resp = HubPullEventsResponse {
        batches: vec![batch.clone()],
        has_more: false,
        hub_frontier,
        server_time: Utc::now(),
    };
    let pull_resp_dec: HubPullEventsResponse =
        decode_hub_json(&encode_hub_json(&pull_resp).unwrap()).unwrap();
    assert_eq!(pull_resp_dec, pull_resp);

    // 3. HubPutBlobRequest & HubGetBlobResponse
    let secret_blob_plaintext = b"CONFIDENTIAL_SOURCE_CODE_BLOB_999";
    let enc_blob = encrypt_blob(&key, &mesh_id, secret_blob_plaintext).unwrap();
    let put_blob_req = HubPutBlobRequest {
        mesh_id: mesh_id.clone(),
        blob: enc_blob.clone(),
    };
    put_blob_req.validate().unwrap();
    let put_blob_bytes = encode_hub_json(&put_blob_req).unwrap();
    assert!(
        !String::from_utf8_lossy(&put_blob_bytes).contains("CONFIDENTIAL_SOURCE_CODE_BLOB_999"),
        "zero-knowledge blob wire frame MUST NOT contain plaintext source"
    );
    let put_blob_dec: HubPutBlobRequest = decode_hub_json(&put_blob_bytes).unwrap();
    assert_eq!(put_blob_dec, put_blob_req);

    let get_blob_resp = HubGetBlobResponse {
        blob_hash: enc_blob.blob_hash,
        blob: Some(enc_blob),
    };
    let get_blob_dec: HubGetBlobResponse =
        decode_hub_json(&encode_hub_json(&get_blob_resp).unwrap()).unwrap();
    assert_eq!(get_blob_dec, get_blob_resp);
    let restored_blob = decrypt_blob(&key, get_blob_dec.blob.as_ref().unwrap()).unwrap();
    assert_eq!(restored_blob, secret_blob_plaintext);

    // 4. HubCasLeaseRequest & HubCasLeaseResponse
    let lease_e1 = SingleWriterLease::new("thr-hub-01", node_mac.clone(), 1, Some("abc123".into()));
    let cas_req = HubCasLeaseRequest {
        mesh_id: mesh_id.clone(),
        thread_id: "thr-hub-01".to_string(),
        expected_epoch: None,
        expected_holder: None,
        proposed: lease_e1.clone(),
    };
    cas_req.validate().unwrap();
    validate_cas_transition(None, &cas_req.to_lease_cas_request()).unwrap();

    let cas_req_dec: HubCasLeaseRequest =
        decode_hub_json(&encode_hub_json(&cas_req).unwrap()).unwrap();
    assert_eq!(cas_req_dec, cas_req);

    let cas_resp = HubCasLeaseResponse {
        thread_id: "thr-hub-01".to_string(),
        outcome: LeaseCasOutcome::Accepted { lease: lease_e1 },
        witness_time: Utc::now(),
    };
    let cas_resp_dec: HubCasLeaseResponse =
        decode_hub_json(&encode_hub_json(&cas_resp).unwrap()).unwrap();
    assert_eq!(cas_resp_dec, cas_resp);

    // 5. HubPeerRecord & HubWireFrame tagged envelope
    let peer = HubPeerRecord {
        mesh_id: mesh_id.clone(),
        node_id: node_win,
        display_name: "Windows RTX Workstation".to_string(),
        role: "workstation".to_string(),
        platform: "windows".to_string(),
        relay_url: Some("https://relay.example.com".to_string()),
        direct_addrs: vec!["192.168.1.42:4433".to_string()],
        capability_tags: vec!["os:windows".to_string(), "cuda-gpu:24".to_string()],
        online: true,
        last_seen_at: Utc::now(),
        signature_hex: None,
    };
    peer.validate().unwrap();
    let peer_dec: HubPeerRecord = decode_hub_json(&encode_hub_json(&peer).unwrap()).unwrap();
    assert_eq!(peer_dec, peer);

    let frame = HubWireFrame::PushEventsRequest(push_req);
    let frame_dec: HubWireFrame = decode_hub_json(&encode_hub_json(&frame).unwrap()).unwrap();
    assert_eq!(frame_dec, frame);

    // 6. Validation catches mesh_id mismatch and tampered ciphertext integrity.
    let mut bad_push = HubPushEventsRequest {
        mesh_id: MeshId::new("wrong-mesh"),
        batch,
    };
    assert!(bad_push.validate().is_err());
    bad_push.mesh_id = mesh_id;
    bad_push.batch.ciphertext[0] ^= 0xFF;
    assert!(bad_push.validate().is_err());
}

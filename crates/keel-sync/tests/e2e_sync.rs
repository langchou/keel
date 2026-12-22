use std::fs;
use std::path::Path;
use std::process::Command;

use keel_sync::{
    clamp_tool_output, decrypt_blob, decrypt_event_batch, diverged_ref_name, encrypt_blob,
    encrypt_event_batch, evaluate_fencing, is_secret_guarded, topological_sort_events,
    wip_ref_name, BlobStoreConfig, ContentAddressedBlobStore, DataEpochKey, EventPayload,
    FencingEvaluation, FolderMailbox, GitRefMailbox, HlcTimestamp, HybridLogicalClock,
    InMemoryMailbox, KeyRing, LeaseCasOutcome, LeaseCasRequest, LeaseCoordinator, MemorySnippet,
    MeshId, NodeId, PendingNoteItem, ProjectKey, RehydrationInput, RehydrationPackBuilder,
    ResolvedDecisionItem, ShadowWipConfig, ShadowWipEngine, SingleWriterLease, SkipReason,
    SkippedFile, SyncError, SyncEvent, SyncEventLog, SyncMailbox, ThreadIdentitySection,
    ToolOutputItem, VectorFrontier, VerbatimTurn, WorkspaceSnapshotSection,
    BLOB_OFFLOAD_THRESHOLD_BYTES, MAX_REHYDRATION_PACK_BYTES, MAX_REHYDRATION_TOKENS,
    TOOL_OUTPUT_CLAMP_BYTES,
};
use tempfile::TempDir;

// ============================================================================
// Helper: deterministic real Git repository setup on disk
// ============================================================================

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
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
        "git {:?} in {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        dir,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn init_bare_repo(path: &Path) {
    fs::create_dir_all(path).unwrap();
    run_git(path, &["init", "--bare", "-b", "main"]);
}

fn init_code_remote_with_seed(tmp: &Path) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let bare_code = tmp.join("code-remote.git");
    init_bare_repo(&bare_code);

    let repo_a = tmp.join("repo-a");
    let repo_b = tmp.join("repo-b");

    // Seed initial commit in repo_a and push `main` to bare_code.
    fs::create_dir_all(&repo_a).unwrap();
    run_git(&repo_a, &["init", "-b", "main"]);
    run_git(
        &repo_a,
        &["remote", "add", "origin", bare_code.to_str().unwrap()],
    );

    fs::create_dir_all(repo_a.join("src")).unwrap();
    fs::write(repo_a.join("README.md"), "# Keel Demo\nbase readme\n").unwrap();
    fs::write(
        repo_a.join("src/app.rs"),
        "pub fn version() -> &'static str {\n    \"v0_base\"\n}\n",
    )
    .unwrap();
    fs::write(repo_a.join("old_file.txt"), "to be staged-deleted\n").unwrap();

    run_git(&repo_a, &["add", "."]);
    run_git(&repo_a, &["commit", "-m", "initial commit"]);
    run_git(&repo_a, &["push", "-u", "origin", "main"]);

    // Clone into repo_b as a completely separate workstation.
    let clone_out = Command::new("git")
        .args([
            "clone",
            "--branch",
            "main",
            bare_code.to_str().unwrap(),
            repo_b.to_str().unwrap(),
        ])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        clone_out.status.success(),
        "git clone failed: {}",
        String::from_utf8_lossy(&clone_out.stderr)
    );

    (bare_code, repo_a, repo_b)
}

// ============================================================================
// Unit Tests: ProjectKey normalization & local fallback
// ============================================================================

#[test]
fn project_key_normalizes_all_git_remote_forms_identically() {
    let https = ProjectKey::from_git_remote("https://git.example.com/dev/keel.git").unwrap();
    let scp = ProjectKey::from_git_remote("git@git.example.com:dev/keel.git").unwrap();
    let ssh_url = ProjectKey::from_git_remote("ssh://git@git.example.com/dev/keel").unwrap();
    let ssh_default_port =
        ProjectKey::from_git_remote("ssh://git@git.example.com:22/dev/keel.git").unwrap();
    let fake_token = ["ghp_", "SUPERSECRET"].concat();
    let https_with_secret_token = ProjectKey::from_git_remote(&format!(
        "https://oauth2:{fake_token}@Git.Example.com:443/Dev/Keel/"
    ))
    .unwrap();

    assert_eq!(https.as_str(), "git:git.example.com/dev/keel");
    assert_eq!(https, scp);
    assert_eq!(https, ssh_url);
    assert_eq!(https, ssh_default_port);
    assert_eq!(https, https_with_secret_token);
    assert!(!https_with_secret_token.as_str().contains("SUPERSECRET"));
    assert!(https.is_git());

    // Non-standard port MUST be preserved.
    let custom_port =
        ProjectKey::from_git_remote("ssh://git@git.example.com:2222/dev/keel.git").unwrap();
    assert_eq!(custom_port.as_str(), "git:git.example.com:2222/dev/keel");
    assert_ne!(custom_port, https);

    // Local-only fallback keys.
    let local_a = ProjectKey::local_from_seed("/Users/dev/scratch-repo");
    let local_b = ProjectKey::local_from_seed("/Users/dev/scratch-repo");
    let local_rand = ProjectKey::new_local();
    assert_eq!(local_a, local_b);
    assert!(local_a.is_local());
    assert!(local_rand.is_local());
    assert_ne!(local_a, local_rand);
    assert!(ProjectKey::global().is_global());

    // Local filesystem remote falls back cleanly.
    let fallback = ProjectKey::from_remote_or_local(Some("/tmp/local-bare.git"), "seed-1");
    assert!(fallback.is_local());
}

// ============================================================================
// Unit Tests: HLC, Causal DAG Topological Sort, Idempotent Merge & Cycle Guard
// ============================================================================

#[test]
fn hlc_monotonicity_remote_merge_and_drift_guard() {
    let node_a = NodeId::new("node-a");
    let node_b = NodeId::new("node-b");

    let mut clk_a = HybridLogicalClock::new(node_a.clone());
    let t1 = clk_a.tick(1_000_000);
    let t2 = clk_a.tick(1_000_000);
    let t3 = clk_a.tick(999_500); // wall clock jumped backward
    assert!(t1 < t2);
    assert!(t2 < t3);
    assert_eq!(t3.physical_ms, 1_000_000);
    assert_eq!(t3.logical, 2);

    // Remote timestamp within 60s drift succeeds and advances local clock.
    let mut clk_b = HybridLogicalClock::new(node_b.clone());
    let merged = clk_b.merge(&t3, 995_000).unwrap();
    assert!(merged > t3);

    // Remote timestamp > 60s in the future is rejected!
    let far_future = HlcTimestamp::new(2_000_000, 0, node_a);
    let err = clk_b.merge(&far_future, 1_000_000).unwrap_err();
    assert!(matches!(err, SyncError::ClockDriftExceeded { .. }));
}

#[test]
fn causal_dag_topological_sort_and_idempotent_merge_across_permutations() {
    let mesh = MeshId::new("kmesh_test");
    let node_a = NodeId::new("node-a");
    let node_b = NodeId::new("node-b");
    let mut clk_a = HybridLogicalClock::new(node_a.clone());
    let mut clk_b = HybridLogicalClock::new(node_b.clone());

    let e1 = SyncEvent::new(
        mesh.clone(),
        node_a.clone(),
        1,
        clk_a.tick(10_000),
        vec![],
        "thr_1",
        Some(1),
        vec![],
        EventPayload::ThreadCreated {
            thread_id: "thr_1".into(),
            project_key: ProjectKey::global(),
            slug: "demo".into(),
            title: Some("Demo".into()),
            parent_thread_id: None,
            branch_name: Some("main".into()),
            swarm_goal: None,
        },
    )
    .unwrap();

    // Concurrent children of e1 on A and B.
    let e2_a = SyncEvent::new(
        mesh.clone(),
        node_a.clone(),
        2,
        clk_a.tick(10_010),
        vec![e1.event_id],
        "thr_1",
        Some(1),
        vec![],
        EventPayload::MessageAppended {
            thread_id: "thr_1".into(),
            message_id: "m1".into(),
            role: "user".into(),
            content_inline: Some("hello from A".into()),
            content_blob: None,
            turn_index: 1,
        },
    )
    .unwrap();

    let e2_b = SyncEvent::new(
        mesh.clone(),
        node_b.clone(),
        1,
        clk_b.tick(10_010),
        vec![e1.event_id],
        "thr_1",
        Some(1),
        vec![],
        EventPayload::SharedBotEvent {
            bot_id: "bot_ops".into(),
            bot_handle: "@ops".into(),
            thread_id: "thr_1".into(),
            host_node_id: node_b.clone(),
            event_kind: "alert".into(),
            summary: "staging latency spike".into(),
            metadata_json: None,
        },
    )
    .unwrap();

    // Merge commit depending on BOTH e2_a and e2_b.
    let e3 = SyncEvent::new(
        mesh,
        node_a.clone(),
        3,
        clk_a.tick(10_020),
        vec![e2_a.event_id, e2_b.event_id],
        "thr_1",
        Some(1),
        vec![],
        EventPayload::DecisionResolved {
            thread_id: "thr_1".into(),
            decision_id: "dec_1".into(),
            option_id: "rollback".into(),
            rationale: Some("safe".into()),
            resolved_by_node: node_a,
        },
    )
    .unwrap();

    let forward = vec![e1.clone(), e2_a.clone(), e2_b.clone(), e3.clone()];
    let reversed_with_dups = vec![
        e3.clone(),
        e2_b.clone(),
        e1.clone(),
        e2_a.clone(),
        e2_b.clone(),
        e1.clone(),
    ];

    let mut log1 = SyncEventLog::new();
    let stats1 = log1.merge(forward).unwrap();
    assert_eq!(stats1.inserted, 4);
    assert_eq!(stats1.duplicates_ignored, 0);

    let mut log2 = SyncEventLog::new();
    let stats2 = log2.merge(reversed_with_dups).unwrap();
    assert_eq!(stats2.inserted, 4);
    assert_eq!(stats2.duplicates_ignored, 2);

    let ord1 = log1.ordered_events().unwrap();
    let ord2 = log2.ordered_events().unwrap();
    assert_eq!(ord1, ord2);
    assert_eq!(ord1[0].event_id, e1.event_id);
    assert_eq!(ord1[3].event_id, e3.event_id);

    // Cycle detection test.
    let mut cyc1 = e1.clone();
    let mut cyc2 = e2_a.clone();
    cyc1.parents = vec![cyc2.event_id];
    cyc2.parents = vec![cyc1.event_id];
    let err = topological_sort_events(&[cyc1, cyc2]).unwrap_err();
    assert!(matches!(err, SyncError::CycleDetected(_)));
}

// ============================================================================
// Unit Tests: XChaCha20-Poly1305 E2EE Envelope, AAD Binding & KeyRing Rotation
// ============================================================================

#[test]
fn xchacha20_envelope_aad_binding_and_keyring_rotation() {
    let mesh = MeshId::new("kmesh_e2ee");
    let node = NodeId::new("node-mac");
    let mut clk = HybridLogicalClock::new(node.clone());
    let key1 = DataEpochKey::generate();
    let key2 = DataEpochKey::generate();

    let ev = SyncEvent::new(
        mesh.clone(),
        node.clone(),
        1,
        clk.tick(42_000),
        vec![],
        "thr_sec",
        Some(1),
        vec![],
        EventPayload::MessageAppended {
            thread_id: "thr_sec".into(),
            message_id: "msg_1".into(),
            role: "user".into(),
            content_inline: Some("confidential architecture notes".into()),
            content_blob: None,
            turn_index: 1,
        },
    )
    .unwrap();

    let batch =
        encrypt_event_batch(&key1, &mesh, "batch-001", &node, std::slice::from_ref(&ev)).unwrap();
    // Ciphertext MUST NOT leak plaintext.
    let serialized = serde_json::to_string(&batch).unwrap();
    assert!(!serialized.contains("confidential architecture notes"));

    // Valid decryption succeeds.
    let decrypted = decrypt_event_batch(&key1, &batch).unwrap();
    assert_eq!(decrypted, vec![ev.clone()]);

    // Wrong key fails with KeyMismatch.
    assert!(matches!(
        decrypt_event_batch(&key2, &batch),
        Err(SyncError::KeyMismatch { .. })
    ));

    // Tampering with AAD (`batch_id` or `mesh_id`) MUST fail even if batch_blake3 is recomputed!
    let mut tampered_aad = batch.clone();
    tampered_aad.batch_id = "batch-evil".to_string();
    tampered_aad.batch_blake3 = tampered_aad.compute_batch_blake3();
    assert!(matches!(
        decrypt_event_batch(&key1, &tampered_aad),
        Err(SyncError::Crypto(_))
    ));

    let mut tampered_mesh = batch.clone();
    tampered_mesh.mesh_id = MeshId::new("kmesh_other");
    tampered_mesh.batch_blake3 = tampered_mesh.compute_batch_blake3();
    assert!(matches!(
        decrypt_event_batch(&key1, &tampered_mesh),
        Err(SyncError::Crypto(_))
    ));

    // EncryptedBlob round-trip + tamper rejection.
    let secret_blob = vec![0xABu8; 70 * 1024];
    let enc_blob = encrypt_blob(&key1, &mesh, &secret_blob).unwrap();
    let dec_blob = decrypt_blob(&key1, &enc_blob).unwrap();
    assert_eq!(dec_blob, secret_blob);

    let mut bad_blob = enc_blob.clone();
    bad_blob.ciphertext[0] ^= 0xFF;
    assert!(decrypt_blob(&key1, &bad_blob).is_err());

    // KeyRing supports historical decryption after rotating to key2.
    let mut ring = KeyRing::new(key1);
    ring.rotate_to(key2);
    assert_eq!(ring.decrypt_event_batch(&batch).unwrap(), vec![ev]);
    assert_eq!(ring.decrypt_blob(&enc_blob).unwrap(), secret_blob);
}

// ============================================================================
// Unit Tests: InMemoryMailbox & FolderMailbox
// ============================================================================

#[tokio::test]
async fn in_memory_and_folder_mailboxes_roundtrip_events_blobs_and_leases() {
    let tmp = TempDir::new().unwrap();
    let mailboxes: Vec<Box<dyn SyncMailbox>> = vec![
        Box::new(InMemoryMailbox::new("mem-0")),
        Box::new(FolderMailbox::open("folder-1", tmp.path().join("icloud-sync")).unwrap()),
    ];

    let mesh = MeshId::new("kmesh_mb");
    let key = DataEpochKey::generate();
    let node_a = NodeId::new("node-a");
    let node_b = NodeId::new("node-b");

    for mb in mailboxes {
        let mut clk = HybridLogicalClock::new(node_a.clone());
        let ev = SyncEvent::new(
            mesh.clone(),
            node_a.clone(),
            1,
            clk.tick(1000),
            vec![],
            "thr_mb",
            Some(1),
            vec![],
            EventPayload::MessageAppended {
                thread_id: "thr_mb".into(),
                message_id: "m1".into(),
                role: "user".into(),
                content_inline: Some("hello mailbox".into()),
                content_blob: None,
                turn_index: 1,
            },
        )
        .unwrap();

        let batch =
            encrypt_event_batch(&key, &mesh, "mb-b1", &node_a, std::slice::from_ref(&ev)).unwrap();
        mb.push_events(batch.clone()).await.unwrap();
        // Idempotent re-push.
        mb.push_events(batch).await.unwrap();

        let pulled = mb.pull_events(&VectorFrontier::new(), 10).await.unwrap();
        assert_eq!(pulled.len(), 1);
        assert_eq!(decrypt_event_batch(&key, &pulled[0]).unwrap(), vec![ev]);

        // Blob round-trip.
        let enc_blob = encrypt_blob(&key, &mesh, b"binary payload").unwrap();
        let h = enc_blob.blob_hash;
        mb.put_blob(enc_blob).await.unwrap();
        let got_blob = mb.get_blob(&h).await.unwrap().unwrap();
        assert_eq!(decrypt_blob(&key, &got_blob).unwrap(), b"binary payload");

        // Lease initial acquire + takeover epoch 1 -> 2 + stale conflict.
        let l1 = LeaseCoordinator::acquire_initial(mb.as_ref(), "thr_mb", &node_a, None)
            .await
            .unwrap();
        assert_eq!(l1.lease_epoch, 1);

        let takeover = LeaseCoordinator::take_over_locally(
            mb.as_ref(),
            "thr_mb",
            &node_b,
            Some("deadbeef".into()),
        )
        .await
        .unwrap();
        assert_eq!(takeover.lease.lease_epoch, 2);
        assert_eq!(takeover.lease.holder_node_id, node_b);

        // Stale CAS expecting epoch 1 must conflict!
        let stale_req = LeaseCasRequest {
            thread_id: "thr_mb".into(),
            expected_epoch: Some(1),
            expected_holder: Some(node_a.clone()),
            proposed: SingleWriterLease::new("thr_mb", node_a.clone(), 2, None),
        };
        assert!(matches!(
            mb.cas_lease(stale_req).await.unwrap(),
            LeaseCasOutcome::Conflict { .. }
        ));
    }
}

// ============================================================================
// MANDATORY VERIFICATION 1: Zero-Server 2-PC Offline Handoff E2E
// ============================================================================

#[tokio::test]
async fn e2e_zero_server_2pc_offline_handoff_via_git_ref_mailbox() {
    let tmp = TempDir::new().unwrap();
    let (bare_code, repo_a, repo_b) = init_code_remote_with_seed(tmp.path());

    // Dedicated private Git sync mailbox remote (completely separate from code remote!).
    let bare_sync = tmp.path().join("sync-mailbox-remote.git");
    init_bare_repo(&bare_sync);

    let mesh_id = MeshId::new("kmesh_personal_001");
    let data_key = DataEpochKey::generate();
    let node_a = NodeId::new("macbook-pro-a");
    let node_b = NodeId::new("windows-workstation-b");
    let thread_id = "thr_0193handoff";
    let project_key = ProjectKey::from_git_remote("https://git.example.com/dev/keel.git").unwrap();

    // ------------------------------------------------------------------------
    // PHASE 1: Node A makes staged + unstaged + untracked + secret + oversized edits
    // ------------------------------------------------------------------------
    // 1a. Staged modification + further unstaged modification on SAME file (`MM src/app.rs`).
    fs::write(
        repo_a.join("src/app.rs"),
        "pub fn version() -> &'static str {\n    \"v1_staged\"\n}\n",
    )
    .unwrap();
    run_git(&repo_a, &["add", "src/app.rs"]);
    fs::write(
        repo_a.join("src/app.rs"),
        "pub fn version() -> &'static str {\n    \"v2_unstaged_on_top\"\n}\n",
    )
    .unwrap();

    // 1b. Newly created & staged file (`A  staged_new.rs`).
    fs::write(repo_a.join("staged_new.rs"), "pub const NEW_STAGED: u32 = 42;\n").unwrap();
    run_git(&repo_a, &["add", "staged_new.rs"]);

    // 1c. Staged deletion (`D  old_file.txt`).
    run_git(&repo_a, &["rm", "old_file.txt"]);

    // 1d. Unstaged modification on tracked file (` M README.md`).
    fs::write(repo_a.join("README.md"), "# Keel Demo\nupdated unstaged readme\n").unwrap();

    // 1e. Untracked file (`?? notes/scratch.txt`).
    fs::create_dir_all(repo_a.join("notes")).unwrap();
    fs::write(repo_a.join("notes/scratch.txt"), "untracked research notes\n").unwrap();

    // 1f. Secret files (BOTH untracked AND accidentally staged!) + oversized (> 5 MiB) file.
    fs::write(repo_a.join(".env"), "API_SECRET=sk-never-leak-this-secret\n").unwrap();
    fs::write(repo_a.join(".env.local"), "LOCAL_SECRET=topsecret\n").unwrap();
    fs::write(repo_a.join(".env.staging"), "STAGING_SECRET=also-never-leak\n").unwrap();
    run_git(&repo_a, &["add", ".env.staging"]); // Accidentally staged secret!
    let pem_header = ["-----", "BEGIN ", "PRIVATE ", "KEY-----\n"].concat();
    fs::write(repo_a.join("server.pem"), pem_header).unwrap();
    fs::write(repo_a.join("id_ed25519"), "OPENSSH PRIVATE KEY\n").unwrap();
    fs::write(repo_a.join("deploy.private.json"), "{\"priv\":true}\n").unwrap();
    fs::write(repo_a.join("huge_dump.bin"), vec![0x5Au8; 5 * 1024 * 1024 + 1024]).unwrap();

    // Snapshot Node A's real `.git/index`, `HEAD`, `main`, and `git status` BEFORE Shadow WIP!
    let index_before = fs::read(repo_a.join(".git/index")).unwrap();
    let head_before = run_git(&repo_a, &["rev-parse", "HEAD"]);
    let main_before = run_git(&repo_a, &["rev-parse", "refs/heads/main"]);
    let status_before = run_git(&repo_a, &["status", "--porcelain=v1"]);

    // Capture 2-Tree Shadow WIP snapshot on Node A.
    let engine = ShadowWipEngine::new(ShadowWipConfig::default());
    let snap_a = engine
        .snapshot(&repo_a, thread_id, 1, &node_a)
        .expect("shadow WIP snapshot on Node A should succeed");

    // VERIFY ZERO POLLUTION of Node A's index, HEAD, main branch, and working tree!
    assert_eq!(
        fs::read(repo_a.join(".git/index")).unwrap(),
        index_before,
        "ShadowWipEngine MUST NOT touch user's real .git/index!"
    );
    assert_eq!(run_git(&repo_a, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(run_git(&repo_a, &["rev-parse", "refs/heads/main"]), main_before);
    assert_eq!(run_git(&repo_a, &["status", "--porcelain=v1"]), status_before);

    // VERIFY explicit skipped_files reporting for every secret and oversized file!
    let skipped_by_path: std::collections::BTreeMap<&str, &SkipReason> = snap_a
        .skipped_files
        .iter()
        .map(|s| (s.path.as_str(), &s.reason))
        .collect();
    assert_eq!(skipped_by_path.get(".env"), Some(&&SkipReason::SecretGuard));
    assert_eq!(
        skipped_by_path.get(".env.local"),
        Some(&&SkipReason::SecretGuard)
    );
    assert_eq!(
        skipped_by_path.get(".env.staging"),
        Some(&&SkipReason::SecretGuard)
    );
    assert_eq!(
        skipped_by_path.get("server.pem"),
        Some(&&SkipReason::SecretGuard)
    );
    assert_eq!(
        skipped_by_path.get("id_ed25519"),
        Some(&&SkipReason::SecretGuard)
    );
    assert_eq!(
        skipped_by_path.get("deploy.private.json"),
        Some(&&SkipReason::SecretGuard)
    );
    assert_eq!(
        skipped_by_path.get("huge_dump.bin"),
        Some(&&SkipReason::SizeLimit)
    );

    // VERIFY zero secret files exist in BOTH the WIP tree AND the staged Parent-2 tree!
    let wip_tree_files = run_git(&repo_a, &["ls-tree", "-r", "--name-only", &snap_a.wip_commit_oid]);
    let staged_tree_files = run_git(
        &repo_a,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            snap_a.staged_commit_oid.as_deref().unwrap(),
        ],
    );
    for forbidden in [
        ".env",
        ".env.local",
        ".env.staging",
        "server.pem",
        "id_ed25519",
        "deploy.private.json",
        "huge_dump.bin",
    ] {
        assert!(!wip_tree_files.lines().any(|l| l == forbidden), "WIP tree leaked {forbidden}");
        assert!(
            !staged_tree_files.lines().any(|l| l == forbidden),
            "Staged tree leaked {forbidden}"
        );
    }

    // Push hidden WIP ref `refs/keel/wip/<thread_id>` to code remote (main untouched!).
    engine.push_ref(&repo_a, "origin", &snap_a.ref_name).unwrap();
    assert_eq!(
        run_git(&bare_code, &["rev-parse", "refs/heads/main"]),
        main_before
    );

    // Node A opens GitRefMailbox, acquires epoch-1 lease, offloads a >= 64 KiB blob,
    // encrypts SyncEvents, pushes everything, and gracefully releases lease before going offline.
    {
        let mailbox_a = GitRefMailbox::open(
            "git-sync-a",
            bare_sync.to_str().unwrap(),
            tmp.path().join("node-a-mailbox.git"),
        )
        .await
        .unwrap();

        let lease_1 = LeaseCoordinator::acquire_initial(
            &mailbox_a,
            thread_id,
            &node_a,
            Some(snap_a.wip_commit_oid.clone()),
        )
        .await
        .unwrap();
        assert_eq!(lease_1.lease_epoch, 1);

        // Offload a >= 64 KiB pasted screenshot/log blob and push encrypted to GitRefMailbox.
        let mut blob_store_a = ContentAddressedBlobStore::open(
            tmp.path().join("node-a-blobs"),
            BlobStoreConfig::with_quota(1024 * 1024),
        )
        .unwrap();
        let big_artifact = "LOG_LINE: deterministic benchmark output\n".repeat(2000); // > 80 KiB
        assert!(big_artifact.len() >= BLOB_OFFLOAD_THRESHOLD_BYTES);
        let (inline, maybe_blob_ref) = blob_store_a
            .maybe_offload_text(&big_artifact, "text/plain", true)
            .unwrap();
        assert!(inline.is_none());
        let artifact_blob_ref = maybe_blob_ref.unwrap();
        assert!(artifact_blob_ref.uri().starts_with("keel-blob://blake3/"));

        let enc_blob = encrypt_blob(&data_key, &mesh_id, big_artifact.as_bytes()).unwrap();
        mailbox_a.put_blob(enc_blob).await.unwrap();
        blob_store_a
            .mark_outbox_synced(&artifact_blob_ref.hash)
            .unwrap();

        // Build causal SyncEvent stream on Node A.
        let mut clk_a = HybridLogicalClock::new(node_a.clone());
        let mut log_a = SyncEventLog::new();

        let ev1 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            1,
            clk_a.tick(1_700_000_000_000),
            vec![],
            thread_id,
            Some(1),
            vec![],
            EventPayload::ThreadCreated {
                thread_id: thread_id.into(),
                project_key: project_key.clone(),
                slug: "offline-handoff-demo".into(),
                title: Some("Zero-server offline handoff".into()),
                parent_thread_id: None,
                branch_name: Some("main".into()),
                swarm_goal: Some("Implement clean 2-tree WIP handoff".into()),
            },
        )
        .unwrap();
        log_a.append(ev1.clone()).unwrap();

        let ev2 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            2,
            clk_a.tick(1_700_000_001_000),
            vec![ev1.event_id],
            thread_id,
            Some(1),
            vec![],
            EventPayload::MessageAppended {
                thread_id: thread_id.into(),
                message_id: "msg-1".into(),
                role: "user".into(),
                content_inline: Some("Update src/app.rs and prepare handoff to Windows PC.".into()),
                content_blob: None,
                turn_index: 1,
            },
        )
        .unwrap();
        log_a.append(ev2.clone()).unwrap();

        let ev3 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            3,
            clk_a.tick(1_700_000_002_000),
            vec![ev2.event_id],
            thread_id,
            Some(1),
            vec![artifact_blob_ref.clone()],
            EventPayload::ToolSummary {
                thread_id: thread_id.into(),
                call_id: "call-cargo-test".into(),
                tool_name: "cargo_test".into(),
                status: "ok".into(),
                summary_inline: "All 12 local checks passed before lid close.".into(),
                output_blob: Some(artifact_blob_ref.clone()),
                duration_ms: Some(1420),
            },
        )
        .unwrap();
        log_a.append(ev3.clone()).unwrap();

        let ev4 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            4,
            clk_a.tick(1_700_000_003_000),
            vec![ev3.event_id],
            thread_id,
            Some(1),
            vec![],
            EventPayload::DecisionResolved {
                thread_id: thread_id.into(),
                decision_id: "dec-crypto".into(),
                option_id: "xchacha20poly1305".into(),
                rationale: Some("Pure Rust, 192-bit nonce".into()),
                resolved_by_node: node_a.clone(),
            },
        )
        .unwrap();
        log_a.append(ev4.clone()).unwrap();

        let ev5 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            5,
            clk_a.tick(1_700_000_004_000),
            vec![ev4.event_id],
            thread_id,
            Some(1),
            vec![],
            EventPayload::InlineNoteAdded {
                thread_id: thread_id.into(),
                note_id: "note-1".into(),
                file_path: Some("src/app.rs".into()),
                line: Some(2),
                body: "Double check version string before tagging release.".into(),
                dispatched: false,
            },
        )
        .unwrap();
        log_a.append(ev5.clone()).unwrap();

        let ev6 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            6,
            clk_a.tick(1_700_000_005_000),
            vec![ev5.event_id],
            thread_id,
            Some(1),
            vec![],
            EventPayload::WipCheckpoint {
                thread_id: thread_id.into(),
                lease_epoch: 1,
                base_commit_oid: snap_a.base_commit_oid.clone(),
                wip_commit_oid: snap_a.wip_commit_oid.clone(),
                staged_tree_oid: snap_a.staged_tree_oid.clone(),
                diff_stat: snap_a.diff_stat.clone(),
                skipped_files: snap_a.skipped_files.clone(),
            },
        )
        .unwrap();
        log_a.append(ev6.clone()).unwrap();

        let released = LeaseCoordinator::release_lease(
            &mailbox_a,
            &lease_1,
            Some(snap_a.wip_commit_oid.clone()),
        )
        .await
        .unwrap();
        assert!(released.released);

        let ev7 = SyncEvent::new(
            mesh_id.clone(),
            node_a.clone(),
            7,
            clk_a.tick(1_700_000_006_000),
            vec![ev6.event_id],
            thread_id,
            Some(1),
            vec![],
            EventPayload::LeaseReleased {
                thread_id: thread_id.into(),
                holder_node_id: node_a.clone(),
                lease_epoch: 1,
                final_wip_oid: Some(snap_a.wip_commit_oid.clone()),
                handoff_to: None,
            },
        )
        .unwrap();
        log_a.append(ev7).unwrap();

        let ordered = log_a.ordered_events().unwrap();
        let enc_batch =
            encrypt_event_batch(&data_key, &mesh_id, "node-a-batch-1", &node_a, &ordered).unwrap();
        mailbox_a.push_events(enc_batch).await.unwrap();
    }
    // Node A is now completely offline / dropped!

    // ------------------------------------------------------------------------
    // PHASE 2: Node B cold-starts, pulls & decrypts events + blob, CAS takes over
    // lease (epoch 1 -> 2), materializes exact 2-Tree WIP, builds <= 32 KiB pack!
    // ------------------------------------------------------------------------
    let mailbox_b = GitRefMailbox::open(
        "git-sync-b",
        bare_sync.to_str().unwrap(),
        tmp.path().join("node-b-mailbox.git"),
    )
    .await
    .unwrap();

    // Pull & decrypt encrypted event batches from hidden `refs/keel/events/*`.
    let pulled_batches = mailbox_b
        .pull_events(&VectorFrontier::new(), 100)
        .await
        .unwrap();
    assert_eq!(pulled_batches.len(), 1);

    let mut log_b = SyncEventLog::new();
    for batch in &pulled_batches {
        let events = decrypt_event_batch(&data_key, batch).unwrap();
        log_b.merge(events).unwrap();
    }
    assert_eq!(log_b.len(), 7);

    // Pull & decrypt the >= 64 KiB offloaded blob referenced in ToolSummary!
    let ordered_b = log_b.ordered_events().unwrap();
    let blob_ref_on_b = ordered_b
        .iter()
        .find_map(|ev| ev.blob_refs.first().cloned())
        .expect("offloaded blob ref should be present in synced events");
    let enc_blob_b = mailbox_b
        .get_blob(&blob_ref_on_b.hash)
        .await
        .unwrap()
        .expect("blob should exist in GitRefMailbox");
    let dec_blob_b = decrypt_blob(&data_key, &enc_blob_b).unwrap();
    assert!(dec_blob_b.len() >= BLOB_OFFLOAD_THRESHOLD_BYTES);

    // CAS takeover on Node B via `git push --force-with-lease` (epoch 1 -> 2)!
    let takeover = LeaseCoordinator::take_over_locally(&mailbox_b, thread_id, &node_b, None)
        .await
        .unwrap();
    assert_eq!(takeover.previous.as_ref().unwrap().lease_epoch, 1);
    assert_eq!(takeover.lease.lease_epoch, 2);
    assert_eq!(takeover.lease.holder_node_id, node_b);
    assert!(!takeover.lease.released);

    // Stale epoch-1 fencing token MUST be rejected by epoch-2 lease!
    let stale_err = takeover
        .lease
        .verify_fencing(1, &takeover.previous.as_ref().unwrap().fencing_token)
        .unwrap_err();
    assert!(matches!(stale_err, SyncError::LeaseFenced { .. }));

    // Stale CAS attempt expecting epoch 1 against bare Git remote MUST fail!
    let stale_cas = mailbox_b
        .cas_lease(LeaseCasRequest {
            thread_id: thread_id.into(),
            expected_epoch: Some(1),
            expected_holder: Some(node_a.clone()),
            proposed: SingleWriterLease::new(thread_id, node_a.clone(), 2, None),
        })
        .await
        .unwrap();
    assert!(matches!(stale_cas, LeaseCasOutcome::Conflict { .. }));

    // Fetch hidden WIP ref into Repo B and materialize into an isolated worktree!
    let wip_ref = wip_ref_name(thread_id);
    engine.fetch_ref(&repo_b, "origin", &wip_ref).unwrap();

    let wt_b = tmp.path().join("node-b-worktree-handoff");
    let hydrated = engine
        .materialize_wip(&repo_b, &wip_ref, &wt_b)
        .expect("materialize_wip on Node B should succeed");
    assert!(hydrated.staged_restored);

    // VERIFY dirty worktree guard refuses to clobber existing non-empty directory!
    let guard_err = engine.materialize_wip(&repo_b, &wip_ref, &wt_b).unwrap_err();
    assert!(matches!(guard_err, SyncError::DirtyWorktreeGuard { .. }));

    // VERIFY 100% EXACT staged + unstaged + untracked + deleted restoration on Node B!
    let status_b = run_git(&wt_b, &["status", "--porcelain=v1", "--untracked-files=all"]);
    assert!(
        status_b.lines().any(|l| l == "MM src/app.rs"),
        "expected `MM src/app.rs`, got:\n{status_b}"
    );
    assert!(
        status_b.lines().any(|l| l == "A  staged_new.rs"),
        "expected `A  staged_new.rs`, got:\n{status_b}"
    );
    assert!(
        status_b.lines().any(|l| l == "D  old_file.txt"),
        "expected `D  old_file.txt`, got:\n{status_b}"
    );
    assert!(
        status_b.lines().any(|l| l == " M README.md"),
        "expected ` M README.md`, got:\n{status_b}"
    );
    assert!(
        status_b.lines().any(|l| l == "?? notes/scratch.txt"),
        "expected `?? notes/scratch.txt`, got:\n{status_b}"
    );

    // Exact content verification of BOTH index (staged) and working tree (unstaged) for `src/app.rs`!
    let staged_app_b = run_git(&wt_b, &["show", ":src/app.rs"]);
    let unstaged_app_b = fs::read_to_string(wt_b.join("src/app.rs")).unwrap();
    assert!(staged_app_b.contains("v1_staged"));
    assert!(unstaged_app_b.contains("v2_unstaged_on_top"));
    assert_eq!(
        fs::read_to_string(wt_b.join("staged_new.rs")).unwrap(),
        "pub const NEW_STAGED: u32 = 42;\n"
    );
    assert!(!wt_b.join("old_file.txt").exists());
    assert_eq!(
        fs::read_to_string(wt_b.join("README.md")).unwrap(),
        "# Keel Demo\nupdated unstaged readme\n"
    );
    assert_eq!(
        fs::read_to_string(wt_b.join("notes/scratch.txt")).unwrap(),
        "untracked research notes\n"
    );

    // VERIFY 100% ZERO LEAKAGE of secrets and oversized files into Node B's worktree!
    for forbidden in [
        ".env",
        ".env.local",
        ".env.staging",
        "server.pem",
        "id_ed25519",
        "deploy.private.json",
        "huge_dump.bin",
    ] {
        assert!(
            !wt_b.join(forbidden).exists(),
            "FORBIDDEN FILE LEAKED TO NODE B: {forbidden}"
        );
    }

    // Build deterministic <= 32 KiB ContextRehydrationPack on Node B!
    let pack = RehydrationPackBuilder::from_event_log(
        &log_b,
        thread_id,
        project_key.clone(),
        true,
        vec![
            MemorySnippet {
                memory_id: "mem-same".into(),
                project_key: Some(project_key.clone()),
                tier: "L2".into(),
                content: "Keep all crates pure Rust with zero OpenSSL.".into(),
            },
            MemorySnippet {
                memory_id: "mem-other-project".into(),
                project_key: Some(ProjectKey::from_git_remote("https://github.com/other/secret.git").unwrap()),
                tier: "L2".into(),
                content: "OTHER_PROJECT_SECRET_MUST_BE_FIREWALLED".into(),
            },
        ],
    )
    .unwrap();

    assert!(pack.byte_len() <= MAX_REHYDRATION_PACK_BYTES);
    assert!(pack.estimated_tokens() <= MAX_REHYDRATION_TOKENS);
    let md = pack.render_markdown();
    assert!(md.contains("## 1. Thread Identity"));
    assert!(md.contains("## 2. Rolling Summary"));
    assert!(md.contains("## 3. Resolved Decisions & Pending Notes"));
    assert!(md.contains("## 4. Recent Verbatim Turns"));
    assert!(md.contains("## 5. Workspace Snapshot & Diff Stat"));
    assert!(md.contains("## 6. Relevant Memory Snippets"));
    assert!(md.contains("xchacha20poly1305"));
    assert!(md.contains(".env"));
    assert!(md.contains("Keep all crates pure Rust"));
    assert!(!md.contains("OTHER_PROJECT_SECRET_MUST_BE_FIREWALLED"));
}

// ============================================================================
// MANDATORY VERIFICATION 2: Split-Brain Non-Destructive Preservation
// ============================================================================

#[tokio::test]
async fn e2e_split_brain_non_destructive_diverged_ref_preservation() {
    let tmp = TempDir::new().unwrap();
    let (_bare_code, repo_a, repo_b) = init_code_remote_with_seed(tmp.path());

    let node_a = NodeId::new("node-alpha");
    let node_b = NodeId::new("node-beta");
    let thread_id = "thr_splitbrain_01";

    // Both nodes go offline and concurrently edit the same file + create unique files at epoch 1!
    let lease_a = SingleWriterLease::new(thread_id, node_a.clone(), 1, None);
    let lease_b = SingleWriterLease::new(thread_id, node_b.clone(), 1, None);

    fs::write(
        repo_a.join("src/app.rs"),
        "pub fn version() -> &'static str {\n    \"offline_edit_A\"\n}\n",
    )
    .unwrap();
    fs::write(repo_a.join("node_a_work.txt"), "precious work from node A\n").unwrap();

    fs::write(
        repo_b.join("src/app.rs"),
        "pub fn version() -> &'static str {\n    \"offline_edit_B\"\n}\n",
    )
    .unwrap();
    fs::write(repo_b.join("node_b_work.txt"), "precious work from node B\n").unwrap();

    // Deterministic split-brain evaluation: same epoch 1 -> `node-beta` > `node-alpha` wins.
    match evaluate_fencing(&lease_a, &lease_b) {
        FencingEvaluation::SplitBrain {
            winner,
            loser,
            local_won,
        } => {
            assert_eq!(winner.holder_node_id, node_b);
            assert_eq!(loser.holder_node_id, node_a);
            assert!(!local_won);
        }
        other => panic!("expected SplitBrain, got {other:?}"),
    }

    let engine = ShadowWipEngine::default();

    // Winner (Node B) snapshots to canonical WIP ref and pushes to remote.
    let snap_b = engine.snapshot(&repo_b, thread_id, 1, &node_b).unwrap();
    engine.push_ref(&repo_b, "origin", &snap_b.ref_name).unwrap();

    // Loser (Node A) resolves split-brain NON-DESTRUCTIVELY -> captures its edits into
    // `refs/keel/diverged/<thread_id>/<node_id>` and pushes to remote WITHOUT wiping Repo A!
    let res_a = LeaseCoordinator::resolve_split_brain_non_destructive(
        &repo_a,
        &lease_a,
        &lease_b,
        &engine,
        Some("origin"),
    )
    .unwrap();

    let expected_div_ref = diverged_ref_name(thread_id, &node_a);
    assert_eq!(expected_div_ref, "refs/keel/diverged/thr_splitbrain_01/node-alpha");
    assert!(!res_a.local_won);
    assert_eq!(res_a.winner.holder_node_id, node_b);
    assert_eq!(res_a.diverged_ref.as_deref(), Some(expected_div_ref.as_str()));
    assert!(res_a.diverged_commit_oid.is_some());

    // ASSERT Repo A's local uncommitted files were NEVER destroyed by git reset --hard!
    assert_eq!(
        fs::read_to_string(repo_a.join("node_a_work.txt")).unwrap(),
        "precious work from node A\n"
    );
    assert!(fs::read_to_string(repo_a.join("src/app.rs"))
        .unwrap()
        .contains("offline_edit_A"));

    // Now on Node B, fetch Node A's diverged ref and verify BOTH sides can be materialized
    // side-by-side with 0 BYTES LOST!
    engine.fetch_ref(&repo_b, "origin", &expected_div_ref).unwrap();

    let wt_winner = tmp.path().join("inspect-winner-b");
    let wt_diverged = tmp.path().join("inspect-diverged-a");
    engine
        .materialize_wip(&repo_b, &snap_b.ref_name, &wt_winner)
        .unwrap();
    engine
        .materialize_wip(&repo_b, &expected_div_ref, &wt_diverged)
        .unwrap();

    assert!(fs::read_to_string(wt_winner.join("src/app.rs"))
        .unwrap()
        .contains("offline_edit_B"));
    assert_eq!(
        fs::read_to_string(wt_winner.join("node_b_work.txt")).unwrap(),
        "precious work from node B\n"
    );

    assert!(fs::read_to_string(wt_diverged.join("src/app.rs"))
        .unwrap()
        .contains("offline_edit_A"));
    assert_eq!(
        fs::read_to_string(wt_diverged.join("node_a_work.txt")).unwrap(),
        "precious work from node A\n"
    );
}

// ============================================================================
// MANDATORY VERIFICATION 3: Blob LRU Quota Safety (>150% write, <=75% steady,
//                           100% preservation of outbox_pending blobs)
// ============================================================================

#[test]
fn blob_store_lru_eviction_respects_quota_and_never_evicts_outbox_pending() {
    let tmp = TempDir::new().unwrap();
    let quota_bytes = 200_000u64; // 200 KB quota -> 75% ceiling = 150,000 bytes
    let mut store =
        ContentAddressedBlobStore::open(tmp.path().join("blob-cache"), BlobStoreConfig::with_quota(quota_bytes))
            .unwrap();

    // 1. Write 6 `outbox_pending` blobs = 60,000 bytes (30% of quota).
    let mut pending_hashes = Vec::new();
    for i in 0u8..6 {
        let mut payload = vec![0xA0u8.wrapping_add(i); 10_000];
        payload[0] = i;
        let bref = store.put(&payload, "application/octet-stream", true).unwrap();
        assert!(store.is_outbox_pending(&bref.hash));
        pending_hashes.push((bref.hash, payload));
    }

    // 2. Write 30 clean blobs = 300,000 bytes (150% of quota alone; 180% total written!).
    let mut clean_hashes = Vec::new();
    for i in 0u8..30 {
        let mut payload = vec![0x10u8.wrapping_add(i); 10_000];
        payload[0] = i;
        payload[1] = 0xCC;
        let bref = store.put(&payload, "application/octet-stream", false).unwrap();
        clean_hashes.push(bref.hash);

        // Keep clean blob #25 hot by reading it right after inserting #27 to verify LRU behavior.
        if i == 27 {
            let hot = store.get(&clean_hashes[25]).unwrap();
            assert!(hot.is_some());
        }
    }

    let stats = store.stats();
    let max_allowed_75_pct = (quota_bytes * 75) / 100;
    assert!(
        stats.total_bytes <= max_allowed_75_pct,
        "expected total_bytes ({}) <= 75% of quota ({max_allowed_75_pct})",
        stats.total_bytes
    );
    assert_eq!(stats.outbox_pending_count, 6);

    // VERIFY 100% of `outbox_pending` blobs survived intact!
    for (hash, expected_bytes) in &pending_hashes {
        assert!(
            store.contains(hash),
            "outbox_pending blob {} MUST NEVER be evicted!",
            hash
        );
        let actual = store.get(hash).unwrap().unwrap();
        assert_eq!(&actual, expected_bytes);
    }

    // VERIFY old clean blobs were evicted while the newest clean blob survived!
    assert!(!store.contains(&clean_hashes[0]), "oldest clean blob should have been evicted");
    assert!(!store.contains(&clean_hashes[1]), "second oldest clean blob should have been evicted");
    assert!(store.contains(&clean_hashes[29]), "most recently written clean blob should survive");

    // VERIFY persistence across restart keeps outbox_pending pins intact!
    drop(store);
    let mut reopened = ContentAddressedBlobStore::open(
        tmp.path().join("blob-cache"),
        BlobStoreConfig::with_quota(quota_bytes),
    )
    .unwrap();
    assert_eq!(reopened.stats().outbox_pending_count, 6);
    for (hash, _) in &pending_hashes {
        assert!(reopened.is_outbox_pending(hash));
        assert!(reopened.get(hash).unwrap().is_some());
    }

    // Marking synced allows clean LRU management later.
    reopened.mark_outbox_synced(&pending_hashes[0].0).unwrap();
    assert!(!reopened.is_outbox_pending(&pending_hashes[0].0));
}

// ============================================================================
// MANDATORY VERIFICATION 4: Rehydration Hard Cap on 100-Turn Huge Conversation
// ============================================================================

#[test]
fn rehydration_pack_100_turn_huge_conversation_compresses_deterministically_under_32kib() {
    let project_key = ProjectKey::from_git_remote("https://git.example.com/dev/keel.git").unwrap();
    let other_project = ProjectKey::from_git_remote("https://github.com/other/repo.git").unwrap();

    let mut input = RehydrationInput::new(ThreadIdentitySection {
        thread_id: "thr_huge_100".into(),
        slug: "massive-refactor".into(),
        project_key: project_key.clone(),
        title: Some("100-turn cross-platform architecture migration".into()),
        branch_name: Some("feat/m2-sync".into()),
        pr_url: Some("https://git.example.com/dev/keel/pulls/88".into()),
        swarm_goal: Some("Compress giant history cleanly under 32 KiB / 8K tokens".into()),
    });
    input.firewall = true;

    // 100 massive turns (~8 KiB message + two 16 KiB tool outputs each = ~4 MB raw input!).
    for i in 1u64..=100 {
        let huge_msg = format!(
            "Turn {i}: 跨设备上下文压缩测试 — {}",
            "detailed architectural discussion and code analysis ".repeat(160)
        );
        let huge_tool_1 = format!("cargo test output turn {i}: {}", "PASSED test_case_xyz\n".repeat(800));
        let huge_tool_2 = format!("git diff output turn {i}: {}", "+ let x = 中文日志;\n".repeat(800));

        assert!(huge_tool_1.len() > TOOL_OUTPUT_CLAMP_BYTES * 10);
        input.all_turns.push(VerbatimTurn {
            turn_index: i,
            role: if i % 2 == 1 { "user".into() } else { "assistant".into() },
            content: huge_msg,
            tool_outputs: vec![
                ToolOutputItem {
                    call_id: format!("call-{i}-a"),
                    tool_name: "run_tests".into(),
                    status: "ok".into(),
                    output: huge_tool_1,
                },
                ToolOutputItem {
                    call_id: format!("call-{i}-b"),
                    tool_name: "inspect_diff".into(),
                    status: "ok".into(),
                    output: huge_tool_2,
                },
            ],
        });
    }

    for d in 1..=25 {
        input.resolved_decisions.push(ResolvedDecisionItem {
            decision_id: format!("dec-{d:02}"),
            title: format!("Architecture decision #{d} on sync protocol invariants"),
            option_id: "option-a".into(),
            rationale: Some("Selected for deterministic offline convergence ".repeat(6)),
            resolved_by_node: NodeId::new("macbook-admin"),
        });
        input.pending_notes.push(PendingNoteItem {
            note_id: format!("note-{d:02}"),
            file_path: Some(format!("crates/keel-sync/src/file_{d}.rs")),
            line: Some(d * 10),
            body: format!("Review edge case #{d} carefully during takeover. ").repeat(5),
        });
    }

    input.workspace = WorkspaceSnapshotSection {
        base_commit_oid: Some("1111111111111111111111111111111111111111".into()),
        wip_commit_oid: Some("2222222222222222222222222222222222222222".into()),
        diff_stat: (1..=300)
            .map(|i| format!(" crates/keel-sync/src/module_{i:03}.rs | 42 ++++++++++++++++++++--\n"))
            .collect(),
        skipped_files: vec![
            SkippedFile {
                path: ".env".into(),
                reason: SkipReason::SecretGuard,
                size_bytes: Some(256),
            },
            SkippedFile {
                path: "certs/server.key".into(),
                reason: SkipReason::SecretGuard,
                size_bytes: Some(1675),
            },
        ],
    };

    for m in 1..=20 {
        input.memories.push(MemorySnippet {
            memory_id: format!("mem-{m:02}"),
            project_key: if m % 3 == 0 {
                Some(other_project.clone())
            } else {
                Some(project_key.clone())
            },
            tier: "L2".into(),
            content: if m % 3 == 0 {
                format!("FIREWALLED_OTHER_PROJECT_MEMORY_{m}")
            } else {
                format!("Project invariant #{m}: ").repeat(40)
            },
        });
    }

    let pack_1 = RehydrationPackBuilder::build(input.clone());
    let pack_2 = RehydrationPackBuilder::build(input);

    // 100% deterministic output!
    assert_eq!(pack_1, pack_2);
    assert!(pack_1.was_compressed);

    // Strict hard byte cap <= 32 KiB AND <= 8,000 tokens!
    assert!(
        pack_1.byte_len() <= MAX_REHYDRATION_PACK_BYTES,
        "pack byte_len {} exceeded 32 KiB ({MAX_REHYDRATION_PACK_BYTES})",
        pack_1.byte_len()
    );
    assert!(
        pack_1.estimated_tokens() <= MAX_REHYDRATION_TOKENS,
        "pack estimated_tokens {} exceeded 8,000",
        pack_1.estimated_tokens()
    );
    assert_eq!(pack_1.byte_len(), pack_1.render_markdown().len());

    // Every retained tool output MUST be clamped to <= 1 KiB!
    for turn in &pack_1.verbatim_turns {
        for tool in &turn.tool_outputs {
            assert!(
                tool.output.len() <= TOOL_OUTPUT_CLAMP_BYTES,
                "tool output len {} exceeded 1 KiB!",
                tool.output.len()
            );
        }
    }

    // Standalone clamp_tool_output check on multi-byte UTF-8.
    let cjk_tool = "测试输出日志🔥".repeat(500);
    let clamped = clamp_tool_output(&cjk_tool);
    assert!(clamped.len() <= TOOL_OUTPUT_CLAMP_BYTES);
    assert!(clamped.contains("truncated"));

    // All 6 sections present & firewalled cross-project memories strictly excluded!
    let md = pack_1.render_markdown();
    assert!(md.contains("## 1. Thread Identity"));
    assert!(md.contains("## 2. Rolling Summary"));
    assert!(md.contains("## 3. Resolved Decisions & Pending Notes"));
    assert!(md.contains("## 4. Recent Verbatim Turns"));
    assert!(md.contains("## 5. Workspace Snapshot & Diff Stat"));
    assert!(md.contains("## 6. Relevant Memory Snippets"));
    assert!(md.contains(".env"));
    assert!(!md.contains("FIREWALLED_OTHER_PROJECT_MEMORY"));
}

#[test]
fn secret_guardlist_blocks_all_required_patterns_case_insensitively() {
    for blocked in [
        ".env",
        ".ENV",
        ".env.local",
        "apps/web/.env.production",
        "tls/server.key",
        "certs/ca.PEM",
        "bundle.p12",
        "id_rsa",
        "ssh/id_rsa.pub",
        "keys/id_ed25519",
        "keys/id_ed25519_work",
        "config/service.private.json",
        "foo.PRIVATE.txt",
        "vault.kdbx",
        "credentials.json",
        ".keel-worktrees/thr_1/src/main.rs",
    ] {
        assert!(is_secret_guarded(blocked), "expected `{blocked}` to be blocked");
    }

    for allowed in [
        "src/main.rs",
        "README.md",
        "Cargo.toml",
        "docs/environment.md",
        "src/env_parser.rs",
        "src/key_rotation.rs",
        "src/private_helpers.rs",
    ] {
        assert!(!is_secret_guarded(allowed), "expected `{allowed}` to be allowed");
    }
}

#[tokio::test]
async fn git_ref_mailbox_concurrent_cas_race_allows_exactly_one_winner() {
    let tmp = TempDir::new().unwrap();
    let bare_sync = tmp.path().join("race-sync.git");
    init_bare_repo(&bare_sync);

    let mb_a = GitRefMailbox::open(
        "race-a",
        bare_sync.to_str().unwrap(),
        tmp.path().join("race-local-a.git"),
    )
    .await
    .unwrap();
    let mb_b = GitRefMailbox::open(
        "race-b",
        bare_sync.to_str().unwrap(),
        tmp.path().join("race-local-b.git"),
    )
    .await
    .unwrap();

    let node_a = NodeId::new("racer-a");
    let node_b = NodeId::new("racer-b");
    let thread_id = "thr_cas_race";

    // Both nodes race simultaneously to claim epoch 1 on an empty remote ref!
    let req_a = LeaseCasRequest {
        thread_id: thread_id.into(),
        expected_epoch: None,
        expected_holder: None,
        proposed: SingleWriterLease::new(thread_id, node_a.clone(), 1, None),
    };
    let req_b = LeaseCasRequest {
        thread_id: thread_id.into(),
        expected_epoch: None,
        expected_holder: None,
        proposed: SingleWriterLease::new(thread_id, node_b.clone(), 1, None),
    };

    let (res_a, res_b) = tokio::join!(mb_a.cas_lease(req_a), mb_b.cas_lease(req_b));
    let out_a = res_a.unwrap();
    let out_b = res_b.unwrap();

    let accepted_count = [&out_a, &out_b]
        .iter()
        .filter(|o| matches!(o, LeaseCasOutcome::Accepted { .. }))
        .count();
    let conflict_count = [&out_a, &out_b]
        .iter()
        .filter(|o| matches!(o, LeaseCasOutcome::Conflict { .. }))
        .count();

    assert_eq!(accepted_count, 1, "exactly one racer must win CAS: a={out_a:?}, b={out_b:?}");
    assert_eq!(conflict_count, 1, "exactly one racer must receive Conflict: a={out_a:?}, b={out_b:?}");

    // Both nodes now observe the exact same single winning lease!
    let read_a = mb_a.read_lease(thread_id).await.unwrap().unwrap();
    let read_b = mb_b.read_lease(thread_id).await.unwrap().unwrap();
    assert_eq!(read_a, read_b);
    assert_eq!(read_a.lease_epoch, 1);
}

#[test]
fn project_key_from_repo_dir_resolves_remote_and_falls_back_when_local() {
    let tmp = TempDir::new().unwrap();
    let repo_with_remote = tmp.path().join("with-remote");
    fs::create_dir_all(&repo_with_remote).unwrap();
    run_git(&repo_with_remote, &["init", "-b", "main"]);
    run_git(
        &repo_with_remote,
        &["remote", "add", "origin", "git@git.example.com:dev/keel.git"],
    );
    let pk_remote = ProjectKey::from_repo_dir(&repo_with_remote).unwrap();
    assert_eq!(pk_remote.as_str(), "git:git.example.com/dev/keel");

    let repo_local_only = tmp.path().join("local-only");
    fs::create_dir_all(&repo_local_only).unwrap();
    run_git(&repo_local_only, &["init", "-b", "main"]);
    let pk_local = ProjectKey::from_repo_dir(&repo_local_only).unwrap();
    assert!(pk_local.is_local());
    assert_eq!(pk_local, ProjectKey::from_repo_dir(&repo_local_only).unwrap());
}

#[test]
fn shadow_wip_preserves_unstaged_deletion_and_nested_directories() {
    let tmp = TempDir::new().unwrap();
    let (_bare, repo_a, repo_b) = init_code_remote_with_seed(tmp.path());

    // Delete `old_file.txt` in working tree WITHOUT staging (` D old_file.txt`)!
    fs::remove_file(repo_a.join("old_file.txt")).unwrap();

    let engine = ShadowWipEngine::default();
    let snap = engine
        .snapshot(&repo_a, "thr_unstaged_del", 1, &NodeId::new("node-a"))
        .unwrap();
    engine.push_ref(&repo_a, "origin", &snap.ref_name).unwrap();

    engine.fetch_ref(&repo_b, "origin", &snap.ref_name).unwrap();
    let wt_b = tmp.path().join("wt-del");
    engine.materialize_wip(&repo_b, &snap.ref_name, &wt_b).unwrap();

    let status_b = run_git(&wt_b, &["status", "--porcelain=v1"]);
    assert!(
        status_b.lines().any(|l| l == " D old_file.txt"),
        "expected ` D old_file.txt`, got:\n{status_b}"
    );
    assert!(!wt_b.join("old_file.txt").exists());
    // Index still contains old_file.txt (deletion was unstaged!).
    let indexed = run_git(&wt_b, &["show", ":old_file.txt"]);
    assert!(indexed.contains("to be staged-deleted"));
}

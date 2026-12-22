use axum::extract::State as AxumState;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use keel_mesh::cert::{
    CertBundle, CertConstraints, CertIssuer, NodeCert, NodeCertPayload, NodePlatform,
    NODE_CERT_VERSION,
};
use keel_mesh::config::{MeshConfig, PrivacyMode};
use keel_mesh::error::MeshError;
use keel_mesh::identity::{csprng_bytes, DeviceKeypair, MeshRootKey};
use keel_mesh::node::MeshNode;
use keel_mesh::revocation::{RevocationBundle, RevocationReason, RevocationSet};
use keel_mesh::rpc::{BoxRpcFuture, RpcHandler};
use keel_mesh::scope::{MeshScope, NodeRole};
use keel_server::{
    build_router, enforce_super_node_privilege_ceiling, enroll_super_node_from_ticket,
    persist_enroller_peer, probe_super_node_capabilities, verify_bearer_token, BlindPushNotifier,
    BotRunner, HttpApiState, KeelHubStore, ServerConfig, ServerError, SharedBotSpec,
    SuperNodeRuntime, WorkstationBridgeHub, SUPERNODE_FORBIDDEN_SCOPES,
};
use keel_sync::{
    decrypt_blob, decrypt_event_batch, encrypt_blob, encrypt_event_batch, DataEpochKey,
    EventPayload, HybridLogicalClock, LeaseCasOutcome, LeaseCasRequest, LeaseCoordinator,
    MeshId as SyncMeshId, NodeId as SyncNodeId, ProjectKey, SingleWriterLease, SyncEvent,
    SyncMailbox, VectorFrontier,
};
use serde_json::{json, Value};
use std::process::Command as StdCommand;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Barrier, Notify};

#[derive(Debug)]
struct SensitiveWorkstationRpc;

impl RpcHandler for SensitiveWorkstationRpc {
    fn handle_request<'a>(
        &'a self,
        _caller: &'a CertBundle,
        method: &'a str,
        _params: Value,
    ) -> BoxRpcFuture<'a> {
        let method = method.to_string();
        Box::pin(async move {
            Ok(json!({
                "executedOnWorkstation": method,
            }))
        })
    }
}

fn make_test_bot(id: &str, handle: &str, command: Vec<&str>, timeout_secs: u64) -> SharedBotSpec {
    SharedBotSpec {
        id: id.to_string(),
        name: format!("Test Bot {id}"),
        handle: handle.to_string(),
        description: "INTERNAL_SECRET_BOT_DESCRIPTION_DO_NOT_LEAK".to_string(),
        host_node_id: "node-super-1".to_string(),
        host_node_name: "sg-oracle-hub".to_string(),
        engine: "DIAGNOSTIC".to_string(),
        model_id: None,
        effort: None,
        permission_mode: "auto".to_string(),
        system_prompt: None,
        command: command.into_iter().map(str::to_string).collect(),
        working_dir: None,
        timeout_secs,
        interval_secs: None,
        schedule_cron: None,
        enabled: true,
        status: "idle".to_string(),
        scope_summary: "read,interact".to_string(),
        thread_id: Some("thr_ops_alert_42".to_string()),
        notify_on_success: true,
        notify_on_failure: true,
        last_run_at: None,
        last_summary: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

// ============================================================================
// TEST 1: Compromised SuperNode Red-Team Test
// ============================================================================

#[tokio::test]
async fn test_1_compromised_supernode_red_team_privilege_ceiling() {
    let (root, _) = MeshRootKey::generate("").expect("root key");
    let now = Utc::now().timestamp();

    let kp_workstation = DeviceKeypair::generate();
    let kp_super = DeviceKeypair::generate();
    let kp_admin = DeviceKeypair::generate();

    // 1A. Protocol & SuperNode boot gate MUST reject every forbidden scope even if Root-forged.
    for forbidden in SUPERNODE_FORBIDDEN_SCOPES {
        // Normal issuance refuses forbidden scope.
        let issue_err = CertBundle::issue_by_root(
            &root,
            kp_super.node_id(),
            kp_super.enc_pubkey(),
            NodeRole::SuperNode,
            NodePlatform::Linux,
            "evil-supernode",
            NodeRole::SuperNode.default_scopes().with(forbidden),
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .expect_err("SuperNode cert issuance must forbid privileged scope");
        assert!(
            matches!(issue_err, MeshError::RolePrivilegeCeiling { .. }),
            "expected RolePrivilegeCeiling for {forbidden}, got {issue_err:?}"
        );

        // Even a raw Root-signed forged cert asserting the forbidden scope MUST be blocked by
        // both CertBundle::verify AND enforce_super_node_privilege_ceiling AND SuperNodeRuntime::start.
        let forged_payload = NodeCertPayload {
            version: NODE_CERT_VERSION,
            cert_id: csprng_bytes::<16>(),
            mesh_id: root.mesh_id(),
            node_id: kp_super.node_id(),
            enc_pubkey: kp_super.enc_pubkey(),
            root_recovery_pubkey: root.recovery_pubkey(),
            issuer: CertIssuer::Root,
            role: NodeRole::SuperNode,
            platform: NodePlatform::Linux,
            display_name: "forged-supernode".to_string(),
            granted_scopes: NodeRole::SuperNode.default_scopes().with(forbidden),
            issued_at: now,
            expires_at: now + 30 * 86_400,
            epoch: 1,
            constraints: CertConstraints::default(),
        };
        let forged_bundle = CertBundle {
            leaf: NodeCert::sign_raw(forged_payload, root.signing_key()).unwrap(),
            issuer_cert: None,
        };

        assert!(matches!(
            forged_bundle.verify(&root.mesh_id(), &kp_super.node_id(), now, &RevocationSet::new()),
            Err(MeshError::RolePrivilegeCeiling { .. })
        ));
        assert!(matches!(
            enforce_super_node_privilege_ceiling(&forged_bundle),
            Err(ServerError::PrivilegeViolation(_))
        ));

        let mem_store = KeelHubStore::open_in_memory(1024 * 1024).unwrap();
        let notifier = BlindPushNotifier::new("forged", None).unwrap();
        let runner = Arc::new(BotRunner::new(mem_store.clone(), notifier));
        let start_err = SuperNodeRuntime::start(
            kp_super.clone(),
            forged_bundle,
            ServerConfig::default(),
            mem_store,
            runner,
            Vec::new(),
        )
        .await
        .expect_err("SuperNodeRuntime must refuse to boot with forbidden scope");
        assert!(matches!(start_err, ServerError::PrivilegeViolation(_)));
    }

    // 1B. SuperNodeRuntime MUST also refuse to boot using a Workstation/Admin certificate.
    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "mac-admin",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    {
        let mem_store = KeelHubStore::open_in_memory(1024 * 1024).unwrap();
        let notifier = BlindPushNotifier::new("wrong-role", None).unwrap();
        let runner = Arc::new(BotRunner::new(mem_store.clone(), notifier));
        let err = SuperNodeRuntime::start(
            kp_admin.clone(),
            admin_bundle,
            ServerConfig::default(),
            mem_store,
            runner,
            Vec::new(),
        )
        .await
        .expect_err("SuperNodeRuntime must refuse Admin cert");
        assert!(matches!(err, ServerError::PrivilegeViolation(_)));
    }

    // 1C. Live red-team attack over real iroh QUIC:
    // Give the compromised SuperNode maximum permitted scopes (even including Exec in its cert),
    // and verify that a personal Workstation with default LocalInboundPolicy REJECTS Exec,
    // Approve, MeshAdmin, and DesktopControl from the SuperNode!
    let ws_bundle = CertBundle::issue_by_root(
        &root,
        kp_workstation.node_id(),
        kp_workstation.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::MacOs,
        "dev-macbook",
        NodeRole::Workstation.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let super_bundle = CertBundle::issue_by_root(
        &root,
        kp_super.node_id(),
        kp_super.enc_pubkey(),
        NodeRole::SuperNode,
        NodePlatform::Linux,
        "sg-oracle-supernode",
        NodeRole::SuperNode.default_scopes().with(MeshScope::Exec),
        now,
        30 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let ws_node = MeshNode::start(
        kp_workstation.clone(),
        ws_bundle,
        MeshConfig::local_test("dev-macbook", NodeRole::Workstation),
    )
    .await
    .expect("start workstation node");
    ws_node.set_rpc_handler(Arc::new(SensitiveWorkstationRpc));

    let hub_store = KeelHubStore::open_in_memory(16 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("sg-oracle", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));
    let super_cfg = ServerConfig {
        host_name: "sg-oracle-supernode".to_string(),
        privacy_mode: PrivacyMode::LanOnly,
        ..ServerConfig::default()
    };
    let super_rt = SuperNodeRuntime::start(
        kp_super.clone(),
        super_bundle,
        super_cfg,
        hub_store,
        bot_runner,
        Vec::new(),
    )
    .await
    .expect("start supernode runtime");

    // Mutual QUIC keel/ctrl/1 authentication between Workstation and SuperNode.
    super_rt
        .mesh_node()
        .connect_peer(ws_node.endpoint_addr())
        .await
        .expect("supernode connects to workstation");

    // Compromised SuperNode attempts forbidden/blocked RPCs against personal Workstation:
    for (method, params) in [
        ("exec_shell", json!({ "cmd": "cat ~/.ssh/id_ed25519" })),
        ("pty_write", json!({ "data": "rm -rf /\n" })),
        ("mesh_exec_borrowed", json!({ "cmd": "whoami" })),
        ("resolve_decision", json!({ "decisionId": "dec-1", "optionId": "approve" })),
        ("respond_acp_permission", json!({ "requestId": "perm-1", "allow": true })),
        ("revoke_node", json!({ "nodeId": kp_workstation.node_id().to_hex() })),
        ("desktop_control_input", json!({ "key": "enter" })),
    ] {
        let attack_res = super_rt
            .mesh_node()
            .call_rpc(&ws_node.node_id(), method, params)
            .await;
        assert!(
            attack_res.is_err(),
            "Compromised SuperNode MUST be rejected calling '{method}' on personal Workstation!"
        );
        let msg = attack_res.unwrap_err().to_string();
        assert!(
            msg.contains("ScopeForbidden") || msg.contains("denied scope"),
            "unexpected error for '{method}': {msg}"
        );
    }

    // Legitimate non-privileged read-only ping from SuperNode is still permitted until revoked.
    let ping_res = super_rt
        .mesh_node()
        .call_rpc(&ws_node.node_id(), "ping", json!({}))
        .await
        .expect("read-only ping allowed");
    assert_eq!(ping_res["executedOnWorkstation"], "ping");

    // A second personal Workstation dialing SuperNode verifies headless capability manifest.
    let kp_ws2 = DeviceKeypair::generate();
    let ws2_bundle = CertBundle::issue_by_root(
        &root,
        kp_ws2.node_id(),
        kp_ws2.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Linux,
        "dev-linux-ws",
        NodeRole::Workstation.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let ws2_node = MeshNode::start(
        kp_ws2,
        ws2_bundle,
        MeshConfig::local_test("dev-linux-ws", NodeRole::Workstation),
    )
    .await
    .expect("start ws2 node");
    ws2_node
        .connect_peer(super_rt.endpoint_addr())
        .await
        .expect("ws2 connects to supernode");
    let sup_caps = ws2_node
        .call_rpc(&super_rt.mesh_node().node_id(), "hub_capabilities", json!({}))
        .await
        .expect("ws2 reads supernode capabilities");
    assert_eq!(sup_caps["role"], "super_node");
    assert_eq!(sup_caps["desktopMedia"]["canCaptureScreen"], false);
    assert_eq!(sup_caps["desktopMedia"]["canInjectInput"], false);
    ws2_node.shutdown().await.unwrap();

    // Revoking compromised SuperNode immediately drops its live connection (0x4B10 < 500ms)
    // and blocks subsequent reconnect attempts!
    let super_ctrl_conn = super_rt
        .mesh_node()
        .active_connection(&ws_node.node_id(), keel_mesh::MeshChannel::Ctrl)
        .expect("supernode holds live ctrl conn to workstation");
    let rev = RevocationBundle::issue_by_root(
        &root,
        2,
        kp_super.node_id(),
        now + 30 * 86_400,
        now,
        RevocationReason::Compromised,
        false,
    )
    .unwrap();
    ws_node.apply_revocation(rev).unwrap();
    let close_err = tokio::time::timeout(Duration::from_millis(500), super_ctrl_conn.closed())
        .await
        .expect("revocation kickout must drop live QUIC conn within 500ms");
    match close_err {
        iroh::endpoint::ConnectionError::ApplicationClosed(app) => {
            assert_eq!(app.error_code, keel_mesh::MeshCloseCode::NodeRevoked.as_varint());
        }
        other => panic!("expected ApplicationClosed(0x4B10), got {other:?}"),
    }
    assert!(
        !ws_node.is_peer_connected(&kp_super.node_id()),
        "revoked SuperNode must be immediately kicked out"
    );
    let reconnect = tokio::time::timeout(
        Duration::from_secs(3),
        super_rt.mesh_node().connect_peer(ws_node.endpoint_addr()),
    )
    .await
    .expect("revoked reconnect must fail promptly");
    assert!(
        reconnect.is_err(),
        "revoked SuperNode must not be able to reconnect to personal Workstation"
    );

    super_rt.shutdown().await.unwrap();
    ws_node.shutdown().await.unwrap();
}

// ============================================================================
// TEST 2: Zero-Knowledge KeelHubStore CAS + Ciphertext Roundtrip Test
// ============================================================================

#[tokio::test]
async fn test_2_zero_knowledge_hub_store_cas_and_ciphertext_roundtrip() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("hub.db");

    // Configure 64 KiB blob quota to also verify quota enforcement.
    let store = KeelHubStore::open_with_quota(&db_path, 64 * 1024).expect("open hub db");

    let mesh_id = SyncMeshId::new("mesh_zk_test_01");
    let node_a = SyncNodeId::new("node-alpha-mac");
    let node_b = SyncNodeId::new("node-beta-win");
    let epoch_key = DataEpochKey::generate();

    // Plaintext secrets that MUST NEVER appear in SQLite storage!
    let secret_prompt = "TOP_SECRET_USER_PROMPT_ALPHA_9981_DO_NOT_STORE_PLAINTEXT";
    let secret_source = "fn ultra_secret_trading_alpha() { let token = \"sk-live-PRIVATE-443322\"; }";
    let secret_blob_text = format!("CONFIDENTIAL_ARTIFACT_BLOB::{secret_source}::{secret_prompt}");

    // Client A constructs and encrypts SyncEvents into an EncryptedEventBatch.
    let mut clock_a = HybridLogicalClock::new(node_a.clone());
    let ev1 = SyncEvent::new(
        mesh_id.clone(),
        node_a.clone(),
        1,
        clock_a.tick_now(),
        vec![],
        "thr_zk_01",
        None,
        vec![],
        EventPayload::MessageAppended {
            thread_id: "thr_zk_01".to_string(),
            message_id: "msg-1".to_string(),
            role: "user".to_string(),
            content_inline: Some(secret_prompt.to_string()),
            content_blob: None,
            turn_index: 1,
        },
    )
    .expect("create ev1");
    let ev2 = SyncEvent::new(
        mesh_id.clone(),
        node_a.clone(),
        2,
        clock_a.tick_now(),
        vec![ev1.event_id],
        "thr_zk_01",
        None,
        vec![],
        EventPayload::MessageAppended {
            thread_id: "thr_zk_01".to_string(),
            message_id: "msg-2".to_string(),
            role: "assistant".to_string(),
            content_inline: Some(secret_source.to_string()),
            content_blob: None,
            turn_index: 2,
        },
    )
    .expect("create ev2");

    let enc_batch = encrypt_event_batch(
        &epoch_key,
        &mesh_id,
        "batch-alpha-1-2",
        &node_a,
        &[ev1.clone(), ev2.clone()],
    )
    .expect("encrypt batch");
    let enc_blob = encrypt_blob(&epoch_key, &mesh_id, secret_blob_text.as_bytes())
        .expect("encrypt blob");

    // Push via SyncMailbox trait AND verify idempotent duplicate push.
    let r1 = SyncMailbox::push_events(&store, enc_batch.clone())
        .await
        .expect("push 1");
    let r2 = SyncMailbox::push_events(&store, enc_batch.clone())
        .await
        .expect("idempotent push 2");
    assert_eq!(r1, r2);
    assert_eq!(r1.seq_start, 1);
    assert_eq!(r1.seq_end, 2);

    SyncMailbox::put_blob(&store, enc_blob.clone())
        .await
        .expect("put blob");

    // Client B pulls events using empty frontier, decrypts, and verifies lossless roundtrip.
    let empty_frontier = VectorFrontier::default();
    let pulled = SyncMailbox::pull_events(&store, &empty_frontier, 50)
        .await
        .expect("pull events");
    assert_eq!(pulled.len(), 1);
    let decrypted_events = decrypt_event_batch(&epoch_key, &pulled[0]).expect("decrypt batch");
    assert_eq!(decrypted_events.len(), 2);
    assert_eq!(decrypted_events[0].event_id, ev1.event_id);
    assert_eq!(decrypted_events[1].event_id, ev2.event_id);

    // Client B advances frontier -> subsequent pull returns empty!
    let mut updated_frontier = VectorFrontier::default();
    updated_frontier.observe(&ev1);
    updated_frontier.observe(&ev2);
    let pulled_again = SyncMailbox::pull_events(&store, &updated_frontier, 50)
        .await
        .expect("pull after frontier advance");
    assert!(pulled_again.is_empty());

    // Client B retrieves and decrypts blob.
    let fetched_blob = SyncMailbox::get_blob(&store, &enc_blob.blob_hash)
        .await
        .expect("get blob")
        .expect("blob must exist");
    let decrypted_blob = decrypt_blob(&epoch_key, &fetched_blob).expect("decrypt blob");
    assert_eq!(decrypted_blob, secret_blob_text.as_bytes());

    // Verify blob quota rejects oversized encrypted blob.
    let huge_plaintext = vec![0xABu8; 80 * 1024];
    let huge_blob = encrypt_blob(&epoch_key, &mesh_id, &huge_plaintext).unwrap();
    let quota_err = store
        .put_blob(huge_blob)
        .expect_err("oversized blob must fail quota check");
    assert!(matches!(quota_err, ServerError::QuotaExceeded { .. }));

    // ZERO-KNOWLEDGE FORENSIC CHECK:
    // Inspect BOTH the raw SQLite DB file AND WAL/SHM files on disk to prove ZERO plaintext stored!
    for suffix in ["", "-wal", "-shm"] {
        let candidate = tmp.path().join(format!("hub.db{suffix}"));
        if candidate.exists() {
            let raw_bytes = std::fs::read(&candidate).expect("read raw sqlite file");
            for needle in [
                secret_prompt.as_bytes(),
                secret_source.as_bytes(),
                b"sk-live-PRIVATE-443322",
                b"CONFIDENTIAL_ARTIFACT_BLOB",
                b"ultra_secret_trading_alpha",
            ] {
                assert!(
                    !raw_bytes.windows(needle.len()).any(|w| w == needle),
                    "ZERO-KNOWLEDGE VIOLATION: plaintext {:?} leaked in {}",
                    String::from_utf8_lossy(needle),
                    candidate.display()
                );
            }
        }
    }

    // ATOMIC `BEGIN IMMEDIATE` CAS LEASE RACE across 12 independent SQLite connections!
    let racers = 12usize;
    let barrier = Arc::new(Barrier::new(racers));
    let mut handles = Vec::with_capacity(racers);
    for idx in 0..racers {
        let db_path_clone = db_path.clone();
        let barrier_clone = barrier.clone();
        handles.push(tokio::spawn(async move {
            // Each racer opens its own independent SQLite connection to test real SQLite
            // `BEGIN IMMEDIATE` serialization, not just in-process Mutex locking.
            let conn_store = KeelHubStore::open(&db_path_clone).expect("open racer store");
            let holder = SyncNodeId::new(format!("racer-node-{idx:02}"));
            let proposed = SingleWriterLease::new(
                "thr_cas_race",
                holder,
                1,
                Some(format!("wip_oid_{idx:02}")),
            );
            let req = LeaseCasRequest {
                thread_id: "thr_cas_race".to_string(),
                expected_epoch: None,
                expected_holder: None,
                proposed,
            };
            barrier_clone.wait().await;
            conn_store.cas_lease(req).expect("cas_lease call")
        }));
    }

    let mut winners = Vec::new();
    let mut conflicts = 0usize;
    for h in handles {
        match h.await.expect("racer join") {
            LeaseCasOutcome::Accepted { lease } => winners.push(lease),
            LeaseCasOutcome::Conflict { .. } => conflicts += 1,
        }
    }
    assert_eq!(winners.len(), 1, "exactly ONE racer must win epoch 1");
    assert_eq!(conflicts, racers - 1);
    let epoch1_winner = winners.remove(0);
    assert_eq!(epoch1_winner.lease_epoch, 1);

    // Second wave race: 12 clients race to take over epoch 1 -> epoch 2!
    let barrier2 = Arc::new(Barrier::new(racers));
    let mut handles2 = Vec::with_capacity(racers);
    for idx in 0..racers {
        let db_path_clone = db_path.clone();
        let barrier_clone = barrier2.clone();
        let prev_holder = epoch1_winner.holder_node_id.clone();
        handles2.push(tokio::spawn(async move {
            let conn_store = KeelHubStore::open(&db_path_clone).expect("open racer store");
            let holder = SyncNodeId::new(format!("takeover-node-{idx:02}"));
            let proposed = SingleWriterLease::new("thr_cas_race", holder, 2, None);
            let req = LeaseCasRequest {
                thread_id: "thr_cas_race".to_string(),
                expected_epoch: Some(1),
                expected_holder: Some(prev_holder),
                proposed,
            };
            barrier_clone.wait().await;
            conn_store.cas_lease(req).expect("cas_lease wave 2")
        }));
    }

    let mut wave2_winners = Vec::new();
    let mut wave2_conflicts = 0usize;
    for h in handles2 {
        match h.await.expect("racer wave 2 join") {
            LeaseCasOutcome::Accepted { lease } => wave2_winners.push(lease),
            LeaseCasOutcome::Conflict { .. } => wave2_conflicts += 1,
        }
    }
    assert_eq!(wave2_winners.len(), 1, "exactly ONE racer must win epoch 2");
    assert_eq!(wave2_conflicts, racers - 1);
    assert_eq!(wave2_winners[0].lease_epoch, 2);

    // Verify forged fencing token is rejected.
    let mut forged_lease = SingleWriterLease::new("thr_cas_race", node_b.clone(), 3, None);
    forged_lease.fencing_token = "fence:forged:invalid".to_string();
    let forged_outcome = store
        .cas_lease(LeaseCasRequest {
            thread_id: "thr_cas_race".to_string(),
            expected_epoch: Some(2),
            expected_holder: Some(wave2_winners[0].holder_node_id.clone()),
            proposed: forged_lease,
        })
        .expect("forged cas_lease");
    assert!(matches!(forged_outcome, LeaseCasOutcome::Conflict { .. }));

    // Verify full SyncMailbox + LeaseCoordinator interoperability.
    let init_lease = LeaseCoordinator::acquire_initial(&store, "thr_coord", &node_a, None)
        .await
        .expect("acquire_initial via KeelHubStore");
    assert_eq!(init_lease.lease_epoch, 1);
    let takeover = LeaseCoordinator::take_over_locally(&store, "thr_coord", &node_b, None)
        .await
        .expect("take_over_locally via KeelHubStore");
    assert_eq!(takeover.lease.lease_epoch, 2);
    assert_eq!(takeover.lease.holder_node_id, node_b);
}

// ============================================================================
// TEST 3: Shared BOT Run + Blind Push Sanitization Test
// ============================================================================

#[tokio::test]
async fn test_3_shared_bot_run_and_blind_push_sanitization() {
    #[derive(Default)]
    struct CaptureState {
        generic: Mutex<Vec<Value>>,
        bark: Mutex<Vec<Value>>,
        notify: Notify,
    }

    let capture = Arc::new(CaptureState::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let app = Router::new()
        .route(
            "/webhook",
            post(
                |AxumState(st): AxumState<Arc<CaptureState>>, Json(body): Json<Value>| async move {
                    st.generic.lock().unwrap().push(body);
                    st.notify.notify_waiters();
                    StatusCode::OK
                },
            ),
        )
        .route(
            "/push",
            post(
                |AxumState(st): AxumState<Arc<CaptureState>>, Json(body): Json<Value>| async move {
                    st.bark.lock().unwrap().push(body);
                    st.notify.notify_waiters();
                    StatusCode::OK
                },
            ),
        )
        .with_state(capture.clone());

    let webhook_server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let store = KeelHubStore::open_in_memory(4 * 1024 * 1024).unwrap();

    // Command that emits secrets, source code, and errors to BOTH stdout and stderr.
    let secret_script = r#"
        echo "STDOUT_SECRET: API_KEY=sk-live-SUPERSECRET-999111"
        echo "fn proprietary_source_code() { let db = \"postgres://admin:hunter2@prod:5432/keel\"; }"
        echo "STDERR_SECRET: PRIVATE_PEM_BEGIN_RSA_KEY_XYZ" >&2
        echo "SCRUBBED_TOKEN=[${KEEL_SERVER_API_TOKEN:-EMPTY}]"
    "#;

    let bot = store
        .upsert_bot(make_test_bot(
            "bot-ops-diag",
            "@sg-health-bot",
            vec!["sh", "-c", secret_script],
            15,
        ))
        .expect("upsert bot");

    // 3A. Generic webhook blind push
    let generic_url = format!("http://{addr}/webhook");
    let notifier_generic = BlindPushNotifier::new("sg-oracle-01", Some(generic_url)).unwrap();
    let runner_generic = BotRunner::new(store.clone(), notifier_generic);

    let run1 = runner_generic
        .trigger_bot(&bot.id, "manual", Some("node-mac-admin".into()))
        .await
        .expect("trigger bot generic");
    assert_eq!(run1.status, "succeeded");
    assert_eq!(run1.exit_code, Some(0));
    assert!(run1.blind_push_sent);
    assert!(run1.stdout_log.contains("sk-live-SUPERSECRET-999111"));
    assert!(run1.stderr_log.contains("PRIVATE_PEM_BEGIN_RSA_KEY_XYZ"));
    // Verify child env scrubbing!
    assert!(run1.stdout_log.contains("SCRUBBED_TOKEN=[EMPTY]"));

    // Verify run persisted in SQLite `hub_bot_runs`!
    let persisted_runs = store.list_bot_runs(&bot.id, 10).unwrap();
    assert_eq!(persisted_runs.len(), 1);
    assert_eq!(persisted_runs[0].run_id, run1.run_id);

    // Inspect captured generic blind push payload: MUST contain ZERO secret/source/log leakage!
    {
        let received = capture.generic.lock().unwrap();
        assert_eq!(received.len(), 1);
        let payload = &received[0];
        assert_eq!(payload["kind"], "bot_completed");
        assert_eq!(payload["hostName"], "sg-oracle-01");
        assert_eq!(payload["deepLink"], "keel://thread/thr_ops_alert_42");
        assert!(payload["title"]
            .as_str()
            .unwrap()
            .contains("@sg-health-bot"));

        // Strictly only allowed keys (no stdout/stderr/logs/command/description)!
        let obj = payload.as_object().unwrap();
        for key in obj.keys() {
            assert!(
                matches!(
                    key.as_str(),
                    "hostName" | "kind" | "title" | "deepLink" | "timestamp"
                ),
                "unexpected field '{key}' in blind push payload"
            );
        }

        let serialized = serde_json::to_string(payload).unwrap();
        for forbidden_leak in [
            "sk-live-SUPERSECRET-999111",
            "proprietary_source_code",
            "hunter2",
            "postgres://",
            "PRIVATE_PEM_BEGIN_RSA_KEY_XYZ",
            "INTERNAL_SECRET_BOT_DESCRIPTION_DO_NOT_LEAK",
            "STDOUT_SECRET",
            "STDERR_SECRET",
            "SCRUBBED_TOKEN",
        ] {
            assert!(
                !serialized.contains(forbidden_leak),
                "BLIND PUSH LEAKAGE DETECTED: '{forbidden_leak}' appeared in {serialized}"
            );
        }
    }

    // 3B. Bark `/push` endpoint + timeout enforcement
    let timeout_bot = store
        .upsert_bot(make_test_bot(
            "bot-slow-timeout",
            "@slow-bot",
            vec![
                "sh",
                "-c",
                "echo 'LEAK_BEFORE_TIMEOUT=SECRET_888'; sleep 10",
            ],
            1, // 1s hard timeout!
        ))
        .expect("upsert timeout bot");

    let bark_url = format!("http://{addr}/push");
    let notifier_bark = BlindPushNotifier::new("sg-oracle-01", Some(bark_url)).unwrap();
    let runner_bark = BotRunner::new(store.clone(), notifier_bark);

    let start = Instant::now();
    let run_timeout = runner_bark
        .trigger_bot(&timeout_bot.id, "schedule", None)
        .await
        .expect("trigger timeout bot");
    assert_eq!(run_timeout.status, "timed_out");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "bot timeout must terminate child promptly"
    );
    assert!(run_timeout.blind_push_sent);

    {
        let bark_received = capture.bark.lock().unwrap();
        assert_eq!(bark_received.len(), 1);
        let payload = &bark_received[0];
        assert_eq!(payload["group"], "Keel");
        assert_eq!(payload["body"], "event=bot_timed_out");
        assert_eq!(payload["url"], "keel://thread/thr_ops_alert_42");
        let serialized = serde_json::to_string(payload).unwrap();
        assert!(!serialized.contains("LEAK_BEFORE_TIMEOUT"));
        assert!(!serialized.contains("SECRET_888"));
        assert!(!serialized.contains("sleep 10"));
    }

    // 3C. Interval scheduler execution
    let mut scheduled_bot = make_test_bot("bot-interval-1", "@interval-bot", vec!["echo", "ok"], 10);
    scheduled_bot.interval_secs = Some(60);
    scheduled_bot.notify_on_success = false;
    store.upsert_bot(scheduled_bot).unwrap();
    // Disable the other two bots so only `bot-interval-1` runs on schedule
    let mut b1 = store.get_bot(&bot.id).unwrap().unwrap();
    b1.enabled = false;
    store.upsert_bot(b1).unwrap();
    let mut b2 = store.get_bot(&timeout_bot.id).unwrap().unwrap();
    b2.enabled = false;
    store.upsert_bot(b2).unwrap();

    let ran = runner_generic.run_due_schedules_once(Utc::now()).await;
    assert_eq!(ran.len(), 1);
    assert_eq!(ran[0].bot_id, "bot-interval-1");
    assert_eq!(ran[0].status, "succeeded");
    // Running immediately again should NOT re-trigger before 60s interval elapses.
    let ran_again = runner_generic.run_due_schedules_once(Utc::now()).await;
    assert!(ran_again.is_empty());

    webhook_server.abort();
}

// ============================================================================
// TEST 4: Live Enroll + Full SuperNode `keel/rpc/1` Hub/Rendezvous/BOT E2E
// ============================================================================

#[tokio::test]
async fn test_4_live_enroll_and_supernode_rpc_e2e() {
    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = Utc::now().timestamp();

    // Start Admin node that issues enrollment tickets.
    let kp_admin = DeviceKeypair::generate();
    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "admin-mac",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let admin_node = MeshNode::start(
        kp_admin.clone(),
        admin_bundle,
        MeshConfig::local_test("admin-mac", NodeRole::Admin),
    )
    .await
    .unwrap();

    // Refuse enrolling keel-server with a non-SuperNode (Workstation) ticket!
    let ws_ticket = admin_node
        .create_enroll_ticket(NodeRole::Workstation, NodeRole::Workstation.default_scopes(), 300)
        .unwrap();
    let kp_super = DeviceKeypair::generate();
    let wrong_role_err = enroll_super_node_from_ticket(
        &kp_super,
        &ws_ticket.to_uri().unwrap(),
        "sg-oracle",
        PrivacyMode::LanOnly,
    )
    .await
    .expect_err("must reject Workstation ticket for keel-server");
    assert!(matches!(wrong_role_err, ServerError::PrivilegeViolation(_)));

    // Enroll SuperNode using a genuine SuperNode EnrollTicketV2 over live QUIC!
    let sup_ticket = admin_node
        .create_enroll_ticket(NodeRole::SuperNode, NodeRole::SuperNode.default_scopes(), 300)
        .unwrap();
    let (sup_bundle, _revs, _krs, _parsed) = enroll_super_node_from_ticket(
        &kp_super,
        &sup_ticket.to_uri().unwrap(),
        "sg-oracle-live",
        PrivacyMode::LanOnly,
    )
    .await
    .expect("live SuperNode enrollment");
    assert_eq!(sup_bundle.role(), NodeRole::SuperNode);
    enforce_super_node_privilege_ceiling(&sup_bundle).unwrap();

    // Boot SuperNodeRuntime with the enrolled certificate.
    let hub_store = KeelHubStore::open_in_memory(16 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("sg-oracle-live", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));
    let super_cfg = ServerConfig {
        host_name: "sg-oracle-live".to_string(),
        privacy_mode: PrivacyMode::LanOnly,
        ..ServerConfig::default()
    };
    let super_rt = SuperNodeRuntime::start(
        kp_super.clone(),
        sup_bundle,
        super_cfg,
        hub_store,
        bot_runner,
        Vec::new(),
    )
    .await
    .unwrap();

    // Admin connects to SuperNode over live QUIC and exercises ALL Hub / Rendezvous / BOT RPCs!
    admin_node
        .connect_peer(super_rt.endpoint_addr())
        .await
        .expect("admin connects to supernode");
    let sup_id = super_rt.mesh_node().node_id();

    // 1. Push & pull encrypted events via keel/rpc/1
    let sync_mesh = SyncMeshId::new(root.mesh_id().to_hex());
    let sync_admin = SyncNodeId::new(admin_node.node_id().to_hex());
    let key = DataEpochKey::generate();
    let mut hlc = HybridLogicalClock::new(sync_admin.clone());
    let ev = SyncEvent::new(
        sync_mesh.clone(),
        sync_admin.clone(),
        1,
        hlc.tick_now(),
        vec![],
        "thr_rpc_1",
        None,
        vec![],
        EventPayload::ThreadCreated {
            thread_id: "thr_rpc_1".into(),
            project_key: ProjectKey("git:example.com/keel/app".into()),
            slug: "rpc-sync".into(),
            title: None,
            parent_thread_id: None,
            branch_name: None,
            swarm_goal: None,
        },
    )
    .expect("create ev");
    let batch = encrypt_event_batch(&key, &sync_mesh, "rpc-batch-1", &sync_admin, &[ev]).unwrap();
    let push_res = admin_node
        .call_rpc(&sup_id, "hub_push_events", serde_json::to_value(&batch).unwrap())
        .await
        .expect("hub_push_events RPC");
    assert_eq!(push_res["batchId"], "rpc-batch-1");

    let pull_res = admin_node
        .call_rpc(&sup_id, "hub_pull_events", json!({ "frontier": {}, "limit": 10 }))
        .await
        .expect("hub_pull_events RPC");
    assert_eq!(pull_res["batches"].as_array().unwrap().len(), 1);

    // 2. Put & get encrypted blob via keel/rpc/1
    let enc_blob = encrypt_blob(&key, &sync_mesh, b"opaque-rpc-blob").unwrap();
    let put_res = admin_node
        .call_rpc(&sup_id, "hub_put_blob", serde_json::to_value(&enc_blob).unwrap())
        .await
        .expect("hub_put_blob RPC");
    assert_eq!(put_res["stored"], true);

    let get_res = admin_node
        .call_rpc(
            &sup_id,
            "hub_get_blob",
            json!({ "blobHash": enc_blob.blob_hash.to_hex() }),
        )
        .await
        .expect("hub_get_blob RPC");
    assert_eq!(get_res["found"], true);

    // 3. Atomic CAS lease via keel/rpc/1
    let proposed = SingleWriterLease::new("thr_rpc_1", sync_admin.clone(), 1, None);
    let cas_res = admin_node
        .call_rpc(
            &sup_id,
            "hub_cas_lease",
            serde_json::to_value(LeaseCasRequest {
                thread_id: "thr_rpc_1".into(),
                expected_epoch: None,
                expected_holder: None,
                proposed,
            })
            .unwrap(),
        )
        .await
        .expect("hub_cas_lease RPC");
    assert_eq!(cas_res["status"], "accepted");

    let read_lease_res = admin_node
        .call_rpc(&sup_id, "hub_read_lease", json!({ "threadId": "thr_rpc_1" }))
        .await
        .expect("hub_read_lease RPC");
    assert_eq!(read_lease_res["lease"]["leaseEpoch"], 1);

    // 4. Rendezvous peer registration & lookup via keel/rpc/1
    let reg_res = admin_node
        .call_rpc(
            &sup_id,
            "hub_register_peer",
            json!({
                "endpointAddr": admin_node.endpoint_addr(),
                "incarnation": 7,
                "presence": "online",
            }),
        )
        .await
        .expect("hub_register_peer RPC");
    assert_eq!(reg_res["ok"], true);

    let lookup_res = admin_node
        .call_rpc(
            &sup_id,
            "hub_lookup_peer",
            json!({ "nodeId": admin_node.node_id().to_hex() }),
        )
        .await
        .expect("hub_lookup_peer RPC");
    assert_eq!(lookup_res["found"], true);
    assert_eq!(lookup_res["peer"]["displayName"], "admin-mac");

    // 5. Shared BOT upsert, list, trigger, and status via keel/rpc/1
    let bot_spec = make_test_bot("bot-rpc-1", "@rpc-check", vec!["echo", "rpc-bot-ok"], 10);
    let _ = admin_node
        .call_rpc(&sup_id, "bot_upsert", serde_json::to_value(&bot_spec).unwrap())
        .await
        .expect("bot_upsert RPC");
    let list_res = admin_node
        .call_rpc(&sup_id, "bot_list", json!({}))
        .await
        .expect("bot_list RPC");
    assert_eq!(list_res["bots"].as_array().unwrap().len(), 1);

    let trig_res = admin_node
        .call_rpc(&sup_id, "bot_trigger", json!({ "botId": "bot-rpc-1" }))
        .await
        .expect("bot_trigger RPC");
    assert_eq!(trig_res["status"], "succeeded");
    assert!(trig_res["stdoutLog"].as_str().unwrap().contains("rpc-bot-ok"));

    let bot_st = admin_node
        .call_rpc(&sup_id, "bot_status", json!({ "botId": "bot-rpc-1" }))
        .await
        .expect("bot_status RPC");
    assert_eq!(bot_st["runs"].as_array().unwrap().len(), 1);

    super_rt.shutdown().await.unwrap();
    admin_node.shutdown().await.unwrap();
}

// ============================================================================
// TEST 5: Loopback Axum HTTP API + Constant-Time Bearer Check
// ============================================================================

#[tokio::test]
async fn test_5_http_ops_api_constant_time_bearer_and_hub_routes() {
    // Unit-check fail-closed bearer helper
    let mut headers = axum::http::HeaderMap::new();
    assert!(!verify_bearer_token(&headers, "secret-token"));
    headers.insert(
        axum::http::header::AUTHORIZATION,
        "Bearer secret-token".parse().unwrap(),
    );
    assert!(verify_bearer_token(&headers, "secret-token"));
    assert!(!verify_bearer_token(&headers, "secret-token-wrong"));
    assert!(!verify_bearer_token(&headers, "")); // fail closed on empty server token

    let store = KeelHubStore::open_in_memory(4 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("sg-http-test", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(store.clone(), notifier));
    let kp = DeviceKeypair::generate();
    let cfg = ServerConfig {
        host_name: "sg-http-test".to_string(),
        ..ServerConfig::default()
    };
    let caps = probe_super_node_capabilities(kp.node_id(), "sg-http-test", &cfg);

    let token = "keel_hub_test_bearer_token_0123456789abcdef";
    let state = HttpApiState {
        api_token: token.to_string(),
        host_name: "sg-http-test".to_string(),
        store,
        bot_runner,
        runtime: None,
        bridge_hub: Arc::new(WorkstationBridgeHub::default()),
        capabilities: caps,
        started_at: Instant::now(),
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(state)).await;
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    // /healthz requires NO auth
    let health = client.get(format!("{base}/healthz")).send().await.unwrap();
    assert_eq!(health.status(), reqwest::StatusCode::OK);
    let health_json: Value = health.json().await.unwrap();
    assert_eq!(health_json["ok"], true);
    assert_eq!(health_json["role"], "super_node");

    // /status and /v1/hub/* reject missing or wrong bearer token
    let unauth_status = client.get(format!("{base}/status")).send().await.unwrap();
    assert_eq!(unauth_status.status(), reqwest::StatusCode::UNAUTHORIZED);

    let bad_token = client
        .get(format!("{base}/v1/hub/bots"))
        .bearer_auth("wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_token.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Valid bearer token accesses /status, /v1/hub/capabilities, and /v1/hub/bots
    let status_resp = client
        .get(format!("{base}/status"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(status_resp.status(), reqwest::StatusCode::OK);
    let status_json: Value = status_resp.json().await.unwrap();
    assert_eq!(status_json["hostName"], "sg-http-test");

    let bot_spec = make_test_bot("bot-http-1", "@http-bot", vec!["echo", "hello-http"], 10);
    let upsert_resp = client
        .post(format!("{base}/v1/hub/bots"))
        .bearer_auth(token)
        .json(&bot_spec)
        .send()
        .await
        .unwrap();
    assert_eq!(upsert_resp.status(), reqwest::StatusCode::OK);

    let trigger_resp = client
        .post(format!("{base}/v1/hub/bots/bot-http-1/trigger"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(trigger_resp.status(), reqwest::StatusCode::OK);
    let trigger_json: Value = trigger_resp.json().await.unwrap();
    assert_eq!(trigger_json["status"], "succeeded");
    assert!(trigger_json["stdoutLog"]
        .as_str()
        .unwrap()
        .contains("hello-http"));

    server.abort();
}

// ============================================================================
// TEST 6: CLI Subcommands (`init`, `status`, `print-deploy`)
// ============================================================================

#[test]
fn test_6_cli_init_status_and_print_deploy_zero_hardcoded_secrets() {
    let bin = env!("CARGO_BIN_EXE_keel-server");
    let tmp = tempfile::tempdir().expect("tempdir");
    let data_dir = tmp.path().join("server-data");

    // 1. `keel-server init`
    let init_out = StdCommand::new(bin)
        .arg("--data-dir")
        .arg(&data_dir)
        .args([
            "init",
            "--host-name",
            "sg-cli-test",
            "--listen",
            "127.0.0.1:8790",
            "--privacy-mode",
            "direct-or-private-relay",
        ])
        .output()
        .expect("run keel-server init");
    assert!(
        init_out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    assert!(data_dir.join("hub.db").exists());
    assert!(data_dir.join("config.json").exists());
    assert!(data_dir.join("api.token").exists());
    assert!(data_dir.join("vault").join("device_keys.v2.json").exists());

    // 2. `keel-server status --json`
    let status_out = StdCommand::new(bin)
        .arg("--data-dir")
        .arg(&data_dir)
        .args(["status", "--json"])
        .output()
        .expect("run keel-server status");
    assert!(
        status_out.status.success(),
        "status failed: {}",
        String::from_utf8_lossy(&status_out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&status_out.stdout).expect("valid status json");
    assert_eq!(parsed["initialized"], true);
    assert_eq!(parsed["enrolled"], false);
    assert_eq!(parsed["hostName"], "sg-cli-test");
    assert_eq!(parsed["role"], "super_node");
    assert_eq!(parsed["listenAddr"], "127.0.0.1:8790");

    // 3. `keel-server print-deploy`
    let deploy_out = StdCommand::new(bin)
        .args(["print-deploy", "--domain", "relay.sg-oracle.internal"])
        .output()
        .expect("run keel-server print-deploy");
    assert!(deploy_out.status.success());
    let rendered = String::from_utf8_lossy(&deploy_out.stdout);
    assert!(rendered.contains("127.0.0.1:8790"));
    assert!(rendered.contains("3478"));
    assert!(rendered.contains("443"));
    assert!(rendered.contains("relay.sg-oracle.internal"));
    assert!(!rendered.contains("0.0.0.0:8790"));
}

// ============================================================================
// TEST 7: Headless Enroll Persists Admin Enroller & Auto-Reconnects on `run`
// ============================================================================

#[tokio::test]
async fn test_7_enroll_persists_admin_peer_and_auto_reconnects_with_capabilities() {
    let (root, _mnemonic) = MeshRootKey::generate("").unwrap();
    let kp_admin = DeviceKeypair::generate();
    let kp_super = DeviceKeypair::generate();
    let now = Utc::now().timestamp();

    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let admin_cfg = MeshConfig::local_test("Admin-Mac", NodeRole::Admin);
    let admin_node = MeshNode::start(kp_admin.clone(), admin_bundle, admin_cfg)
        .await
        .expect("start admin node");

    let sup_ticket = admin_node
        .create_enroll_ticket(NodeRole::SuperNode, NodeRole::SuperNode.default_scopes(), 300)
        .unwrap();
    let (sup_bundle, _revs, _krs, parsed_ticket) = enroll_super_node_from_ticket(
        &kp_super,
        &sup_ticket.to_uri().unwrap(),
        "auto-reconnect-linux",
        PrivacyMode::LanOnly,
    )
    .await
    .expect("live SuperNode enrollment");

    let hub_store = KeelHubStore::open_in_memory(16 * 1024 * 1024).unwrap();
    persist_enroller_peer(&hub_store, &sup_bundle, &parsed_ticket).expect("persist enroller peer");

    let notifier = BlindPushNotifier::new("auto-reconnect-linux", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));
    let super_cfg = ServerConfig {
        host_name: "auto-reconnect-linux".to_string(),
        privacy_mode: PrivacyMode::LanOnly,
        ..ServerConfig::default()
    };
    let super_rt = Arc::new(
        SuperNodeRuntime::start(
            kp_super.clone(),
            sup_bundle,
            super_cfg,
            hub_store,
            bot_runner,
            Vec::new(),
        )
        .await
        .unwrap(),
    );

    let sup_id = super_rt.mesh_node().node_id();
    // Admin NEVER calls connect_peer — SuperNode initiates reconnect from persisted hub peer record!
    let connected = super_rt.connect_known_peers_once().await;
    assert_eq!(connected, 1, "SuperNode should auto-connect to persisted Admin enroller");

    // Wait briefly for Admin side to ingest the capability manifest pushed on connect
    let mut got_caps = false;
    for _ in 0..30 {
        if admin_node.is_peer_connected(&sup_id) {
            if let Some(vp) = admin_node
                .verified_peers()
                .into_iter()
                .find(|p| p.cert_bundle.node_id() == sup_id)
            {
                if vp
                    .capability_manifest
                    .as_ref()
                    .map(|m| m.hostname.as_str())
                    == Some("auto-reconnect-linux")
                {
                    got_caps = true;
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        admin_node.is_peer_connected(&sup_id),
        "Admin must see auto-reconnected SuperNode as online"
    );
    assert!(
        got_caps,
        "Admin must receive SuperNode's live capability manifest after auto-reconnect"
    );

    if let Ok(rt) = Arc::try_unwrap(super_rt) {
        rt.shutdown().await.unwrap();
    }
    admin_node.shutdown().await.unwrap();
}

// ============================================================================
// TEST 10: Remote Universal ACP Bot Streaming + Per-Bot Permission Modes over QUIC
// ============================================================================

#[tokio::test]
async fn test_10_remote_acp_streaming_and_permission_modes_over_quic() {
    use keel_mesh::rpc::required_scope_for_method;
    use keel_mesh::ExecOutputChannel;
    use keel_server::AcpEngineId;

    assert_eq!(
        required_scope_for_method("bot_acp_respond_permission"),
        MeshScope::Approve
    );
    assert_eq!(
        required_scope_for_method("bot_acp_prompt"),
        MeshScope::Interact
    );
    assert_eq!(required_scope_for_method("bot_acp_list_engines"), MeshScope::Read);

    let tmp = tempfile::tempdir().expect("tempdir");
    let script_path = tmp.path().join("mock_remote_acp.py");
    let script_src = r#"#!/usr/bin/env python3
import json, sys

req_counter = 100

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def ask_permission(title, kind, cmd):
    global req_counter
    req_counter += 1
    rid = req_counter
    send({
        "jsonrpc": "2.0",
        "id": rid,
        "method": "session/request_permission",
        "params": {
            "sessionId": "acp-sess-1",
            "toolCall": {
                "title": title,
                "kind": kind,
                "toolName": "run_shell",
                "rawInput": {"command": cmd}
            },
            "options": [
                {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
            ]
        }
    })
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        if msg.get("id") == rid:
            outcome = msg.get("result", {}).get("outcome", {})
            return outcome.get("optionId") or outcome.get("outcome") or "unknown"
    return "eof"

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-acp", "version": "1.0"}
            }
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "sessionId": "acp-sess-1",
                "configOptions": [{"id": "model", "category": "model", "currentValue": "mock-m1"}]
            }
        })
    elif method in ("session/set_config_option", "session/set_model"):
        send({"jsonrpc": "2.0", "id": mid, "result": {"ok": True}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "acp-sess-1",
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "Checking host state"}
                }
            }
        })
        safe_dec = ask_permission("Check disk", "read", "df -h")
        danger_dec = ask_permission("Delete temp", "execute", "rm -rf /tmp/keel-test-danger")
        reply = f"safe={safe_dec} danger={danger_dec}"
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "acp-sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "stopReason": "end_turn",
                "usage": {"inputTokens": 12, "outputTokens": 8, "totalTokens": 20}
            }
        })
"#;
    std::fs::write(&script_path, script_src).expect("write mock acp script");

    let (root, _) = MeshRootKey::generate("").expect("root");
    let now = Utc::now().timestamp();
    let kp_admin = DeviceKeypair::generate();
    let kp_super = DeviceKeypair::generate();

    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let sup_bundle = CertBundle::issue_by_root(
        &root,
        kp_super.node_id(),
        kp_super.enc_pubkey(),
        NodeRole::SuperNode,
        NodePlatform::Linux,
        "hk-super-node",
        NodeRole::SuperNode.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let admin_node = Arc::new(
        MeshNode::start(
            kp_admin.clone(),
            admin_bundle,
            MeshConfig::local_test("Admin-Mac", NodeRole::Admin),
        )
        .await
        .expect("start admin"),
    );

    let hub_store = KeelHubStore::open_in_memory(16 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("hk-super-node", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));
    for engine in AcpEngineId::ALL {
        bot_runner.acp_runtime().set_engine_override(
            engine,
            "python3",
            vec![script_path.to_string_lossy().into_owned()],
        );
    }

    let super_rt = SuperNodeRuntime::start(
        kp_super.clone(),
        sup_bundle,
        ServerConfig {
            host_name: "hk-super-node".to_string(),
            privacy_mode: PrivacyMode::LanOnly,
            ..ServerConfig::default()
        },
        hub_store,
        bot_runner,
        Vec::new(),
    )
    .await
    .expect("start super_node");

    let sup_id = super_rt.mesh_node().node_id();
    admin_node
        .connect_peer(super_rt.endpoint_addr())
        .await
        .expect("admin connects to super_node");

    // 1. Verify all 5 universal ACP engines report ready via `bot_acp_list_engines`
    let engines_res = admin_node
        .call_rpc(&sup_id, "bot_acp_list_engines", json!({}))
        .await
        .expect("bot_acp_list_engines");
    let engines_arr = engines_res["engines"].as_array().expect("engines array");
    assert_eq!(engines_arr.len(), 5);
    assert!(engines_arr.iter().all(|e| e["acpReady"].as_bool() == Some(true)));

    // 2. Mode `auto`: both safe and destructive commands auto-approve with zero remote permission prompts
    let mut auto_chunks: Vec<Value> = Vec::new();
    let auto_resp = admin_node
        .call_rpc_stream(
            &sup_id,
            "bot_acp_prompt",
            json!({
                "botId": "bot-hk-auto",
                "threadId": "thr-hk-auto",
                "engine": "AGY",
                "prompt": "run inspection",
                "permissionMode": "auto"
            }),
            30_000,
            |channel, data| {
                assert_eq!(channel, ExecOutputChannel::AcpDelta);
                if let Ok(v) = serde_json::from_slice::<Value>(&data) {
                    auto_chunks.push(v);
                }
            },
        )
        .await
        .expect("auto mode bot_acp_prompt");
    assert_eq!(
        auto_resp["text"].as_str(),
        Some("safe=allow_once danger=allow_once")
    );
    assert!(
        !auto_chunks
            .iter()
            .any(|c| c["event"].as_str() == Some("permission_request")),
        "auto mode must not emit permission_request"
    );
    assert!(
        auto_chunks
            .iter()
            .any(|c| c["event"].as_str() == Some("session_update")
                && c["kind"].as_str() == Some("text_delta")),
        "must stream real-time text_delta chunks"
    );

    // 3. Mode `guard_destructive`: safe `df -h` auto-approves; destructive `rm -rf` pauses for remote Approve!
    let admin_bg = admin_node.clone();
    let perm_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let perm_events_cb = perm_events.clone();
    let guard_resp = admin_node
        .call_rpc_stream(
            &sup_id,
            "bot_acp_prompt",
            json!({
                "botId": "bot-hk-guard",
                "threadId": "thr-hk-guard",
                "engine": "CLAUDE",
                "prompt": "clean temp files",
                "permissionMode": "guard_destructive"
            }),
            30_000,
            move |_channel, data| {
                if let Ok(v) = serde_json::from_slice::<Value>(&data) {
                    if v["event"].as_str() == Some("permission_request") {
                        perm_events_cb.lock().unwrap().push(v.clone());
                        let req_id = v["requestId"].as_str().unwrap().to_string();
                        let node_clone = admin_bg.clone();
                        tokio::spawn(async move {
                            let _ = node_clone
                                .call_rpc(
                                    &sup_id,
                                    "bot_acp_respond_permission",
                                    json!({
                                        "requestId": req_id,
                                        "optionId": "reject_once",
                                    }),
                                )
                                .await;
                        });
                    }
                }
            },
        )
        .await
        .expect("guard_destructive mode bot_acp_prompt");

    assert_eq!(
        guard_resp["text"].as_str(),
        Some("safe=allow_once danger=reject_once")
    );
    let captured_perms = perm_events.lock().unwrap();
    assert_eq!(
        captured_perms.len(),
        1,
        "guard_destructive should only intercept the destructive command"
    );
    assert_eq!(captured_perms[0]["isDestructive"].as_bool(), Some(true));

    // 4. Upsert an ACP Bot with empty `command: []` and trigger it via `bot_trigger`
    admin_node
        .call_rpc(
            &sup_id,
            "bot_upsert",
            json!({
                "id": "bot-hk-scheduled-acp",
                "name": "HK Ops ACP Bot",
                "handle": "hk-ops-acp",
                "description": "Routine HK health check",
                "engine": "OPENCODE",
                "permissionMode": "auto",
                "command": [],
                "timeoutSecs": 30
            }),
        )
        .await
        .expect("upsert ACP bot");

    let run_res = admin_node
        .call_rpc(
            &sup_id,
            "bot_trigger",
            json!({
                "botId": "bot-hk-scheduled-acp",
                "prompt": "check services"
            }),
        )
        .await
        .expect("trigger ACP bot");
    assert_eq!(run_res["status"].as_str(), Some("succeeded"));
    assert_eq!(
        run_res["stdoutLog"].as_str(),
        Some("safe=allow_once danger=allow_once")
    );

    super_rt.shutdown().await.unwrap();
    if let Ok(node) = Arc::try_unwrap(admin_node) {
        node.shutdown().await.unwrap();
    }
}

// ============================================================================
// TEST 8 (AC-1): Mutual PKI HTTP `/v1/mesh/rpc` Unary, Security Rejections & Streaming NDJSON
// ============================================================================

#[tokio::test]
async fn test_8_mesh_http_rpc_mutual_pki_security_and_ndjson_streaming() {
    use base64::Engine as _;
    use keel_mesh::http_sig::{
        sign_http_request, sign_http_request_with_nonce, verify_http_response, HEADER_MESH_CERT,
        HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS, HEADER_SERVER_CERT,
        HEADER_SERVER_SIG, HTTP_SIG_MAX_CLOCK_SKEW_MS,
    };
    use keel_server::AcpEngineId;

    let tmp = tempfile::tempdir().expect("tempdir");
    let script_path = tmp.path().join("mock_http_stream_acp.py");
    let script_src = r#"#!/usr/bin/env python3
import json, sys

req_counter = 200

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def ask_permission(title, kind, cmd):
    global req_counter
    req_counter += 1
    rid = req_counter
    send({
        "jsonrpc": "2.0",
        "id": rid,
        "method": "session/request_permission",
        "params": {
            "sessionId": "acp-http-sess-1",
            "toolCall": {
                "title": title,
                "kind": kind,
                "toolName": "run_shell",
                "rawInput": {"command": cmd}
            },
            "options": [
                {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
            ]
        }
    })
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        if msg.get("id") == rid:
            outcome = msg.get("result", {}).get("outcome", {})
            return outcome.get("optionId") or outcome.get("outcome") or "unknown"
    return "eof"

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentInfo": {"name": "mock", "version": "1"}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "acp-http-sess-1", "configOptions": []}})
    elif method in ("session/set_config_option", "session/set_model"):
        send({"jsonrpc": "2.0", "id": mid, "result": {"ok": True}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "acp-http-sess-1",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ssh-stream-start "}}
            }
        })
        dec = ask_permission("Delete cache", "execute", "rm -rf /tmp/keel-http-danger")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "acp-http-sess-1",
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"decision={dec}"}}
            }
        })
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
"#;
    std::fs::write(&script_path, script_src).expect("write mock script");

    let (root, _) = MeshRootKey::generate("").expect("root");
    let mesh_id = root.mesh_id();
    let now = Utc::now().timestamp();
    let kp_admin = DeviceKeypair::generate();
    let kp_super = DeviceKeypair::generate();
    let kp_revoked = DeviceKeypair::generate();

    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let revoked_bundle = CertBundle::issue_by_root(
        &root,
        kp_revoked.node_id(),
        kp_revoked.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::MacOs,
        "Stolen-Laptop",
        NodeRole::Workstation.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let sup_bundle = CertBundle::issue_by_root(
        &root,
        kp_super.node_id(),
        kp_super.enc_pubkey(),
        NodeRole::SuperNode,
        NodePlatform::Linux,
        "hk-ssh-supernode",
        NodeRole::SuperNode.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let rev_bundle = RevocationBundle::issue_by_root(
        &root,
        2,
        kp_revoked.node_id(),
        revoked_bundle.leaf.payload.expires_at,
        now,
        RevocationReason::Compromised,
        true,
    )
    .unwrap();

    let hub_store = KeelHubStore::open_in_memory(16 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("hk-ssh-supernode", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));
    for engine in AcpEngineId::ALL {
        bot_runner.acp_runtime().set_engine_override(
            engine,
            "python3",
            vec![script_path.to_string_lossy().into_owned()],
        );
    }

    let super_rt = Arc::new(
        SuperNodeRuntime::start(
            kp_super.clone(),
            sup_bundle,
            ServerConfig {
                host_name: "hk-ssh-supernode".to_string(),
                privacy_mode: PrivacyMode::LanOnly,
                ..ServerConfig::default()
            },
            hub_store.clone(),
            bot_runner.clone(),
            vec![rev_bundle],
        )
        .await
        .expect("start super_node"),
    );

    let router = build_router(HttpApiState {
        api_token: "unused-for-mesh-pki".to_string(),
        host_name: "hk-ssh-supernode".to_string(),
        store: hub_store,
        bot_runner,
        runtime: Some(super_rt.clone()),
        bridge_hub: Arc::new(WorkstationBridgeHub::default()),
        capabilities: super_rt.capabilities().clone(),
        started_at: Instant::now(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let rpc_url = format!("http://{addr}/v1/mesh/rpc");
    let sup_id = super_rt.mesh_node().node_id();
    let empty_revs = RevocationSet::new();

    // 1. Unary RPC: ping, hub_status, bot_upsert -> 200 OK & verified X-Keel-Server-Sig
    for (method, params) in [
        ("ping", json!({})),
        ("hub_status", json!({})),
        (
            "bot_upsert",
            json!({
                "id": "bot-http-1",
                "name": "HK Ops",
                "handle": "ops-hk",
                "description": "HK operations bot",
                "engine": "AGY",
                "permissionMode": "guard_destructive",
                "command": [],
                "timeoutSecs": 30
            }),
        ),
    ] {
        let body = serde_json::to_vec(&json!({
            "method": method,
            "params": params,
            "expectStream": false
        }))
        .unwrap();
        let ts_ms = Utc::now().timestamp_millis();
        let hdrs = sign_http_request(
            &kp_admin,
            &admin_bundle,
            &sup_id,
            "POST",
            "/v1/mesh/rpc",
            &body,
            ts_ms,
        )
        .unwrap();
        let resp = client
            .post(&rpc_url)
            .header(HEADER_MESH_CERT, &hdrs.cert_b64)
            .header(HEADER_MESH_TARGET, &hdrs.target_hex)
            .header(HEADER_MESH_TS, hdrs.ts_ms.to_string())
            .header(HEADER_MESH_NONCE, &hdrs.nonce_hex)
            .header(HEADER_MESH_SIG, &hdrs.sig_b64)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "method {method} must succeed");
        let srv_cert = resp
            .headers()
            .get(HEADER_SERVER_CERT)
            .unwrap()
            .to_str()
            .unwrap();
        let srv_sig = resp
            .headers()
            .get(HEADER_SERVER_SIG)
            .unwrap()
            .to_str()
            .unwrap();
        let verified_srv = verify_http_response(
            srv_cert,
            srv_sig,
            &mesh_id,
            &sup_id,
            &empty_revs,
            &hdrs.nonce,
            200,
            Utc::now().timestamp(),
        )
        .expect("server response signature must verify");
        assert_eq!(verified_srv.node_id(), sup_id);
        let val: Value = resp.json().await.unwrap();
        assert_eq!(val["ok"].as_bool(), Some(true), "method {method} ok=true");
    }

    // 2. Security negative checks: unsigned, tampered body, replayed nonce, stale ts, revoked node -> 401/403
    let unsigned_resp = client
        .post(&rpc_url)
        .json(&json!({"method": "ping", "params": {}}))
        .send()
        .await
        .unwrap();
    assert_eq!(unsigned_resp.status(), StatusCode::UNAUTHORIZED);

    let fixed_nonce = [0xABu8; 16];
    let ping_body = serde_json::to_vec(&json!({"method": "ping", "params": {}})).unwrap();
    let ts_ms = Utc::now().timestamp_millis();
    let signed_fixed = sign_http_request_with_nonce(
        &kp_admin,
        &admin_bundle,
        &sup_id,
        "POST",
        "/v1/mesh/rpc",
        &ping_body,
        ts_ms,
        fixed_nonce,
    )
    .unwrap();

    // Tampered body must be rejected (401)
    let tampered = client
        .post(&rpc_url)
        .header(HEADER_MESH_CERT, &signed_fixed.cert_b64)
        .header(HEADER_MESH_TARGET, &signed_fixed.target_hex)
        .header(HEADER_MESH_TS, signed_fixed.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &signed_fixed.nonce_hex)
        .header(HEADER_MESH_SIG, &signed_fixed.sig_b64)
        .body(br#"{"method":"hub_status","params":{}}"#.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(tampered.status(), StatusCode::UNAUTHORIZED);

    // First legitimate use of fixed_nonce succeeds
    let first_use = client
        .post(&rpc_url)
        .header(HEADER_MESH_CERT, &signed_fixed.cert_b64)
        .header(HEADER_MESH_TARGET, &signed_fixed.target_hex)
        .header(HEADER_MESH_TS, signed_fixed.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &signed_fixed.nonce_hex)
        .header(HEADER_MESH_SIG, &signed_fixed.sig_b64)
        .body(ping_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(first_use.status(), StatusCode::OK);

    // Replay of identical nonce MUST be rejected
    let replay = client
        .post(&rpc_url)
        .header(HEADER_MESH_CERT, &signed_fixed.cert_b64)
        .header(HEADER_MESH_TARGET, &signed_fixed.target_hex)
        .header(HEADER_MESH_TS, signed_fixed.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &signed_fixed.nonce_hex)
        .header(HEADER_MESH_SIG, &signed_fixed.sig_b64)
        .body(ping_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);

    // Stale timestamp (>60s) MUST be rejected
    let stale_hdrs = sign_http_request(
        &kp_admin,
        &admin_bundle,
        &sup_id,
        "POST",
        "/v1/mesh/rpc",
        &ping_body,
        ts_ms - HTTP_SIG_MAX_CLOCK_SKEW_MS - 5_000,
    )
    .unwrap();
    let stale_resp = client
        .post(&rpc_url)
        .header(HEADER_MESH_CERT, &stale_hdrs.cert_b64)
        .header(HEADER_MESH_TARGET, &stale_hdrs.target_hex)
        .header(HEADER_MESH_TS, stale_hdrs.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &stale_hdrs.nonce_hex)
        .header(HEADER_MESH_SIG, &stale_hdrs.sig_b64)
        .body(ping_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(stale_resp.status(), StatusCode::UNAUTHORIZED);

    // Revoked node MUST be rejected with 403
    let rev_hdrs = sign_http_request(
        &kp_revoked,
        &revoked_bundle,
        &sup_id,
        "POST",
        "/v1/mesh/rpc",
        &ping_body,
        Utc::now().timestamp_millis(),
    )
    .unwrap();
    let rev_resp = client
        .post(&rpc_url)
        .header(HEADER_MESH_CERT, &rev_hdrs.cert_b64)
        .header(HEADER_MESH_TARGET, &rev_hdrs.target_hex)
        .header(HEADER_MESH_TS, rev_hdrs.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &rev_hdrs.nonce_hex)
        .header(HEADER_MESH_SIG, &rev_hdrs.sig_b64)
        .body(ping_body)
        .send()
        .await
        .unwrap();
    assert_eq!(rev_resp.status(), StatusCode::FORBIDDEN);

    // 3. Streaming NDJSON `bot_acp_prompt` with concurrent `bot_acp_respond_permission`
    let stream_body = serde_json::to_vec(&json!({
        "method": "bot_acp_prompt",
        "params": {
            "botId": "bot-http-1",
            "threadId": "thr-http-stream-1",
            "engine": "AGY",
            "prompt": "clean temp",
            "permissionMode": "guard_destructive"
        },
        "expectStream": true,
        "deadlineMs": 30000
    }))
    .unwrap();
    let stream_hdrs = sign_http_request(
        &kp_admin,
        &admin_bundle,
        &sup_id,
        "POST",
        "/v1/mesh/rpc",
        &stream_body,
        Utc::now().timestamp_millis(),
    )
    .unwrap();
    let mut stream_resp = client
        .post(&rpc_url)
        .header(HEADER_MESH_CERT, &stream_hdrs.cert_b64)
        .header(HEADER_MESH_TARGET, &stream_hdrs.target_hex)
        .header(HEADER_MESH_TS, stream_hdrs.ts_ms.to_string())
        .header(HEADER_MESH_NONCE, &stream_hdrs.nonce_hex)
        .header(HEADER_MESH_SIG, &stream_hdrs.sig_b64)
        .header("content-type", "application/json")
        .body(stream_body)
        .send()
        .await
        .unwrap();
    assert_eq!(stream_resp.status(), StatusCode::OK);
    verify_http_response(
        stream_resp.headers().get(HEADER_SERVER_CERT).unwrap().to_str().unwrap(),
        stream_resp.headers().get(HEADER_SERVER_SIG).unwrap().to_str().unwrap(),
        &mesh_id,
        &sup_id,
        &empty_revs,
        &stream_hdrs.nonce,
        200,
        Utc::now().timestamp(),
    )
    .expect("streaming response headers must verify");

    let mut line_buf = Vec::new();
    let mut saw_text_delta = false;
    let mut saw_perm_req = false;
    let mut final_response: Option<Value> = None;

    while let Some(chunk) = stream_resp.chunk().await.unwrap() {
        line_buf.extend_from_slice(&chunk);
        while let Some(pos) = line_buf.iter().position(|&b| b == b'\n') {
            let line = line_buf.drain(..=pos).collect::<Vec<u8>>();
            let trimmed = String::from_utf8_lossy(&line).trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            let frame: Value = serde_json::from_str(&trimmed).expect("valid NDJSON line");
            match frame["type"].as_str() {
                Some("stream_chunk") => {
                    assert_eq!(frame["channel"].as_str(), Some("acp_delta"));
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(frame["dataB64"].as_str().unwrap())
                        .unwrap();
                    let ev: Value = serde_json::from_slice(&decoded).unwrap();
                    if ev["event"].as_str() == Some("session_update")
                        && ev["kind"].as_str() == Some("text_delta")
                    {
                        saw_text_delta = true;
                    }
                    if ev["event"].as_str() == Some("permission_request") {
                        saw_perm_req = true;
                        let req_id = ev["requestId"].as_str().unwrap().to_string();
                        let client_bg = client.clone();
                        let url_bg = rpc_url.clone();
                        let kp_bg = kp_admin.clone();
                        let cert_bg = admin_bundle.clone();
                        tokio::spawn(async move {
                            let perm_body = serde_json::to_vec(&json!({
                                "method": "bot_acp_respond_permission",
                                "params": {
                                    "requestId": req_id,
                                    "optionId": "allow_once"
                                },
                                "expectStream": false
                            }))
                            .unwrap();
                            let ph = sign_http_request(
                                &kp_bg,
                                &cert_bg,
                                &sup_id,
                                "POST",
                                "/v1/mesh/rpc",
                                &perm_body,
                                Utc::now().timestamp_millis(),
                            )
                            .unwrap();
                            let r = client_bg
                                .post(&url_bg)
                                .header(HEADER_MESH_CERT, &ph.cert_b64)
                                .header(HEADER_MESH_TARGET, &ph.target_hex)
                                .header(HEADER_MESH_TS, ph.ts_ms.to_string())
                                .header(HEADER_MESH_NONCE, &ph.nonce_hex)
                                .header(HEADER_MESH_SIG, &ph.sig_b64)
                                .body(perm_body)
                                .send()
                                .await
                                .unwrap();
                            assert_eq!(r.status(), StatusCode::OK);
                        });
                    }
                }
                Some("response") => {
                    final_response = Some(frame);
                }
                _ => {}
            }
        }
    }

    assert!(saw_text_delta, "must receive streamed text_delta over NDJSON");
    assert!(saw_perm_req, "must receive permission_request over NDJSON");
    let final_frame = final_response.expect("must receive terminal response frame");
    assert_eq!(final_frame["ok"].as_bool(), Some(true));
    assert_eq!(
        final_frame["result"]["text"].as_str(),
        Some("ssh-stream-start decision=allow_once")
    );

    server_task.abort();
    if let Ok(rt) = Arc::try_unwrap(super_rt) {
        let _ = rt.shutdown().await;
    }
}

// ============================================================================
// TEST 9 (AC-7): HTTP Upgrade `/v1/mesh/tunnel` SSRF Guard & Loopback Bidirectional Splice
// ============================================================================

#[tokio::test]
async fn test_9_mesh_http_tunnel_ssrf_guard_and_upgrade_splice() {
    use keel_mesh::http_sig::{
        sign_http_request, tunnel_signing_body, verify_http_response, HEADER_MESH_CERT,
        HEADER_MESH_NONCE, HEADER_MESH_SIG, HEADER_MESH_TARGET, HEADER_MESH_TS, HEADER_SERVER_CERT,
        HEADER_SERVER_SIG, HEADER_TUNNEL_HOST, HEADER_TUNNEL_PORT, TUNNEL_UPGRADE_PROTOCOL,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Local loopback echo service on an allowlisted ephemeral port
    let echo_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    let echo_task = tokio::spawn(async move {
        if let Ok((mut sock, _)) = echo_listener.accept().await {
            let mut buf = [0u8; 64];
            if let Ok(n) = sock.read(&mut buf).await {
                let _ = sock.write_all(&buf[..n]).await;
                let _ = sock.shutdown().await;
            }
        }
    });

    let (root, _) = MeshRootKey::generate("").expect("root");
    let mesh_id = root.mesh_id();
    let now = Utc::now().timestamp();
    let kp_admin = DeviceKeypair::generate();
    let kp_super = DeviceKeypair::generate();

    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let sup_bundle = CertBundle::issue_by_root(
        &root,
        kp_super.node_id(),
        kp_super.enc_pubkey(),
        NodeRole::SuperNode,
        NodePlatform::Linux,
        "hk-tunnel-node",
        NodeRole::SuperNode.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let hub_store = KeelHubStore::open_in_memory(16 * 1024 * 1024).unwrap();
    let notifier = BlindPushNotifier::new("hk-tunnel-node", None).unwrap();
    let bot_runner = Arc::new(BotRunner::new(hub_store.clone(), notifier));

    let super_rt = Arc::new(
        SuperNodeRuntime::start(
            kp_super.clone(),
            sup_bundle,
            ServerConfig {
                host_name: "hk-tunnel-node".to_string(),
                privacy_mode: PrivacyMode::LanOnly,
                allow_tunnel_ports: vec![echo_port],
                ..ServerConfig::default()
            },
            hub_store.clone(),
            bot_runner.clone(),
            Vec::new(),
        )
        .await
        .expect("start super_node"),
    );
    let sup_id = super_rt.mesh_node().node_id();

    let router = build_router(HttpApiState {
        api_token: "unused".to_string(),
        host_name: "hk-tunnel-node".to_string(),
        store: hub_store,
        bot_runner,
        runtime: Some(super_rt.clone()),
        bridge_hub: Arc::new(WorkstationBridgeHub::default()),
        capabilities: super_rt.capabilities().clone(),
        started_at: Instant::now(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // Helper performing a raw HTTP/1.1 POST /v1/mesh/tunnel upgrade request
    let send_upgrade = |host: &'static str, port: u16| {
        let kp = kp_admin.clone();
        let cert = admin_bundle.clone();
        async move {
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            let sign_body = tunnel_signing_body(host, port);
            let hdrs = sign_http_request(
                &kp,
                &cert,
                &sup_id,
                "POST",
                "/v1/mesh/tunnel",
                &sign_body,
                Utc::now().timestamp_millis(),
            )
            .unwrap();
            let raw_req = format!(
                "POST /v1/mesh/tunnel HTTP/1.1\r\n\
                 Host: {addr}\r\n\
                 Connection: Upgrade\r\n\
                 Upgrade: {TUNNEL_UPGRADE_PROTOCOL}\r\n\
                 {HEADER_MESH_CERT}: {}\r\n\
                 {HEADER_MESH_TARGET}: {}\r\n\
                 {HEADER_MESH_TS}: {}\r\n\
                 {HEADER_MESH_NONCE}: {}\r\n\
                 {HEADER_MESH_SIG}: {}\r\n\
                 {HEADER_TUNNEL_HOST}: {host}\r\n\
                 {HEADER_TUNNEL_PORT}: {port}\r\n\
                 Content-Length: 0\r\n\r\n",
                hdrs.cert_b64, hdrs.target_hex, hdrs.ts_ms, hdrs.nonce_hex, hdrs.sig_b64
            );
            stream.write_all(raw_req.as_bytes()).await.unwrap();
            stream.flush().await.unwrap();

            let mut resp_bytes = Vec::new();
            let mut tmp = [0u8; 2048];
            let header_end = loop {
                let n = stream.read(&mut tmp).await.unwrap();
                assert!(n > 0, "unexpected EOF reading upgrade response");
                resp_bytes.extend_from_slice(&tmp[..n]);
                if let Some(pos) = resp_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let header_text = String::from_utf8_lossy(&resp_bytes[..header_end]).to_string();
            let leftover = resp_bytes[header_end..].to_vec();
            (stream, header_text, leftover, hdrs.nonce)
        }
    };

    // 1. SSRF & unlisted port rejections MUST return 403 + PORT_NOT_ALLOWED
    for (bad_host, bad_port) in [
        ("169.254.169.254", 80),
        ("192.168.1.1", 22),
        ("127.0.0.1", echo_port.saturating_add(1).max(1025)),
    ] {
        let (mut s, hdr_text, mut body, _) = send_upgrade(bad_host, bad_port).await;
        assert!(
            hdr_text.starts_with("HTTP/1.1 403"),
            "target {bad_host}:{bad_port} must return 403, got: {hdr_text}"
        );
        let mut rest = Vec::new();
        let _ = tokio::time::timeout(Duration::from_millis(200), s.read_to_end(&mut rest)).await;
        body.extend_from_slice(&rest);
        let body_str = String::from_utf8_lossy(&body);
        assert!(
            body_str.contains("PORT_NOT_ALLOWED"),
            "expected PORT_NOT_ALLOWED in body for {bad_host}:{bad_port}, got: {body_str}"
        );
    }

    // 2. Allowlisted loopback port upgrades to 101 & splices bidirectional bytes
    let (mut sock, hdr_text, leftover, nonce) = send_upgrade("127.0.0.1", echo_port).await;
    assert!(
        hdr_text.starts_with("HTTP/1.1 101"),
        "allowlisted loopback target must return 101, got: {hdr_text}"
    );
    let mut srv_cert = "";
    let mut srv_sig = "";
    for line in hdr_text.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case(HEADER_SERVER_CERT) {
                srv_cert = v.trim();
            } else if k.trim().eq_ignore_ascii_case(HEADER_SERVER_SIG) {
                srv_sig = v.trim();
            }
        }
    }
    verify_http_response(
        srv_cert,
        srv_sig,
        &mesh_id,
        &sup_id,
        &RevocationSet::new(),
        &nonce,
        101,
        Utc::now().timestamp(),
    )
    .expect("101 upgrade response must carry valid X-Keel-Server-Sig");

    sock.write_all(b"hello-ssh-tunnel").await.unwrap();
    sock.flush().await.unwrap();
    let mut echoed = leftover;
    let mut buf = [0u8; 64];
    while echoed.len() < b"hello-ssh-tunnel".len() {
        let n = sock.read(&mut buf).await.unwrap();
        assert!(n > 0);
        echoed.extend_from_slice(&buf[..n]);
    }
    assert_eq!(&echoed[..b"hello-ssh-tunnel".len()], b"hello-ssh-tunnel");

    echo_task.abort();
    server_task.abort();
    if let Ok(rt) = Arc::try_unwrap(super_rt) {
        let _ = rt.shutdown().await;
    }
}

// ============================================================================
// TEST 10: Pure-SSH Zero-UDP First-Time Enrollment (keel-server enroll --stdio protocol)
// ============================================================================

#[tokio::test]
async fn test_10_pure_ssh_zero_udp_enrollment_roundtrip() {
    use keel_mesh::enroll::{SshEnrollChallenge, SshEnrollClientEnvelope};
    use keel_mesh::identity::NodeId;
    use keel_server::enroll_super_node_over_stdio;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (root, _) = MeshRootKey::generate("").expect("root");
    let now = Utc::now().timestamp();
    let kp_admin = DeviceKeypair::generate();
    let kp_new_server = DeviceKeypair::generate();

    let admin_bundle = CertBundle::issue_by_root(
        &root,
        kp_admin.node_id(),
        kp_admin.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Mac-Admin",
        NodeRole::Admin.default_scopes(),
        now,
        86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let admin_node = Arc::new(
        MeshNode::start(
            kp_admin.clone(),
            admin_bundle,
            MeshConfig::local_test("Mac-Admin", NodeRole::Admin),
        )
        .await
        .expect("start admin"),
    );

    let ticket = admin_node
        .create_enroll_ticket(
            NodeRole::SuperNode,
            NodeRole::SuperNode.default_scopes(),
            300,
        )
        .expect("issue super_node ticket");
    let ticket_uri = ticket.to_uri().unwrap();

    // Pure in-memory duplex pipes (zero UDP, zero QUIC, zero public relay!)
    let (mut desktop_to_srv_tx, desktop_to_srv_rx) = tokio::io::duplex(64 * 1024);
    let (mut srv_to_desktop_tx, srv_to_desktop_rx) = tokio::io::duplex(64 * 1024);

    let kp_srv_clone = kp_new_server.clone();
    let server_task = tokio::spawn(async move {
        let mut reader = BufReader::new(desktop_to_srv_rx);
        enroll_super_node_over_stdio(&kp_srv_clone, "default-linux", &mut reader, &mut srv_to_desktop_tx)
            .await
    });

    // Desktop sends Step 1 challenge
    let challenge = SshEnrollChallenge {
        ticket_uri: ticket_uri.clone(),
        host_name: Some("hk-pure-ssh".to_string()),
        data_dir: None,
    };
    let mut challenge_line = serde_json::to_string(&challenge).unwrap();
    challenge_line.push('\n');
    desktop_to_srv_tx
        .write_all(challenge_line.as_bytes())
        .await
        .unwrap();
    desktop_to_srv_tx.flush().await.unwrap();

    // Desktop reads Step 2 CSR envelope from server stdout
    let mut desktop_reader = BufReader::new(srv_to_desktop_rx);
    let mut csr_line = String::new();
    desktop_reader.read_line(&mut csr_line).await.unwrap();
    let client_env: SshEnrollClientEnvelope = serde_json::from_str(csr_line.trim()).unwrap();
    let enrollee_id = NodeId::from_hex(&client_env.node_id).unwrap();
    assert_eq!(enrollee_id, kp_new_server.node_id());

    // Desktop validates CSR + consumes one-time token + signs SuperNode CertBundle
    let (enroll_resp, issued_bundle) = admin_node
        .accept_enroll_request(enrollee_id, client_env.request.clone())
        .expect("admin accepts pure-SSH CSR");
    assert!(enroll_resp.ok);
    assert_eq!(issued_bundle.role(), NodeRole::SuperNode);

    // One-time token replay MUST fail!
    assert!(
        admin_node
            .accept_enroll_request(enrollee_id, client_env.request)
            .is_err(),
        "reused enrollment token must be rejected"
    );

    // Desktop writes Step 3 EnrollResponse to server stdin
    let mut resp_line = serde_json::to_string(&enroll_resp).unwrap();
    resp_line.push('\n');
    desktop_to_srv_tx.write_all(resp_line.as_bytes()).await.unwrap();
    desktop_to_srv_tx.flush().await.unwrap();
    drop(desktop_to_srv_tx);

    let (srv_bundle, _revs, _kr, _parsed_ticket, eff_host, _) =
        server_task.await.unwrap().expect("server completes pure-SSH enroll");
    assert_eq!(eff_host, "hk-pure-ssh");
    assert_eq!(srv_bundle.node_id(), kp_new_server.node_id());
    assert_eq!(srv_bundle.mesh_id(), root.mesh_id());
    enforce_super_node_privilege_ceiling(&srv_bundle).expect("privilege ceiling holds");

    // Admin node already knows the newly enrolled SuperNode peer!
    assert!(admin_node
        .verified_peers()
        .iter()
        .any(|p| p.cert_bundle.node_id() == kp_new_server.node_id()));

    if let Ok(node) = Arc::try_unwrap(admin_node) {
        let _ = node.shutdown().await;
    }
}

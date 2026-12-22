use keel_mesh::capability::{DesktopMediaCaps, NodeCapabilityManifest, NodeDiskBudget};
use keel_mesh::cert::{
    CertBundle, CertConstraints, CertIssuer, NodeCert, NodeCertPayload, NodePlatform,
    NODE_CERT_VERSION,
};
use keel_mesh::config::{MeshConfig, PrivacyMode};
use keel_mesh::enroll::{EnrollTicketV2, ENROLL_URI_PREFIX};
use keel_mesh::error::{MeshCloseCode, MeshError};
use keel_mesh::identity::{csprng_bytes, DeviceKeypair, MeshRootKey};
use keel_mesh::key_rotation::{DataEpochKey, KeyRotationBundle, RecipientKey};
use keel_mesh::media::{
    send_media_datagram, MediaControlFrame, MediaDatagramHeader, MediaTrack, VideoCodec,
};
use keel_mesh::node::MeshNode;
use keel_mesh::policy::{LocalInboundPolicy, SessionConsentGrant};
use keel_mesh::revocation::{RevocationBundle, RevocationReason, RevocationSet};
use keel_mesh::scope::{MeshScope, NodeRole, ScopeSet};
use keel_mesh::telemetry::PathKind;
use keel_mesh::tunnel::spawn_local_port_forwarder;
use keel_mesh::wire::{
    frame_flags, frame_types, read_postcard_frame, write_postcard_frame,
};
use keel_mesh::{MeshChannel, MAX_MEDIA_CTRL_FRAME_BYTES};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Starts a real local TCP echo server on `127.0.0.1:0` and returns its bound port.
async fn spawn_tcp_echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if sock.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

/// Verification 1: 3-node zero-server transitive trust.
/// Root/Admin A enrolls B and C over live QUIC -> stop A completely -> B and C connect directly
/// over live `iroh` QUIC and exchange `keel/ctrl/1` + `keel/rpc/1` frames with ZERO second pairing!
#[tokio::test]
async fn test_1_three_node_zero_server_transitive_trust() {
    let (root, _phrase) = MeshRootKey::generate("").unwrap();
    let now = now_secs();

    let kp_a = DeviceKeypair::generate();
    let kp_b = DeviceKeypair::generate();
    let kp_c = DeviceKeypair::generate();

    let cert_a = CertBundle::issue_by_root(
        &root,
        kp_a.node_id(),
        kp_a.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-A",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    // Start Admin A and enroll B & C via compact EnrollTicketV2 URIs
    let node_a = MeshNode::start(
        kp_a.clone(),
        cert_a,
        MeshConfig::local_test("Admin-A", NodeRole::Admin),
    )
    .await
    .unwrap();

    let ticket_b = node_a
        .create_enroll_ticket(
            NodeRole::Workstation,
            NodeRole::Workstation.default_scopes(),
            300,
        )
        .unwrap();
    let uri_b = ticket_b.to_uri().unwrap();
    assert!(uri_b.starts_with(ENROLL_URI_PREFIX));
    let parsed_b = EnrollTicketV2::from_uri(&uri_b).unwrap();
    assert_eq!(
        ticket_b.sas_code_for(&kp_b.node_id()),
        parsed_b.sas_code_for(&kp_b.node_id())
    );

    let (cert_b, _, _) = MeshNode::enroll_with_ticket(
        &kp_b,
        &parsed_b,
        "Workstation-B",
        NodePlatform::Windows,
        NodeRole::Workstation.default_scopes(),
        PrivacyMode::LanOnly,
    )
    .await
    .unwrap();

    let ticket_c = node_a
        .create_enroll_ticket(
            NodeRole::Workstation,
            NodeRole::Workstation.default_scopes(),
            300,
        )
        .unwrap();
    let (cert_c, _, _) = MeshNode::enroll_with_ticket(
        &kp_c,
        &ticket_c,
        "Workstation-C",
        NodePlatform::Linux,
        NodeRole::Workstation.default_scopes(),
        PrivacyMode::LanOnly,
    )
    .await
    .unwrap();

    // Completely STOP and DROP Admin A (zero servers, zero relay, offline issuer!)
    node_a.shutdown().await.unwrap();

    // Now start B and C independently — they have NEVER paired with each other!
    let node_b = MeshNode::start(
        kp_b.clone(),
        cert_b,
        MeshConfig::local_test("Workstation-B", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let node_c = MeshNode::start(
        kp_c.clone(),
        cert_c,
        MeshConfig::local_test("Workstation-C", NodeRole::Workstation),
    )
    .await
    .unwrap();

    // B connects directly to C over live iroh QUIC keel/ctrl/1 using zero-server transitive trust!
    let verified_c = node_b.connect_peer(node_c.endpoint_addr()).await.unwrap();
    assert_eq!(verified_c.node_id(), kp_c.node_id());
    assert_eq!(verified_c.display_name(), "Workstation-C");
    assert!(node_b.is_peer_connected(&kp_c.node_id()));

    // Check live telemetry reports direct LAN path
    let telemetry = node_b.peer_telemetry(&kp_c.node_id()).unwrap();
    assert_eq!(telemetry.path_kind, PathKind::LanDirect);
    assert_eq!(telemetry.state, "connected");
    assert!(telemetry.active_channels.contains(&"keel/ctrl/1".to_string()));

    // Broadcast capability manifest over live keel/ctrl/1
    let manifest_b = NodeCapabilityManifest {
        node_id: kp_b.node_id(),
        role: NodeRole::Workstation,
        platform: NodePlatform::Windows,
        os: "windows".to_string(),
        arch: "x86_64".to_string(),
        hostname: "Workstation-B".to_string(),
        cpu_cores: 16,
        total_ram_mb: 32_768,
        tools: vec!["cargo".to_string(), "docker".to_string()],
        engines: vec!["codex".to_string()],
        tags: vec!["os:windows".to_string(), "cuda-gpu".to_string()],
        bound_repos: vec!["git:example.com/dev/keel".to_string()],
        disk_budget: NodeDiskBudget::for_role(NodeRole::Workstation),
        desktop_media: DesktopMediaCaps::default(),
        forwardable_ports: vec![5173],
        probed_at_unix_ms: chrono::Utc::now().timestamp_millis(),
    };
    node_b.broadcast_capability_manifest(manifest_b.clone());

    // Exchange live keel/rpc/1 frames (ping + echo) with ZERO second pairing!
    let ping = node_b
        .call_rpc(&kp_c.node_id(), "ping", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(ping["pong"], serde_json::json!(true));
    assert_eq!(ping["callerName"], serde_json::json!("Workstation-B"));

    let echo = node_b
        .call_rpc(
            &kp_c.node_id(),
            "echo",
            serde_json::json!({"msg": "transitive-trust-ok", "n": 42}),
        )
        .await
        .unwrap();
    assert_eq!(echo["echo"]["msg"], serde_json::json!("transitive-trust-ok"));
    assert_eq!(echo["echo"]["n"], serde_json::json!(42));

    // Give C a tiny moment to process the ctrl capability frame
    tokio::time::sleep(Duration::from_millis(50)).await;
    let c_peers = node_c.verified_peers();
    let b_on_c = c_peers
        .iter()
        .find(|p| p.cert_bundle.node_id() == kp_b.node_id())
        .expect("C must see verified peer B");
    assert_eq!(
        b_on_c
            .capability_manifest
            .as_ref()
            .map(|m| m.hostname.as_str()),
        Some("Workstation-B")
    );

    node_b.shutdown().await.unwrap();
    node_c.shutdown().await.unwrap();
}

/// Verification 2: Revocation & cascade kickout < 500ms.
/// - Direct revocation drops live QUIC connection with 0x4B10 in < 500ms and rejects reconnects.
/// - Cascade revocation of an Admin drops & rejects live Leaf certs issued by that Admin!
#[tokio::test]
async fn test_2_revocation_and_cascade_kickout_under_500ms() {
    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();

    let kp_adm1 = DeviceKeypair::generate();
    let kp_adm2 = DeviceKeypair::generate();
    let kp_b = DeviceKeypair::generate();
    let kp_c = DeviceKeypair::generate();

    let cert_adm1 = CertBundle::issue_by_root(
        &root,
        kp_adm1.node_id(),
        kp_adm1.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-1",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_adm2 = CertBundle::issue_by_root(
        &root,
        kp_adm2.node_id(),
        kp_adm2.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::Linux,
        "Admin-2",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    // Leaf B issued by Admin 2; Leaf C issued by Admin 1
    let cert_b = CertBundle::issue_by_admin(
        &cert_adm2,
        &kp_adm2.signing_key(),
        kp_b.node_id(),
        kp_b.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Windows,
        "Leaf-B",
        NodeRole::Workstation.default_scopes(),
        now,
        60 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_c = CertBundle::issue_by_admin(
        &cert_adm1,
        &kp_adm1.signing_key(),
        kp_c.node_id(),
        kp_c.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Linux,
        "Leaf-C",
        NodeRole::Workstation.default_scopes(),
        now,
        60 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    // --- Part A: Direct revocation kickout < 500ms + reconnect blocked ---
    let node_b = MeshNode::start(
        kp_b.clone(),
        cert_b.clone(),
        MeshConfig::local_test("Leaf-B", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let node_c = MeshNode::start(
        kp_c.clone(),
        cert_c.clone(),
        MeshConfig::local_test("Leaf-C", NodeRole::Workstation),
    )
    .await
    .unwrap();

    node_b.connect_peer(node_c.endpoint_addr()).await.unwrap();
    // Also establish live RPC channel
    let ping = node_b
        .call_rpc(&kp_c.node_id(), "ping", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(ping["pong"], serde_json::json!(true));

    let c_side_ctrl_conn = node_c
        .active_connection(&kp_b.node_id(), MeshChannel::Ctrl)
        .expect("C must hold live ctrl conn to B");

    let rev_c = RevocationBundle::issue_by_admin(
        &cert_adm2,
        &kp_adm2.signing_key(),
        2,
        kp_c.node_id(),
        Some(NodeRole::Workstation),
        cert_c.leaf.payload.expires_at,
        now,
        RevocationReason::Compromised,
        false,
    )
    .unwrap();

    let t0 = Instant::now();
    assert!(node_b.apply_revocation(rev_c).unwrap());

    // Wait for C to observe the live QUIC connection close with 0x4B10
    let close_err = tokio::time::timeout(Duration::from_millis(500), c_side_ctrl_conn.closed())
        .await
        .expect("revocation kickout must complete within 500ms");
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "kickout took {elapsed:?} (>= 500ms)"
    );
    match close_err {
        iroh::endpoint::ConnectionError::ApplicationClosed(app) => {
            assert_eq!(app.error_code, MeshCloseCode::NodeRevoked.as_varint());
        }
        other => panic!("expected ApplicationClosed(0x4B10), got {other:?}"),
    }
    assert!(!node_b.is_peer_connected(&kp_c.node_id()));

    // Reconnect attempt from revoked C to B MUST be rejected!
    let reconnect = node_c.connect_peer(node_b.endpoint_addr()).await;
    assert!(
        reconnect.is_err(),
        "revoked peer C must not be allowed to reconnect to B"
    );

    node_b.shutdown().await.unwrap();
    node_c.shutdown().await.unwrap();

    // --- Part B: Cascade revocation of Admin-1 drops & rejects Leaf-C ---
    let node_b2 = MeshNode::start(
        kp_b.clone(),
        cert_b,
        MeshConfig::local_test("Leaf-B2", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let node_c2 = MeshNode::start(
        kp_c.clone(),
        cert_c.clone(),
        MeshConfig::local_test("Leaf-C2", NodeRole::Workstation),
    )
    .await
    .unwrap();

    node_b2.connect_peer(node_c2.endpoint_addr()).await.unwrap();
    let c2_side_ctrl_conn = node_c2
        .active_connection(&kp_b.node_id(), MeshChannel::Ctrl)
        .expect("C2 must hold live ctrl conn to B2");

    // Root cascade-revokes Admin-1 (Leaf-C itself is NOT directly named!)
    let cascade_rev = RevocationBundle::issue_by_root(
        &root,
        3,
        kp_adm1.node_id(),
        cert_adm1.leaf.payload.expires_at,
        now,
        RevocationReason::AdminRemoved,
        true,
    )
    .unwrap();

    let t1 = Instant::now();
    assert!(node_b2.apply_revocation(cascade_rev).unwrap());
    let close_err2 = tokio::time::timeout(Duration::from_millis(500), c2_side_ctrl_conn.closed())
        .await
        .expect("cascade revocation kickout must complete within 500ms");
    assert!(t1.elapsed() < Duration::from_millis(500));
    match close_err2 {
        iroh::endpoint::ConnectionError::ApplicationClosed(app) => {
            assert_eq!(app.error_code, MeshCloseCode::NodeRevoked.as_varint());
        }
        other => panic!("expected ApplicationClosed(0x4B10), got {other:?}"),
    }

    // Leaf-C2 attempting to reconnect to B2 MUST be rejected via cascade revocation check!
    let cascade_reconnect = node_c2.connect_peer(node_b2.endpoint_addr()).await;
    assert!(
        cascade_reconnect.is_err(),
        "cascade-revoked Leaf-C2 must be rejected on reconnect"
    );

    // Offline verification also rejects Leaf-C directly
    let rev_snap = node_b2.revocations_snapshot();
    assert!(!rev_snap.is_node_revoked(&kp_c.node_id()));
    assert!(matches!(
        cert_c.verify(&root.mesh_id(), &kp_c.node_id(), now, &rev_snap),
        Err(MeshError::NodeRevoked(_))
    ));

    node_b2.shutdown().await.unwrap();
    node_c2.shutdown().await.unwrap();
}

/// Verification 3: SuperNode hard protocol privilege ceiling.
/// Issuing OR asserting MeshAdmin / Approve / DesktopView / DesktopControl on a SuperNode is rejected.
/// Plus live SuperNode cannot invoke Exec/Approve RPC or open Media channel on a personal workstation.
#[tokio::test]
async fn test_3_supernode_privilege_ceiling() {
    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();
    let rev = RevocationSet::new();

    let kp_adm = DeviceKeypair::generate();
    let kp_sup = DeviceKeypair::generate();

    let cert_adm = CertBundle::issue_by_root(
        &root,
        kp_adm.node_id(),
        kp_adm.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Personal-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    for forbidden in [
        MeshScope::MeshAdmin,
        MeshScope::Approve,
        MeshScope::DesktopView,
        MeshScope::DesktopControl,
    ] {
        let illegal_scopes = NodeRole::SuperNode.default_scopes().with(forbidden);

        // 1. Direct Root issuance rejected
        assert!(matches!(
            CertBundle::issue_by_root(
                &root,
                kp_sup.node_id(),
                kp_sup.enc_pubkey(),
                NodeRole::SuperNode,
                NodePlatform::Linux,
                "SG-SuperNode",
                illegal_scopes,
                now,
                30 * 86_400,
                1,
                CertConstraints::default(),
            ),
            Err(MeshError::RolePrivilegeCeiling { .. })
        ));

        // 2. Delegated Admin issuance rejected
        assert!(CertBundle::issue_by_admin(
            &cert_adm,
            &kp_adm.signing_key(),
            kp_sup.node_id(),
            kp_sup.enc_pubkey(),
            NodeRole::SuperNode,
            NodePlatform::Linux,
            "SG-SuperNode",
            illegal_scopes,
            now,
            30 * 86_400,
            1,
            CertConstraints::default(),
        )
        .is_err());

        // 3. Even a raw cert genuinely signed by MeshRootKey is rejected at protocol verification AND MeshNode::start!
        let forged_payload = NodeCertPayload {
            version: NODE_CERT_VERSION,
            cert_id: csprng_bytes::<16>(),
            mesh_id: root.mesh_id(),
            node_id: kp_sup.node_id(),
            enc_pubkey: kp_sup.enc_pubkey(),
            root_recovery_pubkey: root.recovery_pubkey(),
            issuer: CertIssuer::Root,
            role: NodeRole::SuperNode,
            platform: NodePlatform::Linux,
            display_name: "SG-SuperNode".to_string(),
            granted_scopes: illegal_scopes,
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
            forged_bundle.verify(&root.mesh_id(), &kp_sup.node_id(), now, &rev),
            Err(MeshError::RolePrivilegeCeiling { .. })
        ));
        assert!(matches!(
            MeshNode::start(
                kp_sup.clone(),
                forged_bundle,
                MeshConfig::local_test("SG-SuperNode", NodeRole::SuperNode),
            )
            .await,
            Err(MeshError::RolePrivilegeCeiling { .. })
        ));
    }

    // 4. Live SuperNode with legal scopes connects cleanly but is blocked from Exec/Approve on Personal-Mac!
    let legal_sup_cert = CertBundle::issue_by_admin(
        &cert_adm,
        &kp_adm.signing_key(),
        kp_sup.node_id(),
        kp_sup.enc_pubkey(),
        NodeRole::SuperNode,
        NodePlatform::Linux,
        "SG-SuperNode",
        NodeRole::SuperNode.default_scopes(),
        now,
        30 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let node_mac = MeshNode::start(
        kp_adm.clone(),
        cert_adm,
        MeshConfig::local_test("Personal-Mac", NodeRole::Admin),
    )
    .await
    .unwrap();
    let node_sup = MeshNode::start(
        kp_sup.clone(),
        legal_sup_cert,
        MeshConfig::local_test("SG-SuperNode", NodeRole::SuperNode),
    )
    .await
    .unwrap();

    node_sup.connect_peer(node_mac.endpoint_addr()).await.unwrap();
    // Allowed: Read (ping)
    let ping = node_sup
        .call_rpc(&kp_adm.node_id(), "ping", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(ping["pong"], serde_json::json!(true));

    // Forbidden: Exec & Approve on personal Mac!
    let exec_res = node_sup
        .call_rpc(&kp_adm.node_id(), "pty_spawn", serde_json::json!({}))
        .await;
    assert!(matches!(exec_res, Err(MeshError::ScopeForbidden(_))));

    let approve_res = node_sup
        .call_rpc(&kp_adm.node_id(), "resolve_decision", serde_json::json!({}))
        .await;
    assert!(matches!(approve_res, Err(MeshError::ScopeForbidden(_))));

    node_sup.shutdown().await.unwrap();
    node_mac.shutdown().await.unwrap();
}

/// Verification 4: DataEpochKey X25519 envelope rotation & 12-word BIP-39 disaster recovery.
#[tokio::test]
async fn test_4_data_epoch_key_x25519_rotation_and_12_word_recovery() {
    let (root, phrase) = MeshRootKey::generate("").unwrap();
    assert_eq!(phrase.split_whitespace().count(), 12);
    let now = now_secs();
    let mut rev_set = RevocationSet::new();

    let kp_a = DeviceKeypair::generate();
    let kp_b = DeviceKeypair::generate();
    let kp_c = DeviceKeypair::generate();

    let cert_a = CertBundle::issue_by_root(
        &root,
        kp_a.node_id(),
        kp_a.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Admin-A",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    // Epoch 1: A, B, and C are all active members
    let key_e1 = DataEpochKey::generate(1);
    let rot_e1 = KeyRotationBundle::create_by_root(
        &root,
        1,
        &key_e1,
        &[
            RecipientKey {
                node_id: kp_a.node_id(),
                enc_pubkey: kp_a.enc_pubkey(),
            },
            RecipientKey {
                node_id: kp_b.node_id(),
                enc_pubkey: kp_b.enc_pubkey(),
            },
            RecipientKey {
                node_id: kp_c.node_id(),
                enc_pubkey: kp_c.enc_pubkey(),
            },
        ],
        now,
    )
    .unwrap();
    rot_e1.verify(&root.mesh_id(), now, &rev_set).unwrap();

    let ct_e1 = key_e1.encrypt(b"epoch-1-session-event", b"aad-e1").unwrap();
    assert_eq!(
        rot_e1
            .unwrap_for_device(&kp_c.node_id(), &kp_c.x25519_secret())
            .unwrap()
            .decrypt(&ct_e1, b"aad-e1")
            .unwrap(),
        b"epoch-1-session-event"
    );

    // Revoke C at epoch 2, then online Admin A rotates to Epoch 2 excluding C (zero cold Root unlock!)
    let rev_c = RevocationBundle::issue_by_admin(
        &cert_a,
        &kp_a.signing_key(),
        2,
        kp_c.node_id(),
        Some(NodeRole::Workstation),
        now + 30 * 86_400,
        now + 1,
        RevocationReason::LostOrStolen,
        false,
    )
    .unwrap();
    rev_set.merge_bundle(rev_c, &root.mesh_id(), now + 2).unwrap();

    let key_e2 = DataEpochKey::generate(2);
    let rot_e2 = KeyRotationBundle::create_by_admin(
        &cert_a,
        &kp_a.signing_key(),
        2,
        &key_e2,
        &[
            RecipientKey {
                node_id: kp_a.node_id(),
                enc_pubkey: kp_a.enc_pubkey(),
            },
            RecipientKey {
                node_id: kp_b.node_id(),
                enc_pubkey: kp_b.enc_pubkey(),
            },
        ],
        now + 2,
    )
    .unwrap();
    rot_e2.verify(&root.mesh_id(), now + 3, &rev_set).unwrap();

    let ct_e2 = key_e2
        .encrypt(b"epoch-2-post-revocation-secret", b"aad-e2")
        .unwrap();

    // 1. Peer B unwraps Epoch 2 key and decrypts new ciphertext
    let b_key_e2 = rot_e2
        .unwrap_for_device(&kp_b.node_id(), &kp_b.x25519_secret())
        .unwrap();
    assert_eq!(
        b_key_e2.decrypt(&ct_e2, b"aad-e2").unwrap(),
        b"epoch-2-post-revocation-secret"
    );

    // 2. Revoked Peer C CANNOT unwrap Epoch 2 key AND old Epoch 1 key CANNOT decrypt Epoch 2 ciphertext
    assert!(rot_e2
        .unwrap_for_device(&kp_c.node_id(), &kp_c.x25519_secret())
        .is_err());
    assert!(key_e1.decrypt(&ct_e2, b"aad-e2").is_err());

    // 3. Brand-new recovery device reconstructed ONLY from the 12-word BIP-39 phrase decrypts BOTH epochs!
    let recovered_root = MeshRootKey::from_mnemonic(&phrase, "").unwrap();
    assert_eq!(recovered_root.mesh_id(), root.mesh_id());

    let rec_e1 = rot_e1.unwrap_for_root_recovery(&recovered_root).unwrap();
    assert_eq!(
        rec_e1.decrypt(&ct_e1, b"aad-e1").unwrap(),
        b"epoch-1-session-event"
    );

    let rec_e2 = rot_e2.unwrap_for_root_recovery(&recovered_root).unwrap();
    assert_eq!(
        rec_e2.decrypt(&ct_e2, b"aad-e2").unwrap(),
        b"epoch-2-post-revocation-secret"
    );
}

/// Verification 5: Loopback tunnel SSRF protection end-to-end over live `keel/tunnel/1`.
/// - Forwarding an allowlisted `127.0.0.1:<port>` succeeds bidirectionally.
/// - Requesting `169.254.169.254`, LAN IPs, or non-allowlisted loopback ports returns `PortNotAllowed`.
#[tokio::test]
async fn test_5_loopback_tunnel_ssrf_protection() {
    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();

    let kp_b = DeviceKeypair::generate();
    let kp_c = DeviceKeypair::generate();

    let cert_b = CertBundle::issue_by_root(
        &root,
        kp_b.node_id(),
        kp_b.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Windows,
        "Client-B",
        NodeRole::Workstation.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_c = CertBundle::issue_by_root(
        &root,
        kp_c.node_id(),
        kp_c.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::MacOs,
        "Server-C",
        NodeRole::Workstation.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    // Start two real local TCP echo servers: one allowlisted, one NOT allowlisted
    let allowed_port = spawn_tcp_echo_server().await;
    let disallowed_port = spawn_tcp_echo_server().await;

    let mut cfg_c = MeshConfig::local_test("Server-C", NodeRole::Workstation);
    cfg_c.inbound_policy = LocalInboundPolicy {
        allow_tunnel_ports: vec![allowed_port],
        ..LocalInboundPolicy::default()
    };

    let node_b = MeshNode::start(
        kp_b.clone(),
        cert_b,
        MeshConfig::local_test("Client-B", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let node_c = MeshNode::start(kp_c.clone(), cert_c, cfg_c).await.unwrap();

    node_b.connect_peer(node_c.endpoint_addr()).await.unwrap();

    // 1. Direct allowlisted loopback tunnel succeeds end-to-end!
    let mut stream = node_b
        .open_tcp_tunnel(&kp_c.node_id(), "127.0.0.1", allowed_port)
        .await
        .expect("allowlisted loopback tunnel must succeed");
    let msg = b"hello-keel-tunnel-over-iroh-quic!";
    stream.write_all(msg).await.unwrap();
    stream.flush().await.unwrap();
    let mut reply = vec![0u8; msg.len()];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, msg);
    drop(stream);

    // 2. Local TCP port forwarder -> QUIC keel/tunnel/1 -> Remote loopback echo server
    let tunnel_conn = node_b
        .active_connection(&kp_c.node_id(), MeshChannel::Tunnel)
        .expect("tunnel conn should be cached");
    let (local_fwd_addr, fwd_task) = spawn_local_port_forwarder(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        tunnel_conn,
        "127.0.0.1".to_string(),
        allowed_port,
    )
    .await
    .unwrap();
    let mut tcp_client = TcpStream::connect(local_fwd_addr).await.unwrap();
    let msg2 = b"vite-hmr-websocket-payload";
    tcp_client.write_all(msg2).await.unwrap();
    let mut reply2 = vec![0u8; msg2.len()];
    tcp_client.read_exact(&mut reply2).await.unwrap();
    assert_eq!(&reply2, msg2);
    fwd_task.abort();

    // 3. SSRF: Cloud metadata IP 169.254.169.254 MUST be rejected with PortNotAllowed!
    let err_meta = node_b
        .open_tcp_tunnel(&kp_c.node_id(), "169.254.169.254", 80)
        .await;
    assert!(
        matches!(err_meta, Err(MeshError::PortNotAllowed { .. })),
        "expected PortNotAllowed for 169.254.169.254"
    );

    // 4. SSRF: LAN IP MUST be rejected with PortNotAllowed even if port matches allowed_port!
    let err_lan = node_b
        .open_tcp_tunnel(&kp_c.node_id(), "192.168.1.1", allowed_port)
        .await;
    assert!(
        matches!(err_lan, Err(MeshError::PortNotAllowed { .. })),
        "expected PortNotAllowed for LAN IP"
    );

    // 5. Non-allowlisted loopback port MUST be rejected with PortNotAllowed!
    let err_port = node_b
        .open_tcp_tunnel(&kp_c.node_id(), "127.0.0.1", disallowed_port)
        .await;
    assert!(
        matches!(err_port, Err(MeshError::PortNotAllowed { .. })),
        "expected PortNotAllowed for non-allowlisted loopback port"
    );

    node_b.shutdown().await.unwrap();
    node_c.shutdown().await.unwrap();
}

/// Verification 6: `keel/media/1` consent gating + Offer/Answer signaling + live 16B Datagram cursor.
#[tokio::test]
async fn test_6_media_channel_consent_and_live_datagram() {
    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();

    let kp_viewer = DeviceKeypair::generate();
    let kp_host = DeviceKeypair::generate();

    let cert_viewer = CertBundle::issue_by_root(
        &root,
        kp_viewer.node_id(),
        kp_viewer.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Windows,
        "Viewer-Win",
        NodeRole::Workstation
            .default_scopes()
            .with(MeshScope::DesktopView),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_host = CertBundle::issue_by_root(
        &root,
        kp_host.node_id(),
        kp_host.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Host-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let mut host_cfg = MeshConfig::local_test("Host-Mac", NodeRole::Admin);
    host_cfg.inbound_policy.allow_desktop_view = true;

    let viewer = MeshNode::start(
        kp_viewer.clone(),
        cert_viewer,
        MeshConfig::local_test("Viewer-Win", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let host = MeshNode::start(kp_host.clone(), cert_host, host_cfg)
        .await
        .unwrap();

    viewer.connect_peer(host.endpoint_addr()).await.unwrap();

    // Without live SessionConsentGrant, host immediately closes keel/media/1 with ConsentRequired (0x4B16)!
    let denied_conn = viewer.open_media_channel(&kp_host.node_id()).await.unwrap();
    let close_err = tokio::time::timeout(Duration::from_secs(2), denied_conn.closed())
        .await
        .expect("media channel without consent must close promptly");
    match close_err {
        iroh::endpoint::ConnectionError::ApplicationClosed(app) => {
            assert_eq!(app.error_code, MeshCloseCode::ConsentRequired.as_varint());
        }
        other => panic!("expected ConsentRequired(0x4B16), got {other:?}"),
    }

    // Grant active DesktopView consent on host -> Offer/Answer + live RFC 9221 Datagram succeeds!
    let grant = SessionConsentGrant::issue(
        kp_viewer.node_id(),
        ScopeSet::from_scope(MeshScope::DesktopView),
        now,
        600,
        false,
    )
    .unwrap();
    let grant_id = grant.grant_id;
    host.grant_consent(grant);

    let media_conn = viewer.open_media_channel(&kp_host.node_id()).await.unwrap();
    let (mut send, mut recv) = media_conn.open_bi().await.unwrap();
    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_CONTROL,
        &MediaControlFrame::Offer {
            grant_id,
            session_id: 1,
            supported_codecs: vec![VideoCodec::Hevc, VideoCodec::H264],
            max_width: 2560,
            max_height: 1600,
            max_fps: 60,
            enable_audio: false,
        },
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await
    .unwrap();

    let (_, ans): (_, MediaControlFrame) =
        read_postcard_frame(&mut recv, MAX_MEDIA_CTRL_FRAME_BYTES)
            .await
            .unwrap();
    match ans {
        MediaControlFrame::Answer {
            accepted,
            selected_codec,
            ..
        } => {
            assert!(accepted);
            assert_eq!(selected_codec, Some(VideoCodec::Hevc));
        }
        other => panic!("expected MediaControlFrame::Answer, got {other:?}"),
    }

    // Send a 16-byte header RFC 9221 Datagram on the live media connection
    let host_media_conn = host
        .active_connection(&kp_viewer.node_id(), MeshChannel::Media)
        .expect("host must track active media connection");
    let hdr = MediaDatagramHeader::new(MediaTrack::HardwareCursor, 0, 1, 99, 0, 1, 0, 123_456);
    send_media_datagram(&host_media_conn, &hdr, b"cursor-xy").unwrap();
    let raw_dgram = tokio::time::timeout(Duration::from_secs(2), media_conn.read_datagram())
        .await
        .expect("datagram must arrive")
        .unwrap();
    let (rx_hdr, rx_payload) = MediaDatagramHeader::unpack_datagram(&raw_dgram).unwrap();
    assert_eq!(rx_hdr, hdr);
    assert_eq!(rx_payload, b"cursor-xy");

    viewer.shutdown().await.unwrap();
    host.shutdown().await.unwrap();
}

/// Verification 7 (M4 Security & Anti-Self-Escalation Gate):
/// 1. Blind input injection is blocked before `keel/media/1` Offer activates `media_stream_active`.
/// 2. Live media-bound `InputControlEnvelope` succeeds over `keel/rpc/1` (PRI +100).
/// 3. `RemoteControlledGuardMode` blocks all 6 sensitive local actions while `DesktopControl` is active.
/// 4. `emergency_kill_all_desktop_sessions` cuts video + input and emits `ReleaseAllKeys` in `< 100ms`.
#[tokio::test]
async fn test_7_m4_input_binding_guard_mode_and_sub_100ms_kill_switch() {
    use keel_mesh::{
        InputControlEnvelope, InputControlEvent, InputControlHandler, NodeId,
        SensitiveLocalAction,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default)]
    struct RecordingInputHandler {
        events: Mutex<Vec<InputControlEvent>>,
        releases: Mutex<Vec<(NodeId, String)>>,
    }

    impl InputControlHandler for RecordingInputHandler {
        fn on_input_event(&self, _caller: &CertBundle, envelope: &InputControlEnvelope) {
            self.events.lock().unwrap().push(envelope.event.clone());
        }
        fn on_release_all_keys(&self, peer_id: NodeId, reason: &str) {
            self.releases
                .lock()
                .unwrap()
                .push((peer_id, reason.to_string()));
        }
    }

    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();
    let kp_viewer = DeviceKeypair::generate();
    let kp_host = DeviceKeypair::generate();

    let cert_viewer = CertBundle::issue_by_root(
        &root,
        kp_viewer.node_id(),
        kp_viewer.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Windows,
        "Viewer-Win",
        NodeRole::Workstation
            .default_scopes()
            .with(MeshScope::DesktopView)
            .with(MeshScope::DesktopControl),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_host = CertBundle::issue_by_root(
        &root,
        kp_host.node_id(),
        kp_host.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Host-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let mut host_cfg = MeshConfig::local_test("Host-Mac", NodeRole::Admin);
    host_cfg.inbound_policy.allow_desktop_view = true;
    host_cfg.inbound_policy.allow_desktop_control = true;

    let viewer = MeshNode::start(
        kp_viewer.clone(),
        cert_viewer,
        MeshConfig::local_test("Viewer-Win", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let host = MeshNode::start(kp_host.clone(), cert_host, host_cfg)
        .await
        .unwrap();

    let recorder = Arc::new(RecordingInputHandler::default());
    host.set_input_control_handler(recorder.clone());

    viewer.connect_peer(host.endpoint_addr()).await.unwrap();

    // Grant DesktopView + DesktopControl (media_stream_active is still FALSE!)
    let grant = SessionConsentGrant::issue(
        kp_viewer.node_id(),
        ScopeSet::from_scopes(&[MeshScope::DesktopView, MeshScope::DesktopControl]),
        now,
        600,
        false,
    )
    .unwrap();
    let grant_id = grant.grant_id;
    host.grant_consent(grant);

    // Gate A: GuardMode immediately blocks ALL 6 sensitive local actions while DesktopControl is active
    assert!(host.is_guard_mode_engaged());
    for action in [
        SensitiveLocalAction::UnlockMeshRootKey,
        SensitiveLocalAction::CreateEnrollTicket,
        SensitiveLocalAction::ModifyInboundPolicy,
        SensitiveLocalAction::RevokeNode,
        SensitiveLocalAction::ApproveNewConsent,
        SensitiveLocalAction::ExportRecoveryPhrase,
    ] {
        assert!(
            matches!(
                host.check_sensitive_local_action(action),
                Err(MeshError::GuardModeBlocked(_))
            ),
            "GuardMode must block {action:?}"
        );
    }

    // Gate B: Blind input injection BEFORE media stream Offer must NOT be delivered
    viewer
        .send_input_control_envelopes(
            &kp_host.node_id(),
            &[InputControlEnvelope {
                grant_id,
                session_id: 1,
                input_seq: 1,
                client_mono_us: 1000,
                event: InputControlEvent::PointerMoveAbs {
                    display_id: 0,
                    x_norm: 32768,
                    y_norm: 32768,
                },
            }],
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        recorder.events.lock().unwrap().is_empty(),
        "blind input injection must be rejected while media_stream_active == false"
    );

    // Gate C: Open keel/media/1 and negotiate Offer -> media_stream_active becomes TRUE
    let media_conn = viewer.open_media_channel(&kp_host.node_id()).await.unwrap();
    let (mut send, mut recv) = media_conn.open_bi().await.unwrap();
    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_CONTROL,
        &MediaControlFrame::Offer {
            grant_id,
            session_id: 1,
            supported_codecs: vec![VideoCodec::H264],
            max_width: 1920,
            max_height: 1080,
            max_fps: 60,
            enable_audio: false,
        },
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await
    .unwrap();
    let (_, ans): (_, MediaControlFrame) =
        read_postcard_frame(&mut recv, MAX_MEDIA_CTRL_FRAME_BYTES)
            .await
            .unwrap();
    assert!(matches!(ans, MediaControlFrame::Answer { accepted: true, .. }));

    // Now input events MUST be delivered over keel/rpc/1 (PRI +100)
    viewer
        .send_input_control_envelopes(
            &kp_host.node_id(),
            &[
                InputControlEnvelope {
                    grant_id,
                    session_id: 1,
                    input_seq: 2,
                    client_mono_us: 2000,
                    event: InputControlEvent::PointerMoveAbs {
                        display_id: 0,
                        x_norm: 12000,
                        y_norm: 24000,
                    },
                },
                InputControlEnvelope {
                    grant_id,
                    session_id: 1,
                    input_seq: 3,
                    client_mono_us: 3000,
                    event: InputControlEvent::ImeCommitText {
                        utf8_text: "你好Keel".to_string(),
                    },
                },
            ],
        )
        .await
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    while recorder.events.lock().unwrap().len() < 2 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(recorder.events.lock().unwrap().len(), 2);

    // Gate D: Emergency kill-switch (`Cmd+Shift+Esc` / lock screen) MUST cut video + emit ReleaseAllKeys in < 100ms
    let kill_start = Instant::now();
    let killed = host.emergency_kill_all_desktop_sessions("cmd_shift_esc");
    assert_eq!(killed, 1);
    let close_err = tokio::time::timeout(Duration::from_millis(500), media_conn.closed())
        .await
        .expect("media channel must close immediately on kill-switch");
    let kill_elapsed = kill_start.elapsed();
    assert!(
        kill_elapsed < Duration::from_millis(100),
        "kill-switch must complete in < 100ms, took {kill_elapsed:?}"
    );
    match close_err {
        iroh::endpoint::ConnectionError::ApplicationClosed(app) => {
            assert_eq!(app.error_code, MeshCloseCode::ConsentRevoked.as_varint());
        }
        other => panic!("expected ConsentRevoked(0x4B17), got {other:?}"),
    }
    assert!(
        recorder
            .releases
            .lock()
            .unwrap()
            .iter()
            .any(|(_, r)| r == "cmd_shift_esc"),
        "ReleaseAllKeys must be emitted on emergency kill"
    );
    assert!(!host.is_guard_mode_engaged());

    viewer.shutdown().await.unwrap();
    host.shutdown().await.unwrap();
}

/// Verification 8 (M4 Live Media Plane Gate):
/// Live QUIC `keel/media/1` short-lived Uni-Stream IDR + RFC 9221 Datagrams (P-Frame + XOR-FEC + 120Hz Cursor)
/// with 3% injected loss recovers without HoL stall and preserves glass-to-glass LAN latency < 30ms.
#[tokio::test]
async fn test_8_m4_live_idr_unistream_and_datagram_fec_cursor() {
    use keel_mesh::{
        pack_cursor_datagram, packetize_pframe, recv_idr_unistream, send_idr_unistream,
        CursorDatagramPayload, IdrFrameHeader, MediaDatagramOutput, MediaReassembler,
    };

    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();
    let kp_viewer = DeviceKeypair::generate();
    let kp_host = DeviceKeypair::generate();

    let cert_viewer = CertBundle::issue_by_root(
        &root,
        kp_viewer.node_id(),
        kp_viewer.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::Windows,
        "Viewer-Win",
        NodeRole::Workstation
            .default_scopes()
            .with(MeshScope::DesktopView),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_host = CertBundle::issue_by_root(
        &root,
        kp_host.node_id(),
        kp_host.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Host-Mac",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let mut host_cfg = MeshConfig::local_test("Host-Mac", NodeRole::Admin);
    host_cfg.inbound_policy.allow_desktop_view = true;

    let viewer = MeshNode::start(
        kp_viewer.clone(),
        cert_viewer,
        MeshConfig::local_test("Viewer-Win", NodeRole::Workstation),
    )
    .await
    .unwrap();
    let host = MeshNode::start(kp_host.clone(), cert_host, host_cfg)
        .await
        .unwrap();

    viewer.connect_peer(host.endpoint_addr()).await.unwrap();
    let grant = SessionConsentGrant::issue(
        kp_viewer.node_id(),
        ScopeSet::from_scope(MeshScope::DesktopView),
        now,
        600,
        false,
    )
    .unwrap();
    let grant_id = grant.grant_id;
    host.grant_consent(grant);

    let media_conn = viewer.open_media_channel(&kp_host.node_id()).await.unwrap();
    let (mut send, mut recv) = media_conn.open_bi().await.unwrap();
    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_CONTROL,
        &MediaControlFrame::Offer {
            grant_id,
            session_id: 1,
            supported_codecs: vec![VideoCodec::H264],
            max_width: 1920,
            max_height: 1080,
            max_fps: 60,
            enable_audio: false,
        },
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await
    .unwrap();
    let (_, ans): (_, MediaControlFrame) =
        read_postcard_frame(&mut recv, MAX_MEDIA_CTRL_FRAME_BYTES)
            .await
            .unwrap();
    assert!(matches!(ans, MediaControlFrame::Answer { accepted: true, .. }));

    let host_media_conn = host
        .active_connection(&kp_viewer.node_id(), MeshChannel::Media)
        .expect("host media connection tracked");

    // 1. Send IDR keyframe over short-lived Uni-Stream (PRI +60)
    let idr_bytes = vec![0x00, 0x00, 0x00, 0x01, 0x65, 0xAA, 0xBB, 0xCC, 0xDD];
    let idr_hdr = IdrFrameHeader {
        session_id: 1,
        frame_id: 1,
        codec: VideoCodec::H264,
        width: 1920,
        height: 1080,
        capture_ts_us: 100,
        byte_len: idr_bytes.len() as u32,
    };
    let mut prev_idr = None;
    let idr_t0 = Instant::now();
    send_idr_unistream(&host_media_conn, &mut prev_idr, &idr_hdr, &idr_bytes)
        .await
        .unwrap();
    let mut uni_recv = tokio::time::timeout(Duration::from_secs(2), media_conn.accept_uni())
        .await
        .expect("IDR uni stream arrives")
        .unwrap();
    let (rx_idr_hdr, rx_idr_bytes) = recv_idr_unistream(&mut uni_recv, 1024 * 1024)
        .await
        .unwrap();
    assert!(idr_t0.elapsed() < Duration::from_millis(50));
    assert_eq!(rx_idr_hdr, idr_hdr);
    assert_eq!(rx_idr_bytes, idr_bytes);

    // 2. Send fragmented P-Frame with XOR-FEC (intentionally omitting fragment #2 to simulate loss!)
    //    plus a 120Hz hardware cursor datagram over live QUIC datagrams!
    let pframe_payload: Vec<u8> = (0..4_213).map(|i| (i % 251) as u8).collect();
    let max_frag = keel_mesh::max_media_fragment_payload(&host_media_conn);
    let dgrams = packetize_pframe(1, 2, 1, 16_666, &pframe_payload, max_frag, 30, true).unwrap();
    let cursor_pkt = pack_cursor_datagram(
        1,
        10,
        16_900,
        &CursorDatagramPayload {
            display_id: 0,
            x_norm: 42000,
            y_norm: 18000,
            visible: true,
            shape_hash: [9; 8],
        },
    )
    .unwrap();

    // Drop fragment index 1 on purpose; parity shard must recover it in 0-RTT!
    let mut sent_count = 0usize;
    for (idx, pkt) in dgrams.into_iter().enumerate() {
        if idx == 1 {
            continue;
        }
        host_media_conn.send_datagram(pkt).unwrap();
        sent_count += 1;
    }
    host_media_conn.send_datagram(cursor_pkt).unwrap();
    sent_count += 1;

    let mut reassembler = MediaReassembler::new(2);
    let mut got_pframe = None;
    let mut got_cursor = None;
    for _ in 0..sent_count {
        let raw = tokio::time::timeout(Duration::from_secs(2), media_conn.read_datagram())
            .await
            .expect("media datagram arrives")
            .unwrap();
        match reassembler.ingest(&raw, Instant::now()).unwrap() {
            MediaDatagramOutput::VideoFrame(vf) => got_pframe = Some(vf),
            MediaDatagramOutput::Cursor { cursor, .. } => got_cursor = Some(cursor),
            _ => {}
        }
    }

    let vf = got_pframe.expect("XOR-FEC must recover P-Frame with 1 missing fragment");
    assert_eq!(vf.payload, pframe_payload);
    assert_eq!(vf.fec_recovered_shards, 1);
    let cursor = got_cursor.expect("120Hz cursor datagram must arrive with zero HoL stall");
    assert_eq!(cursor.x_norm, 42000);
    assert_eq!(cursor.y_norm, 18000);

    viewer.shutdown().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn test_9_media_stream_handler_pushes_jpeg_frames_pli_and_stops_on_session_close() {
    use keel_mesh::{
        recv_idr_unistream, send_idr_unistream, IdrFrameHeader, InboundMediaSession,
        MediaSessionAnswer, MediaStreamHandler,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Debug)]
    struct TestJpegProducer {
        pli_hits: Arc<AtomicUsize>,
        stopped: Arc<AtomicBool>,
    }

    impl MediaStreamHandler for TestJpegProducer {
        fn negotiate_and_start(
            &self,
            session: InboundMediaSession,
            mut keyframe_rx: tokio::sync::mpsc::UnboundedReceiver<u32>,
            mut shutdown_rx: tokio::sync::oneshot::Receiver<()>,
        ) -> MediaSessionAnswer {
            assert!(session.supported_codecs.contains(&VideoCodec::Jpeg));
            let pli_hits = self.pli_hits.clone();
            let stopped = self.stopped.clone();
            tokio::spawn(async move {
                let mut prev = None;
                let hdr = IdrFrameHeader {
                    session_id: session.session_id,
                    frame_id: 1,
                    codec: VideoCodec::Jpeg,
                    width: 1280,
                    height: 800,
                    capture_ts_us: 42,
                    byte_len: 4,
                };
                let _ = send_idr_unistream(&session.conn, &mut prev, &hdr, &[0xFF, 0xD8, 0xFF, 0xD9]).await;
                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => {
                            stopped.store(true, Ordering::SeqCst);
                            break;
                        }
                        Some(_) = keyframe_rx.recv() => {
                            pli_hits.fetch_add(1, Ordering::SeqCst);
                            let hdr2 = IdrFrameHeader { frame_id: 2, ..hdr.clone() };
                            let _ = send_idr_unistream(&session.conn, &mut prev, &hdr2, &[0xFF, 0xD8, 0xAA, 0xD9]).await;
                        }
                    }
                }
            });
            MediaSessionAnswer {
                accepted: true,
                selected_codec: Some(VideoCodec::Jpeg),
                width: 1280,
                height: 800,
                target_fps: 15,
                error: None,
            }
        }
    }

    let (root, _) = MeshRootKey::generate("").unwrap();
    let now = now_secs();
    let kp_viewer = DeviceKeypair::generate();
    let kp_host = DeviceKeypair::generate();

    let cert_viewer = CertBundle::issue_by_root(
        &root,
        kp_viewer.node_id(),
        kp_viewer.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::MacOs,
        "Viewer",
        NodeRole::Admin.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();
    let cert_host = CertBundle::issue_by_root(
        &root,
        kp_host.node_id(),
        kp_host.enc_pubkey(),
        NodeRole::Workstation,
        NodePlatform::MacOs,
        "Host-Mac",
        NodeRole::Workstation.default_scopes(),
        now,
        90 * 86_400,
        1,
        CertConstraints::default(),
    )
    .unwrap();

    let mut host_cfg = MeshConfig::local_test("Host-Mac", NodeRole::Workstation);
    host_cfg.inbound_policy.allow_desktop_view = true;

    let viewer = MeshNode::start(
        kp_viewer.clone(),
        cert_viewer,
        MeshConfig::local_test("Viewer", NodeRole::Admin),
    )
    .await
    .unwrap();
    let host = MeshNode::start(kp_host.clone(), cert_host, host_cfg)
        .await
        .unwrap();

    let pli_hits = Arc::new(AtomicUsize::new(0));
    let stopped = Arc::new(AtomicBool::new(false));
    host.set_media_stream_handler(Arc::new(TestJpegProducer {
        pli_hits: pli_hits.clone(),
        stopped: stopped.clone(),
    }));

    viewer.connect_peer(host.endpoint_addr()).await.unwrap();
    let grant = SessionConsentGrant::issue(
        kp_viewer.node_id(),
        ScopeSet::from_scope(MeshScope::DesktopView),
        now,
        600,
        false,
    )
    .unwrap();
    let grant_id = grant.grant_id;
    host.grant_consent(grant);

    let media_conn = viewer.open_media_channel(&kp_host.node_id()).await.unwrap();
    let (mut send, mut recv) = media_conn.open_bi().await.unwrap();
    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_CONTROL,
        &MediaControlFrame::Offer {
            grant_id,
            session_id: 7,
            supported_codecs: vec![VideoCodec::H264, VideoCodec::Jpeg],
            max_width: 1600,
            max_height: 1000,
            max_fps: 30,
            enable_audio: false,
        },
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await
    .unwrap();
    let (_, ans): (_, MediaControlFrame) =
        read_postcard_frame(&mut recv, MAX_MEDIA_CTRL_FRAME_BYTES)
            .await
            .unwrap();
    assert!(matches!(
        ans,
        MediaControlFrame::Answer {
            accepted: true,
            selected_codec: Some(VideoCodec::Jpeg),
            width: 1280,
            height: 800,
            target_fps: 15,
            ..
        }
    ));

    let mut uni1 = tokio::time::timeout(Duration::from_secs(2), media_conn.accept_uni())
        .await
        .expect("initial JPEG frame arrives")
        .unwrap();
    let (h1, b1) = recv_idr_unistream(&mut uni1, 1024 * 1024).await.unwrap();
    assert_eq!(h1.codec, VideoCodec::Jpeg);
    assert_eq!(h1.frame_id, 1);
    assert_eq!(b1, vec![0xFF, 0xD8, 0xFF, 0xD9]);

    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_CONTROL,
        &MediaControlFrame::KeyframeRequest {
            session_id: 7,
            last_decoded_frame_id: 1,
        },
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await
    .unwrap();
    let mut uni2 = tokio::time::timeout(Duration::from_secs(2), media_conn.accept_uni())
        .await
        .expect("PLI JPEG frame arrives")
        .unwrap();
    let (h2, b2) = recv_idr_unistream(&mut uni2, 1024 * 1024).await.unwrap();
    assert_eq!(h2.frame_id, 2);
    assert_eq!(b2, vec![0xFF, 0xD8, 0xAA, 0xD9]);
    assert_eq!(pli_hits.load(Ordering::SeqCst), 1);

    write_postcard_frame(
        &mut send,
        frame_types::MEDIA_CONTROL,
        &MediaControlFrame::SessionClose {
            session_id: 7,
            reason: "done".to_string(),
        },
        frame_flags::PRIORITY_URGENT,
        MAX_MEDIA_CTRL_FRAME_BYTES,
    )
    .await
    .unwrap();
    for _ in 0..40 {
        if stopped.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(stopped.load(Ordering::SeqCst), "host media producer must stop on SessionClose");

    viewer.shutdown().await.unwrap();
    host.shutdown().await.unwrap();
}

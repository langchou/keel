use super::*;
use crate::diagnostics::LogRingBuffer;
use crate::remote::p2p::load_or_create_secret_key;
use crate::types::DeviceScope;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn test_two_node_iroh_p2p_pairing_rpc_catchup_and_revocation() {
    let host_dir = tempfile::tempdir().unwrap();
    let client_dir = tempfile::tempdir().unwrap();

    // Verify persistent Ed25519 key round-trip
    let k1 = load_or_create_secret_key(host_dir.path()).unwrap();
    let k2 = load_or_create_secret_key(host_dir.path()).unwrap();
    assert_eq!(k1.public(), k2.public());

    let workspace_dir = host_dir.path().join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();
    let sample_file = workspace_dir.join("README.md");
    std::fs::write(&sample_file, "# Remote Keel\n\nLine 2\nLine 3\n").unwrap();
    let env_secret = workspace_dir.join(".env");
    std::fs::write(&env_secret, "SECRET_TOKEN=topsecret\n").unwrap();

    // 1. Boot headless host kernel + iroh P2P server (RelayMode::Disabled for deterministic offline test)
    let logs = Arc::new(LogRingBuffer::default_capacity());
    let kernel = KernelServices::open_in_dir(host_dir.path().to_path_buf(), logs, None).unwrap();
    kernel
        .store
        .add_repo("remote-ws".to_string(), workspace_dir.display().to_string())
        .unwrap();
    let server = KeelP2pServer::start(
        kernel.clone(),
        P2pServerConfig {
            host_name: "Mac-Mini-Test".to_string(),
            relay: P2pRelayConfig::Disabled,
        },
    )
    .await
    .unwrap();

    let status = server.status();
    assert!(status.running);
    assert_eq!(status.host_name, "Mac-Mini-Test");
    assert_eq!(status.paired_device_count, 0);

    // 2. Host mints one-time QR pairing ticket (only allows Read, Chat, Approve)
    let ticket_info = server
        .create_pairing_ticket(
            300,
            Some(vec![
                DeviceScope::Read,
                DeviceScope::Chat,
                DeviceScope::Approve,
            ]),
        )
        .unwrap();
    assert!(ticket_info.uri.starts_with("keel://pair?v=1&t="));

    // 3. Boot independent client iroh node (simulating iOS/Android/Laptop)
    let client_key = load_or_create_secret_key(client_dir.path()).unwrap();
    let client = KeelP2pClient::start(client_key, P2pRelayConfig::Disabled)
        .await
        .unwrap();

    // Attempt to escalate privileges by requesting Write & DesktopControl -> MUST be narrowed!
    let paired = client
        .pair_with_ticket(
            &ticket_info.uri,
            "My iPhone",
            "ios",
            vec![
                DeviceScope::Read,
                DeviceScope::Chat,
                DeviceScope::Write,
                DeviceScope::DesktopControl,
            ],
        )
        .await
        .unwrap();

    assert_eq!(paired.host_name, "Mac-Mini-Test");
    assert_eq!(paired.granted_scopes, vec![DeviceScope::Read, DeviceScope::Chat]);
    assert!(!paired.granted_scopes.contains(&DeviceScope::Write));
    assert!(!paired.granted_scopes.contains(&DeviceScope::DesktopControl));

    // Replaying the same one-time pairing token MUST fail!
    let replay_err = client
        .pair_with_ticket(&ticket_info.uri, "Replay Device", "ios", vec![DeviceScope::Read])
        .await;
    assert!(replay_err.is_err(), "one-time pairing token must not be reusable");

    // 4. Execute real cross-node RPCs over QUIC
    let ping_seq = paired.conn.ping().await.unwrap();
    assert!(ping_seq >= 1);

    let boot = paired
        .conn
        .call_rpc("bootstrap_state", json!({}))
        .await
        .unwrap();
    assert!(boot["projects"].is_array());

    // Create a thread remotely (allowed by `Chat` scope)
    let created = paired
        .conn
        .call_rpc(
            "create_thread",
            json!({ "req": { "slug": "from-iphone", "repo": "global" } }),
        )
        .await
        .unwrap();
    assert_eq!(created["slug"], "from-iphone");

    // Read a local file with `#L2-L3` remotely (allowed by `Read` scope)
    let file_resp = paired
        .conn
        .call_rpc(
            "read_local_file",
            json!({ "path": format!("{}#L2-L3", sample_file.display()) }),
        )
        .await
        .unwrap();
    assert_eq!(file_resp["kind"], "markdown");
    assert_eq!(file_resp["startLine"], 2);
    assert_eq!(file_resp["endLine"], 3);
    assert!(file_resp["content"].as_str().unwrap().contains("Remote Keel"));

    // Reading outside registered workspace or sensitive files remotely MUST be denied!
    let escape_err = paired
        .conn
        .call_rpc(
            "read_local_file",
            json!({ "path": host_dir.path().join("keel.db").display().to_string() }),
        )
        .await;
    assert!(
        escape_err.is_err(),
        "remote read outside registered workspace must be denied"
    );
    let env_err = paired
        .conn
        .call_rpc(
            "read_local_file",
            json!({ "path": env_secret.display().to_string() }),
        )
        .await;
    assert!(env_err.is_err(), "remote read of .env must be denied");
    let ssh_err = paired
        .conn
        .call_rpc("read_local_file", json!({ "path": "~/.ssh/id_rsa" }))
        .await;
    assert!(ssh_err.is_err(), "remote read of ~/.ssh/id_rsa must be denied");

    // Calling a `Write`-scoped RPC (`add_repo`) MUST be rejected with FORBIDDEN!
    let forbidden = paired
        .conn
        .call_rpc("add_repo", json!({ "name": "hack", "path": "/tmp" }))
        .await;
    let err_msg = forbidden.unwrap_err().to_string();
    assert!(
        err_msg.contains("FORBIDDEN"),
        "expected FORBIDDEN error, got: {err_msg}"
    );

    // 5. Subscribe to live event stream from `since_seq = paired.latest_seq`
    let mut sub = paired.conn.subscribe_events(paired.latest_seq).await.unwrap();
    let live_ev = kernel
        .event_bus
        .publish("acp:session_update", json!({ "threadId": "t-1", "text": "hello" }));

    let received = tokio::time::timeout(Duration::from_secs(5), sub.next_event())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(received.seq, live_ev.seq);
    assert_eq!(received.event, "acp:session_update");
    assert_eq!(received.payload["text"], "hello");

    // 6. Simulate mobile disconnect -> offline events happen on host -> reconnect with `since_seq`
    drop(sub);
    paired.conn.close();
    let offline_1 = kernel
        .event_bus
        .publish("orchestration:child_update", json!({ "step": 1 }));
    let offline_2 = kernel
        .event_bus
        .publish("orchestration:quiescence", json!({ "pendingCount": 0 }));

    let reconnected = client.connect_host(paired.endpoint_addr.clone()).await.unwrap();
    let mut sub2 = reconnected.subscribe_events(received.seq).await.unwrap();

    let caught_1 = tokio::time::timeout(Duration::from_secs(5), sub2.next_event())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let caught_2 = tokio::time::timeout(Duration::from_secs(5), sub2.next_event())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(caught_1.seq, offline_1.seq);
    assert_eq!(caught_2.seq, offline_2.seq);

    // 7. Instant revocation MUST tear down active connection AND block subsequent RPCs!
    let revoked = server.revoke_device(&client.endpoint_id()).unwrap();
    assert!(revoked);

    // Active stream should terminate promptly
    let stream_end = tokio::time::timeout(Duration::from_secs(3), sub2.next()).await;
    assert!(
        matches!(stream_end, Ok(Ok(None)) | Ok(Err(_))),
        "revoked client's active event stream must close immediately, got: {stream_end:?}"
    );

    // New dial + RPC from revoked device MUST fail with UNAUTHORIZED
    let fresh_conn = client.connect_host(paired.endpoint_addr).await.unwrap();
    let unauth = fresh_conn.call_rpc("bootstrap_state", json!({})).await;
    let unauth_msg = unauth.unwrap_err().to_string();
    assert!(
        unauth_msg.contains("UNAUTHORIZED"),
        "expected UNAUTHORIZED after revocation, got: {unauth_msg}"
    );

    fresh_conn.close();
    client.close().await;
    server.stop().await;
}

#[tokio::test]
async fn test_remote_host_manager_multi_host_pair_rpc_and_event_forwarding() {
    struct RecordingSink {
        events: std::sync::Mutex<Vec<(String, serde_json::Value)>>,
    }
    impl crate::traits::EventSink for RecordingSink {
        fn emit_json(&self, event: &str, payload: serde_json::Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    let host_dir = tempfile::tempdir().unwrap();
    let desktop_dir = tempfile::tempdir().unwrap();

    // 1. Start permanent headless host
    let host_logs = Arc::new(LogRingBuffer::default_capacity());
    let host_kernel =
        KernelServices::open_in_dir(host_dir.path().to_path_buf(), host_logs, None).unwrap();
    let server = KeelP2pServer::start(
        host_kernel.clone(),
        P2pServerConfig {
            host_name: "Linux-Build-Box".to_string(),
            relay: P2pRelayConfig::Disabled,
        },
    )
    .await
    .unwrap();
    let ticket = server
        .create_pairing_ticket(300, Some(DeviceScope::full_owner_scopes()))
        .unwrap();

    // 2. Start desktop RemoteHostManager with its own SQLite store & event sink
    let desktop_store = Arc::new(crate::store::Store::open_in_dir(desktop_dir.path().to_path_buf()).unwrap());
    let sink = Arc::new(RecordingSink {
        events: std::sync::Mutex::new(Vec::new()),
    });
    let mgr = RemoteHostManager::with_relay(desktop_store, sink.clone(), P2pRelayConfig::Disabled);

    // Pair from desktop -> host
    let paired = mgr
        .pair_host(&ticket.uri, Some("MacBook-Pro".to_string()))
        .await
        .unwrap();
    assert_eq!(paired.host_name, "Linux-Build-Box");
    assert_eq!(paired.state, "connected");

    // 3. Call remote RPC through RemoteHostManager
    let thread = mgr
        .call_rpc(
            &paired.endpoint_id,
            "create_thread",
            json!({ "req": { "slug": "overnight-refactor", "repo": "global" } }),
        )
        .await
        .unwrap();
    assert_eq!(thread["slug"], "overnight-refactor");

    // 4. Publish event on host -> verify forwarded to desktop EventSink as `remote:host_event`
    host_kernel
        .event_bus
        .publish("acp:session_update", json!({ "threadId": thread["id"], "text": "streaming" }));

    let mut saw_forwarded = false;
    for _ in 0..40 {
        let snap = sink.events.lock().unwrap().clone();
        if snap.iter().any(|(name, p)| {
            name == "remote:host_event"
                && p["hostId"] == paired.endpoint_id
                && p["event"] == "acp:session_update"
                && p["payload"]["text"] == "streaming"
        }) {
            saw_forwarded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(saw_forwarded, "expected remote:host_event to reach desktop EventSink");

    // 5. Disconnect & remove host cleanly
    assert!(mgr.remove_host(&paired.endpoint_id).unwrap());
    assert!(mgr.list_host_statuses().unwrap().is_empty());

    mgr.shutdown().await;
    server.stop().await;
}

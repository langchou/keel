use axum::extract::State as AxumState;
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use keel_server::{
    build_account_router, compute_pkce_s256_challenge, default_allow_dev_login, AccountApiState,
    AccountServerConfig, AccountStore, ServerPaths,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

struct SpawnedServer {
    base_url: String,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for SpawnedServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_account_server(mut config: AccountServerConfig, store: AccountStore) -> SpawnedServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral account server");
    let addr: SocketAddr = listener.local_addr().expect("local_addr");
    if config.public_url == "http://127.0.0.1:8791" {
        config.public_url = format!("http://{addr}");
    }
    config.listen_addr = addr.to_string();

    let state = AccountApiState::new(config, store).expect("build account state");
    let router = build_account_router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    SpawnedServer {
        base_url: format!("http://{addr}"),
        handle,
    }
}

fn no_redirect_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client")
}

#[derive(Clone)]
struct MockGoogleState {
    expected_client_id: String,
    expected_client_secret: String,
    expected_redirect_uri: String,
    codes: Arc<Mutex<HashMap<String, MockAuthCode>>>,
    tokens: Arc<Mutex<HashMap<String, MockGoogleUser>>>,
}

#[derive(Clone)]
struct MockAuthCode {
    code_challenge: String,
    nonce: String,
    user: MockGoogleUser,
}

#[derive(Clone)]
struct MockGoogleUser {
    sub: String,
    email: String,
    email_verified: bool,
    name: String,
    picture: Option<String>,
}

async fn spawn_mock_google(state: MockGoogleState) -> SpawnedServer {
    let router = Router::new()
        .route("/token", post(mock_google_token))
        .route("/userinfo", get(mock_google_userinfo))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock google");
    let addr = listener.local_addr().expect("mock google addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    SpawnedServer {
        base_url: format!("http://{addr}"),
        handle,
    }
}

async fn mock_google_token(
    AxumState(state): AxumState<MockGoogleState>,
    body: String,
) -> (StatusCode, Json<Value>) {
    let params: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();

    if params.get("grant_type").map(String::as_str) != Some("authorization_code") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unsupported_grant_type" })),
        );
    }
    if params.get("client_id").map(String::as_str) != Some(state.expected_client_id.as_str())
        || params.get("client_secret").map(String::as_str)
            != Some(state.expected_client_secret.as_str())
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid_client" })),
        );
    }
    if params.get("redirect_uri").map(String::as_str) != Some(state.expected_redirect_uri.as_str())
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "redirect_uri_mismatch" })),
        );
    }

    let Some(code) = params.get("code") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_request" })),
        );
    };
    let Some(verifier) = params.get("code_verifier") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing_code_verifier" })),
        );
    };

    let auth_code = state.codes.lock().unwrap().remove(code);
    let Some(auth_code) = auth_code else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant" })),
        );
    };

    // Enforce RFC 7636 PKCE S256 verification on the mock Google server!
    let computed_challenge = compute_pkce_s256_challenge(verifier);
    if computed_challenge != auth_code.code_challenge {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_pkce_verifier" })),
        );
    }

    let access_token = format!("mock_google_at_{}", auth_code.user.sub);
    state
        .tokens
        .lock()
        .unwrap()
        .insert(access_token.clone(), auth_code.user.clone());

    let jwt_header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#);
    let jwt_payload = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&json!({
            "iss": "https://accounts.google.com",
            "sub": auth_code.user.sub,
            "email": auth_code.user.email,
            "nonce": auth_code.nonce,
        }))
        .unwrap(),
    );
    let id_token = format!("{jwt_header}.{jwt_payload}.mock_signature");

    (
        StatusCode::OK,
        Json(json!({
            "access_token": access_token,
            "token_type": "Bearer",
            "expires_in": 3600,
            "id_token": id_token,
        })),
    )
}

async fn mock_google_userinfo(
    AxumState(state): AxumState<MockGoogleState>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let user = state.tokens.lock().unwrap().get(token).cloned();
    let Some(user) = user else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid_token" })),
        );
    };
    (
        StatusCode::OK,
        Json(json!({
            "sub": user.sub,
            "email": user.email,
            "email_verified": user.email_verified,
            "name": user.name,
            "picture": user.picture,
        })),
    )
}

fn extract_cookie_pair(resp: &reqwest::Response) -> Option<String> {
    for val in resp.headers().get_all(header::SET_COOKIE) {
        let Ok(s) = val.to_str() else { continue };
        if let Some(first) = s.split(';').next() {
            if first.trim().starts_with("keel_session=") {
                return Some(first.trim().to_string());
            }
        }
    }
    None
}

#[tokio::test]
async fn healthz_providers_isolation_and_dev_login_auto_policy() {
    assert!(default_allow_dev_login("http://127.0.0.1:8791", false));
    assert!(default_allow_dev_login("http://localhost:8791", false));
    assert!(!default_allow_dev_login("http://127.0.0.1:8791", true));
    assert!(!default_allow_dev_login("https://keel.example.com", false));

    let tmp = tempfile::tempdir().expect("tempdir");
    let paths = ServerPaths::new(tmp.path());
    assert_eq!(paths.account_db_path(), tmp.path().join("account.db"));

    let store = AccountStore::open(paths.account_db_path()).expect("open account db");
    let server = spawn_account_server(AccountServerConfig::default(), store).await;
    let client = no_redirect_client();

    let health: Value = client
        .get(format!("{}/healthz", server.base_url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ok"], true);
    assert_eq!(health["service"], "keel-account");
    assert_eq!(health["googleEnabled"], false);
    assert_eq!(health["devLoginEnabled"], true);

    let providers: Value = client
        .get(format!("{}/api/auth/providers", server.base_url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(providers["ok"], true);
    assert_eq!(providers["emailAuthEnabled"], true);
    assert_eq!(providers["googleEnabled"], false);
    assert_eq!(providers["devLoginEnabled"], true);

    // Internal SuperNode ops routes MUST NEVER be exposed on public account router.
    for ops_path in ["/v1/hub/bots", "/v1/hub/peers", "/status"] {
        let resp = client
            .get(format!("{}{ops_path}", server.base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "ops path {ops_path} must not exist on public account router"
        );
    }

    // Unconfigured Google OAuth must return 503 JSON or HTML referencing env vars.
    let g_json = client
        .get(format!("{}/api/auth/google/start", server.base_url))
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(g_json.status(), StatusCode::SERVICE_UNAVAILABLE);
    let g_body = g_json.text().await.unwrap();
    assert!(g_body.contains("KEEL_GOOGLE_CLIENT_ID"));
    assert!(g_body.contains("KEEL_GOOGLE_CLIENT_SECRET"));

    let g_html = client
        .get(format!("{}/api/auth/google/start", server.base_url))
        .header(header::ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(g_html.status(), StatusCode::SERVICE_UNAVAILABLE);
    let g_html_text = g_html.text().await.unwrap();
    assert!(g_html_text.contains("KEEL_GOOGLE_CLIENT_ID"));
    assert!(g_html_text.contains("KEEL_GOOGLE_CLIENT_SECRET"));
}

#[tokio::test]
async fn email_auth_sessions_profile_mesh_devices_and_recovery_vault_lifecycle() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("account.db");
    let store = AccountStore::open(&db_path).expect("open db");
    let server = spawn_account_server(AccountServerConfig::default(), store).await;
    let client = no_redirect_client();

    // Register web user
    let reg_resp = client
        .post(format!("{}/api/auth/register", server.base_url))
        .json(&json!({
            "email": "Alice@Example.com",
            "password": "super-secret-password",
            "displayName": "Alice Chen",
            "clientType": "web",
            "deviceName": "Safari macOS",
            "deviceOs": "macos"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::OK);
    let set_cookie_raw = reg_resp
        .headers()
        .get(header::SET_COOKIE)
        .expect("web register must set cookie")
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie_raw.contains("HttpOnly"));
    assert!(set_cookie_raw.contains("SameSite=Lax"));
    assert!(set_cookie_raw.contains("Max-Age=2592000"));
    let web_cookie = extract_cookie_pair(&reg_resp).expect("keel_session cookie");

    let reg_json: Value = reg_resp.json().await.unwrap();
    assert_eq!(reg_json["ok"], true);
    let web_token = reg_json["token"].as_str().unwrap().to_string();
    assert!(web_token.starts_with("keel_acc_"));
    assert_eq!(reg_json["user"]["email"], "alice@example.com");
    assert_eq!(reg_json["user"]["hasPassword"], true);
    assert_eq!(reg_json["user"]["displayName"], "Alice Chen");
    let web_session_id = reg_json["session"]["id"].as_str().unwrap().to_string();

    // Verify plaintext token is NEVER stored in SQLite!
    let db_bytes = std::fs::read(&db_path).expect("read sqlite file");
    assert!(
        !db_bytes
            .windows(web_token.len())
            .any(|w| w == web_token.as_bytes()),
        "raw session token must never be stored in plaintext in account.db"
    );

    // Duplicate email rejected with 409 Conflict
    let dup = client
        .post(format!("{}/api/auth/register", server.base_url))
        .json(&json!({
            "email": "alice@example.com",
            "password": "another-password"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup.status(), StatusCode::CONFLICT);

    // Wrong password rejected with 401
    let bad_login = client
        .post(format!("{}/api/auth/login", server.base_url))
        .json(&json!({
            "email": "alice@example.com",
            "password": "wrong-password"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_login.status(), StatusCode::UNAUTHORIZED);

    // Second login from desktop client (no Set-Cookie header, Bearer token returned)
    let desk_resp = client
        .post(format!("{}/api/auth/login", server.base_url))
        .json(&json!({
            "email": "alice@example.com",
            "password": "super-secret-password",
            "clientType": "desktop",
            "deviceName": "MacBook Pro M4",
            "deviceOs": "macos",
            "meshNodeId": "node_mac_001"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(desk_resp.status(), StatusCode::OK);
    assert!(desk_resp.headers().get(header::SET_COOKIE).is_none());
    let desk_json: Value = desk_resp.json().await.unwrap();
    let desk_token = desk_json["token"].as_str().unwrap().to_string();
    let desk_session_id = desk_json["session"]["id"].as_str().unwrap().to_string();
    assert_ne!(desk_session_id, web_session_id);

    // Cookie auth works on /api/account/me
    let me_cookie: Value = client
        .get(format!("{}/api/account/me", server.base_url))
        .header(header::COOKIE, &web_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me_cookie["ok"], true);
    assert_eq!(me_cookie["currentSessionId"], web_session_id);
    assert_eq!(me_cookie["meshDevicesCount"], 0);
    assert_eq!(me_cookie["hasRecoveryVault"], false);
    assert!(me_cookie["recoveryVaultMeta"].is_null());

    // Update profile displayName + avatarUrl, then update displayName only (preserves avatarUrl)
    let p1: Value = client
        .patch(format!("{}/api/account/profile", server.base_url))
        .bearer_auth(&desk_token)
        .json(&json!({
            "displayName": "Alice C.",
            "avatarUrl": "https://cdn.example.com/alice.png"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p1["user"]["displayName"], "Alice C.");
    assert_eq!(p1["user"]["avatarUrl"], "https://cdn.example.com/alice.png");

    let p2: Value = client
        .patch(format!("{}/api/account/profile", server.base_url))
        .bearer_auth(&desk_token)
        .json(&json!({ "displayName": "Alice Updated" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p2["user"]["displayName"], "Alice Updated");
    assert_eq!(p2["user"]["avatarUrl"], "https://cdn.example.com/alice.png");

    // Register & update Personal Mesh devices
    let dev1: Value = client
        .post(format!("{}/api/account/mesh/devices/register", server.base_url))
        .bearer_auth(&desk_token)
        .json(&json!({
            "meshId": "mesh_alpha_001",
            "nodeId": "node_mac_001",
            "deviceName": "MacBook Pro",
            "role": "admin",
            "os": "macos",
            "arch": "aarch64",
            "relayUrl": "https://relay.example.com/",
            "capabilities": ["sync", "exec", "desktop-view"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev1["ok"], true);
    assert_eq!(dev1["device"]["nodeId"], "node_mac_001");
    assert_eq!(dev1["device"]["capabilities"].as_array().unwrap().len(), 3);
    let dev1_id = dev1["device"]["id"].as_str().unwrap().to_string();

    // Upsert same nodeId updates in-place keeping id
    let dev1_updated: Value = client
        .post(format!("{}/api/account/mesh/devices/register", server.base_url))
        .bearer_auth(&desk_token)
        .json(&json!({
            "meshId": "mesh_alpha_001",
            "nodeId": "node_mac_001",
            "deviceName": "MacBook Pro M4 Max",
            "role": "admin",
            "os": "macos",
            "arch": "aarch64",
            "capabilities": ["sync", "exec"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev1_updated["device"]["id"], dev1_id);
    assert_eq!(dev1_updated["device"]["deviceName"], "MacBook Pro M4 Max");

    let devices_list: Value = client
        .get(format!("{}/api/account/mesh/devices", server.base_url))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(devices_list["devices"].as_array().unwrap().len(), 1);

    // Zero-Knowledge Recovery Vault lifecycle
    let empty_vault: Value = client
        .get(format!("{}/api/account/mesh/recovery-vault", server.base_url))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(empty_vault["vault"].is_null());

    let put_vault: Value = client
        .put(format!("{}/api/account/mesh/recovery-vault", server.base_url))
        .bearer_auth(&desk_token)
        .json(&json!({
            "meshId": "mesh_alpha_001",
            "meshFingerprint": "kmesh#a1b2c3d4",
            "meshName": "Alice Personal Mesh",
            "vaultVersion": 1,
            "kdfAlg": "pbkdf2-hmac-sha256-v1",
            "kdfIterations": 200000,
            "kdfSaltB64": URL_SAFE_NO_PAD.encode([7u8; 16]),
            "cipherAlg": "xchacha20-poly1305",
            "nonceB64": URL_SAFE_NO_PAD.encode([9u8; 24]),
            "ciphertextB64": URL_SAFE_NO_PAD.encode(b"opaque-encrypted-root-key-blob")
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(put_vault["ok"], true);
    assert_eq!(put_vault["meta"]["meshFingerprint"], "kmesh#a1b2c3d4");
    assert_eq!(put_vault["meta"]["cipherAlg"], "xchacha20-poly1305");

    let got_vault: Value = client
        .get(format!("{}/api/account/mesh/recovery-vault", server.base_url))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        got_vault["vault"]["ciphertextB64"],
        URL_SAFE_NO_PAD.encode(b"opaque-encrypted-root-key-blob")
    );

    let me_after: Value = client
        .get(format!("{}/api/account/me", server.base_url))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me_after["meshDevicesCount"], 1);
    assert_eq!(me_after["hasRecoveryVault"], true);
    assert_eq!(me_after["recoveryVaultMeta"]["meshName"], "Alice Personal Mesh");

    // Delete mesh device & recovery vault
    let del_dev: Value = client
        .delete(format!(
            "{}/api/account/mesh/devices/node_mac_001",
            server.base_url
        ))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(del_dev["deleted"], true);

    let del_vault: Value = client
        .delete(format!("{}/api/account/mesh/recovery-vault", server.base_url))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(del_vault["deleted"], true);

    // Sessions list + revoke desktop session from web session
    let sessions: Value = client
        .get(format!("{}/api/account/sessions", server.base_url))
        .header(header::COOKIE, &web_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);

    let revoke: Value = client
        .delete(format!(
            "{}/api/account/sessions/{desk_session_id}",
            server.base_url
        ))
        .header(header::COOKIE, &web_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(revoke["revoked"], true);

    // Revoked desktop token immediately returns 401
    let revoked_check = client
        .get(format!("{}/api/account/me", server.base_url))
        .bearer_auth(&desk_token)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked_check.status(), StatusCode::UNAUTHORIZED);

    // Logout web session clears cookie and invalidates session
    let logout = client
        .post(format!("{}/api/auth/logout", server.base_url))
        .header(header::COOKIE, &web_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::OK);
    let cleared = logout
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(cleared.contains("Max-Age=0"));

    let after_logout = client
        .get(format!("{}/api/account/me", server.base_url))
        .header(header::COOKIE, &web_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mock_google_oauth_end_to_end_web_and_desktop_flows_with_replay_and_unlink_guards() {
    let codes = Arc::new(Mutex::new(HashMap::new()));
    let tokens = Arc::new(Mutex::new(HashMap::new()));

    // Bind account server first so we know its exact callback URL for mock Google validation.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind account listener");
    let account_addr = listener.local_addr().unwrap();
    let public_url = format!("https://keel-test.local:{}", account_addr.port());
    let expected_callback = format!("{public_url}/api/auth/google/callback");

    let mock_google_state = MockGoogleState {
        expected_client_id: "test-google-client-id".to_string(),
        expected_client_secret: "test-google-client-secret".to_string(),
        expected_redirect_uri: expected_callback.clone(),
        codes: codes.clone(),
        tokens: tokens.clone(),
    };
    let mock_google = spawn_mock_google(mock_google_state).await;

    let store = AccountStore::open_in_memory().expect("in-memory store");
    let cfg = AccountServerConfig {
        listen_addr: account_addr.to_string(),
        public_url: public_url.clone(),
        google_client_id: Some("test-google-client-id".to_string()),
        google_client_secret: Some("test-google-client-secret".to_string()),
        google_redirect_uri: Some(expected_callback),
        google_auth_base_url: format!("{}/authorize", mock_google.base_url),
        google_token_url: format!("{}/token", mock_google.base_url),
        google_userinfo_url: format!("{}/userinfo", mock_google.base_url),
        allow_dev_login: false,
        web_dist_dir: None,
        cors_origins: AccountServerConfig::default().cors_origins,
    };
    let state = AccountApiState::new(cfg, store).expect("account state");
    let router = build_account_router(state);
    let _server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let base_url = format!("http://{account_addr}");
    let client = no_redirect_client();

    // 0. Dev login MUST be 403 when disabled!
    let dev_denied = client
        .post(format!("{base_url}/api/auth/dev-login"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(dev_denied.status(), StatusCode::FORBIDDEN);

    // 1. Open redirect attempts MUST be rejected with 400!
    for bad_url in [
        format!("{base_url}/api/auth/google/start?client=web&redirect_uri=https://evil.com/pwn"),
        format!("{base_url}/api/auth/google/start?client=web&redirect_uri=//evil.com/pwn"),
        format!("{base_url}/api/auth/google/start?client=desktop&redirect_uri=https://evil.com/oauth/callback"),
        format!("{base_url}/api/auth/google/start?client=desktop&redirect_uri=http://127.0.0.1:54321/not-oauth"),
        format!("{base_url}/api/auth/google/start?client=ios&redirect_uri=keel://evil/callback"),
    ] {
        let resp = client.get(&bad_url).send().await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "disallowed redirect_uri must return 400 for {bad_url}"
        );
    }

    // 2. WEB FLOW: start -> mock Google auth -> callback -> Secure HttpOnly cookie + redirect
    let web_start = client
        .get(format!(
            "{base_url}/api/auth/google/start?client=web&redirect_uri=/account?loggedIn=google"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(web_start.status(), StatusCode::FOUND);
    let auth_loc = web_start
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let parsed_auth = url::Url::parse(&auth_loc).expect("valid auth redirect url");
    let auth_params: HashMap<String, String> = parsed_auth.query_pairs().into_owned().collect();
    assert_eq!(auth_params.get("scope").map(String::as_str), Some("openid email profile"));
    assert_eq!(auth_params.get("code_challenge_method").map(String::as_str), Some("S256"));
    assert_eq!(auth_params.get("prompt").map(String::as_str), Some("select_account"));
    let web_state = auth_params.get("state").unwrap().clone();
    let web_challenge = auth_params.get("code_challenge").unwrap().clone();
    let web_nonce = auth_params.get("nonce").unwrap().clone();

    codes.lock().unwrap().insert(
        "google_code_web_1".to_string(),
        MockAuthCode {
            code_challenge: web_challenge,
            nonce: web_nonce,
            user: MockGoogleUser {
                sub: "google-sub-bob-99".to_string(),
                email: "bob@gmail.com".to_string(),
                email_verified: true,
                name: "Bob Builder".to_string(),
                picture: Some("https://lh3.googleusercontent.com/bob.png".to_string()),
            },
        },
    );

    let web_cb = client
        .get(format!(
            "{base_url}/api/auth/google/callback?code=google_code_web_1&state={web_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(web_cb.status(), StatusCode::FOUND);
    assert_eq!(
        web_cb.headers().get(header::LOCATION).unwrap().to_str().unwrap(),
        "/account?loggedIn=google"
    );
    let set_cookie = web_cb
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Secure"), "https public_url must mark cookie Secure");
    let bob_cookie = extract_cookie_pair(&web_cb).expect("bob cookie");

    // Replay of the exact same OAuth state MUST fail with 400!
    let replay_cb = client
        .get(format!(
            "{base_url}/api/auth/google/callback?code=google_code_web_1&state={web_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_cb.status(), StatusCode::BAD_REQUEST);

    // Bob's /api/account/me reflects Google OAuth profile
    let bob_me: Value = client
        .get(format!("{base_url}/api/account/me"))
        .header(header::COOKIE, &bob_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_me["user"]["email"], "bob@gmail.com");
    assert_eq!(bob_me["user"]["emailVerified"], true);
    assert_eq!(bob_me["user"]["hasPassword"], false);
    assert_eq!(bob_me["providers"][0]["provider"], "google");

    // Lockout protection: Bob cannot unlink Google because he has no password!
    let unlink_blocked = client
        .delete(format!("{base_url}/api/account/providers/google"))
        .header(header::COOKIE, &bob_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(unlink_blocked.status(), StatusCode::BAD_REQUEST);

    // 3. DESKTOP FLOW + VERIFIED-EMAIL ACCOUNT LINKING + ONE-TIME EXCHANGE CODE
    let reg_carol = client
        .post(format!("{base_url}/api/auth/register"))
        .json(&json!({
            "email": "carol@gmail.com",
            "password": "carol-strong-password",
            "displayName": "Carol Lin",
            "clientType": "desktop"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_carol.status(), StatusCode::OK);
    let carol_id = reg_carol.json::<Value>().await.unwrap()["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let desk_start = client
        .get(format!(
            "{base_url}/api/auth/google/start?client=desktop&redirect_uri=http%3A%2F%2F127.0.0.1%3A54321%2Foauth%2Fcallback&device_name=Carol-Mac&device_os=macos&mesh_node_id=node_carol"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(desk_start.status(), StatusCode::FOUND);
    let desk_auth_url = url::Url::parse(
        desk_start
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let desk_params: HashMap<String, String> = desk_auth_url.query_pairs().into_owned().collect();
    let desk_state = desk_params.get("state").unwrap().clone();

    codes.lock().unwrap().insert(
        "google_code_desktop_carol".to_string(),
        MockAuthCode {
            code_challenge: desk_params.get("code_challenge").unwrap().clone(),
            nonce: desk_params.get("nonce").unwrap().clone(),
            user: MockGoogleUser {
                sub: "google-sub-carol-42".to_string(),
                email: "carol@gmail.com".to_string(),
                email_verified: true,
                name: "Carol Google".to_string(),
                picture: Some("https://lh3.googleusercontent.com/carol.png".to_string()),
            },
        },
    );

    let desk_cb = client
        .get(format!(
            "{base_url}/api/auth/google/callback?code=google_code_desktop_carol&state={desk_state}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(desk_cb.status(), StatusCode::FOUND);
    let loopback_loc = desk_cb
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(loopback_loc.starts_with("http://127.0.0.1:54321/oauth/callback?"));
    let parsed_loopback = url::Url::parse(&loopback_loc).unwrap();
    let lb_params: HashMap<String, String> = parsed_loopback.query_pairs().into_owned().collect();
    let exchange_code = lb_params.get("code").unwrap().clone();
    assert!(exchange_code.starts_with("keel_code_"));
    assert_eq!(lb_params.get("state").unwrap(), &desk_state);

    // Redeem one-time exchange code
    let exchanged: Value = client
        .post(format!("{base_url}/api/auth/exchange"))
        .json(&json!({
            "code": exchange_code,
            "deviceName": "Carol MacBook",
            "deviceOs": "macos",
            "meshNodeId": "node_carol"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(exchanged["ok"], true);
    assert_eq!(exchanged["user"]["id"], carol_id, "must link to existing verified-email user");
    assert_eq!(exchanged["user"]["hasPassword"], true);
    assert_eq!(exchanged["user"]["emailVerified"], true);
    assert_eq!(exchanged["providers"][0]["provider"], "google");
    let carol_token = exchanged["token"].as_str().unwrap().to_string();

    // Replaying the one-time exchange code MUST fail with 401!
    let replay_exchange = client
        .post(format!("{base_url}/api/auth/exchange"))
        .json(&json!({ "code": exchange_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_exchange.status(), StatusCode::UNAUTHORIZED);

    // Since Carol has a password, unlinking Google succeeds cleanly!
    let unlinked: Value = client
        .delete(format!("{base_url}/api/account/providers/google"))
        .bearer_auth(&carol_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unlinked["ok"], true);
    assert_eq!(unlinked["providers"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn dev_login_simulate_google_cors_and_static_spa_traversal_guard() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dist_dir = tmp.path().join("dist");
    let assets_dir = dist_dir.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::write(dist_dir.join("index.html"), "<html><body>Keel Web SPA</body></html>").unwrap();
    std::fs::write(assets_dir.join("app.js"), "console.log('keel');").unwrap();
    std::fs::write(tmp.path().join("secret.txt"), "TOP_SECRET_DO_NOT_READ").unwrap();

    let store = AccountStore::open_in_memory().unwrap();
    let cfg = AccountServerConfig {
        web_dist_dir: Some(dist_dir),
        ..AccountServerConfig::default()
    };
    let server = spawn_account_server(cfg, store).await;
    let client = no_redirect_client();

    // Dev login with simulateGoogle attaches google provider
    let dev_resp = client
        .post(format!("{}/api/auth/dev-login", server.base_url))
        .json(&json!({
            "email": "local@keel.dev",
            "displayName": "Local Dev",
            "clientType": "web",
            "simulateGoogle": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dev_resp.status(), StatusCode::OK);
    let dev_json: Value = dev_resp.json().await.unwrap();
    assert_eq!(dev_json["providers"][0]["provider"], "google");
    assert_eq!(dev_json["user"]["email"], "local@keel.dev");

    // Allowed CORS preflight
    let cors_ok = client
        .request(reqwest::Method::OPTIONS, format!("{}/api/auth/providers", server.base_url))
        .header(header::ORIGIN, "http://localhost:5173")
        .send()
        .await
        .unwrap();
    assert_eq!(cors_ok.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        cors_ok
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        "http://localhost:5173"
    );
    assert_eq!(
        cors_ok
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .unwrap(),
        "true"
    );

    // Disallowed CORS preflight rejected without ACAO header
    let cors_bad = client
        .request(reqwest::Method::OPTIONS, format!("{}/api/auth/providers", server.base_url))
        .header(header::ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(cors_bad.status(), StatusCode::FORBIDDEN);
    assert!(cors_bad
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());

    // SPA routes serve index.html
    for spa_route in ["/", "/login", "/account", "/download"] {
        let resp = client
            .get(format!("{}{spa_route}", server.base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/html"));
        let body = resp.text().await.unwrap();
        assert!(body.contains("Keel Web SPA"));
    }

    // Static asset serves with exact MIME type
    let asset = client
        .get(format!("{}/assets/app.js", server.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), StatusCode::OK);
    assert!(asset
        .headers()
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("application/javascript"));

    // Missing static asset & unknown /api/* return 404 (never HTML fallback!)
    let missing_asset = client
        .get(format!("{}/assets/nope.js", server.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_asset.status(), StatusCode::NOT_FOUND);

    let missing_api = client
        .get(format!("{}/api/unknown-route", server.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_api.status(), StatusCode::NOT_FOUND);
    let missing_api_json: Value = missing_api.json().await.unwrap();
    assert_eq!(missing_api_json["ok"], false);

    // Strict path traversal rejection using raw HTTP/1.1 requests (bypassing client URL normalization)
    let addr_str = server.base_url.trim_start_matches("http://");
    for raw_target in [
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/assets/%2e%2e/%2e%2e/secret.txt",
        "/assets/..\\..\\secret.txt",
    ] {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr_str)
            .await
            .expect("connect raw tcp");
        let req = format!(
            "GET {raw_target} HTTP/1.1\r\nHost: {addr_str}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).await.unwrap();
        assert!(
            buf.starts_with("HTTP/1.1 400 "),
            "traversal target {raw_target} must be rejected with 400, got: {}",
            buf.lines().next().unwrap_or("")
        );
        assert!(!buf.contains("TOP_SECRET_DO_NOT_READ"));
    }

    // Symlink escape inside web_dist_dir MUST be rejected with 403 Forbidden
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            tmp.path().join("secret.txt"),
            tmp.path().join("dist").join("escape.txt"),
        )
        .unwrap();
        let sym_resp = client
            .get(format!("{}/escape.txt", server.base_url))
            .send()
            .await
            .unwrap();
        assert_eq!(sym_resp.status(), StatusCode::FORBIDDEN);
        let sym_body = sym_resp.text().await.unwrap();
        assert!(!sym_body.contains("TOP_SECRET_DO_NOT_READ"));
    }
}

use crate::account_store::{
    compute_pkce_s256_challenge, hash_password, normalize_client_type, verify_password,
    AccountStore, AccountStoreError, AuthenticatedSession, GoogleUserProfile,
    RegisterMeshDeviceInput, UpsertRecoveryVaultInput, SESSION_TTL_SECS,
};
use crate::config::AccountServerConfig;
use crate::error::{ServerError, ServerResult};
use crate::mobile_gateway::{build_mobile_gateway_router, MobileGatewayState};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::header::{
    self, HeaderName, HeaderValue, ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_HEADERS,
    ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_MAX_AGE,
    CACHE_CONTROL, CONTENT_TYPE, LOCATION, ORIGIN, SET_COOKIE, VARY,
};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::path::{Component, Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;

/// Hard request body cap (2 MiB) for the public Account & Web Portal HTTP server.
pub const MAX_ACCOUNT_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;

const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct AccountApiState {
    pub config: AccountServerConfig,
    pub store: AccountStore,
    pub http_client: reqwest::Client,
    pub cors_origins: Arc<Vec<String>>,
    pub web_dist_canonical: Option<PathBuf>,
    pub mobile_gateway: Option<Arc<MobileGatewayState>>,
}

impl std::fmt::Debug for AccountApiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountApiState")
            .field("listen_addr", &self.config.listen_addr)
            .field("public_url", &self.config.public_url)
            .field("google_enabled", &self.config.google_enabled())
            .field("allow_dev_login", &self.config.allow_dev_login)
            .field("web_dist_dir", &self.config.web_dist_dir)
            .field("mobile_gateway_enabled", &self.mobile_gateway.is_some())
            .finish()
    }
}

#[allow(deprecated)]
fn ensure_rustls_ring_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

impl AccountApiState {
    pub fn new(config: AccountServerConfig, store: AccountStore) -> ServerResult<Self> {
        ensure_rustls_ring_provider();
        let http_client = reqwest::Client::builder()
            .user_agent(format!("keel-account/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(OAUTH_HTTP_TIMEOUT)
            .build()
            .map_err(|e| ServerError::Http(format!("failed to build OAuth HTTP client: {e}")))?;

        let web_dist_canonical = config
            .web_dist_dir
            .as_ref()
            .and_then(|dir| std::fs::canonicalize(dir).ok());
        let cors_origins = Arc::new(config.effective_cors_origins());

        Ok(Self {
            config,
            store,
            http_client,
            cors_origins,
            web_dist_canonical,
            mobile_gateway: None,
        })
    }

    pub fn with_mobile_gateway(mut self, gateway: Arc<MobileGatewayState>) -> Self {
        self.mobile_gateway = Some(gateway);
        self
    }

    fn resolve_web_dist_root(&self) -> Option<PathBuf> {
        if let Some(ref canonical) = self.web_dist_canonical {
            return Some(canonical.clone());
        }
        self.config
            .web_dist_dir
            .as_ref()
            .and_then(|dir| std::fs::canonicalize(dir).ok())
    }
}

/// Builds the dedicated public Account, Google OAuth 2.0/OIDC, Personal Mesh binding,
/// and Web Portal Axum router.
///
/// Security boundary: NEVER mounts internal `127.0.0.1:8790` Super-Node ops `/v1/hub/*` routes!
pub fn build_account_router(state: AccountApiState) -> Router {
    let mobile_gateway = state.mobile_gateway.clone();

    let account_routes = Router::new()
        .route("/healthz", get(handle_healthz))
        .route("/api/auth/providers", get(handle_auth_providers))
        .route("/api/auth/google/start", get(handle_google_start))
        .route("/api/auth/google/callback", get(handle_google_callback))
        .route("/api/auth/exchange", post(handle_auth_exchange))
        .route("/api/auth/register", post(handle_auth_register))
        .route("/api/auth/login", post(handle_auth_login))
        .route("/api/auth/dev-login", post(handle_auth_dev_login))
        .route("/api/auth/logout", post(handle_auth_logout))
        .route("/api/account/me", get(handle_account_me))
        .route("/api/account/profile", patch(handle_account_profile))
        .route("/api/account/sessions", get(handle_list_sessions))
        .route(
            "/api/account/sessions/{session_id}",
            delete(handle_revoke_session),
        )
        .route(
            "/api/account/providers/{provider}",
            delete(handle_unlink_provider),
        )
        .route("/api/account/mesh/devices", get(handle_list_mesh_devices))
        .route(
            "/api/account/mesh/devices/register",
            post(handle_register_mesh_device),
        )
        .route(
            "/api/account/mesh/devices/{node_id}",
            delete(handle_delete_mesh_device),
        )
        .route(
            "/api/account/mesh/recovery-vault",
            get(handle_get_recovery_vault)
                .put(handle_put_recovery_vault)
                .delete(handle_delete_recovery_vault),
        )
        .fallback(handle_web_fallback)
        .layer(DefaultBodyLimit::max(MAX_ACCOUNT_HTTP_BODY_BYTES))
        .with_state(state.clone());

    let root = if let Some(gw) = mobile_gateway {
        account_routes.nest("/api/mobile/v1", build_mobile_gateway_router(gw))
    } else {
        account_routes
    };

    root.layer(middleware::from_fn_with_state(
        state,
        cors_and_security_headers_middleware,
    ))
}

async fn cors_and_security_headers_middleware(
    State(state): State<AccountApiState>,
    req: Request,
    next: Next,
) -> Response {
    let origin = req
        .headers()
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().trim_end_matches('/').to_string());

    let allowed_origin = origin.as_deref().and_then(|orig| {
        if state.cors_origins.iter().any(|allowed| allowed == orig) {
            HeaderValue::from_str(orig).ok()
        } else {
            None
        }
    });

    if req.method() == Method::OPTIONS {
        let mut resp = if allowed_origin.is_some() {
            StatusCode::NO_CONTENT.into_response()
        } else {
            StatusCode::FORBIDDEN.into_response()
        };
        apply_cors_and_security_headers(resp.headers_mut(), allowed_origin);
        return resp;
    }

    let mut resp = next.run(req).await;
    apply_cors_and_security_headers(resp.headers_mut(), allowed_origin);
    resp
}

fn apply_cors_and_security_headers(
    headers: &mut HeaderMap,
    allowed_origin: Option<HeaderValue>,
) {
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.append(VARY, HeaderValue::from_static("Origin"));

    if let Some(origin_val) = allowed_origin {
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin_val);
        headers.insert(
            ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
        );
        headers.insert(
            ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Authorization, Content-Type, Accept"),
        );
        headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    }
}

async fn handle_healthz(State(state): State<AccountApiState>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "service": "keel-account",
        "version": env!("CARGO_PKG_VERSION"),
        "googleEnabled": state.config.google_enabled(),
        "devLoginEnabled": state.config.allow_dev_login,
    }))
}

async fn handle_auth_providers(State(state): State<AccountApiState>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "publicUrl": state.config.public_url,
        "googleEnabled": state.config.google_enabled(),
        "emailAuthEnabled": true,
        "devLoginEnabled": state.config.allow_dev_login,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

#[derive(Debug, Deserialize)]
struct GoogleStartQuery {
    client: Option<String>,
    redirect_uri: Option<String>,
    device_name: Option<String>,
    device_os: Option<String>,
    mesh_node_id: Option<String>,
}

async fn handle_google_start(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Query(query): Query<GoogleStartQuery>,
) -> Result<Response, AccountApiError> {
    let client_type = normalize_client_type(query.client.as_deref().unwrap_or("web"))?;
    let redirect_uri = match query
        .redirect_uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(uri) => uri.to_string(),
        None => match client_type {
            "web" => "/account?loggedIn=google".to_string(),
            "ios" => "keel://auth/callback".to_string(),
            "desktop" => {
                return Err(AccountApiError::bad_request(
                    "redirect_uri is required for desktop OAuth (expected http://127.0.0.1:<port>/oauth/callback or keel://auth/callback)",
                ));
            }
            _ => unreachable!(),
        },
    };

    validate_client_redirect_uri(client_type, &redirect_uri)?;

    if !state.config.google_enabled() {
        return Ok(google_unconfigured_503_response(&headers));
    }

    let google_client_id = state
        .config
        .google_client_id
        .clone()
        .unwrap_or_default();
    let callback_uri = state.config.effective_google_redirect_uri();
    let store = state.store.clone();
    let client_type_owned = client_type.to_string();
    let redirect_uri_owned = redirect_uri.clone();
    let device_name = query.device_name.clone();
    let device_os = query.device_os.clone();
    let mesh_node_id = query.mesh_node_id.clone();

    let flow = tokio::task::spawn_blocking(move || {
        store.create_oauth_flow(
            "google",
            &client_type_owned,
            &redirect_uri_owned,
            device_name.as_deref(),
            device_os.as_deref(),
            mesh_node_id.as_deref(),
        )
    })
    .await
    .map_err(|e| AccountApiError::internal(e.to_string()))??;

    let code_challenge = compute_pkce_s256_challenge(&flow.code_verifier);
    let mut auth_url = url::Url::parse(&state.config.google_auth_base_url).map_err(|e| {
        AccountApiError::internal(format!("invalid google_auth_base_url configuration: {e}"))
    })?;
    auth_url
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &google_client_id)
        .append_pair("redirect_uri", &callback_uri)
        .append_pair("scope", "openid email profile")
        .append_pair("state", &flow.state)
        .append_pair("nonce", &flow.nonce)
        .append_pair("code_challenge", &code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("prompt", "select_account");

    Ok(build_redirect_response(auth_url.as_str(), None))
}

#[derive(Debug, Deserialize)]
struct GoogleCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GoogleTokenResponse {
    access_token: String,
    #[serde(default)]
    id_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GoogleUserInfoResponse {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_bool_lenient")]
    email_verified: Option<bool>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
}

async fn handle_google_callback(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Query(query): Query<GoogleCallbackQuery>,
) -> Result<Response, AccountApiError> {
    if let Some(err_code) = query
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(st) = query
            .state
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let store = state.store.clone();
            let st_owned = st.to_string();
            if let Ok(Ok(flow)) =
                tokio::task::spawn_blocking(move || store.consume_oauth_flow(&st_owned)).await
            {
                let mut qs = url::form_urlencoded::Serializer::new(String::new());
                qs.append_pair("error", err_code);
                if let Some(desc) = query
                    .error_description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    qs.append_pair("error_description", desc);
                }
                if flow.client_type == "web" {
                    let target = format!("/login?{}", qs.finish());
                    return Ok(build_redirect_response(&target, None));
                } else {
                    qs.append_pair("state", &flow.state);
                    let target = append_query_params(&flow.redirect_uri, &qs.finish());
                    return Ok(build_redirect_response(&target, None));
                }
            }
        }
        return Err(AccountApiError::bad_request(format!(
            "Google OAuth authorization error: {err_code}"
        )));
    }

    if !state.config.google_enabled() {
        return Ok(google_unconfigured_503_response(&headers));
    }

    let auth_code = query
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AccountApiError::bad_request("missing OAuth code parameter"))?
        .to_string();
    let state_param = query
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AccountApiError::bad_request("missing OAuth state parameter"))?
        .to_string();

    let store_consume = state.store.clone();
    let state_for_consume = state_param.clone();
    let flow =
        tokio::task::spawn_blocking(move || store_consume.consume_oauth_flow(&state_for_consume))
            .await
            .map_err(|e| AccountApiError::internal(e.to_string()))??;

    // Exchange authorization code + PKCE code_verifier at Google token endpoint.
    let client_id = state.config.google_client_id.clone().unwrap_or_default();
    let client_secret = state
        .config
        .google_client_secret
        .clone()
        .unwrap_or_default();
    let callback_uri = state.config.effective_google_redirect_uri();

    let form_body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("code", &auth_code)
        .append_pair("client_id", &client_id)
        .append_pair("client_secret", &client_secret)
        .append_pair("redirect_uri", &callback_uri)
        .append_pair("code_verifier", &flow.code_verifier)
        .finish();

    let token_resp = state
        .http_client
        .post(&state.config.google_token_url)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::ACCEPT, "application/json")
        .body(form_body)
        .send()
        .await
        .map_err(|e| {
            AccountApiError::bad_gateway(format!("failed to contact Google token endpoint: {e}"))
        })?;

    if !token_resp.status().is_success() {
        let status = token_resp.status();
        let body_text = token_resp.text().await.unwrap_or_default();
        tracing::warn!(%status, body = %truncate_for_log(&body_text, 200), "Google token exchange failed");
        return Err(AccountApiError::bad_gateway(format!(
            "Google token exchange rejected with HTTP {status}"
        )));
    }

    let token_data: GoogleTokenResponse = token_resp.json().await.map_err(|e| {
        AccountApiError::bad_gateway(format!("invalid JSON from Google token endpoint: {e}"))
    })?;
    if token_data.access_token.trim().is_empty() {
        return Err(AccountApiError::bad_gateway(
            "Google token endpoint returned empty access_token",
        ));
    }

    if let Some(ref id_token) = token_data.id_token {
        verify_optional_id_token_nonce(id_token, &flow.nonce)?;
    }

    // Fetch OpenID Connect userinfo profile.
    let userinfo_resp = state
        .http_client
        .get(&state.config.google_userinfo_url)
        .bearer_auth(token_data.access_token.trim())
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| {
            AccountApiError::bad_gateway(format!("failed to contact Google userinfo endpoint: {e}"))
        })?;

    if !userinfo_resp.status().is_success() {
        let status = userinfo_resp.status();
        return Err(AccountApiError::bad_gateway(format!(
            "Google userinfo endpoint rejected with HTTP {status}"
        )));
    }

    let userinfo: GoogleUserInfoResponse = userinfo_resp.json().await.map_err(|e| {
        AccountApiError::bad_gateway(format!("invalid JSON from Google userinfo endpoint: {e}"))
    })?;
    let email = userinfo
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AccountApiError::bad_request("Google account did not provide an email address")
        })?
        .to_string();

    let profile = GoogleUserProfile {
        sub: userinfo.sub,
        email,
        email_verified: userinfo.email_verified.unwrap_or(false),
        name: userinfo.name,
        picture: userinfo.picture,
    };

    let user_agent = extract_user_agent(&headers);
    let store_upsert = state.store.clone();
    let user = tokio::task::spawn_blocking(move || store_upsert.upsert_google_user(&profile))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    if flow.client_type == "web" {
        let store_session = state.store.clone();
        let uid = user.id.clone();
        let device_name = flow
            .device_name
            .clone()
            .or_else(|| summarize_user_agent(user_agent.as_deref()));
        let device_os = flow.device_os.clone();
        let mesh_node_id = flow.mesh_node_id.clone();
        let ua = user_agent.clone();

        let created = tokio::task::spawn_blocking(move || {
            store_session.create_session(
                &uid,
                "web",
                device_name.as_deref(),
                device_os.as_deref(),
                mesh_node_id.as_deref(),
                ua.as_deref(),
            )
        })
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

        let cookie = build_session_cookie(&created.raw_token, state.config.is_https());
        Ok(build_redirect_response(&flow.redirect_uri, Some(cookie)))
    } else {
        let store_code = state.store.clone();
        let uid = user.id.clone();
        let client_type = flow.client_type.clone();
        let device_name = flow.device_name.clone();
        let device_os = flow.device_os.clone();
        let mesh_node_id = flow.mesh_node_id.clone();

        let raw_code = tokio::task::spawn_blocking(move || {
            store_code.create_exchange_code(
                &uid,
                &client_type,
                device_name.as_deref(),
                device_os.as_deref(),
                mesh_node_id.as_deref(),
            )
        })
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

        let query_str = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", &raw_code)
            .append_pair("state", &flow.state)
            .finish();
        let target = append_query_params(&flow.redirect_uri, &query_str);
        Ok(build_redirect_response(&target, None))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExchangeBody {
    code: String,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    device_os: Option<String>,
    #[serde(default)]
    mesh_node_id: Option<String>,
}

async fn handle_auth_exchange(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Json(body): Json<ExchangeBody>,
) -> Result<Response, AccountApiError> {
    let user_agent = extract_user_agent(&headers);
    let store = state.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        let consumed = store.consume_exchange_code(&body.code)?;
        let user = store
            .get_user_by_id(&consumed.user_id)?
            .ok_or_else(|| AccountStoreError::NotFound("user not found".to_string()))?;
        let device_name = body.device_name.or(consumed.device_name);
        let device_os = body.device_os.or(consumed.device_os);
        let mesh_node_id = body.mesh_node_id.or(consumed.mesh_node_id);
        let created = store.create_session(
            &user.id,
            &consumed.client_type,
            device_name.as_deref(),
            device_os.as_deref(),
            mesh_node_id.as_deref(),
            user_agent.as_deref(),
        )?;
        let providers = store.list_providers(&user.id)?;
        Ok::<_, AccountStoreError>((created, user, providers))
    })
    .await
    .map_err(|e| AccountApiError::internal(e.to_string()))??;

    let (created, user, providers) = result;
    Ok(Json(json!({
        "ok": true,
        "token": created.raw_token,
        "session": created.session,
        "user": user,
        "providers": providers,
    }))
    .into_response())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterBody {
    email: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    client_type: Option<String>,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    device_os: Option<String>,
    #[serde(default)]
    mesh_node_id: Option<String>,
}

async fn handle_auth_register(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Json(body): Json<RegisterBody>,
) -> Result<Response, AccountApiError> {
    let client_type = normalize_client_type(body.client_type.as_deref().unwrap_or("web"))?;
    let user_agent = extract_user_agent(&headers);
    let is_https = state.config.is_https();
    let store = state.store.clone();

    let (created, user, providers) = tokio::task::spawn_blocking(move || {
        let password_hash = hash_password(&body.password)?;
        let display_name = body.display_name.as_deref().unwrap_or("");
        let user = store.register_email_user(&body.email, &password_hash, display_name)?;
        let device_name = body
            .device_name
            .or_else(|| summarize_user_agent(user_agent.as_deref()));
        let created = store.create_session(
            &user.id,
            client_type,
            device_name.as_deref(),
            body.device_os.as_deref(),
            body.mesh_node_id.as_deref(),
            user_agent.as_deref(),
        )?;
        let providers = store.list_providers(&user.id)?;
        Ok::<_, AccountStoreError>((created, user, providers))
    })
    .await
    .map_err(|e| AccountApiError::internal(e.to_string()))??;

    let mut resp = Json(json!({
        "ok": true,
        "token": created.raw_token,
        "session": created.session,
        "user": user,
        "providers": providers,
    }))
    .into_response();
    if client_type == "web" {
        set_cookie_header(
            resp.headers_mut(),
            &build_session_cookie(&created.raw_token, is_https),
        );
    }
    Ok(resp)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginBody {
    email: String,
    password: String,
    #[serde(default)]
    client_type: Option<String>,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    device_os: Option<String>,
    #[serde(default)]
    mesh_node_id: Option<String>,
}

async fn handle_auth_login(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<Response, AccountApiError> {
    let client_type = normalize_client_type(body.client_type.as_deref().unwrap_or("web"))?;
    let user_agent = extract_user_agent(&headers);
    let is_https = state.config.is_https();
    let store = state.store.clone();

    let (created, user, providers) = tokio::task::spawn_blocking(move || {
        let Some((user, Some(stored_hash))) = store.find_user_for_password_login(&body.email)?
        else {
            return Err(AccountStoreError::Unauthorized(
                "Invalid email or password".to_string(),
            ));
        };
        if !verify_password(&body.password, &stored_hash) {
            return Err(AccountStoreError::Unauthorized(
                "Invalid email or password".to_string(),
            ));
        }
        let device_name = body
            .device_name
            .or_else(|| summarize_user_agent(user_agent.as_deref()));
        let created = store.create_session(
            &user.id,
            client_type,
            device_name.as_deref(),
            body.device_os.as_deref(),
            body.mesh_node_id.as_deref(),
            user_agent.as_deref(),
        )?;
        let providers = store.list_providers(&user.id)?;
        Ok::<_, AccountStoreError>((created, user, providers))
    })
    .await
    .map_err(|e| AccountApiError::internal(e.to_string()))??;

    let mut resp = Json(json!({
        "ok": true,
        "token": created.raw_token,
        "session": created.session,
        "user": user,
        "providers": providers,
    }))
    .into_response();
    if client_type == "web" {
        set_cookie_header(
            resp.headers_mut(),
            &build_session_cookie(&created.raw_token, is_https),
        );
    }
    Ok(resp)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DevLoginBody {
    email: Option<String>,
    display_name: Option<String>,
    client_type: Option<String>,
    device_name: Option<String>,
    device_os: Option<String>,
    mesh_node_id: Option<String>,
    simulate_google: Option<bool>,
}

async fn handle_auth_dev_login(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    body: Option<Json<DevLoginBody>>,
) -> Result<Response, AccountApiError> {
    if !state.config.allow_dev_login {
        return Err(AccountApiError::forbidden(
            "Local dev login is disabled on this server",
        ));
    }

    let body = body.map(|Json(b)| b).unwrap_or_default();
    let client_type = normalize_client_type(body.client_type.as_deref().unwrap_or("web"))?;
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("dev@keel.local")
        .to_string();
    let simulate_google = body.simulate_google.unwrap_or(false);
    let user_agent = extract_user_agent(&headers);
    let is_https = state.config.is_https();
    let store = state.store.clone();

    let (created, user, providers) = tokio::task::spawn_blocking(move || {
        let user = store.upsert_dev_user(&email, body.display_name.as_deref(), simulate_google)?;
        let device_name = body
            .device_name
            .or_else(|| summarize_user_agent(user_agent.as_deref()));
        let created = store.create_session(
            &user.id,
            client_type,
            device_name.as_deref(),
            body.device_os.as_deref(),
            body.mesh_node_id.as_deref(),
            user_agent.as_deref(),
        )?;
        let providers = store.list_providers(&user.id)?;
        Ok::<_, AccountStoreError>((created, user, providers))
    })
    .await
    .map_err(|e| AccountApiError::internal(e.to_string()))??;

    let mut resp = Json(json!({
        "ok": true,
        "token": created.raw_token,
        "session": created.session,
        "user": user,
        "providers": providers,
    }))
    .into_response();
    if client_type == "web" {
        set_cookie_header(
            resp.headers_mut(),
            &build_session_cookie(&created.raw_token, is_https),
        );
    }
    Ok(resp)
}

async fn handle_auth_logout(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
) -> Result<Response, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id.clone();
    let sid = auth.session_id.clone();
    tokio::task::spawn_blocking(move || store.revoke_session(&uid, &sid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    let mut resp = Json(json!({ "ok": true })).into_response();
    set_cookie_header(
        resp.headers_mut(),
        &build_clear_session_cookie(state.config.is_https()),
    );
    Ok(resp)
}

async fn handle_account_me(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id.clone();
    let sid = auth.session_id.clone();

    let (user, providers, mesh_devices_count, recovery_vault_meta) =
        tokio::task::spawn_blocking(move || {
            let user = store
                .get_user_by_id(&uid)?
                .ok_or_else(|| AccountStoreError::Unauthorized("user not found".to_string()))?;
            let providers = store.list_providers(&uid)?;
            let mesh_devices_count = store.count_mesh_devices(&uid)?;
            let recovery_vault_meta = store.get_recovery_vault_meta(&uid)?;
            Ok::<_, AccountStoreError>((user, providers, mesh_devices_count, recovery_vault_meta))
        })
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "user": user,
        "currentSessionId": sid,
        "providers": providers,
        "meshDevicesCount": mesh_devices_count,
        "hasRecoveryVault": recovery_vault_meta.is_some(),
        "recoveryVaultMeta": recovery_vault_meta,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProfileBody {
    display_name: String,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    avatar_url: Option<Option<String>>,
}

async fn handle_account_profile(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Json(body): Json<UpdateProfileBody>,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;

    let validated_avatar = match body.avatar_url {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Some(None)
            } else {
                let parsed = url::Url::parse(trimmed).map_err(|_| {
                    AccountApiError::bad_request("avatarUrl must be a valid http(s) URL")
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || trimmed.len() > 1024 {
                    return Err(AccountApiError::bad_request(
                        "avatarUrl must be an http(s) URL up to 1024 characters",
                    ));
                }
                Some(Some(trimmed.to_string()))
            }
        }
    };

    let store = state.store.clone();
    let uid = auth.user_id;
    let user = tokio::task::spawn_blocking(move || {
        store.update_user_profile(&uid, &body.display_name, validated_avatar)
    })
    .await
    .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "user": user,
    })))
}

async fn handle_list_sessions(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id;
    let sid = auth.session_id.clone();
    let sessions = tokio::task::spawn_blocking(move || store.list_active_sessions(&uid, &sid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "currentSessionId": auth.session_id,
        "sessions": sessions,
    })))
}

async fn handle_revoke_session(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Response, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let is_current = auth.session_id == session_id;
    let store = state.store.clone();
    let uid = auth.user_id;
    let sid = session_id.clone();

    let revoked = tokio::task::spawn_blocking(move || store.revoke_session(&uid, &sid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    if !revoked {
        return Err(AccountApiError::not_found(format!(
            "session '{session_id}' not found"
        )));
    }

    let mut resp = Json(json!({
        "ok": true,
        "revoked": true,
    }))
    .into_response();
    if is_current {
        set_cookie_header(
            resp.headers_mut(),
            &build_clear_session_cookie(state.config.is_https()),
        );
    }
    Ok(resp)
}

async fn handle_unlink_provider(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Path(provider): Path<String>,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id;
    let providers = tokio::task::spawn_blocking(move || store.unlink_provider(&uid, &provider))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "providers": providers,
    })))
}

async fn handle_list_mesh_devices(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id;
    let devices = tokio::task::spawn_blocking(move || store.list_mesh_devices(&uid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "devices": devices,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterMeshDeviceBody {
    mesh_id: String,
    node_id: String,
    device_name: String,
    role: String,
    #[serde(default)]
    os: Option<String>,
    #[serde(default)]
    arch: Option<String>,
    #[serde(default)]
    relay_url: Option<String>,
    #[serde(default)]
    capabilities: Option<Value>,
}

async fn handle_register_mesh_device(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Json(body): Json<RegisterMeshDeviceBody>,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let capabilities = normalize_capabilities(body.capabilities);
    let input = RegisterMeshDeviceInput {
        mesh_id: body.mesh_id,
        node_id: body.node_id,
        device_name: body.device_name,
        role: body.role,
        os: body.os,
        arch: body.arch,
        relay_url: body.relay_url,
        capabilities,
    };

    let store = state.store.clone();
    let uid = auth.user_id;
    let device = tokio::task::spawn_blocking(move || store.upsert_mesh_device(&uid, input))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "device": device,
    })))
}

async fn handle_delete_mesh_device(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id;
    let nid = node_id.clone();

    let deleted = tokio::task::spawn_blocking(move || store.delete_mesh_device(&uid, &nid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;
    if !deleted {
        return Err(AccountApiError::not_found(format!(
            "mesh device '{node_id}' not found"
        )));
    }

    Ok(Json(json!({
        "ok": true,
        "deleted": true,
    })))
}

async fn handle_get_recovery_vault(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id;
    let vault = tokio::task::spawn_blocking(move || store.get_recovery_vault(&uid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "vault": vault,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PutRecoveryVaultBody {
    mesh_id: String,
    mesh_fingerprint: String,
    mesh_name: String,
    #[serde(default = "default_vault_version")]
    vault_version: u32,
    kdf_alg: String,
    kdf_iterations: u32,
    kdf_salt_b64: String,
    cipher_alg: String,
    nonce_b64: String,
    ciphertext_b64: String,
}

fn default_vault_version() -> u32 {
    1
}

async fn handle_put_recovery_vault(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
    Json(body): Json<PutRecoveryVaultBody>,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    validate_base64_field(&body.kdf_salt_b64, "kdfSaltB64")?;
    validate_base64_field(&body.nonce_b64, "nonceB64")?;
    validate_base64_field(&body.ciphertext_b64, "ciphertextB64")?;

    let input = UpsertRecoveryVaultInput {
        mesh_id: body.mesh_id,
        mesh_fingerprint: body.mesh_fingerprint,
        mesh_name: body.mesh_name,
        vault_version: body.vault_version,
        kdf_alg: body.kdf_alg,
        kdf_iterations: body.kdf_iterations,
        kdf_salt_b64: body.kdf_salt_b64,
        cipher_alg: body.cipher_alg,
        nonce_b64: body.nonce_b64,
        ciphertext_b64: body.ciphertext_b64,
    };

    let store = state.store.clone();
    let uid = auth.user_id;
    let meta = tokio::task::spawn_blocking(move || store.upsert_recovery_vault(&uid, input))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "meta": meta,
    })))
}

async fn handle_delete_recovery_vault(
    State(state): State<AccountApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AccountApiError> {
    let auth = require_auth(&state, &headers).await?;
    let store = state.store.clone();
    let uid = auth.user_id;
    let _deleted = tokio::task::spawn_blocking(move || store.delete_recovery_vault(&uid))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    Ok(Json(json!({
        "ok": true,
        "deleted": true,
    })))
}

/// Serves built `apps/web/dist` assets with strict path-traversal rejection and SPA `index.html` fallback.
/// Never falls back to HTML for `/api/*` paths.
async fn handle_web_fallback(State(state): State<AccountApiState>, req: Request) -> Response {
    let raw_path = req.uri().path().to_string();

    if raw_path == "/api"
        || raw_path.starts_with("/api/")
        || raw_path == "/v1"
        || raw_path.starts_with("/v1/")
        || raw_path == "/status"
    {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "ok": false,
                "error": "API endpoint not found",
            })),
        )
            .into_response();
    }

    // Strict path traversal rejection BEFORE touching the filesystem (catches raw & percent-encoded `..`, `\`, NUL).
    let decoded_path = match decode_and_validate_web_path(&raw_path) {
        Ok(p) => p,
        Err(status) => {
            return (
                status,
                Json(json!({
                    "ok": false,
                    "error": "invalid or forbidden path",
                })),
            )
                .into_response();
        }
    };

    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({
                "ok": false,
                "error": "method not allowed",
            })),
        )
            .into_response();
    }

    let Some(dist_root) = state.resolve_web_dist_root() else {
        if decoded_path == "/" {
            let html = format!(
                "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"/><title>Keel Account Server</title></head>\
                 <body style=\"font-family:system-ui,-apple-system,sans-serif;max-width:640px;margin:48px auto;padding:0 20px;color:#171717\">\
                 <h1>Keel Account Server v{}</h1>\
                 <p>Account API is online. Pass <code>--web-dist-dir apps/web/dist</code> or set <code>KEEL_WEB_DIST_DIR</code> to serve the Keel Web Homepage &amp; Account Portal.</p>\
                 <ul><li><code>GET /healthz</code></li><li><code>GET /api/auth/providers</code></li></ul>\
                 </body></html>",
                env!("CARGO_PKG_VERSION")
            );
            return (StatusCode::OK, Html(html)).into_response();
        }
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "ok": false,
                "error": "web portal static assets not configured (set KEEL_WEB_DIST_DIR)",
            })),
        )
            .into_response();
    };

    let rel = decoded_path.trim_start_matches('/');
    let head_only = *req.method() == Method::HEAD;

    if !rel.is_empty() {
        let candidate = dist_root.join(rel);
        if candidate.is_file() {
            return serve_checked_file(&dist_root, &candidate, head_only).await;
        }
        if looks_like_static_asset(rel) {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "ok": false,
                    "error": "static asset not found",
                })),
            )
                .into_response();
        }
    }

    let index_path = dist_root.join("index.html");
    if index_path.is_file() {
        return serve_checked_file(&dist_root, &index_path, head_only).await;
    }

    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "ok": false,
            "error": "index.html not found in web_dist_dir",
        })),
    )
        .into_response()
}

async fn serve_checked_file(dist_root: &StdPath, candidate: &StdPath, head_only: bool) -> Response {
    let Ok(canonical) = std::fs::canonicalize(candidate) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !canonical.starts_with(dist_root) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "ok": false,
                "error": "path escapes web_dist_dir",
            })),
        )
            .into_response();
    }

    let Ok(bytes) = tokio::fs::read(&canonical).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    let content_type = content_type_for_path(&canonical);
    let is_html = content_type.starts_with("text/html");
    let is_hashed_asset = canonical
        .strip_prefix(dist_root)
        .ok()
        .is_some_and(|p| p.starts_with("assets"));
    let cache_control = if is_html {
        "no-cache"
    } else if is_hashed_asset {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };

    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, content_type)
        .header(CACHE_CONTROL, cache_control)
        .header(header::CONTENT_LENGTH, bytes.len());

    if head_only {
        builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    } else {
        builder
            .body(Body::from(bytes))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
    }
}

/// Validates and percent-decodes a web request path, rejecting `..`, backslashes, and NUL bytes.
pub fn decode_and_validate_web_path(raw_path: &str) -> Result<String, StatusCode> {
    if raw_path.contains('\0') || raw_path.contains('\\') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let decoded = percent_decode_path(raw_path).ok_or(StatusCode::BAD_REQUEST)?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Check both raw and decoded segments for `..` traversal attempts.
    for candidate in [raw_path, decoded.as_str()] {
        for segment in candidate.split('/') {
            if segment == ".." {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
    }
    let rel = decoded.trim_start_matches('/');
    for component in StdPath::new(rel).components() {
        if matches!(component, Component::ParentDir | Component::Prefix(_)) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    Ok(decoded)
}

fn percent_decode_path(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = from_hex_digit(bytes[i + 1])?;
            let lo = from_hex_digit(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn from_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn looks_like_static_asset(rel: &str) -> bool {
    if rel.starts_with("assets/") {
        return true;
    }
    matches!(
        StdPath::new(rel)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some(
            "js" | "mjs"
                | "css"
                | "map"
                | "svg"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "ico"
                | "woff"
                | "woff2"
                | "ttf"
                | "otf"
                | "json"
                | "txt"
                | "xml"
                | "wasm"
                | "ipa"
        )
    )
}

fn content_type_for_path(path: &StdPath) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") | Some("map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Strictly validates client `redirect_uri` for `/api/auth/google/start`:
/// - `web`: ONLY safe relative web paths starting with `/` (NOT `//`, NOT `/\`, no control chars).
/// - `desktop` / `ios`: ONLY `http://127.0.0.1:<port>/oauth/callback`,
///   `http://localhost:<port>/oauth/callback`, or `keel://auth/callback`.
pub fn validate_client_redirect_uri(
    client_type: &str,
    redirect_uri: &str,
) -> Result<(), AccountApiError> {
    let trimmed = redirect_uri.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(AccountApiError::bad_request("invalid redirect_uri"));
    }

    if client_type == "web" {
        if !trimmed.starts_with('/')
            || trimmed.starts_with("//")
            || trimmed.starts_with("/\\")
            || trimmed.contains('\\')
        {
            return Err(AccountApiError::bad_request(
                "web redirect_uri must be a safe relative path starting with '/'",
            ));
        }
        return Ok(());
    }

    // desktop | ios
    if trimmed == "keel://auth/callback" {
        return Ok(());
    }

    let parsed = url::Url::parse(trimmed).map_err(|_| {
        AccountApiError::bad_request(
            "invalid redirect_uri: allowed values are http://127.0.0.1:<port>/oauth/callback, http://localhost:<port>/oauth/callback, or keel://auth/callback",
        )
    })?;

    if parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
        && parsed.port().is_some_and(|p| p > 0)
        && parsed.path() == "/oauth/callback"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
    {
        return Ok(());
    }

    Err(AccountApiError::bad_request(
        "disallowed redirect_uri: only http://127.0.0.1:<port>/oauth/callback, http://localhost:<port>/oauth/callback, or keel://auth/callback are permitted",
    ))
}

fn verify_optional_id_token_nonce(id_token: &str, expected_nonce: &str) -> Result<(), AccountApiError> {
    let mut parts = id_token.split('.');
    let _header = parts.next();
    let Some(payload_b64) = parts.next() else {
        return Ok(());
    };
    let Ok(payload_bytes) = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| URL_SAFE.decode(payload_b64))
    else {
        return Ok(());
    };
    let Ok(claims) = serde_json::from_slice::<Value>(&payload_bytes) else {
        return Ok(());
    };
    if let Some(nonce_claim) = claims.get("nonce").and_then(Value::as_str) {
        let provided = blake3::hash(nonce_claim.as_bytes());
        let expected = blake3::hash(expected_nonce.as_bytes());
        if !bool::from(provided.as_bytes().ct_eq(expected.as_bytes())) {
            return Err(AccountApiError::bad_request(
                "Google OIDC id_token nonce mismatch",
            ));
        }
    }
    Ok(())
}

async fn require_auth(
    state: &AccountApiState,
    headers: &HeaderMap,
) -> Result<AuthenticatedSession, AccountApiError> {
    let Some(raw_token) = extract_session_token(headers) else {
        return Err(AccountApiError::unauthorized("authentication required"));
    };
    let store = state.store.clone();
    let session = tokio::task::spawn_blocking(move || store.authenticate_session_token(&raw_token))
        .await
        .map_err(|e| AccountApiError::internal(e.to_string()))??;

    session.ok_or_else(|| AccountApiError::unauthorized("invalid or expired session"))
}

/// Extracts session token from `Authorization: Bearer <token>` or `Cookie: keel_session=<token>`.
pub fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = auth_val.trim();
        if let Some(rest) = trimmed
            .strip_prefix("Bearer ")
            .or_else(|| trimmed.strip_prefix("bearer "))
        {
            let token = rest.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }

    for cookie_hdr in headers.get_all(header::COOKIE) {
        let Ok(raw) = cookie_hdr.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let trimmed = pair.trim();
            if let Some((name, val)) = trimmed.split_once('=') {
                if name.trim() == "keel_session" {
                    let token = val.trim();
                    if !token.is_empty() {
                        return Some(token.to_string());
                    }
                }
            }
        }
    }

    None
}

fn build_session_cookie(token: &str, is_https: bool) -> String {
    if is_https {
        format!(
            "keel_session={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={SESSION_TTL_SECS}; Secure"
        )
    } else {
        format!("keel_session={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={SESSION_TTL_SECS}")
    }
}

fn build_clear_session_cookie(is_https: bool) -> String {
    if is_https {
        "keel_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Secure".to_string()
    } else {
        "keel_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0".to_string()
    }
}

fn set_cookie_header(headers: &mut HeaderMap, cookie: &str) {
    if let Ok(val) = HeaderValue::from_str(cookie) {
        headers.append(SET_COOKIE, val);
    }
}

fn build_redirect_response(location: &str, set_cookie: Option<String>) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::FOUND)
        .header(LOCATION, location)
        .header(CACHE_CONTROL, "no-store");
    if let Some(cookie) = set_cookie {
        builder = builder.header(SET_COOKIE, cookie);
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn google_unconfigured_503_response(headers: &HeaderMap) -> Response {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let prefers_html = accept.contains("text/html") && !accept.contains("application/json");
    if prefers_html {
        let html = "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"/><title>Google OAuth 未配置 · Keel</title></head>\
            <body style=\"font-family:system-ui,-apple-system,sans-serif;max-width:560px;margin:56px auto;padding:0 20px;color:#171717;line-height:1.6\">\
            <h2>Google OAuth 尚未在此服务器配置</h2>\
            <p>管理员请在 <code>keel-server</code> 上配置环境变量 <code>KEEL_GOOGLE_CLIENT_ID</code> 与 <code>KEEL_GOOGLE_CLIENT_SECRET</code> 后重启服务。</p>\
            <p><a href=\"/login\">返回登录页</a></p>\
            </body></html>";
        return (StatusCode::SERVICE_UNAVAILABLE, Html(html)).into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "ok": false,
            "error": "Google OAuth is not configured on this server. Set KEEL_GOOGLE_CLIENT_ID and KEEL_GOOGLE_CLIENT_SECRET.",
            "googleEnabled": false,
        })),
    )
        .into_response()
}

fn append_query_params(base: &str, encoded_query: &str) -> String {
    if base.contains('?') {
        format!("{base}&{encoded_query}")
    } else {
        format!("{base}?{encoded_query}")
    }
}

fn extract_user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().chars().take(256).collect::<String>())
        .filter(|s| !s.is_empty())
}

fn summarize_user_agent(ua: Option<&str>) -> Option<String> {
    let raw = ua?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.contains("Edg/") {
        Some("Microsoft Edge".to_string())
    } else if raw.contains("Chrome/") {
        Some("Chrome Browser".to_string())
    } else if raw.contains("Firefox/") {
        Some("Firefox Browser".to_string())
    } else if raw.contains("Safari/") {
        Some("Safari Browser".to_string())
    } else {
        Some(raw.chars().take(64).collect())
    }
}

fn normalize_capabilities(val: Option<Value>) -> Vec<String> {
    match val {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| match item {
                Value::String(s) => Some(s),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Some(Value::Object(map)) => map
            .into_iter()
            .filter_map(|(k, v)| match v {
                Value::Bool(true) => Some(k),
                Value::String(s) if !s.trim().is_empty() => Some(format!("{k}:{s}")),
                _ => None,
            })
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn validate_base64_field(raw: &str, field: &str) -> Result<(), AccountApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AccountApiError::bad_request(format!(
            "{field} must not be empty"
        )));
    }
    let valid = STANDARD.decode(trimmed).is_ok()
        || URL_SAFE_NO_PAD.decode(trimmed).is_ok()
        || URL_SAFE.decode(trimmed).is_ok();
    if !valid {
        return Err(AccountApiError::bad_request(format!(
            "{field} must be valid base64"
        )));
    }
    Ok(())
}

fn truncate_for_log(input: &str, max_chars: usize) -> String {
    input.chars().take(max_chars).collect()
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

fn deserialize_opt_bool_lenient<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<Value>::deserialize(deserializer)?;
    match opt {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(b)),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(Some(true)),
            "false" | "0" => Ok(Some(false)),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

#[derive(Debug)]
pub struct AccountApiError {
    status: StatusCode,
    message: String,
}

impl AccountApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: message.into(),
        }
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    pub fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl From<AccountStoreError> for AccountApiError {
    fn from(err: AccountStoreError) -> Self {
        let status = match &err {
            AccountStoreError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AccountStoreError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            AccountStoreError::Forbidden(_) => StatusCode::FORBIDDEN,
            AccountStoreError::Conflict(_) => StatusCode::CONFLICT,
            AccountStoreError::NotFound(_) => StatusCode::NOT_FOUND,
            AccountStoreError::Database(_)
            | AccountStoreError::Io(_)
            | AccountStoreError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = match &err {
            AccountStoreError::BadRequest(m)
            | AccountStoreError::Unauthorized(m)
            | AccountStoreError::Forbidden(m)
            | AccountStoreError::Conflict(m)
            | AccountStoreError::NotFound(m) => m.clone(),
            _ => err.to_string(),
        };
        Self { status, message }
    }
}

impl IntoResponse for AccountApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({
                "ok": false,
                "error": self.message,
            })),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_uri_validation_enforces_strict_allowlist() {
        // Valid web relative paths
        assert!(validate_client_redirect_uri("web", "/account").is_ok());
        assert!(validate_client_redirect_uri("web", "/account?loggedIn=google").is_ok());
        assert!(validate_client_redirect_uri("web", "/").is_ok());

        // Rejected web open redirects
        assert!(validate_client_redirect_uri("web", "//evil.com/phish").is_err());
        assert!(validate_client_redirect_uri("web", "https://evil.com/account").is_err());
        assert!(validate_client_redirect_uri("web", "/\\evil.com").is_err());
        assert!(validate_client_redirect_uri("web", "javascript:alert(1)").is_err());

        // Valid desktop / ios redirect URIs
        assert!(validate_client_redirect_uri("desktop", "http://127.0.0.1:54321/oauth/callback").is_ok());
        assert!(validate_client_redirect_uri("desktop", "http://localhost:8765/oauth/callback").is_ok());
        assert!(validate_client_redirect_uri("desktop", "keel://auth/callback").is_ok());
        assert!(validate_client_redirect_uri("ios", "keel://auth/callback").is_ok());

        // Rejected desktop / ios redirect URIs
        assert!(validate_client_redirect_uri("desktop", "https://evil.com/oauth/callback").is_err());
        assert!(validate_client_redirect_uri("desktop", "http://127.0.0.1:54321/other").is_err());
        assert!(validate_client_redirect_uri("desktop", "http://127.0.0.1/oauth/callback").is_err());
        assert!(validate_client_redirect_uri("desktop", "http://127.0.0.1:54321/oauth/callback?foo=bar").is_err());
        assert!(validate_client_redirect_uri("desktop", "keel://evil/callback").is_err());
        assert!(validate_client_redirect_uri("desktop", "/account").is_err());
    }

    #[test]
    fn web_path_validation_rejects_traversal() {
        assert_eq!(decode_and_validate_web_path("/").unwrap(), "/");
        assert_eq!(decode_and_validate_web_path("/account").unwrap(), "/account");
        assert_eq!(
            decode_and_validate_web_path("/assets/index-abc.js").unwrap(),
            "/assets/index-abc.js"
        );
        assert!(decode_and_validate_web_path("/../etc/passwd").is_err());
        assert!(decode_and_validate_web_path("/%2e%2e/etc/passwd").is_err());
        assert!(decode_and_validate_web_path("/assets/..%2f..%2fsecret").is_err());
        assert!(decode_and_validate_web_path("/foo\\bar").is_err());
        assert!(decode_and_validate_web_path("/foo%00bar").is_err());
    }
}

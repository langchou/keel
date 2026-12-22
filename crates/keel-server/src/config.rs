use crate::error::{ServerError, ServerResult};
use keel_mesh::config::{PrivacyMode, RelayEndpointSpec};
use keel_mesh::identity::csprng_bytes;
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Default loopback-only internal HTTP API bind address (NEVER public `0.0.0.0`).
pub const DEFAULT_HTTP_LISTEN: &str = "127.0.0.1:8790";

/// Default Account & Web Portal HTTP bind address (fronted by Caddy/Nginx HTTPS in production).
pub const DEFAULT_ACCOUNT_LISTEN: &str = "127.0.0.1:8791";

/// Default public base URL for local development.
pub const DEFAULT_PUBLIC_URL: &str = "http://127.0.0.1:8791";

/// Default Google OAuth 2.0 / OIDC endpoints (overridable in tests).
pub const DEFAULT_GOOGLE_AUTH_BASE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const DEFAULT_GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const DEFAULT_GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";

/// Built-in default CORS origins permitted with `Access-Control-Allow-Credentials: true`.
pub const DEFAULT_CORS_ORIGINS: &[&str] = &[
    "http://127.0.0.1:5173",
    "http://localhost:5173",
    "http://127.0.0.1:5174",
    "http://localhost:5174",
    "tauri://localhost",
    "http://tauri.localhost",
];

/// Default Tier-2 SuperNode encrypted blob pool quota (10 GiB per Architecture Spec §3.4).
pub const DEFAULT_BLOB_QUOTA_BYTES: u64 = 10 * 1024 * 1024 * 1024;

/// Persistent configuration for a headless `keel-server` Tier-2 Super-Node.
///
/// NOTE: Secrets (bearer token, webhook URL) are NEVER required to be stored in `config.json`.
/// Bearer tokens are stored separately in `0o600` `api.token` or supplied via `KEEL_SERVER_API_TOKEN`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub host_name: String,
    pub listen_addr: String,
    pub privacy_mode: PrivacyMode,
    #[serde(default)]
    pub relays: Vec<RelayEndpointSpec>,
    #[serde(default = "default_blob_quota_bytes")]
    pub blob_quota_bytes: u64,
    #[serde(default)]
    pub allow_tunnel_ports: Vec<u16>,
    #[serde(default = "default_scheduler_tick_secs")]
    pub scheduler_tick_secs: u64,
}

fn default_blob_quota_bytes() -> u64 {
    DEFAULT_BLOB_QUOTA_BYTES
}

fn default_scheduler_tick_secs() -> u64 {
    15
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host_name: detect_default_host_name(),
            listen_addr: DEFAULT_HTTP_LISTEN.to_string(),
            privacy_mode: PrivacyMode::Auto,
            relays: Vec::new(),
            blob_quota_bytes: DEFAULT_BLOB_QUOTA_BYTES,
            allow_tunnel_ports: Vec::new(),
            scheduler_tick_secs: default_scheduler_tick_secs(),
        }
    }
}

impl ServerConfig {
    pub fn parsed_listen_addr(&self) -> ServerResult<SocketAddr> {
        self.listen_addr
            .parse::<SocketAddr>()
            .map_err(|e| ServerError::InvalidRequest(format!("invalid listen_addr '{}': {e}", self.listen_addr)))
    }

    pub fn load_or_default(path: &Path) -> ServerResult<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> ServerResult<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_file_atomic(path, &bytes, false)
    }
}

/// Standard directory layout under `<data_dir>` (default `~/.keel-server`).
#[derive(Debug, Clone)]
pub struct ServerPaths {
    pub root: PathBuf,
}

impl ServerPaths {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    pub fn default_data_dir() -> PathBuf {
        if let Ok(env_dir) = std::env::var("KEEL_SERVER_DATA_DIR") {
            let trimmed = env_dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".keel-server")
    }

    pub fn ensure_dirs(&self) -> ServerResult<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(self.vault_dir())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(self.vault_dir(), fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn vault_dir(&self) -> PathBuf {
        self.root.join("vault")
    }

    pub fn hub_db_path(&self) -> PathBuf {
        self.root.join("hub.db")
    }

    pub fn account_db_path(&self) -> PathBuf {
        self.root.join("account.db")
    }

    pub fn cert_bundle_path(&self) -> PathBuf {
        self.root.join("super_node_cert.json")
    }

    pub fn revocations_path(&self) -> PathBuf {
        self.root.join("revocations.json")
    }

    pub fn api_token_path(&self) -> PathBuf {
        self.root.join("api.token")
    }
}

/// Loads an existing local API bearer token or generates a fresh 256-bit OS CSPRNG token (`0o600`).
pub fn load_or_create_api_token(path: &Path) -> ServerResult<(String, bool)> {
    if path.exists() {
        let token = fs::read_to_string(path)?.trim().to_string();
        if !token.is_empty() {
            return Ok((token, false));
        }
    }
    let raw = csprng_bytes::<32>();
    let token = format!("keel_hub_{}", hex::encode(raw));
    write_file_atomic(path, token.as_bytes(), true)?;
    Ok((token, true))
}

/// Writes `contents` atomically via a temporary sibling file + rename, applying `0o600` when `secret == true`.
pub fn write_file_atomic(path: &Path, contents: &[u8], secret: bool) -> ServerResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let suffix = hex::encode(csprng_bytes::<8>());
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("keel-server");
    let tmp_path = path.with_file_name(format!(".{file_name}.{suffix}.tmp"));
    fs::write(&tmp_path, contents)?;
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

pub fn detect_default_host_name() -> String {
    for var in ["KEEL_HOST_NAME", "HOSTNAME", "COMPUTERNAME"] {
        if let Ok(v) = std::env::var(var) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().filter(|c| !c.is_control()).take(48).collect();
            }
        }
    }
    if let Ok(hostname) = fs::read_to_string("/etc/hostname") {
        let trimmed = hostname.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().filter(|c| !c.is_control()).take(48).collect();
        }
    }
    "keel-super-node".to_string()
}

pub fn parse_privacy_mode(raw: &str) -> ServerResult<PrivacyMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" | "standard" => Ok(PrivacyMode::Auto),
        "prefer-private-relay" | "prefer_private_relay" => Ok(PrivacyMode::PreferPrivateRelay),
        "direct-or-private-relay" | "direct_or_private_relay" | "direct-or-private-relay-only" | "direct_or_private_relay_only" => {
            Ok(PrivacyMode::DirectOrPrivateRelayOnly)
        }
        "lan-only" | "lan_only" | "lan" => Ok(PrivacyMode::LanOnly),
        other => Err(ServerError::InvalidRequest(format!(
            "unsupported privacy mode '{other}' (expected auto | prefer-private-relay | direct-or-private-relay | lan-only)"
        ))),
    }
}

/// Configuration for the dedicated public Account, Google OAuth 2.0/OIDC, Personal Mesh binding,
/// and Web Portal HTTP server.
///
/// Strictly separated from the internal loopback Super-Node ops API (`127.0.0.1:8790`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountServerConfig {
    pub listen_addr: String,
    pub public_url: String,
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub google_redirect_uri: Option<String>,
    pub google_auth_base_url: String,
    pub google_token_url: String,
    pub google_userinfo_url: String,
    pub allow_dev_login: bool,
    pub web_dist_dir: Option<PathBuf>,
    pub cors_origins: Vec<String>,
}

impl Default for AccountServerConfig {
    fn default() -> Self {
        let public_url = DEFAULT_PUBLIC_URL.to_string();
        let allow_dev_login = default_allow_dev_login(&public_url, false);
        Self {
            listen_addr: DEFAULT_ACCOUNT_LISTEN.to_string(),
            cors_origins: default_cors_origins_for(&public_url),
            public_url,
            google_client_id: None,
            google_client_secret: None,
            google_redirect_uri: None,
            google_auth_base_url: DEFAULT_GOOGLE_AUTH_BASE_URL.to_string(),
            google_token_url: DEFAULT_GOOGLE_TOKEN_URL.to_string(),
            google_userinfo_url: DEFAULT_GOOGLE_USERINFO_URL.to_string(),
            allow_dev_login,
            web_dist_dir: None,
        }
    }
}

impl AccountServerConfig {
    /// Builds an `AccountServerConfig` from explicit CLI/option overrides + environment fallbacks.
    #[allow(clippy::too_many_arguments)]
    pub fn from_overrides(
        listen_addr: Option<String>,
        public_url: Option<String>,
        google_client_id: Option<String>,
        google_client_secret: Option<String>,
        google_redirect_uri: Option<String>,
        web_dist_dir: Option<PathBuf>,
        allow_dev_login_override: Option<bool>,
        extra_cors_origins: Vec<String>,
    ) -> ServerResult<Self> {
        let listen = clean_non_empty(listen_addr)
            .or_else(|| read_env_non_empty("KEEL_ACCOUNT_LISTEN"))
            .unwrap_or_else(|| DEFAULT_ACCOUNT_LISTEN.to_string());
        let parsed_listen: SocketAddr = listen.parse().map_err(|e| {
            ServerError::InvalidRequest(format!("invalid account listen_addr '{listen}': {e}"))
        })?;

        let raw_public_url = clean_non_empty(public_url)
            .or_else(|| read_env_non_empty("KEEL_PUBLIC_URL"))
            .unwrap_or_else(|| derive_default_public_url(parsed_listen));
        let normalized_public_url = normalize_public_url(&raw_public_url)?;

        let google_client_id = clean_non_empty(google_client_id)
            .or_else(|| read_env_non_empty("KEEL_GOOGLE_CLIENT_ID"));
        let google_client_secret = clean_non_empty(google_client_secret)
            .or_else(|| read_env_non_empty("KEEL_GOOGLE_CLIENT_SECRET"));
        let google_redirect_uri = clean_non_empty(google_redirect_uri)
            .or_else(|| read_env_non_empty("KEEL_GOOGLE_REDIRECT_URI"));
        let google_auth_base_url = read_env_non_empty("KEEL_GOOGLE_AUTH_BASE_URL")
            .unwrap_or_else(|| DEFAULT_GOOGLE_AUTH_BASE_URL.to_string());
        let google_token_url = read_env_non_empty("KEEL_GOOGLE_TOKEN_URL")
            .unwrap_or_else(|| DEFAULT_GOOGLE_TOKEN_URL.to_string());
        let google_userinfo_url = read_env_non_empty("KEEL_GOOGLE_USERINFO_URL")
            .unwrap_or_else(|| DEFAULT_GOOGLE_USERINFO_URL.to_string());

        let web_dist_dir = web_dist_dir.or_else(|| {
            read_env_non_empty("KEEL_WEB_DIST_DIR").map(PathBuf::from)
        });

        let google_enabled = google_client_id.is_some() && google_client_secret.is_some();
        let env_dev_login = read_env_non_empty("KEEL_ALLOW_DEV_LOGIN")
            .map(|raw| parse_bool_flag(&raw))
            .transpose()?;
        let allow_dev_login = allow_dev_login_override
            .or(env_dev_login)
            .unwrap_or_else(|| default_allow_dev_login(&normalized_public_url, google_enabled));

        let mut cors_origins = default_cors_origins_for(&normalized_public_url);
        if let Some(env_cors) = read_env_non_empty("KEEL_CORS_ORIGINS") {
            for item in env_cors.split(',') {
                push_unique_origin(&mut cors_origins, item);
            }
        }
        for item in extra_cors_origins {
            push_unique_origin(&mut cors_origins, &item);
        }

        Ok(Self {
            listen_addr: listen,
            public_url: normalized_public_url,
            google_client_id,
            google_client_secret,
            google_redirect_uri,
            google_auth_base_url,
            google_token_url,
            google_userinfo_url,
            allow_dev_login,
            web_dist_dir,
            cors_origins,
        })
    }

    pub fn parsed_listen_addr(&self) -> ServerResult<SocketAddr> {
        self.listen_addr.parse::<SocketAddr>().map_err(|e| {
            ServerError::InvalidRequest(format!(
                "invalid account listen_addr '{}': {e}",
                self.listen_addr
            ))
        })
    }

    pub fn google_enabled(&self) -> bool {
        self.google_client_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
            && self
                .google_client_secret
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
    }

    pub fn effective_google_redirect_uri(&self) -> String {
        if let Some(uri) = self
            .google_redirect_uri
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return uri.to_string();
        }
        format!(
            "{}/api/auth/google/callback",
            self.public_url.trim_end_matches('/')
        )
    }

    pub fn is_https(&self) -> bool {
        self.public_url
            .trim()
            .to_ascii_lowercase()
            .starts_with("https://")
    }

    /// Returns the deduplicated list of allowed CORS origins, always including `public_url`'s origin.
    pub fn effective_cors_origins(&self) -> Vec<String> {
        let mut out = Vec::new();
        for origin in &self.cors_origins {
            push_unique_origin(&mut out, origin);
        }
        if let Some(pub_origin) = extract_origin(&self.public_url) {
            push_unique_origin(&mut out, &pub_origin);
        }
        out
    }
}

/// Returns `true` ONLY when `public_url` points to localhost / 127.0.0.1 / ::1 AND Google OAuth is unconfigured.
pub fn default_allow_dev_login(public_url: &str, google_enabled: bool) -> bool {
    !google_enabled && is_localhost_url(public_url)
}

pub fn is_localhost_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    matches!(
        parsed.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    )
}

pub fn default_cors_origins_for(public_url: &str) -> Vec<String> {
    let mut origins = Vec::new();
    for origin in DEFAULT_CORS_ORIGINS {
        push_unique_origin(&mut origins, origin);
    }
    if let Some(pub_origin) = extract_origin(public_url) {
        push_unique_origin(&mut origins, &pub_origin);
    }
    origins
}

fn derive_default_public_url(addr: SocketAddr) -> String {
    if addr.ip().is_unspecified() {
        format!("http://127.0.0.1:{}", addr.port())
    } else if addr.is_ipv6() {
        format!("http://[{}]:{}", addr.ip(), addr.port())
    } else {
        format!("http://{addr}")
    }
}

fn normalize_public_url(raw: &str) -> ServerResult<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = url::Url::parse(trimmed).map_err(|e| {
        ServerError::InvalidRequest(format!("invalid KEEL_PUBLIC_URL '{raw}': {e}"))
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ServerError::InvalidRequest(format!(
            "KEEL_PUBLIC_URL must use http:// or https://, got '{raw}'"
        )));
    }
    if parsed.host_str().is_none() {
        return Err(ServerError::InvalidRequest(format!(
            "KEEL_PUBLIC_URL must include a host, got '{raw}'"
        )));
    }
    Ok(trimmed.to_string())
}

fn extract_origin(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    let scheme = parsed.scheme();
    let host = parsed.host_str()?;
    match parsed.port() {
        Some(port) => Some(format!("{scheme}://{host}:{port}")),
        None => Some(format!("{scheme}://{host}")),
    }
}

fn push_unique_origin(list: &mut Vec<String>, raw: &str) {
    let normalized = raw.trim().trim_end_matches('/');
    if normalized.is_empty() {
        return;
    }
    if !list.iter().any(|existing| existing == normalized) {
        list.push(normalized.to_string());
    }
}

fn clean_non_empty(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn read_env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_bool_flag(raw: &str) -> ServerResult<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(ServerError::InvalidRequest(format!(
            "invalid boolean value '{other}' (expected true/false)"
        ))),
    }
}

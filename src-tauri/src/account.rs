use crate::remote::capability_probe::{
    capability_tags_from_manifest, detect_hostname, detect_os, probe_local_capabilities,
    probe_local_capabilities_sync,
};
use crate::remote::MeshRuntime;
use crate::store::mesh_store::fill_csprng;
use crate::store::Store;
use crate::traits::EventSink;
use crate::types::NodeCapabilityManifest;
use anyhow::{anyhow, bail, Context, Result};
use axum::extract::{Query, State as AxumState};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use keel_mesh::{
    CertBundle, CertConstraints, FileKeyVault, KeyVault, MeshId, MeshRootKey, NodePlatform,
    NodeRole,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex as AsyncMutex};
use zeroize::{Zeroize, Zeroizing};

pub const DEFAULT_ACCOUNT_SERVER_URL: &str = "http://127.0.0.1:8791";
pub const ACCOUNT_SERVER_URL_ENV: &str = "KEEL_ACCOUNT_SERVER_URL";
pub const ACCOUNT_CHANGED_EVENT: &str = "account:changed";

pub const VAULT_VERSION_V1: u32 = 1;
pub const VAULT_KDF_ALG: &str = "pbkdf2-hmac-sha256-v1";
pub const VAULT_KDF_ITERATIONS: u32 = 200_000;
pub const VAULT_CIPHER_ALG: &str = "xchacha20-poly1305";

const ACCOUNT_SESSION_FILE: &str = "account_session.json";
const OAUTH_LOOPBACK_TIMEOUT_SECS: u64 = 180;
const MIN_VAULT_PASSPHRASE_LEN: usize = 8;
const MAX_VAULT_KDF_ITERATIONS: u32 = 5_000_000;
const SYNC_KEY_SLOT_ID: [u8; 16] = *b"keel.sync.key.v1";

/* ── Public IPC & API Data Models (strict camelCase) ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountServerProviders {
    #[serde(default)]
    pub public_url: String,
    #[serde(default)]
    pub google_enabled: bool,
    #[serde(default)]
    pub email_auth_enabled: bool,
    #[serde(default)]
    pub dev_login_enabled: bool,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUser {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub email_verified: bool,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountLinkedProvider {
    pub provider: String,
    #[serde(default)]
    pub provider_email: Option<String>,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub provider_avatar: Option<String>,
    #[serde(default)]
    pub linked_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSession {
    pub id: String,
    #[serde(default)]
    pub client_type: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub device_os: String,
    #[serde(default)]
    pub mesh_node_id: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub last_seen_at: String,
    #[serde(default)]
    pub expires_at: String,
    #[serde(default)]
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeshDevice {
    #[serde(default)]
    pub id: String,
    pub mesh_id: String,
    pub node_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub relay_url: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub last_seen_at: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecoveryVaultMeta {
    pub mesh_id: String,
    #[serde(default)]
    pub mesh_fingerprint: String,
    #[serde(default)]
    pub mesh_name: String,
    #[serde(default = "default_vault_version")]
    pub vault_version: u32,
    #[serde(default)]
    pub kdf_alg: String,
    #[serde(default)]
    pub kdf_iterations: u32,
    #[serde(default)]
    pub cipher_alg: String,
    #[serde(default)]
    pub updated_at: String,
}

fn default_vault_version() -> u32 {
    VAULT_VERSION_V1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountOAuthStartResult {
    pub auth_url: String,
    pub callback_port: u16,
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStateSnapshot {
    pub server_url: String,
    pub server_reachable: bool,
    pub authenticated: bool,
    pub offline_cached: bool,
    pub oauth_pending: bool,
    pub oauth_auth_url: Option<String>,
    pub server_providers: Option<AccountServerProviders>,
    pub user: Option<AccountUser>,
    pub current_session_id: Option<String>,
    pub linked_providers: Vec<AccountLinkedProvider>,
    pub sessions: Vec<AccountSession>,
    pub mesh_devices: Vec<AccountMeshDevice>,
    pub recovery_vault_meta: Option<AccountRecoveryVaultMeta>,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
}

/* ── Zero-Knowledge Recovery Vault Types ── */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshRecoveryVaultPayload {
    pub version: u32,
    pub mesh_id: String,
    pub mesh_name: String,
    pub entropy_b64: String,
    pub mnemonic: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_epoch_key_b64: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryVaultUploadRequest {
    pub mesh_id: String,
    pub mesh_fingerprint: String,
    pub mesh_name: String,
    pub vault_version: u32,
    pub kdf_alg: String,
    pub kdf_iterations: u32,
    pub kdf_salt_b64: String,
    pub cipher_alg: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryVaultRecord {
    pub mesh_id: String,
    #[serde(default)]
    pub mesh_fingerprint: String,
    #[serde(default)]
    pub mesh_name: String,
    #[serde(default = "default_vault_version")]
    pub vault_version: u32,
    pub kdf_alg: String,
    pub kdf_iterations: u32,
    pub kdf_salt_b64: String,
    pub cipher_alg: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
    #[serde(default)]
    pub updated_at: String,
}

impl RecoveryVaultRecord {
    pub fn to_meta(&self) -> AccountRecoveryVaultMeta {
        AccountRecoveryVaultMeta {
            mesh_id: self.mesh_id.clone(),
            mesh_fingerprint: self.mesh_fingerprint.clone(),
            mesh_name: self.mesh_name.clone(),
            vault_version: self.vault_version,
            kdf_alg: self.kdf_alg.clone(),
            kdf_iterations: self.kdf_iterations,
            cipher_alg: self.cipher_alg.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

/* ── Deep-Link Parsing (`keel://auth/callback?...`) ── */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeelAuthDeepLink {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// Parses a `keel://auth/callback?code=...&state=...` (or `?error=...`) deep link.
pub fn parse_keel_auth_deep_link(raw_url: &str) -> Option<KeelAuthDeepLink> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    if !parsed.scheme().eq_ignore_ascii_case("keel") {
        return None;
    }
    if parsed
        .host_str()
        .map(|h| h.eq_ignore_ascii_case("auth"))
        != Some(true)
    {
        return None;
    }
    if !parsed
        .path()
        .trim_matches('/')
        .eq_ignore_ascii_case("callback")
    {
        return None;
    }

    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut error_description = None;

    for (k, v) in parsed.query_pairs() {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            continue;
        }
        match k.as_ref() {
            "code" => code = Some(trimmed.to_string()),
            "state" => state = Some(trimmed.to_string()),
            "error" => error = Some(trimmed.to_string()),
            "error_description" | "errorDescription" => {
                error_description = Some(trimmed.to_string())
            }
            _ => {}
        }
    }

    if code.is_none() && error.is_none() {
        return None;
    }

    Some(KeelAuthDeepLink {
        code,
        state,
        error,
        error_description,
    })
}

/* ── Pure-Rust PBKDF2-HMAC-SHA256 & XChaCha20-Poly1305 Vault Crypto ── */

/// Derives a 32-byte key using standard RFC 2898 PBKDF2-HMAC-SHA256 (pure Rust via `sha2`).
pub fn pbkdf2_hmac_sha256(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
) -> Result<Zeroizing<[u8; 32]>> {
    if iterations == 0 {
        bail!("PBKDF2 iterations must be greater than zero");
    }

    const BLOCK_SIZE: usize = 64;
    let mut key_block = Zeroizing::new([0u8; BLOCK_SIZE]);
    if password.len() > BLOCK_SIZE {
        let digest = Sha256::digest(password);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..password.len()].copy_from_slice(password);
    }

    let mut ipad = Zeroizing::new([0x36u8; BLOCK_SIZE]);
    let mut opad = Zeroizing::new([0x5cu8; BLOCK_SIZE]);
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    // Precompute mid-states after absorbing ipad/opad once to cut 200k-round overhead in half.
    let mut inner_init = Sha256::new();
    inner_init.update(&*ipad);
    let mut outer_init = Sha256::new();
    outer_init.update(&*opad);

    // Block index 1 (big-endian u32 = 1) produces the full 32-byte derived key.
    let mut inner = inner_init.clone();
    inner.update(salt);
    inner.update(1u32.to_be_bytes());
    let inner_digest = inner.finalize();

    let mut outer = outer_init.clone();
    outer.update(inner_digest);
    let first_u = outer.finalize();

    let mut u = Zeroizing::new([0u8; 32]);
    u.copy_from_slice(&first_u);
    let mut dk = Zeroizing::new([0u8; 32]);
    dk.copy_from_slice(&first_u);

    for _ in 1..iterations {
        let mut h_in = inner_init.clone();
        h_in.update(&*u);
        let d_in = h_in.finalize();

        let mut h_out = outer_init.clone();
        h_out.update(d_in);
        let d_out = h_out.finalize();

        u.copy_from_slice(&d_out);
        for (acc, byte) in dk.iter_mut().zip(u.iter()) {
            *acc ^= *byte;
        }
    }

    Ok(dk)
}

/// Encrypts a local Personal Mesh recovery payload with PBKDF2-HMAC-SHA256 + XChaCha20-Poly1305.
/// Binds `mesh_id` as AEAD Additional Authenticated Data (AAD).
pub fn encrypt_mesh_recovery_vault(
    payload: &MeshRecoveryVaultPayload,
    passphrase: &str,
    iterations: u32,
) -> Result<RecoveryVaultUploadRequest> {
    if passphrase.len() < MIN_VAULT_PASSPHRASE_LEN {
        bail!("恢复口令长度至少需要 {MIN_VAULT_PASSPHRASE_LEN} 位");
    }
    if iterations == 0 || iterations > MAX_VAULT_KDF_ITERATIONS {
        bail!("无效的 KDF 迭代次数: {iterations}");
    }
    let mesh_id = MeshId::from_hex(&payload.mesh_id)
        .map_err(|_| anyhow!("无效的 Personal Mesh ID，无法加密备份"))?;
    let mesh_fingerprint = mesh_id.short_fingerprint();

    let mut salt = [0u8; 16];
    fill_csprng(&mut salt)?;
    let mut nonce_bytes = [0u8; 24];
    fill_csprng(&mut nonce_bytes)?;

    let derived_key = pbkdf2_hmac_sha256(passphrase.as_bytes(), &salt, iterations)?;
    let plaintext = Zeroizing::new(
        serde_json::to_vec(payload).context("serialize mesh recovery vault payload")?,
    );

    let cipher = XChaCha20Poly1305::new(derived_key.as_ref().into());
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext.as_slice(),
                aad: payload.mesh_id.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("加密 Personal Mesh 恢复保险库失败"))?;

    let b64 = base64::engine::general_purpose::STANDARD;
    Ok(RecoveryVaultUploadRequest {
        mesh_id: payload.mesh_id.clone(),
        mesh_fingerprint,
        mesh_name: payload.mesh_name.clone(),
        vault_version: VAULT_VERSION_V1,
        kdf_alg: VAULT_KDF_ALG.to_string(),
        kdf_iterations: iterations,
        kdf_salt_b64: b64.encode(salt),
        cipher_alg: VAULT_CIPHER_ALG.to_string(),
        nonce_b64: b64.encode(nonce_bytes),
        ciphertext_b64: b64.encode(ciphertext),
    })
}

/// Decrypts & authenticates a downloaded Personal Mesh recovery vault record.
/// Returns friendly Chinese error `"恢复口令不正确或备份已损坏"` on key/tag/integrity mismatch.
pub fn decrypt_mesh_recovery_vault(
    record: &RecoveryVaultRecord,
    passphrase: &str,
) -> Result<MeshRecoveryVaultPayload> {
    const WRONG_PASSPHRASE_ERR: &str = "恢复口令不正确或备份已损坏";

    if passphrase.is_empty() {
        bail!("请输入恢复口令");
    }
    if record.kdf_alg != VAULT_KDF_ALG {
        bail!("不支持的密钥派生算法: {}", record.kdf_alg);
    }
    if record.cipher_alg != VAULT_CIPHER_ALG {
        bail!("不支持的加密算法: {}", record.cipher_alg);
    }
    if record.kdf_iterations == 0 || record.kdf_iterations > MAX_VAULT_KDF_ITERATIONS {
        bail!("{WRONG_PASSPHRASE_ERR}");
    }

    let b64 = base64::engine::general_purpose::STANDARD;
    let salt = b64
        .decode(record.kdf_salt_b64.trim())
        .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;
    let nonce_vec = b64
        .decode(record.nonce_b64.trim())
        .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;
    let ciphertext = b64
        .decode(record.ciphertext_b64.trim())
        .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;

    if salt.is_empty() || nonce_vec.len() != 24 || ciphertext.is_empty() {
        bail!("{WRONG_PASSPHRASE_ERR}");
    }

    let derived_key = pbkdf2_hmac_sha256(passphrase.as_bytes(), &salt, record.kdf_iterations)?;
    let cipher = XChaCha20Poly1305::new(derived_key.as_ref().into());
    let nonce = XNonce::from_slice(&nonce_vec);

    let plaintext = Zeroizing::new(
        cipher
            .decrypt(
                nonce,
                Payload {
                    msg: ciphertext.as_slice(),
                    aad: record.mesh_id.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?,
    );

    let payload: MeshRecoveryVaultPayload =
        serde_json::from_slice(&plaintext).map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;

    if !payload.mesh_id.eq_ignore_ascii_case(record.mesh_id.trim()) {
        bail!("{WRONG_PASSPHRASE_ERR}");
    }

    // Cryptographically verify that the decrypted 16-byte entropy derives the exact MeshId.
    let entropy_vec = b64
        .decode(payload.entropy_b64.trim())
        .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;
    if entropy_vec.len() != 16 {
        bail!("{WRONG_PASSPHRASE_ERR}");
    }
    let mut entropy = Zeroizing::new([0u8; 16]);
    entropy.copy_from_slice(&entropy_vec);
    let (root_key, _) = MeshRootKey::from_entropy(*entropy, "")
        .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;
    if root_key.mesh_id().to_hex() != payload.mesh_id {
        bail!("{WRONG_PASSPHRASE_ERR}");
    }
    if !payload.mnemonic.trim().is_empty() {
        let from_words = MeshRootKey::from_mnemonic(&payload.mnemonic, "")
            .map_err(|_| anyhow!("{WRONG_PASSPHRASE_ERR}"))?;
        if from_words.mesh_id() != root_key.mesh_id() {
            bail!("{WRONG_PASSPHRASE_ERR}");
        }
    }

    Ok(payload)
}

/* ── Local Session Persistence (`<data_dir>/account_session.json`, atomic + 0o600) ── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedAccountSession {
    #[serde(default = "default_session_file_version")]
    pub version: u8,
    pub server_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
    #[serde(default)]
    pub user: Option<AccountUser>,
    #[serde(default)]
    pub current_session_id: Option<String>,
    #[serde(default)]
    pub linked_providers: Vec<AccountLinkedProvider>,
    #[serde(default)]
    pub sessions: Vec<AccountSession>,
    #[serde(default)]
    pub mesh_devices: Vec<AccountMeshDevice>,
    #[serde(default)]
    pub recovery_vault_meta: Option<AccountRecoveryVaultMeta>,
    #[serde(default)]
    pub server_providers: Option<AccountServerProviders>,
    #[serde(default)]
    pub last_synced_at: Option<String>,
}

fn default_session_file_version() -> u8 {
    1
}

impl PersistedAccountSession {
    fn empty_with_server_url(server_url: String) -> Self {
        Self {
            version: 1,
            server_url,
            session_token: None,
            user: None,
            current_session_id: None,
            linked_providers: Vec::new(),
            sessions: Vec::new(),
            mesh_devices: Vec::new(),
            recovery_vault_meta: None,
            server_providers: None,
            last_synced_at: None,
        }
    }

    fn clear_auth_fields(&mut self) {
        if let Some(ref mut tok) = self.session_token {
            tok.zeroize();
        }
        self.session_token = None;
        self.user = None;
        self.current_session_id = None;
        self.linked_providers.clear();
        self.sessions.clear();
        self.mesh_devices.clear();
        self.recovery_vault_meta = None;
        self.last_synced_at = None;
    }

    fn is_authenticated(&self) -> bool {
        self.session_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
    }
}

/// Validates and normalizes an account server URL (`http://` or `https://`).
pub fn normalize_server_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        bail!("账号服务器地址不能为空");
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| anyhow!("无效的账号服务器地址: {trimmed}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        bail!("账号服务器地址必须使用 http:// 或 https:// 协议");
    }
    if parsed.host_str().is_none() {
        bail!("账号服务器地址缺少有效主机名");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("账号服务器地址不应包含内嵌凭据");
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        bail!("账号服务器地址不应包含查询参数或锚点");
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

fn is_loopback_url(raw_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    match parsed.host_str().map(|h| h.to_ascii_lowercase()) {
        Some(h) if h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "[::1]" => true,
        _ => false,
    }
}

fn default_server_url_from_env() -> Option<String> {
    std::env::var(ACCOUNT_SERVER_URL_ENV)
        .ok()
        .and_then(|v| normalize_server_url(&v).ok())
}

pub fn account_session_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(ACCOUNT_SESSION_FILE)
}

pub fn load_persisted_session(data_dir: &Path) -> PersistedAccountSession {
    let env_url = default_server_url_from_env();
    let path = account_session_file_path(data_dir);

    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(mut parsed) = serde_json::from_str::<PersistedAccountSession>(&raw) {
            if let Ok(norm) = normalize_server_url(&parsed.server_url) {
                parsed.server_url = norm;
            } else {
                parsed.server_url = env_url
                    .clone()
                    .unwrap_or_else(|| DEFAULT_ACCOUNT_SERVER_URL.to_string());
            }

            // If KEEL_ACCOUNT_SERVER_URL explicitly overrides to a DIFFERENT server,
            // switch server cleanly without leaking the previous server's bearer token.
            if let Some(override_url) = env_url {
                if override_url != parsed.server_url {
                    let mut switched = PersistedAccountSession::empty_with_server_url(override_url);
                    switched.server_providers = None;
                    return switched;
                }
            }

            return parsed;
        }
    }

    PersistedAccountSession::empty_with_server_url(
        env_url.unwrap_or_else(|| DEFAULT_ACCOUNT_SERVER_URL.to_string()),
    )
}

pub fn save_persisted_session(data_dir: &Path, session: &PersistedAccountSession) -> Result<()> {
    let path = account_session_file_path(data_dir);
    let json = Zeroizing::new(
        serde_json::to_vec_pretty(session).context("serialize account_session.json")?,
    );
    write_secret_file_atomic(&path, &json)
}

fn write_secret_file_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create parent dir '{}'", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("secret"),
        uuid::Uuid::new_v4()
    );
    let tmp_path = path.with_file_name(tmp_name);

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp_path)
            .with_context(|| format!("create temp file '{}'", tmp_path.display()))?;
        file.write_all(contents)
            .with_context(|| format!("write temp file '{}'", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("fsync temp file '{}'", tmp_path.display()))?;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }

    #[cfg(not(unix))]
    {
        std::fs::write(&tmp_path, contents)
            .with_context(|| format!("write temp file '{}'", tmp_path.display()))?;
    }

    std::fs::rename(&tmp_path, path).with_context(|| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("atomically persist '{}'", path.display())
    })?;
    Ok(())
}

/* ── Local Mesh Vault Read / Restore Integration (`FileKeyVault` + `live_state.v2.json` + SQLite) ── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveMeshStateFile {
    version: u8,
    mesh_id_hex: String,
    mesh_name: String,
    self_cert: CertBundle,
    #[serde(default)]
    known_peers: Vec<serde_json::Value>,
}

fn live_state_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mesh-vault").join("live_state.v2.json")
}

fn read_live_mesh_state_file(data_dir: &Path) -> Option<LiveMeshStateFile> {
    let raw = std::fs::read_to_string(live_state_file_path(data_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn find_latest_root_entropy_mesh_id(vault_dir: &Path) -> Option<MeshId> {
    let roots_dir = vault_dir.join("roots");
    let entries = std::fs::read_dir(roots_dir).ok()?;
    let mut best: Option<(std::time::SystemTime, MeshId)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("entropy") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(mesh_id) = MeshId::from_hex(stem) else {
            continue;
        };
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| mtime >= *t) {
            best = Some((mtime, mesh_id));
        }
    }
    best.map(|(_, id)| id)
}

/// Reads the local `MeshRootKey` entropy from `FileKeyVault` (or upgrades a SQLite-only initialized
/// admin identity into a real `MeshRootKey` in `FileKeyVault` + SQLite) for zero-knowledge backup.
pub fn export_local_mesh_vault_payload(
    store: &Store,
    caps: &NodeCapabilityManifest,
) -> Result<MeshRecoveryVaultPayload> {
    let data_dir = store.data_dir();
    let vault_dir = data_dir.join("mesh-vault");
    let vault = FileKeyVault::new(&vault_dir)
        .map_err(|e| anyhow!("无法打开本地 Mesh 密钥库: {e}"))?;

    let live_state = read_live_mesh_state_file(data_dir);
    let mesh_status = store.get_mesh_status(caps.clone(), None)?;

    let mut candidate_mesh_ids: Vec<MeshId> = Vec::new();
    if let Some(ref ls) = live_state {
        if let Ok(id) = MeshId::from_hex(&ls.mesh_id_hex) {
            candidate_mesh_ids.push(id);
        }
    }
    if let Some(ref sid) = mesh_status.mesh_id {
        if let Ok(id) = MeshId::from_hex(sid) {
            if !candidate_mesh_ids.contains(&id) {
                candidate_mesh_ids.push(id);
            }
        }
    }
    if let Some(latest) = find_latest_root_entropy_mesh_id(&vault_dir) {
        if !candidate_mesh_ids.contains(&latest) {
            candidate_mesh_ids.push(latest);
        }
    }

    let b64 = base64::engine::general_purpose::STANDARD;

    for mesh_id in candidate_mesh_ids {
        if let Ok(Some(entropy)) = vault.load_sealed_root_entropy(&mesh_id) {
            let (root_key, phrase) = MeshRootKey::from_entropy(*entropy, "")
                .map_err(|e| anyhow!("本地 Mesh 根密钥数据损坏: {e}"))?;
            let mesh_name = {
                let s_name = mesh_status.mesh_name.trim();
                if !s_name.is_empty() {
                    s_name.to_string()
                } else if let Some(ls_name) = live_state
                    .as_ref()
                    .map(|l| l.mesh_name.trim())
                    .filter(|s| !s.is_empty())
                {
                    ls_name.to_string()
                } else {
                    "Personal Mesh".to_string()
                }
            };
            let sync_epoch_key_b64 = vault
                .load_data_epoch_key(&SYNC_KEY_SLOT_ID)
                .ok()
                .flatten()
                .map(|k| b64.encode(*k));
            return Ok(MeshRecoveryVaultPayload {
                version: VAULT_VERSION_V1,
                mesh_id: root_key.mesh_id().to_hex(),
                mesh_name,
                entropy_b64: b64.encode(*entropy),
                mnemonic: (*phrase).clone(),
                sync_epoch_key_b64,
                created_at: chrono::Utc::now().to_rfc3339(),
            });
        }
    }

    // No sealed root entropy in FileKeyVault yet.
    if let Some(ref ls) = live_state {
        if ls.self_cert.role() != NodeRole::Admin {
            bail!(
                "当前设备为成员节点，未持有个人网格根密钥（MeshRootKey），请在主控管理员设备上执行保险库备份"
            );
        }
    }

    if !mesh_status.initialized {
        bail!(
            "本地尚未初始化 Personal Mesh，请先在「设备网格」中初始化个人网格身份后再进行云端加密备份"
        );
    }

    // SQLite `mesh_identity` was initialized via `mesh_init_identity` before a live `MeshRootKey`
    // was persisted in `FileKeyVault`. Materialize a real cryptographic `MeshRootKey`, persist it
    // to `FileKeyVault` + `live_state.v2.json`, and synchronize SQLite so backup & restore are 100% consistent.
    let mesh_name = {
        let trimmed = mesh_status.mesh_name.trim();
        if trimmed.is_empty() {
            format!("{}'s Mesh", caps.hostname)
        } else {
            trimmed.to_string()
        }
    };

    let (root_key, phrase) = MeshRootKey::generate("")
        .map_err(|e| anyhow!("生成 Personal Mesh 根密钥失败: {e}"))?;
    let mesh_id = root_key.mesh_id();
    let entropy = root_key.entropy();
    vault
        .store_sealed_root_entropy(&mesh_id, &entropy)
        .map_err(|e| anyhow!("写入本地 Mesh 密钥库失败: {e}"))?;

    let device_keys = vault
        .load_or_create_device_keys()
        .map_err(|e| anyhow!("加载本地设备密钥失败: {e}"))?;
    let now_secs = chrono::Utc::now().timestamp();
    let self_cert = CertBundle::issue_by_root(
        &root_key,
        device_keys.node_id(),
        device_keys.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::current(),
        caps.hostname.clone(),
        NodeRole::Admin.default_scopes(),
        now_secs,
        NodeRole::Admin.default_cert_ttl_secs(),
        1,
        CertConstraints::default(),
    )
    .map_err(|e| anyhow!("签发本机 Mesh 管理员证书失败: {e}"))?;

    let live_file = LiveMeshStateFile {
        version: 2,
        mesh_id_hex: mesh_id.to_hex(),
        mesh_name: mesh_name.clone(),
        self_cert: self_cert.clone(),
        known_peers: Vec::new(),
    };
    let live_json = serde_json::to_vec_pretty(&live_file)?;
    write_secret_file_atomic(&live_state_file_path(data_dir), &live_json)?;

    let self_scopes: Vec<String> = self_cert
        .scopes()
        .to_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    store.sync_live_self_identity(
        &mesh_id.to_hex(),
        &mesh_name,
        &device_keys.node_id().to_hex(),
        &hex::encode(device_keys.enc_pubkey()),
        NodeRole::Admin.as_str(),
        &self_scopes,
        caps,
        None,
        self_cert.leaf.payload.issued_at,
        self_cert.leaf.payload.expires_at,
        self_cert.leaf.payload.epoch,
    )?;

    let sync_epoch_key_b64 = vault
        .load_data_epoch_key(&SYNC_KEY_SLOT_ID)
        .ok()
        .flatten()
        .map(|k| b64.encode(*k));

    Ok(MeshRecoveryVaultPayload {
        version: VAULT_VERSION_V1,
        mesh_id: mesh_id.to_hex(),
        mesh_name,
        entropy_b64: b64.encode(*entropy),
        mnemonic: (*phrase).clone(),
        sync_epoch_key_b64,
        created_at: chrono::Utc::now().to_rfc3339(),
    })
}

/// Restores a decrypted `MeshRecoveryVaultPayload` into `FileKeyVault`, `live_state.v2.json`,
/// and SQLite `mesh_identity` / `mesh_node_certs` with a fresh Admin certificate for this device.
pub fn restore_local_mesh_vault_payload(
    store: &Store,
    payload: &MeshRecoveryVaultPayload,
    caps: &NodeCapabilityManifest,
) -> Result<()> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let entropy_vec = b64
        .decode(payload.entropy_b64.trim())
        .map_err(|_| anyhow!("恢复口令不正确或备份已损坏"))?;
    if entropy_vec.len() != 16 {
        bail!("恢复口令不正确或备份已损坏");
    }
    let mut entropy = Zeroizing::new([0u8; 16]);
    entropy.copy_from_slice(&entropy_vec);

    let (root_key, _) = MeshRootKey::from_entropy(*entropy, "")
        .map_err(|_| anyhow!("恢复口令不正确或备份已损坏"))?;
    let mesh_id = root_key.mesh_id();
    if mesh_id.to_hex() != payload.mesh_id {
        bail!("恢复口令不正确或备份已损坏");
    }

    let data_dir = store.data_dir();
    let vault_dir = data_dir.join("mesh-vault");
    let vault = FileKeyVault::new(&vault_dir)
        .map_err(|e| anyhow!("无法打开本地 Mesh 密钥库: {e}"))?;

    vault
        .store_sealed_root_entropy(&mesh_id, &entropy)
        .map_err(|e| anyhow!("写入恢复后的 Mesh 根密钥失败: {e}"))?;

    if let Some(ref sync_b64) = payload.sync_epoch_key_b64 {
        if let Ok(raw) = b64.decode(sync_b64.trim()) {
            if raw.len() == 32 {
                let mut key = Zeroizing::new([0u8; 32]);
                key.copy_from_slice(&raw);
                let _ = vault.store_data_epoch_key(&SYNC_KEY_SLOT_ID, &key);
            }
        }
    }

    let device_keys = vault
        .load_or_create_device_keys()
        .map_err(|e| anyhow!("加载本地设备密钥失败: {e}"))?;
    let now_secs = chrono::Utc::now().timestamp();
    let mesh_name = {
        let trimmed = payload.mesh_name.trim();
        if trimmed.is_empty() {
            "Personal Mesh".to_string()
        } else {
            trimmed.to_string()
        }
    };

    let self_cert = CertBundle::issue_by_root(
        &root_key,
        device_keys.node_id(),
        device_keys.enc_pubkey(),
        NodeRole::Admin,
        NodePlatform::current(),
        caps.hostname.clone(),
        NodeRole::Admin.default_scopes(),
        now_secs,
        NodeRole::Admin.default_cert_ttl_secs(),
        1,
        CertConstraints::default(),
    )
    .map_err(|e| anyhow!("签发恢复后的本机管理员证书失败: {e}"))?;

    let live_file = LiveMeshStateFile {
        version: 2,
        mesh_id_hex: mesh_id.to_hex(),
        mesh_name: mesh_name.clone(),
        self_cert: self_cert.clone(),
        known_peers: Vec::new(),
    };
    let live_json = serde_json::to_vec_pretty(&live_file)?;
    write_secret_file_atomic(&live_state_file_path(data_dir), &live_json)?;

    let self_scopes: Vec<String> = self_cert
        .scopes()
        .to_names()
        .into_iter()
        .map(str::to_string)
        .collect();

    store.sync_live_self_identity(
        &mesh_id.to_hex(),
        &mesh_name,
        &device_keys.node_id().to_hex(),
        &hex::encode(device_keys.enc_pubkey()),
        NodeRole::Admin.as_str(),
        &self_scopes,
        caps,
        None,
        self_cert.leaf.payload.issued_at,
        self_cert.leaf.payload.expires_at,
        self_cert.leaf.payload.epoch,
    )?;

    Ok(())
}

/* ── HTTP Wire Payloads ── */

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthResponse {
    token: String,
    session: AccountSession,
    user: AccountUser,
    #[serde(default)]
    providers: Vec<AccountLinkedProvider>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountMeResponse {
    user: AccountUser,
    #[serde(default)]
    current_session_id: Option<String>,
    #[serde(default)]
    providers: Vec<AccountLinkedProvider>,
    #[serde(default)]
    recovery_vault_meta: Option<AccountRecoveryVaultMeta>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileResponse {
    user: AccountUser,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionsResponse {
    #[serde(default)]
    current_session_id: Option<String>,
    #[serde(default)]
    sessions: Vec<AccountSession>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProvidersListResponse {
    #[serde(default)]
    providers: Vec<AccountLinkedProvider>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeshDevicesResponse {
    #[serde(default)]
    devices: Vec<AccountMeshDevice>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryVaultGetResponse {
    #[serde(default)]
    vault: Option<RecoveryVaultRecord>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryVaultPutResponse {
    #[serde(default)]
    meta: Option<AccountRecoveryVaultMeta>,
}

/* ── HTTP & Browser Helpers ── */

#[allow(deprecated)]
fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn build_http_client_for(base_url: &str) -> Result<reqwest::Client> {
    ensure_rustls_provider();
    let mut builder = reqwest::Client::builder()
        .user_agent(format!("Keel-Desktop/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20));
    if is_loopback_url(base_url) {
        builder = builder.no_proxy();
    }
    builder.build().context("failed to build account HTTP client")
}

fn encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn extract_server_error_message(status: reqwest::StatusCode, body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for key in ["error", "message", "detail"] {
            if let Some(msg) = val
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return msg.to_string();
            }
        }
    }
    if !trimmed.is_empty() && !trimmed.starts_with('<') {
        let short: String = trimmed.chars().take(240).collect();
        return short;
    }
    format!(
        "账号服务器返回错误 (HTTP {})",
        status.as_u16()
    )
}

fn open_url_in_system_browser(raw_url: &str) -> Result<()> {
    let parsed = url::Url::parse(raw_url.trim())
        .map_err(|_| anyhow!("无效的授权跳转地址"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("仅允许打开 http:// 或 https:// 浏览器链接");
    }
    let clean = parsed.as_str();

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(clean)
            .spawn()
            .context("无法调用 macOS 默认浏览器")?;
    }

    #[cfg(target_os = "windows")]
    {
        // Use rundll32 FileProtocolHandler first so `&` in OAuth query strings is never split by cmd.exe.
        let launched = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", clean])
            .spawn();
        if launched.is_err() {
            let escaped = clean.replace('&', "^&");
            std::process::Command::new("cmd")
                .args(["/C", "start", "", &escaped])
                .spawn()
                .context("无法调用 Windows 默认浏览器")?;
        }
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        std::process::Command::new("xdg-open")
            .arg(clean)
            .spawn()
            .context("无法调用系统默认浏览器")?;
    }

    Ok(())
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_oauth_callback_html(success: bool, title: &str, message: &str, detail: Option<&str>) -> String {
    let accent = if success { "#16a34a" } else { "#dc2626" };
    let icon = if success { "✓" } else { "!" };
    let title_esc = escape_html(title);
    let msg_esc = escape_html(message);
    let detail_block = detail
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|d| format!("<p class=\"detail\">{}</p>", escape_html(d)))
        .unwrap_or_default();

    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>Keel — {title_esc}</title>
<style>
  :root {{ color-scheme: light dark; }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Helvetica Neue", sans-serif;
    background: #f5f5f7;
    color: #171717;
  }}
  @media (prefers-color-scheme: dark) {{
    body {{ background: #0b0c0e; color: #f3f4f6; }}
    .card {{ background: #141519; border-color: rgba(255,255,255,0.08); }}
    .detail {{ color: #9ca3af; }}
  }}
  .card {{
    width: 100%;
    max-width: 420px;
    background: #ffffff;
    border: 1px solid rgba(0,0,0,0.08);
    border-radius: 14px;
    padding: 32px 28px;
    text-align: center;
    box-shadow: 0 12px 36px rgba(0,0,0,0.08);
  }}
  .badge {{
    width: 44px;
    height: 44px;
    margin: 0 auto 16px;
    border-radius: 999px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 20px;
    font-weight: 700;
    color: #ffffff;
    background: {accent};
  }}
  h1 {{ margin: 0 0 8px; font-size: 19px; font-weight: 600; }}
  p {{ margin: 0; font-size: 14px; line-height: 1.6; }}
  .detail {{ margin-top: 10px; font-size: 12.5px; color: #6b7280; word-break: break-word; }}
</style>
</head>
<body>
  <main class="card">
    <div class="badge">{icon}</div>
    <h1>{title_esc}</h1>
    <p>{msg_esc}</p>
    {detail_block}
  </main>
</body>
</html>"#
    )
}

/* ── AccountManager Runtime State ── */

struct AccountRuntimeState {
    persisted: PersistedAccountSession,
    server_reachable: bool,
    offline_cached: bool,
    oauth_pending: bool,
    oauth_auth_url: Option<String>,
    last_error: Option<String>,
}

impl AccountRuntimeState {
    fn snapshot(&self) -> AccountStateSnapshot {
        let authenticated = self.persisted.is_authenticated();
        AccountStateSnapshot {
            server_url: self.persisted.server_url.clone(),
            server_reachable: self.server_reachable,
            authenticated,
            offline_cached: authenticated && self.offline_cached,
            oauth_pending: self.oauth_pending,
            oauth_auth_url: self.oauth_auth_url.clone(),
            server_providers: self.persisted.server_providers.clone(),
            user: self.persisted.user.clone(),
            current_session_id: self.persisted.current_session_id.clone(),
            linked_providers: self.persisted.linked_providers.clone(),
            sessions: self.persisted.sessions.clone(),
            mesh_devices: self.persisted.mesh_devices.clone(),
            recovery_vault_meta: self.persisted.recovery_vault_meta.clone(),
            last_synced_at: self.persisted.last_synced_at.clone(),
            last_error: self.last_error.clone(),
        }
    }
}

struct PendingOAuthHandle {
    attempt_id: u64,
    cancel_tx: Option<oneshot::Sender<()>>,
}

struct LoopbackRouterState {
    manager: Arc<AccountManager>,
    attempt_id: u64,
    server_url: String,
    done_tx: Arc<StdMutex<Option<oneshot::Sender<()>>>>,
    exchange_lock: Arc<AsyncMutex<Option<String>>>,
}

pub struct AccountManager {
    store: Arc<Store>,
    mesh_runtime: Arc<MeshRuntime>,
    events: Arc<dyn EventSink>,
    state: RwLock<AccountRuntimeState>,
    pending_oauth: StdMutex<Option<PendingOAuthHandle>>,
    next_attempt_id: AtomicU64,
}

impl AccountManager {
    pub fn new(
        store: Arc<Store>,
        mesh_runtime: Arc<MeshRuntime>,
        events: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        let persisted = load_persisted_session(store.data_dir());
        let offline_cached = persisted.is_authenticated();
        let runtime = AccountRuntimeState {
            persisted,
            server_reachable: false,
            offline_cached,
            oauth_pending: false,
            oauth_auth_url: None,
            last_error: None,
        };
        Arc::new(Self {
            store,
            mesh_runtime,
            events,
            state: RwLock::new(runtime),
            pending_oauth: StdMutex::new(None),
            next_attempt_id: AtomicU64::new(1),
        })
    }

    pub fn get_state(&self) -> AccountStateSnapshot {
        self.state
            .read()
            .map(|g| g.snapshot())
            .unwrap_or_else(|_| AccountStateSnapshot {
                server_url: DEFAULT_ACCOUNT_SERVER_URL.to_string(),
                server_reachable: false,
                authenticated: false,
                offline_cached: false,
                oauth_pending: false,
                oauth_auth_url: None,
                server_providers: None,
                user: None,
                current_session_id: None,
                linked_providers: Vec::new(),
                sessions: Vec::new(),
                mesh_devices: Vec::new(),
                recovery_vault_meta: None,
                last_synced_at: None,
                last_error: Some("账号状态读取异常".to_string()),
            })
    }

    fn emit_changed(&self, snapshot: &AccountStateSnapshot) {
        if let Ok(payload) = serde_json::to_value(snapshot) {
            self.events.emit_json(ACCOUNT_CHANGED_EVENT, payload);
        }
    }

    fn persist_current(&self) -> Result<()> {
        let persisted = {
            let guard = self
                .state
                .read()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.clone()
        };
        save_persisted_session(self.store.data_dir(), &persisted)
    }

    fn current_server_url(&self) -> String {
        self.state
            .read()
            .map(|g| g.persisted.server_url.clone())
            .unwrap_or_else(|_| DEFAULT_ACCOUNT_SERVER_URL.to_string())
    }

    fn require_auth(&self) -> Result<(String, String)> {
        let guard = self
            .state
            .read()
            .map_err(|_| anyhow!("account state lock poisoned"))?;
        let token = guard
            .persisted
            .session_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("请先登录 Keel 账号"))?;
        Ok((guard.persisted.server_url.clone(), token))
    }

    fn current_local_mesh_node_id(&self) -> Option<String> {
        let caps = probe_local_capabilities_sync(&self.store);
        let status = self.store.get_mesh_status(caps, None).ok()?;
        if status.initialized {
            status
                .self_node_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| Some(self.mesh_runtime.device_node_id().to_hex()))
        } else {
            None
        }
    }

    fn cancel_pending_oauth_inner(&self, expected_attempt_id: Option<u64>) {
        let handle = {
            let Ok(mut guard) = self.pending_oauth.lock() else {
                return;
            };
            match (expected_attempt_id, guard.as_ref()) {
                (Some(expected), Some(cur)) if cur.attempt_id != expected => None,
                _ => guard.take(),
            }
        };
        if let Some(mut h) = handle {
            if let Some(tx) = h.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    /// Cancels any active OAuth loopback listener without emitting events (used on app exit).
    pub fn shutdown_sync(&self) {
        self.cancel_pending_oauth_inner(None);
    }

    /// Best-effort non-blocking refresh on startup so local-first cached sessions stay fresh
    /// when online and gracefully fall back to `offlineCached: true` when offline.
    pub async fn refresh_on_startup(&self) {
        let _ = self.refresh().await;
    }

    pub async fn set_server_url(&self, server_url: String) -> Result<AccountStateSnapshot> {
        let normalized = normalize_server_url(&server_url)?;
        let changed = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            let changed = guard.persisted.server_url != normalized;
            if changed {
                guard.persisted.server_url = normalized.clone();
                guard.persisted.clear_auth_fields();
                guard.persisted.server_providers = None;
                guard.server_reachable = false;
                guard.offline_cached = false;
                guard.oauth_pending = false;
                guard.oauth_auth_url = None;
                guard.last_error = None;
            }
            changed
        };

        if changed {
            self.cancel_pending_oauth_inner(None);
            self.persist_current()?;
        }

        // Best-effort probe of the configured server (never fail saving URL when offline).
        let _ = self.probe_server(None).await;
        let snapshot = self.get_state();
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn probe_server(
        &self,
        server_url: Option<String>,
    ) -> Result<AccountServerProviders> {
        let current_url = self.current_server_url();
        let target_url = match server_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(override_url) => normalize_server_url(override_url)?,
            None => current_url.clone(),
        };
        let is_current = target_url == current_url;

        let client = build_http_client_for(&target_url)?;
        let endpoint = format!("{target_url}/api/auth/providers");
        let resp = match client.get(&endpoint).send().await {
            Ok(r) => r,
            Err(err) => {
                if is_current {
                    let snapshot = {
                        let mut guard = self
                            .state
                            .write()
                            .map_err(|_| anyhow!("account state lock poisoned"))?;
                        guard.server_reachable = false;
                        guard.offline_cached = guard.persisted.is_authenticated();
                        guard.last_error = Some(format!("无法连接账号服务器: {err}"));
                        guard.snapshot()
                    };
                    self.emit_changed(&snapshot);
                }
                bail!("无法连接账号服务器 ({target_url}): {err}");
            }
        };

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = extract_server_error_message(status, &body);
            if is_current {
                let snapshot = {
                    let mut guard = self
                        .state
                        .write()
                        .map_err(|_| anyhow!("account state lock poisoned"))?;
                    guard.server_reachable = false;
                    guard.last_error = Some(msg.clone());
                    guard.snapshot()
                };
                self.emit_changed(&snapshot);
            }
            bail!("{msg}");
        }

        let providers: AccountServerProviders = serde_json::from_str(&body)
            .context("账号服务器返回了无法解析的 providers 响应")?;

        if is_current {
            let snapshot = {
                let mut guard = self
                    .state
                    .write()
                    .map_err(|_| anyhow!("account state lock poisoned"))?;
                guard.server_reachable = true;
                guard.persisted.server_providers = Some(providers.clone());
                if !guard.persisted.is_authenticated() {
                    guard.offline_cached = false;
                }
                guard.last_error = None;
                guard.snapshot()
            };
            let _ = self.persist_current();
            self.emit_changed(&snapshot);
        }

        Ok(providers)
    }

    pub async fn start_google_login(
        self: &Arc<Self>,
        server_url: Option<String>,
    ) -> Result<AccountOAuthStartResult> {
        self.start_google_login_inner(server_url, true, Duration::from_secs(OAUTH_LOOPBACK_TIMEOUT_SECS))
            .await
    }

    async fn start_google_login_inner(
        self: &Arc<Self>,
        server_url: Option<String>,
        open_browser: bool,
        timeout: Duration,
    ) -> Result<AccountOAuthStartResult> {
        let target_server_url = if let Some(raw) = server_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let norm = normalize_server_url(raw)?;
            let changed = {
                let mut guard = self
                    .state
                    .write()
                    .map_err(|_| anyhow!("account state lock poisoned"))?;
                let changed = guard.persisted.server_url != norm;
                if changed {
                    guard.persisted.server_url = norm.clone();
                    guard.persisted.clear_auth_fields();
                    guard.persisted.server_providers = None;
                    guard.server_reachable = false;
                    guard.offline_cached = false;
                }
                changed
            };
            if changed {
                self.persist_current()?;
            }
            norm
        } else {
            normalize_server_url(&self.current_server_url())?
        };

        // Cancel any prior pending loopback listener cleanly before starting a new one.
        self.cancel_pending_oauth_inner(None);

        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let listener = TcpListener::bind(bind_addr)
            .await
            .context("无法在 127.0.0.1 绑定 OAuth 回调监听端口")?;
        let callback_port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{callback_port}/oauth/callback");

        let device_name = detect_hostname();
        let device_os = detect_os().to_string();
        let mesh_node_id = self.current_local_mesh_node_id();

        let mut auth_url = url::Url::parse(&format!("{target_server_url}/api/auth/google/start"))
            .context("构建 Google OAuth 启动链接失败")?;
        {
            let mut pairs = auth_url.query_pairs_mut();
            pairs.append_pair("client", "desktop");
            pairs.append_pair("redirect_uri", &redirect_uri);
            pairs.append_pair("device_name", &device_name);
            pairs.append_pair("device_os", &device_os);
            if let Some(ref node_id) = mesh_node_id {
                pairs.append_pair("mesh_node_id", node_id);
            }
        }
        let auth_url_str = auth_url.to_string();

        let attempt_id = self.next_attempt_id.fetch_add(1, Ordering::SeqCst);
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let (done_tx, done_rx) = oneshot::channel::<()>();

        {
            let mut guard = self
                .pending_oauth
                .lock()
                .map_err(|_| anyhow!("pending_oauth lock poisoned"))?;
            *guard = Some(PendingOAuthHandle {
                attempt_id,
                cancel_tx: Some(cancel_tx),
            });
        }

        let pending_snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.oauth_pending = true;
            guard.oauth_auth_url = Some(auth_url_str.clone());
            guard.last_error = None;
            guard.snapshot()
        };
        self.emit_changed(&pending_snapshot);

        let router_state = Arc::new(LoopbackRouterState {
            manager: self.clone(),
            attempt_id,
            server_url: target_server_url,
            done_tx: Arc::new(StdMutex::new(Some(done_tx))),
            exchange_lock: Arc::new(AsyncMutex::new(None)),
        });

        let router = Router::new()
            .route("/oauth/callback", get(handle_loopback_oauth_callback))
            .with_state(router_state);

        let mgr_bg = self.clone();
        tokio::spawn(async move {
            let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

            let server_task = tokio::spawn(async move {
                let _ = axum::serve(listener, router)
                    .with_graceful_shutdown(async move {
                        let _ = shutdown_rx.await;
                    })
                    .await;
            });

            let timed_out = tokio::select! {
                _ = done_rx => false,
                _ = cancel_rx => false,
                _ = tokio::time::sleep(timeout) => true,
            };

            // Give the HTTP response a brief moment to flush before closing the listener.
            if !timed_out {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            let _ = shutdown_tx.send(());
            let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;

            // Only clean up state if this attempt is still the active pending attempt.
            let was_active = {
                let Ok(mut guard) = mgr_bg.pending_oauth.lock() else {
                    return;
                };
                if guard.as_ref().is_some_and(|h| h.attempt_id == attempt_id) {
                    guard.take();
                    true
                } else {
                    false
                }
            };

            if was_active {
                let snapshot = {
                    let Ok(mut guard) = mgr_bg.state.write() else {
                        return;
                    };
                    guard.oauth_pending = false;
                    guard.oauth_auth_url = None;
                    if timed_out {
                        guard.last_error = Some("Google 登录等待超时，请重试".to_string());
                    }
                    guard.snapshot()
                };
                mgr_bg.emit_changed(&snapshot);
            }
        });

        if open_browser {
            if let Err(err) = open_url_in_system_browser(&auth_url_str) {
                tracing::warn!("Failed to launch system browser for Google OAuth: {err}");
            }
        }

        Ok(AccountOAuthStartResult {
            auth_url: auth_url_str,
            callback_port,
            pending: true,
        })
    }

    pub fn cancel_google_login(&self) -> AccountStateSnapshot {
        self.cancel_pending_oauth_inner(None);
        let snapshot = {
            if let Ok(mut guard) = self.state.write() {
                guard.oauth_pending = false;
                guard.oauth_auth_url = None;
                guard.snapshot()
            } else {
                self.get_state()
            }
        };
        self.emit_changed(&snapshot);
        snapshot
    }

    /// Handles an incoming `keel://auth/callback?code=...` deep link.
    /// Returns `Ok(true)` if the URL was an auth callback deep link (handled), `Ok(false)` otherwise.
    pub async fn handle_auth_deep_link(self: &Arc<Self>, raw_url: &str) -> Result<bool> {
        let Some(link) = parse_keel_auth_deep_link(raw_url) else {
            return Ok(false);
        };

        self.cancel_pending_oauth_inner(None);

        if let Some(err_code) = link.error {
            let msg = match link.error_description {
                Some(desc) => format!("Google 授权失败: {desc} ({err_code})"),
                None => format!("Google 授权失败: {err_code}"),
            };
            let snapshot = {
                let mut guard = self
                    .state
                    .write()
                    .map_err(|_| anyhow!("account state lock poisoned"))?;
                guard.oauth_pending = false;
                guard.oauth_auth_url = None;
                guard.last_error = Some(msg);
                guard.snapshot()
            };
            self.emit_changed(&snapshot);
            return Ok(true);
        }

        if let Some(code) = link.code {
            let server_url = self.current_server_url();
            if let Err(err) = self.exchange_code_and_finalize(&server_url, &code).await {
                let snapshot = {
                    let mut guard = self
                        .state
                        .write()
                        .map_err(|_| anyhow!("account state lock poisoned"))?;
                    guard.oauth_pending = false;
                    guard.oauth_auth_url = None;
                    guard.last_error = Some(err.to_string());
                    guard.snapshot()
                };
                self.emit_changed(&snapshot);
                return Err(err);
            }
        }

        Ok(true)
    }

    async fn exchange_code_and_finalize(
        self: &Arc<Self>,
        server_url: &str,
        code: &str,
    ) -> Result<AccountStateSnapshot> {
        let clean_code = code.trim();
        if clean_code.is_empty() {
            bail!("缺少授权交换码");
        }

        let client = build_http_client_for(server_url)?;
        let device_name = detect_hostname();
        let device_os = detect_os().to_string();
        let mesh_node_id = self.current_local_mesh_node_id();

        let body = serde_json::json!({
            "code": clean_code,
            "deviceName": device_name,
            "deviceOs": device_os,
            "meshNodeId": mesh_node_id,
        });

        let resp = client
            .post(format!("{server_url}/api/auth/exchange"))
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!("无法连接账号服务器完成登录交换: {e}"))?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let auth: AuthResponse = serde_json::from_str(&text)
            .context("账号服务器返回了无法解析的登录交换响应")?;

        self.apply_auth_response(server_url, auth).await
    }

    async fn apply_auth_response(
        &self,
        server_url: &str,
        auth: AuthResponse,
    ) -> Result<AccountStateSnapshot> {
        self.cancel_pending_oauth_inner(None);
        let now_iso = chrono::Utc::now().to_rfc3339();
        {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.server_url = server_url.to_string();
            guard.persisted.session_token = Some(auth.token);
            guard.persisted.user = Some(auth.user);
            guard.persisted.current_session_id = Some(auth.session.id.clone());
            guard.persisted.linked_providers = auth.providers;
            guard.persisted.sessions = vec![auth.session];
            guard.persisted.last_synced_at = Some(now_iso);
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.oauth_pending = false;
            guard.oauth_auth_url = None;
            guard.last_error = None;
        }
        self.persist_current()?;

        // Best-effort post-login sync: register local Mesh device (if initialized) and pull full snapshot.
        let _ = self.sync_mesh_devices_internal(false).await;
        let _ = self.refresh_authenticated_details().await;

        let snapshot = self.get_state();
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn login_email(
        &self,
        email: String,
        password: String,
    ) -> Result<AccountStateSnapshot> {
        let email = email.trim().to_string();
        if email.is_empty() || password.is_empty() {
            bail!("请输入邮箱和密码");
        }
        let server_url = normalize_server_url(&self.current_server_url())?;
        let client = build_http_client_for(&server_url)?;
        let body = serde_json::json!({
            "email": email,
            "password": password,
            "clientType": "desktop",
            "deviceName": detect_hostname(),
            "deviceOs": detect_os(),
            "meshNodeId": self.current_local_mesh_node_id(),
        });

        let resp = client
            .post(format!("{server_url}/api/auth/login"))
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!("无法连接账号服务器: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let auth: AuthResponse = serde_json::from_str(&text)
            .context("账号服务器返回了无法解析的登录响应")?;
        self.apply_auth_response(&server_url, auth).await
    }

    pub async fn register_email(
        &self,
        email: String,
        password: String,
        display_name: Option<String>,
    ) -> Result<AccountStateSnapshot> {
        let email = email.trim().to_string();
        if email.is_empty() || password.is_empty() {
            bail!("请输入邮箱和密码");
        }
        let clean_name = display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let server_url = normalize_server_url(&self.current_server_url())?;
        let client = build_http_client_for(&server_url)?;
        let body = serde_json::json!({
            "email": email,
            "password": password,
            "displayName": clean_name,
            "clientType": "desktop",
            "deviceName": detect_hostname(),
            "deviceOs": detect_os(),
            "meshNodeId": self.current_local_mesh_node_id(),
        });

        let resp = client
            .post(format!("{server_url}/api/auth/register"))
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!("无法连接账号服务器: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let auth: AuthResponse = serde_json::from_str(&text)
            .context("账号服务器返回了无法解析的注册响应")?;
        self.apply_auth_response(&server_url, auth).await
    }

    pub async fn dev_login(
        &self,
        email: Option<String>,
        display_name: Option<String>,
        simulate_google: Option<bool>,
    ) -> Result<AccountStateSnapshot> {
        let server_url = normalize_server_url(&self.current_server_url())?;
        let client = build_http_client_for(&server_url)?;
        let body = serde_json::json!({
            "email": email.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            "displayName": display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            "clientType": "desktop",
            "deviceName": detect_hostname(),
            "deviceOs": detect_os(),
            "meshNodeId": self.current_local_mesh_node_id(),
            "simulateGoogle": simulate_google.unwrap_or(true),
        });

        let resp = client
            .post(format!("{server_url}/api/auth/dev-login"))
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!("无法连接账号服务器: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let auth: AuthResponse = serde_json::from_str(&text)
            .context("账号服务器返回了无法解析的开发环境登录响应")?;
        self.apply_auth_response(&server_url, auth).await
    }

    pub async fn logout(&self) -> Result<AccountStateSnapshot> {
        self.cancel_pending_oauth_inner(None);

        let token_and_url = {
            let guard = self
                .state
                .read()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard
                .persisted
                .session_token
                .clone()
                .map(|tok| (guard.persisted.server_url.clone(), tok))
        };

        if let Some((server_url, token)) = token_and_url {
            if let Ok(client) = build_http_client_for(&server_url) {
                let _ = client
                    .post(format!("{server_url}/api/auth/logout"))
                    .bearer_auth(&token)
                    .send()
                    .await;
            }
        }

        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.clear_auth_fields();
            guard.offline_cached = false;
            guard.oauth_pending = false;
            guard.oauth_auth_url = None;
            guard.last_error = None;
            guard.snapshot()
        };
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn refresh(&self) -> Result<AccountStateSnapshot> {
        let server_url = match normalize_server_url(&self.current_server_url()) {
            Ok(u) => u,
            Err(err) => {
                let snapshot = {
                    let mut guard = self
                        .state
                        .write()
                        .map_err(|_| anyhow!("account state lock poisoned"))?;
                    guard.server_reachable = false;
                    guard.offline_cached = guard.persisted.is_authenticated();
                    guard.last_error = Some(err.to_string());
                    guard.snapshot()
                };
                self.emit_changed(&snapshot);
                return Ok(snapshot);
            }
        };

        let client = build_http_client_for(&server_url)?;

        // 1. Probe providers (also verifies reachability).
        match client
            .get(format!("{server_url}/api/auth/providers"))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(text) = resp.text().await {
                    if let Ok(providers) = serde_json::from_str::<AccountServerProviders>(&text) {
                        if let Ok(mut guard) = self.state.write() {
                            guard.server_reachable = true;
                            guard.persisted.server_providers = Some(providers);
                        }
                    }
                }
            }
            Ok(resp) => {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                let msg = extract_server_error_message(status, &body);
                let snapshot = {
                    let mut guard = self
                        .state
                        .write()
                        .map_err(|_| anyhow!("account state lock poisoned"))?;
                    guard.server_reachable = false;
                    guard.offline_cached = guard.persisted.is_authenticated();
                    guard.last_error = Some(msg);
                    guard.snapshot()
                };
                self.emit_changed(&snapshot);
                return Ok(snapshot);
            }
            Err(_) => {
                // Local-first offline resilience: keep cached user/devices intact with offlineCached = true.
                let snapshot = {
                    let mut guard = self
                        .state
                        .write()
                        .map_err(|_| anyhow!("account state lock poisoned"))?;
                    guard.server_reachable = false;
                    guard.offline_cached = guard.persisted.is_authenticated();
                    guard.last_error = None;
                    guard.snapshot()
                };
                self.emit_changed(&snapshot);
                return Ok(snapshot);
            }
        }

        // 2. If authenticated, refresh `/me`, `/sessions`, and `/mesh/devices`.
        let has_token = self
            .state
            .read()
            .map(|g| g.persisted.is_authenticated())
            .unwrap_or(false);
        if has_token {
            if let Err(err) = self.refresh_authenticated_details().await {
                if let Ok(mut guard) = self.state.write() {
                    guard.last_error = Some(err.to_string());
                }
            }
        } else {
            if let Ok(mut guard) = self.state.write() {
                guard.offline_cached = false;
                guard.last_error = None;
            }
            let _ = self.persist_current();
        }

        let snapshot = self.get_state();
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    async fn refresh_authenticated_details(&self) -> Result<()> {
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;

        // GET /api/account/me
        let me_resp = client
            .get(format!("{server_url}/api/account/me"))
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("无法获取账号信息: {e}"))?;

        if me_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            {
                let mut guard = self
                    .state
                    .write()
                    .map_err(|_| anyhow!("account state lock poisoned"))?;
                guard.persisted.clear_auth_fields();
                guard.server_reachable = true;
                guard.offline_cached = false;
                guard.last_error = Some("登录态已失效，请重新登录".to_string());
            }
            let _ = self.persist_current();
            return Ok(());
        }

        let me_status = me_resp.status();
        let me_body = me_resp.text().await.unwrap_or_default();
        if !me_status.is_success() {
            bail!("{}", extract_server_error_message(me_status, &me_body));
        }
        let me: AccountMeResponse =
            serde_json::from_str(&me_body).context("解析 /api/account/me 响应失败")?;

        // GET /api/account/sessions (best-effort)
        let sessions_opt = match client
            .get(format!("{server_url}/api/account/sessions"))
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .text()
                .await
                .ok()
                .and_then(|t| serde_json::from_str::<SessionsResponse>(&t).ok()),
            _ => None,
        };

        // GET /api/account/mesh/devices (best-effort)
        let devices_opt = match client
            .get(format!("{server_url}/api/account/mesh/devices"))
            .bearer_auth(&token)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .text()
                .await
                .ok()
                .and_then(|t| serde_json::from_str::<MeshDevicesResponse>(&t).ok())
                .map(|d| d.devices),
            _ => None,
        };

        let now_iso = chrono::Utc::now().to_rfc3339();
        {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.user = Some(me.user);
            if let Some(sid) = me.current_session_id {
                guard.persisted.current_session_id = Some(sid);
            }
            guard.persisted.linked_providers = me.providers;
            guard.persisted.recovery_vault_meta = me.recovery_vault_meta;
            if let Some(sr) = sessions_opt {
                if let Some(sid) = sr.current_session_id {
                    guard.persisted.current_session_id = Some(sid);
                }
                guard.persisted.sessions = sr.sessions;
            }
            if let Some(devices) = devices_opt {
                guard.persisted.mesh_devices = devices;
            }
            guard.persisted.last_synced_at = Some(now_iso);
        }
        self.persist_current()?;
        Ok(())
    }

    pub async fn update_profile(&self, display_name: String) -> Result<AccountStateSnapshot> {
        let clean = display_name.trim().to_string();
        if clean.is_empty() {
            bail!("显示名称不能为空");
        }
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;

        let resp = client
            .patch(format!("{server_url}/api/account/profile"))
            .bearer_auth(&token)
            .json(&serde_json::json!({ "displayName": clean }))
            .send()
            .await
            .map_err(|e| anyhow!("更新个人资料失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let parsed: ProfileResponse =
            serde_json::from_str(&text).context("解析个人资料更新响应失败")?;
        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.user = Some(parsed.user);
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
            guard.snapshot()
        };
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn revoke_session(&self, session_id: String) -> Result<AccountStateSnapshot> {
        let clean_id = session_id.trim().to_string();
        if clean_id.is_empty() {
            bail!("会话 ID 不能为空");
        }
        let (server_url, token) = self.require_auth()?;
        let is_current_session = self
            .state
            .read()
            .ok()
            .and_then(|g| g.persisted.current_session_id.clone())
            .is_some_and(|cur| cur == clean_id);

        let client = build_http_client_for(&server_url)?;
        let url = format!(
            "{server_url}/api/account/sessions/{}",
            encode_path_segment(&clean_id)
        );
        let resp = client
            .delete(&url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("吊销会话失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        if is_current_session {
            let snapshot = {
                let mut guard = self
                    .state
                    .write()
                    .map_err(|_| anyhow!("account state lock poisoned"))?;
                guard.persisted.clear_auth_fields();
                guard.offline_cached = false;
                guard.last_error = None;
                guard.snapshot()
            };
            self.persist_current()?;
            self.emit_changed(&snapshot);
            return Ok(snapshot);
        }

        // Remove immediately and refresh sessions list from server.
        {
            if let Ok(mut guard) = self.state.write() {
                guard.persisted.sessions.retain(|s| s.id != clean_id);
                guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
            }
        }
        let _ = self.refresh_authenticated_details().await;
        let snapshot = self.get_state();
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn unlink_provider(&self, provider: String) -> Result<AccountStateSnapshot> {
        let clean = provider.trim().to_ascii_lowercase();
        if clean.is_empty() {
            bail!("第三方登录提供方不能为空");
        }
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;
        let url = format!(
            "{server_url}/api/account/providers/{}",
            encode_path_segment(&clean)
        );
        let resp = client
            .delete(&url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("解绑第三方登录失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let parsed: ProvidersListResponse = serde_json::from_str(&text).unwrap_or_else(|_| {
            ProvidersListResponse {
                providers: Vec::new(),
            }
        });
        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.linked_providers = parsed.providers;
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
            guard.snapshot()
        };
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn sync_mesh_devices(&self) -> Result<AccountStateSnapshot> {
        self.sync_mesh_devices_internal(true).await
    }

    async fn sync_mesh_devices_internal(&self, emit: bool) -> Result<AccountStateSnapshot> {
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;

        let caps = probe_local_capabilities(self.store.clone()).await;
        let active_relay = if let Some(node) = self.mesh_runtime.live_mesh_node().await {
            node.endpoint_addr()
                .relay_urls()
                .next()
                .map(|u| u.to_string())
        } else {
            None
        };

        if let Ok(mesh_status) = self.store.get_mesh_status(caps.clone(), active_relay.clone()) {
            if mesh_status.initialized {
                if let (Some(mesh_id), Some(node_id)) = (
                    mesh_status.mesh_id.as_deref().filter(|s| !s.trim().is_empty()),
                    mesh_status
                        .self_node_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty()),
                ) {
                    let self_node = mesh_status.nodes.iter().find(|n| n.is_self);
                    let device_name = self_node
                        .map(|n| n.display_name.clone())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| caps.hostname.clone());
                    let role = if !mesh_status.self_role.trim().is_empty() {
                        mesh_status.self_role.clone()
                    } else {
                        "admin".to_string()
                    };
                    let os = self_node
                        .map(|n| n.os.clone())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| caps.os.clone());
                    let arch = self_node
                        .map(|n| n.arch.clone())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| caps.arch.clone());
                    let capabilities = self_node
                        .map(|n| n.capabilities.clone())
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| capability_tags_from_manifest(&caps));
                    let relay_url = mesh_status.relay_url.or(active_relay);

                    let register_body = serde_json::json!({
                        "meshId": mesh_id,
                        "nodeId": node_id,
                        "deviceName": device_name,
                        "role": role,
                        "os": os,
                        "arch": arch,
                        "relayUrl": relay_url,
                        "capabilities": capabilities,
                    });

                    let reg_resp = client
                        .post(format!("{server_url}/api/account/mesh/devices/register"))
                        .bearer_auth(&token)
                        .json(&register_body)
                        .send()
                        .await
                        .map_err(|e| anyhow!("同步本机 Mesh 设备失败: {e}"))?;
                    let reg_status = reg_resp.status();
                    let reg_text = reg_resp.text().await.unwrap_or_default();
                    if !reg_status.is_success() {
                        bail!("{}", extract_server_error_message(reg_status, &reg_text));
                    }
                }
            }
        }

        let list_resp = client
            .get(format!("{server_url}/api/account/mesh/devices"))
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("获取账号 Mesh 设备列表失败: {e}"))?;
        let list_status = list_resp.status();
        let list_text = list_resp.text().await.unwrap_or_default();
        if !list_status.is_success() {
            bail!("{}", extract_server_error_message(list_status, &list_text));
        }

        let parsed: MeshDevicesResponse =
            serde_json::from_str(&list_text).context("解析账号 Mesh 设备列表失败")?;

        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.mesh_devices = parsed.devices;
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
            guard.snapshot()
        };
        self.persist_current()?;
        if emit {
            self.emit_changed(&snapshot);
        }
        Ok(snapshot)
    }

    pub async fn remove_mesh_device(&self, node_id: String) -> Result<AccountStateSnapshot> {
        let clean = node_id.trim().to_string();
        if clean.is_empty() {
            bail!("设备 nodeId 不能为空");
        }
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;
        let url = format!(
            "{server_url}/api/account/mesh/devices/{}",
            encode_path_segment(&clean)
        );
        let resp = client
            .delete(&url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("移除账号 Mesh 设备失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.mesh_devices.retain(|d| d.node_id != clean);
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
            guard.snapshot()
        };
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn backup_mesh_vault(&self, passphrase: String) -> Result<AccountStateSnapshot> {
        let passphrase = Zeroizing::new(passphrase);
        if passphrase.len() < MIN_VAULT_PASSPHRASE_LEN {
            bail!("恢复口令长度至少需要 {MIN_VAULT_PASSPHRASE_LEN} 位");
        }
        let (server_url, token) = self.require_auth()?;
        let caps = probe_local_capabilities(self.store.clone()).await;

        let store_for_export = self.store.clone();
        let pass_for_kdf = passphrase.clone();
        let upload_req = tokio::task::spawn_blocking(move || -> Result<RecoveryVaultUploadRequest> {
            let payload = export_local_mesh_vault_payload(&store_for_export, &caps)?;
            encrypt_mesh_recovery_vault(&payload, &pass_for_kdf, VAULT_KDF_ITERATIONS)
        })
        .await
        .map_err(|e| anyhow!("加密保险库任务异常中断: {e}"))??;

        let client = build_http_client_for(&server_url)?;
        let resp = client
            .put(format!("{server_url}/api/account/mesh/recovery-vault"))
            .bearer_auth(&token)
            .json(&upload_req)
            .send()
            .await
            .map_err(|e| anyhow!("上传零知识恢复保险库失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let now_iso = chrono::Utc::now().to_rfc3339();
        let meta = serde_json::from_str::<RecoveryVaultPutResponse>(&text)
            .ok()
            .and_then(|r| r.meta)
            .unwrap_or_else(|| AccountRecoveryVaultMeta {
                mesh_id: upload_req.mesh_id.clone(),
                mesh_fingerprint: upload_req.mesh_fingerprint.clone(),
                mesh_name: upload_req.mesh_name.clone(),
                vault_version: upload_req.vault_version,
                kdf_alg: upload_req.kdf_alg.clone(),
                kdf_iterations: upload_req.kdf_iterations,
                cipher_alg: upload_req.cipher_alg.clone(),
                updated_at: now_iso.clone(),
            });

        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.recovery_vault_meta = Some(meta);
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(now_iso);
            guard.snapshot()
        };
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn restore_mesh_vault(&self, passphrase: String) -> Result<AccountStateSnapshot> {
        let passphrase = Zeroizing::new(passphrase);
        if passphrase.is_empty() {
            bail!("请输入恢复口令");
        }
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;

        let resp = client
            .get(format!("{server_url}/api/account/mesh/recovery-vault"))
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("下载恢复保险库失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let parsed: RecoveryVaultGetResponse =
            serde_json::from_str(&text).context("解析恢复保险库响应失败")?;
        let record = parsed
            .vault
            .ok_or_else(|| anyhow!("云端尚未找到 Personal Mesh 恢复保险库备份"))?;
        let meta = record.to_meta();

        let caps = probe_local_capabilities(self.store.clone()).await;
        let store_for_restore = self.store.clone();
        let pass_for_kdf = passphrase.clone();

        tokio::task::spawn_blocking(move || -> Result<()> {
            let payload = decrypt_mesh_recovery_vault(&record, &pass_for_kdf)?;
            restore_local_mesh_vault_payload(&store_for_restore, &payload, &caps)
        })
        .await
        .map_err(|e| anyhow!("解密保险库任务异常中断: {e}"))??;

        {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.recovery_vault_meta = Some(meta);
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
        }
        self.persist_current()?;

        // Register this newly restored device under the user's account Mesh devices (best-effort).
        let _ = self.sync_mesh_devices_internal(false).await;
        let snapshot = self.get_state();
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }

    pub async fn delete_mesh_vault(&self) -> Result<AccountStateSnapshot> {
        let (server_url, token) = self.require_auth()?;
        let client = build_http_client_for(&server_url)?;

        let resp = client
            .delete(format!("{server_url}/api/account/mesh/recovery-vault"))
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| anyhow!("删除云端恢复保险库失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{}", extract_server_error_message(status, &text));
        }

        let snapshot = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| anyhow!("account state lock poisoned"))?;
            guard.persisted.recovery_vault_meta = None;
            guard.server_reachable = true;
            guard.offline_cached = false;
            guard.last_error = None;
            guard.persisted.last_synced_at = Some(chrono::Utc::now().to_rfc3339());
            guard.snapshot()
        };
        self.persist_current()?;
        self.emit_changed(&snapshot);
        Ok(snapshot)
    }
}

/* ── Axum Loopback OAuth Callback Handler ── */

fn html_response(status: StatusCode, html: String) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        html,
    )
        .into_response()
}

async fn handle_loopback_oauth_callback(
    AxumState(ctx): AxumState<Arc<LoopbackRouterState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let mut once_guard = ctx.exchange_lock.lock().await;
    if let Some(ref cached_html) = *once_guard {
        return html_response(StatusCode::OK, cached_html.clone());
    }

    let err_param = params
        .get("error")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let err_desc = params
        .get("error_description")
        .or_else(|| params.get("errorDescription"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    let (status, html) = if let Some(err_code) = err_param {
        let detail = match err_desc {
            Some(desc) => format!("{desc} ({err_code})"),
            None => err_code.to_string(),
        };
        if let Ok(mut guard) = ctx.manager.state.write() {
            guard.oauth_pending = false;
            guard.oauth_auth_url = None;
            guard.last_error = Some(format!("Google 登录未完成: {detail}"));
            let snap = guard.snapshot();
            drop(guard);
            ctx.manager.emit_changed(&snap);
        }
        (
            StatusCode::BAD_REQUEST,
            render_oauth_callback_html(
                false,
                "Google 登录未完成",
                "授权未通过或已取消，请返回 Keel 桌面端重试。",
                Some(&detail),
            ),
        )
    } else if let Some(code) = params
        .get("code")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        match ctx
            .manager
            .exchange_code_and_finalize(&ctx.server_url, code)
            .await
        {
            Ok(snapshot) => {
                let user_label = snapshot.user.as_ref().map(|u| {
                    if u.display_name.trim().is_empty() {
                        u.email.clone()
                    } else {
                        format!("{} ({})", u.display_name, u.email)
                    }
                });
                (
                    StatusCode::OK,
                    render_oauth_callback_html(
                        true,
                        "已登录 Keel",
                        "已登录 Keel，你可以关闭此标签页并返回桌面端。",
                        user_label.as_deref(),
                    ),
                )
            }
            Err(err) => {
                let msg = err.to_string();
                if let Ok(mut guard) = ctx.manager.state.write() {
                    guard.oauth_pending = false;
                    guard.oauth_auth_url = None;
                    guard.last_error = Some(msg.clone());
                    let snap = guard.snapshot();
                    drop(guard);
                    ctx.manager.emit_changed(&snap);
                }
                (
                    StatusCode::BAD_GATEWAY,
                    render_oauth_callback_html(
                        false,
                        "登录交换失败",
                        "无法完成桌面端会话交换，请返回 Keel 桌面端重试。",
                        Some(&msg),
                    ),
                )
            }
        }
    } else {
        (
            StatusCode::BAD_REQUEST,
            render_oauth_callback_html(
                false,
                "无效的回调参数",
                "缺少授权码（code），请返回 Keel 桌面端重新发起登录。",
                None,
            ),
        )
    };

    *once_guard = Some(html.clone());
    drop(once_guard);

    // Signal the background listener task to shut down cleanly after this response is sent.
    ctx.manager.cancel_pending_oauth_inner(Some(ctx.attempt_id));
    if let Ok(mut guard) = ctx.done_tx.lock() {
        if let Some(tx) = guard.take() {
            let _ = tx.send(());
        }
    }

    html_response(status, html)
}

/* ── Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::NoopEventSink;
    use axum::routing::{get as axum_get, post as axum_post};
    use tempfile::TempDir;

    #[test]
    fn pbkdf2_hmac_sha256_matches_rfc_test_vectors() {
        // Official RFC 6070 / PBKDF2-HMAC-SHA256 test vectors (dkLen = 32)
        let v1 = pbkdf2_hmac_sha256(b"password", b"salt", 1).unwrap();
        assert_eq!(
            hex::encode(*v1),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );

        let v2 = pbkdf2_hmac_sha256(b"password", b"salt", 2).unwrap();
        assert_eq!(
            hex::encode(*v2),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );

        let v4096 = pbkdf2_hmac_sha256(b"password", b"salt", 4096).unwrap();
        assert_eq!(
            hex::encode(*v4096),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    #[test]
    fn recovery_vault_encrypt_decrypt_roundtrip_and_wrong_passphrase_rejection() {
        let (root, phrase) = MeshRootKey::generate("").unwrap();
        let mesh_id = root.mesh_id();
        let b64 = base64::engine::general_purpose::STANDARD;

        let payload = MeshRecoveryVaultPayload {
            version: VAULT_VERSION_V1,
            mesh_id: mesh_id.to_hex(),
            mesh_name: "My Personal Mesh".to_string(),
            entropy_b64: b64.encode(*root.entropy()),
            mnemonic: (*phrase).clone(),
            sync_epoch_key_b64: Some(b64.encode([42u8; 32])),
            created_at: "2026-12-13T08:00:00Z".to_string(),
        };

        // Reject passphrase shorter than 8 characters
        let short_err = encrypt_mesh_recovery_vault(&payload, "short7", 1024).unwrap_err();
        assert!(short_err.to_string().contains("至少需要 8 位"));

        // Encrypt & upload structure
        let uploaded = encrypt_mesh_recovery_vault(&payload, "correct-horse-battery", 1024).unwrap();
        assert_eq!(uploaded.mesh_id, mesh_id.to_hex());
        assert_eq!(uploaded.mesh_fingerprint, mesh_id.short_fingerprint());
        assert!(uploaded.mesh_fingerprint.starts_with("kmesh#"));
        assert_eq!(uploaded.kdf_alg, VAULT_KDF_ALG);
        assert_eq!(uploaded.cipher_alg, VAULT_CIPHER_ALG);
        assert_eq!(uploaded.vault_version, VAULT_VERSION_V1);

        let record = RecoveryVaultRecord {
            mesh_id: uploaded.mesh_id.clone(),
            mesh_fingerprint: uploaded.mesh_fingerprint.clone(),
            mesh_name: uploaded.mesh_name.clone(),
            vault_version: uploaded.vault_version,
            kdf_alg: uploaded.kdf_alg.clone(),
            kdf_iterations: uploaded.kdf_iterations,
            kdf_salt_b64: uploaded.kdf_salt_b64.clone(),
            cipher_alg: uploaded.cipher_alg.clone(),
            nonce_b64: uploaded.nonce_b64.clone(),
            ciphertext_b64: uploaded.ciphertext_b64.clone(),
            updated_at: "2026-12-13T08:01:00Z".to_string(),
        };

        // Correct passphrase restores exact payload
        let decrypted = decrypt_mesh_recovery_vault(&record, "correct-horse-battery").unwrap();
        assert_eq!(decrypted, payload);

        // Wrong passphrase MUST fail with friendly Chinese message
        let wrong_err = decrypt_mesh_recovery_vault(&record, "wrong-passphrase-999").unwrap_err();
        assert_eq!(wrong_err.to_string(), "恢复口令不正确或备份已损坏");

        // Tampered AAD (mesh_id mismatch) MUST also fail AEAD authentication
        let mut tampered_aad = record.clone();
        tampered_aad.mesh_id = "0".repeat(64);
        let aad_err = decrypt_mesh_recovery_vault(&tampered_aad, "correct-horse-battery").unwrap_err();
        assert_eq!(aad_err.to_string(), "恢复口令不正确或备份已损坏");

        // Tampered ciphertext MUST fail AEAD tag check
        let mut raw_ct = b64.decode(&record.ciphertext_b64).unwrap();
        raw_ct[0] ^= 0xFF;
        let mut tampered_ct = record;
        tampered_ct.ciphertext_b64 = b64.encode(raw_ct);
        let ct_err = decrypt_mesh_recovery_vault(&tampered_ct, "correct-horse-battery").unwrap_err();
        assert_eq!(ct_err.to_string(), "恢复口令不正确或备份已损坏");
    }

    #[test]
    fn deep_link_and_server_url_parsing() {
        let link = parse_keel_auth_deep_link(
            "keel://auth/callback?code=keel_code_abc123&state=st_xyz",
        )
        .unwrap();
        assert_eq!(link.code.as_deref(), Some("keel_code_abc123"));
        assert_eq!(link.state.as_deref(), Some("st_xyz"));
        assert!(link.error.is_none());

        let err_link = parse_keel_auth_deep_link(
            "keel://auth/callback?error=access_denied&error_description=User+cancelled",
        )
        .unwrap();
        assert!(err_link.code.is_none());
        assert_eq!(err_link.error.as_deref(), Some("access_denied"));
        assert_eq!(err_link.error_description.as_deref(), Some("User cancelled"));

        // Non-auth deep links are ignored
        assert!(parse_keel_auth_deep_link("keel://thread/thr-123").is_none());
        assert!(parse_keel_auth_deep_link("https://example.com/auth/callback?code=1").is_none());
        assert!(parse_keel_auth_deep_link("keel://auth/callback").is_none());

        // Server URL validation
        assert_eq!(
            normalize_server_url("  https://keel.example.com/  ").unwrap(),
            "https://keel.example.com"
        );
        assert_eq!(
            normalize_server_url("http://127.0.0.1:8791/").unwrap(),
            "http://127.0.0.1:8791"
        );
        assert!(normalize_server_url("ftp://keel.example.com").is_err());
        assert!(normalize_server_url("javascript:alert(1)").is_err());
        assert!(normalize_server_url("https://user:pass@keel.example.com").is_err());
    }

    #[test]
    fn local_session_file_atomic_roundtrip_and_unix_permissions() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");

        let mut session =
            PersistedAccountSession::empty_with_server_url("https://keel.example.com".to_string());
        session.session_token = Some("keel_acc_0123456789abcdef".to_string());
        session.current_session_id = Some("sess-1".to_string());
        session.user = Some(AccountUser {
            id: "usr-1".to_string(),
            email: "user@example.com".to_string(),
            email_verified: true,
            display_name: "Dev User".to_string(),
            avatar_url: Some("https://example.com/a.png".to_string()),
            has_password: true,
            created_at: "2026-12-13T00:00:00Z".to_string(),
            updated_at: "2026-12-13T00:00:00Z".to_string(),
        });
        session.linked_providers = vec![AccountLinkedProvider {
            provider: "google".to_string(),
            provider_email: Some("user@example.com".to_string()),
            provider_name: Some("Dev User".to_string()),
            provider_avatar: None,
            linked_at: "2026-12-13T00:00:00Z".to_string(),
        }];
        session.recovery_vault_meta = Some(AccountRecoveryVaultMeta {
            mesh_id: "a".repeat(64),
            mesh_fingerprint: "kmesh#12345678".to_string(),
            mesh_name: "Home Mesh".to_string(),
            vault_version: 1,
            kdf_alg: VAULT_KDF_ALG.to_string(),
            kdf_iterations: VAULT_KDF_ITERATIONS,
            cipher_alg: VAULT_CIPHER_ALG.to_string(),
            updated_at: "2026-12-13T00:00:00Z".to_string(),
        });

        save_persisted_session(&data_dir, &session).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(account_session_file_path(&data_dir)).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        let loaded = load_persisted_session(&data_dir);
        assert_eq!(loaded.server_url, "https://keel.example.com");
        assert_eq!(
            loaded.session_token.as_deref(),
            Some("keel_acc_0123456789abcdef")
        );
        assert_eq!(loaded.user.as_ref().unwrap().email, "user@example.com");
        assert_eq!(loaded.linked_providers.len(), 1);
        assert_eq!(
            loaded
                .recovery_vault_meta
                .as_ref()
                .unwrap()
                .mesh_fingerprint,
            "kmesh#12345678"
        );
    }

    #[test]
    fn mesh_vault_export_and_restore_across_two_devices() {
        let tmp_a = TempDir::new().unwrap();
        let tmp_b = TempDir::new().unwrap();
        let store_a = Store::open_in_dir(tmp_a.path().join(".keel")).unwrap();
        let store_b = Store::open_in_dir(tmp_b.path().join(".keel")).unwrap();
        let caps_a = probe_local_capabilities_sync(&store_a);
        let caps_b = probe_local_capabilities_sync(&store_b);

        // Device A initializes SQLite Personal Mesh identity
        store_a
            .init_mesh_identity(Some("My Studio Mesh".to_string()), caps_a.clone(), None)
            .unwrap();

        // Export & encrypt from Device A
        let exported = export_local_mesh_vault_payload(&store_a, &caps_a).unwrap();
        assert_eq!(exported.mesh_name, "My Studio Mesh");
        assert_eq!(exported.mnemonic.split_whitespace().count(), 12);

        let uploaded = encrypt_mesh_recovery_vault(&exported, "my-secret-passphrase!", 1024).unwrap();
        let record = RecoveryVaultRecord {
            mesh_id: uploaded.mesh_id,
            mesh_fingerprint: uploaded.mesh_fingerprint,
            mesh_name: uploaded.mesh_name,
            vault_version: uploaded.vault_version,
            kdf_alg: uploaded.kdf_alg,
            kdf_iterations: uploaded.kdf_iterations,
            kdf_salt_b64: uploaded.kdf_salt_b64,
            cipher_alg: uploaded.cipher_alg,
            nonce_b64: uploaded.nonce_b64,
            ciphertext_b64: uploaded.ciphertext_b64,
            updated_at: chrono::Utc::now().to_rfc3339(),
        };

        // Decrypt & restore onto completely fresh Device B
        let decrypted = decrypt_mesh_recovery_vault(&record, "my-secret-passphrase!").unwrap();
        restore_local_mesh_vault_payload(&store_b, &decrypted, &caps_b).unwrap();

        let status_a = store_a.get_mesh_status(caps_a, None).unwrap();
        let status_b = store_b.get_mesh_status(caps_b, None).unwrap();
        assert!(status_b.initialized);
        assert_eq!(status_b.mesh_id, status_a.mesh_id);
        assert_eq!(status_b.mesh_name, "My Studio Mesh");
        assert_eq!(status_b.self_role, "admin");

        // Verify FileKeyVault on Device B actually has the exact sealed root entropy!
        let vault_b = FileKeyVault::new(store_b.data_dir().join("mesh-vault")).unwrap();
        let mesh_id = MeshId::from_hex(status_b.mesh_id.as_deref().unwrap()).unwrap();
        assert!(vault_b.load_sealed_root_entropy(&mesh_id).unwrap().is_some());
    }

    #[tokio::test]
    async fn loopback_oauth_flow_exchanges_code_and_persists_session() {
        // Spin up a minimal mock Account server implementing /api/auth/exchange + /api/account/*
        let mock_app = Router::new()
            .route(
                "/api/auth/exchange",
                axum_post(|| async {
                    axum::Json(serde_json::json!({
                        "ok": true,
                        "token": "keel_acc_mock_token_12345",
                        "session": {
                            "id": "sess-loopback-1",
                            "clientType": "desktop",
                            "deviceName": "TestMac",
                            "deviceOs": "macos",
                            "meshNodeId": null,
                            "createdAt": "2026-12-13T08:00:00Z",
                            "lastSeenAt": "2026-12-13T08:00:00Z",
                            "expiresAt": "2027-01-12T08:00:00Z",
                            "isCurrent": true
                        },
                        "user": {
                            "id": "usr-google-1",
                            "email": "dev@example.com",
                            "emailVerified": true,
                            "displayName": "Dev User",
                            "avatarUrl": null,
                            "hasPassword": false,
                            "createdAt": "2026-12-13T08:00:00Z",
                            "updatedAt": "2026-12-13T08:00:00Z"
                        },
                        "providers": [{
                            "provider": "google",
                            "providerEmail": "dev@example.com",
                            "providerName": "Dev User",
                            "providerAvatar": null,
                            "linkedAt": "2026-12-13T08:00:00Z"
                        }]
                    }))
                }),
            )
            .route(
                "/api/account/me",
                axum_get(|| async {
                    axum::Json(serde_json::json!({
                        "ok": true,
                        "user": {
                            "id": "usr-google-1",
                            "email": "dev@example.com",
                            "emailVerified": true,
                            "displayName": "Dev User",
                            "avatarUrl": null,
                            "hasPassword": false,
                            "createdAt": "2026-12-13T08:00:00Z",
                            "updatedAt": "2026-12-13T08:00:00Z"
                        },
                        "currentSessionId": "sess-loopback-1",
                        "providers": [{
                            "provider": "google",
                            "providerEmail": "dev@example.com",
                            "providerName": "Dev User",
                            "providerAvatar": null,
                            "linkedAt": "2026-12-13T08:00:00Z"
                        }],
                        "meshDevicesCount": 0,
                        "hasRecoveryVault": false,
                        "recoveryVaultMeta": null
                    }))
                }),
            )
            .route(
                "/api/account/sessions",
                axum_get(|| async {
                    axum::Json(serde_json::json!({
                        "ok": true,
                        "currentSessionId": "sess-loopback-1",
                        "sessions": [{
                            "id": "sess-loopback-1",
                            "clientType": "desktop",
                            "deviceName": "TestMac",
                            "deviceOs": "macos",
                            "meshNodeId": null,
                            "createdAt": "2026-12-13T08:00:00Z",
                            "lastSeenAt": "2026-12-13T08:00:00Z",
                            "expiresAt": "2027-01-12T08:00:00Z",
                            "isCurrent": true
                        }]
                    }))
                }),
            )
            .route(
                "/api/account/mesh/devices",
                axum_get(|| async {
                    axum::Json(serde_json::json!({
                        "ok": true,
                        "devices": []
                    }))
                }),
            );

        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = mock_listener.local_addr().unwrap().port();
        let mock_server_url = format!("http://127.0.0.1:{mock_port}");
        let mock_task = tokio::spawn(async move {
            let _ = axum::serve(mock_listener, mock_app).await;
        });

        let tmp = TempDir::new().unwrap();
        let store = Arc::new(Store::open_in_dir(tmp.path().join(".keel")).unwrap());
        let sink: Arc<dyn EventSink> = Arc::new(NoopEventSink);
        let mesh_rt = Arc::new(MeshRuntime::new(store.clone(), sink.clone()));
        let mgr = AccountManager::new(store.clone(), mesh_rt, sink);

        let started = mgr
            .start_google_login_inner(Some(mock_server_url.clone()), false, Duration::from_secs(30))
            .await
            .unwrap();
        assert!(started.pending);
        assert!(started.callback_port > 0);
        assert!(started.auth_url.contains("/api/auth/google/start"));
        assert!(started.auth_url.contains("client=desktop"));

        // Simulate browser redirect hitting the ephemeral loopback callback listener
        let client = build_http_client_for(&mock_server_url).unwrap();
        let cb_resp = client
            .get(format!(
                "http://127.0.0.1:{}/oauth/callback?code=keel_code_test999&state=st_1",
                started.callback_port
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(cb_resp.status(), reqwest::StatusCode::OK);
        let html = cb_resp.text().await.unwrap();
        assert!(html.contains("已登录 Keel，你可以关闭此标签页并返回桌面端"));

        // Verify AccountManager updated state & persisted token cleanly
        let snap = mgr.get_state();
        assert!(snap.authenticated);
        assert!(!snap.oauth_pending);
        assert_eq!(snap.user.as_ref().unwrap().email, "dev@example.com");
        assert_eq!(snap.current_session_id.as_deref(), Some("sess-loopback-1"));
        assert_eq!(snap.linked_providers.len(), 1);
        assert_eq!(snap.linked_providers[0].provider, "google");

        let persisted = load_persisted_session(store.data_dir());
        assert_eq!(
            persisted.session_token.as_deref(),
            Some("keel_acc_mock_token_12345")
        );

        mock_task.abort();
    }
}

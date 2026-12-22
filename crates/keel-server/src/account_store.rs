use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use keel_mesh::identity::csprng_bytes;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
use thiserror::Error;

/// PBKDF2-HMAC-SHA256 default work factor (>= 100,000 iterations).
pub const PBKDF2_DEFAULT_ITERATIONS: u32 = 120_000;
pub const PBKDF2_MIN_ITERATIONS: u32 = 100_000;
pub const PBKDF2_MAX_ITERATIONS: u32 = 2_000_000;

/// Session lifetime (30 days, aligned with Web `Max-Age=2592000`).
pub const SESSION_TTL_SECS: i64 = 2_592_000;
/// OAuth authorization flow TTL (10 minutes).
pub const OAUTH_FLOW_TTL_SECS: i64 = 600;
/// Desktop/iOS one-time exchange code TTL (2 minutes).
pub const EXCHANGE_CODE_TTL_SECS: i64 = 120;

#[derive(Debug, Error)]
pub enum AccountStoreError {
    #[error("invalid request: {0}")]
    BadRequest(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("internal error: {0}")]
    Internal(String),
}

pub type AccountStoreResult<T> = Result<T, AccountStoreError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUser {
    pub id: String,
    pub email: String,
    pub email_verified: bool,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub has_password: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedProviderView {
    pub provider: String,
    pub provider_email: Option<String>,
    pub provider_name: Option<String>,
    pub provider_avatar: Option<String>,
    pub linked_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSessionView {
    pub id: String,
    pub client_type: String,
    pub device_name: Option<String>,
    pub device_os: Option<String>,
    pub mesh_node_id: Option<String>,
    pub created_at: String,
    pub last_seen_at: String,
    pub expires_at: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedSession {
    pub session_id: String,
    pub user_id: String,
    pub client_type: String,
}

#[derive(Debug, Clone)]
pub struct CreatedSession {
    pub raw_token: String,
    pub session: AccountSessionView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthFlowRecord {
    pub state: String,
    pub provider: String,
    pub code_verifier: String,
    pub nonce: String,
    pub client_type: String,
    pub redirect_uri: String,
    pub device_name: Option<String>,
    pub device_os: Option<String>,
    pub mesh_node_id: Option<String>,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumedExchangeCode {
    pub user_id: String,
    pub client_type: String,
    pub device_name: Option<String>,
    pub device_os: Option<String>,
    pub mesh_node_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountMeshDevice {
    pub id: String,
    pub mesh_id: String,
    pub node_id: String,
    pub device_name: String,
    pub role: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub relay_url: Option<String>,
    pub capabilities: Vec<String>,
    pub last_seen_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct RegisterMeshDeviceInput {
    pub mesh_id: String,
    pub node_id: String,
    pub device_name: String,
    pub role: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub relay_url: Option<String>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryVaultMeta {
    pub mesh_id: String,
    pub mesh_fingerprint: String,
    pub mesh_name: String,
    pub vault_version: u32,
    pub kdf_alg: String,
    pub kdf_iterations: u32,
    pub cipher_alg: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryVaultRecord {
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
    pub updated_at: String,
}

impl RecoveryVaultRecord {
    pub fn to_meta(&self) -> RecoveryVaultMeta {
        RecoveryVaultMeta {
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

#[derive(Debug, Clone)]
pub struct UpsertRecoveryVaultInput {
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

#[derive(Debug, Clone)]
pub struct GoogleUserProfile {
    pub sub: String,
    pub email: String,
    pub email_verified: bool,
    pub name: Option<String>,
    pub picture: Option<String>,
}

/// Persistent SQLite store for Keel Account, Google OAuth 2.0/OIDC, Personal Mesh devices,
/// and Zero-Knowledge Recovery Vaults (`<data_dir>/account.db`).
#[derive(Clone)]
pub struct AccountStore {
    db_path: Option<PathBuf>,
    conn: Arc<Mutex<Connection>>,
}

impl std::fmt::Debug for AccountStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountStore")
            .field("db_path", &self.db_path)
            .finish()
    }
}

impl AccountStore {
    /// Opens or creates a persistent SQLite `AccountStore` at `path` (WAL + foreign_keys ON).
    pub fn open(path: impl AsRef<Path>) -> AccountStoreResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&path)?;
        configure_connection(&conn, true)?;
        apply_migrations(&conn)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(Self {
            db_path: Some(path),
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Opens an in-memory SQLite `AccountStore` for unit and integration tests.
    pub fn open_in_memory() -> AccountStoreResult<Self> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        apply_migrations(&conn)?;
        Ok(Self {
            db_path: None,
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    fn lock_conn(&self) -> AccountStoreResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| AccountStoreError::Internal("account store mutex poisoned".to_string()))
    }

    pub fn register_email_user(
        &self,
        email: &str,
        password_hash: &str,
        display_name: &str,
    ) -> AccountStoreResult<AccountUser> {
        let normalized_email = normalize_email(email)?;
        let clean_name = sanitize_display_name(display_name, &normalized_email);
        let now = now_rfc3339();
        let user_id = generate_prefixed_id("usr");

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM users WHERE email = ?1",
                params![normalized_email],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(AccountStoreError::Conflict(
                "An account with this email already exists".to_string(),
            ));
        }

        tx.execute(
            "INSERT INTO users (id, email, email_verified, display_name, avatar_url, password_hash, created_at, updated_at)
             VALUES (?1, ?2, 0, ?3, NULL, ?4, ?5, ?6)",
            params![user_id, normalized_email, clean_name, password_hash, now, now],
        )?;
        tx.commit()?;

        Ok(AccountUser {
            id: user_id,
            email: normalized_email,
            email_verified: false,
            display_name: clean_name,
            avatar_url: None,
            has_password: true,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn find_user_for_password_login(
        &self,
        email: &str,
    ) -> AccountStoreResult<Option<(AccountUser, Option<String>)>> {
        let normalized_email = normalize_email(email)?;
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT id, email, email_verified, display_name, avatar_url, password_hash, created_at, updated_at
                 FROM users WHERE email = ?1",
                params![normalized_email],
                |row| {
                    let password_hash: Option<String> = row.get(5)?;
                    let user = AccountUser {
                        id: row.get(0)?,
                        email: row.get(1)?,
                        email_verified: row.get::<_, i64>(2)? != 0,
                        display_name: row.get(3)?,
                        avatar_url: row.get(4)?,
                        has_password: password_hash
                            .as_deref()
                            .is_some_and(|h| !h.trim().is_empty()),
                        created_at: row.get(6)?,
                        updated_at: row.get(7)?,
                    };
                    Ok((user, password_hash))
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn get_user_by_id(&self, user_id: &str) -> AccountStoreResult<Option<AccountUser>> {
        let conn = self.lock_conn()?;
        query_user_by_id(&conn, user_id)
    }

    pub fn update_user_profile(
        &self,
        user_id: &str,
        display_name: &str,
        avatar_url: Option<Option<String>>,
    ) -> AccountStoreResult<AccountUser> {
        let trimmed_name = display_name.trim();
        if trimmed_name.is_empty() || trimmed_name.chars().count() > 80 {
            return Err(AccountStoreError::BadRequest(
                "displayName must be between 1 and 80 characters".to_string(),
            ));
        }
        let clean_name: String = trimmed_name.chars().filter(|c| !c.is_control()).collect();
        if clean_name.is_empty() {
            return Err(AccountStoreError::BadRequest(
                "displayName cannot be empty".to_string(),
            ));
        }

        let now = now_rfc3339();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let changed = match avatar_url {
            Some(new_avatar) => tx.execute(
                "UPDATE users SET display_name = ?1, avatar_url = ?2, updated_at = ?3 WHERE id = ?4",
                params![clean_name, new_avatar, now, user_id],
            )?,
            None => tx.execute(
                "UPDATE users SET display_name = ?1, updated_at = ?2 WHERE id = ?3",
                params![clean_name, now, user_id],
            )?,
        };
        if changed == 0 {
            return Err(AccountStoreError::NotFound("user not found".to_string()));
        }
        let user = query_user_by_id(&tx, user_id)?
            .ok_or_else(|| AccountStoreError::NotFound("user not found".to_string()))?;
        tx.commit()?;
        Ok(user)
    }

    /// Upserts a Google OAuth user & `oauth_identities` row atomically.
    ///
    /// - Existing `("google", sub)` identity -> refreshes metadata and returns linked user.
    /// - Otherwise, if an existing user matches `email` AND Google verified the email -> links Google to that user.
    /// - If an existing user matches `email` but Google did NOT verify the email -> fails closed (prevents takeover).
    /// - Otherwise -> creates a new user + Google identity.
    pub fn upsert_google_user(
        &self,
        profile: &GoogleUserProfile,
    ) -> AccountStoreResult<AccountUser> {
        let sub = profile.sub.trim();
        if sub.is_empty() {
            return Err(AccountStoreError::BadRequest(
                "Google profile missing subject (sub)".to_string(),
            ));
        }
        let normalized_email = normalize_email(&profile.email)?;
        let display_name = sanitize_display_name(
            profile.name.as_deref().unwrap_or(""),
            &normalized_email,
        );
        let avatar = profile
            .picture
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .map(str::to_string);
        let now = now_rfc3339();

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 1. Check existing oauth_identity by (provider, provider_sub)
        let existing_user_id: Option<String> = tx
            .query_row(
                "SELECT user_id FROM oauth_identities WHERE provider = 'google' AND provider_sub = ?1",
                params![sub],
                |row| row.get(0),
            )
            .optional()?;

        let user_id = if let Some(uid) = existing_user_id {
            tx.execute(
                "UPDATE oauth_identities
                 SET provider_email = ?1, provider_name = ?2, provider_avatar = ?3, updated_at = ?4
                 WHERE provider = 'google' AND provider_sub = ?5",
                params![normalized_email, display_name, avatar, now, sub],
            )?;
            if profile.email_verified {
                tx.execute(
                    "UPDATE users
                     SET email_verified = 1,
                         avatar_url = COALESCE(avatar_url, ?1),
                         updated_at = ?2
                     WHERE id = ?3",
                    params![avatar, now, uid],
                )?;
            } else {
                tx.execute(
                    "UPDATE users
                     SET avatar_url = COALESCE(avatar_url, ?1),
                         updated_at = ?2
                     WHERE id = ?3",
                    params![avatar, now, uid],
                )?;
            }
            uid
        } else {
            // 2. Check existing user by verified email
            let email_user_id: Option<String> = tx
                .query_row(
                    "SELECT id FROM users WHERE email = ?1",
                    params![normalized_email],
                    |row| row.get(0),
                )
                .optional()?;

            let uid = if let Some(existing_uid) = email_user_id {
                if !profile.email_verified {
                    return Err(AccountStoreError::Forbidden(
                        "Google email must be verified before linking to an existing account"
                            .to_string(),
                    ));
                }
                tx.execute(
                    "UPDATE users
                     SET email_verified = 1,
                         avatar_url = COALESCE(avatar_url, ?1),
                         updated_at = ?2
                     WHERE id = ?3",
                    params![avatar, now, existing_uid],
                )?;
                existing_uid
            } else {
                let new_uid = generate_prefixed_id("usr");
                tx.execute(
                    "INSERT INTO users (id, email, email_verified, display_name, avatar_url, password_hash, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7)",
                    params![
                        new_uid,
                        normalized_email,
                        if profile.email_verified { 1 } else { 0 },
                        display_name,
                        avatar,
                        now,
                        now
                    ],
                )?;
                new_uid
            };

            let ident_id = generate_prefixed_id("oid");
            tx.execute(
                "INSERT INTO oauth_identities
                    (id, user_id, provider, provider_sub, provider_email, provider_name, provider_avatar, created_at, updated_at)
                 VALUES (?1, ?2, 'google', ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    ident_id,
                    uid,
                    sub,
                    normalized_email,
                    display_name,
                    avatar,
                    now,
                    now
                ],
            )?;
            uid
        };

        let user = query_user_by_id(&tx, &user_id)?
            .ok_or_else(|| AccountStoreError::Internal("failed to load upserted user".to_string()))?;
        tx.commit()?;
        Ok(user)
    }

    /// Creates or logs in a local development user, optionally attaching a simulated Google identity.
    pub fn upsert_dev_user(
        &self,
        email: &str,
        display_name: Option<&str>,
        simulate_google: bool,
    ) -> AccountStoreResult<AccountUser> {
        let normalized_email = normalize_email(email)?;
        let clean_name = sanitize_display_name(
            display_name.unwrap_or("Keel Developer"),
            &normalized_email,
        );
        let now = now_rfc3339();

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing_uid: Option<String> = tx
            .query_row(
                "SELECT id FROM users WHERE email = ?1",
                params![normalized_email],
                |row| row.get(0),
            )
            .optional()?;

        let user_id = if let Some(uid) = existing_uid {
            if let Some(explicit_name) = display_name.map(str::trim).filter(|s| !s.is_empty()) {
                let updated_name = sanitize_display_name(explicit_name, &normalized_email);
                tx.execute(
                    "UPDATE users SET email_verified = 1, display_name = ?1, updated_at = ?2 WHERE id = ?3",
                    params![updated_name, now, uid],
                )?;
            } else {
                tx.execute(
                    "UPDATE users SET email_verified = 1, updated_at = ?1 WHERE id = ?2",
                    params![now, uid],
                )?;
            }
            uid
        } else {
            let uid = generate_prefixed_id("usr");
            tx.execute(
                "INSERT INTO users (id, email, email_verified, display_name, avatar_url, password_hash, created_at, updated_at)
                 VALUES (?1, ?2, 1, ?3, NULL, NULL, ?4, ?5)",
                params![uid, normalized_email, clean_name, now, now],
            )?;
            uid
        };

        if simulate_google {
            let email_hash = blake3::hash(normalized_email.as_bytes()).to_hex();
            let dev_sub = format!("dev-google-{}", &email_hash[..24]);
            let ident_id = generate_prefixed_id("oid");
            tx.execute(
                "INSERT INTO oauth_identities
                    (id, user_id, provider, provider_sub, provider_email, provider_name, provider_avatar, created_at, updated_at)
                 VALUES (?1, ?2, 'google', ?3, ?4, ?5, NULL, ?6, ?7)
                 ON CONFLICT(provider, provider_sub) DO UPDATE SET
                    user_id = excluded.user_id,
                    provider_email = excluded.provider_email,
                    provider_name = excluded.provider_name,
                    updated_at = excluded.updated_at",
                params![
                    ident_id,
                    user_id,
                    dev_sub,
                    normalized_email,
                    clean_name,
                    now,
                    now
                ],
            )?;
        }

        let user = query_user_by_id(&tx, &user_id)?
            .ok_or_else(|| AccountStoreError::Internal("failed to load dev user".to_string()))?;
        tx.commit()?;
        Ok(user)
    }

    pub fn list_providers(&self, user_id: &str) -> AccountStoreResult<Vec<LinkedProviderView>> {
        let conn = self.lock_conn()?;
        query_providers_for_user(&conn, user_id)
    }

    pub fn unlink_provider(
        &self,
        user_id: &str,
        provider: &str,
    ) -> AccountStoreResult<Vec<LinkedProviderView>> {
        let provider_norm = provider.trim().to_ascii_lowercase();
        if provider_norm.is_empty() {
            return Err(AccountStoreError::BadRequest(
                "provider must not be empty".to_string(),
            ));
        }

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let user = query_user_by_id(&tx, user_id)?
            .ok_or_else(|| AccountStoreError::NotFound("user not found".to_string()))?;
        let providers = query_providers_for_user(&tx, user_id)?;
        let matching_count = providers
            .iter()
            .filter(|p| p.provider == provider_norm)
            .count();
        if matching_count == 0 {
            return Err(AccountStoreError::NotFound(format!(
                "provider '{provider_norm}' is not linked to this account"
            )));
        }

        let remaining_providers = providers.len().saturating_sub(matching_count);
        if !user.has_password && remaining_providers == 0 {
            return Err(AccountStoreError::BadRequest(
                "Cannot unlink your only authentication provider without a password configured"
                    .to_string(),
            ));
        }

        tx.execute(
            "DELETE FROM oauth_identities WHERE user_id = ?1 AND provider = ?2",
            params![user_id, provider_norm],
        )?;
        let updated = query_providers_for_user(&tx, user_id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn create_session(
        &self,
        user_id: &str,
        client_type: &str,
        device_name: Option<&str>,
        device_os: Option<&str>,
        mesh_node_id: Option<&str>,
        user_agent: Option<&str>,
    ) -> AccountStoreResult<CreatedSession> {
        let client_type = normalize_client_type(client_type)?;
        let raw_token = generate_session_token();
        let token_hash = hash_token_blake3(&raw_token);
        let session_id = generate_prefixed_id("ses");
        let now_dt = Utc::now();
        let now = format_rfc3339(now_dt);
        let expires_at = format_rfc3339(now_dt + Duration::seconds(SESSION_TTL_SECS));

        let device_name = clean_opt_str(device_name, 120);
        let device_os = clean_opt_str(device_os, 64);
        let mesh_node_id = clean_opt_str(mesh_node_id, 128);
        let user_agent = clean_opt_str(user_agent, 256);

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO sessions
                (id, user_id, token_hash, client_type, device_name, device_os, mesh_node_id, user_agent, created_at, last_seen_at, expires_at, revoked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL)",
            params![
                session_id,
                user_id,
                token_hash,
                client_type,
                device_name,
                device_os,
                mesh_node_id,
                user_agent,
                now,
                now,
                expires_at
            ],
        )?;

        Ok(CreatedSession {
            raw_token,
            session: AccountSessionView {
                id: session_id,
                client_type: client_type.to_string(),
                device_name,
                device_os,
                mesh_node_id,
                created_at: now.clone(),
                last_seen_at: now,
                expires_at,
                is_current: true,
            },
        })
    }

    pub fn authenticate_session_token(
        &self,
        raw_token: &str,
    ) -> AccountStoreResult<Option<AuthenticatedSession>> {
        let trimmed = raw_token.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let token_hash = hash_token_blake3(trimmed);
        let now_dt = Utc::now();
        let now_str = format_rfc3339(now_dt);

        let conn = self.lock_conn()?;
        let row: Option<(String, String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT id, user_id, client_type, expires_at, revoked_at
                 FROM sessions WHERE token_hash = ?1",
                params![token_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;

        let Some((session_id, user_id, client_type, expires_at, revoked_at)) = row else {
            return Ok(None);
        };
        if revoked_at.is_some() || is_expired(&expires_at, now_dt) {
            return Ok(None);
        }

        let _ = conn.execute(
            "UPDATE sessions SET last_seen_at = ?1 WHERE id = ?2",
            params![now_str, session_id],
        );

        Ok(Some(AuthenticatedSession {
            session_id,
            user_id,
            client_type,
        }))
    }

    pub fn list_active_sessions(
        &self,
        user_id: &str,
        current_session_id: &str,
    ) -> AccountStoreResult<Vec<AccountSessionView>> {
        let now_dt = Utc::now();
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, client_type, device_name, device_os, mesh_node_id, created_at, last_seen_at, expires_at
             FROM sessions
             WHERE user_id = ?1 AND revoked_at IS NULL
             ORDER BY last_seen_at DESC",
        )?;
        let rows = stmt.query_map(params![user_id], |r| {
            let id: String = r.get(0)?;
            Ok(AccountSessionView {
                is_current: id == current_session_id,
                id,
                client_type: r.get(1)?,
                device_name: r.get(2)?,
                device_os: r.get(3)?,
                mesh_node_id: r.get(4)?,
                created_at: r.get(5)?,
                last_seen_at: r.get(6)?,
                expires_at: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            let session = item?;
            if !is_expired(&session.expires_at, now_dt) {
                out.push(session);
            }
        }
        Ok(out)
    }

    pub fn revoke_session(&self, user_id: &str, session_id: &str) -> AccountStoreResult<bool> {
        let now = now_rfc3339();
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE sessions SET revoked_at = ?1
             WHERE id = ?2 AND user_id = ?3 AND revoked_at IS NULL",
            params![now, session_id, user_id],
        )?;
        Ok(changed > 0)
    }

    pub fn create_oauth_flow(
        &self,
        provider: &str,
        client_type: &str,
        redirect_uri: &str,
        device_name: Option<&str>,
        device_os: Option<&str>,
        mesh_node_id: Option<&str>,
    ) -> AccountStoreResult<OAuthFlowRecord> {
        let client_type = normalize_client_type(client_type)?;
        let state = URL_SAFE_NO_PAD.encode(csprng_bytes::<32>());
        let code_verifier = URL_SAFE_NO_PAD.encode(csprng_bytes::<32>());
        let nonce = URL_SAFE_NO_PAD.encode(csprng_bytes::<24>());
        let now_dt = Utc::now();
        let created_at = format_rfc3339(now_dt);
        let expires_at = format_rfc3339(now_dt + Duration::seconds(OAUTH_FLOW_TTL_SECS));
        let prune_before = format_rfc3339(now_dt - Duration::hours(1));

        let device_name = clean_opt_str(device_name, 120);
        let device_os = clean_opt_str(device_os, 64);
        let mesh_node_id = clean_opt_str(mesh_node_id, 128);

        let conn = self.lock_conn()?;
        let _ = conn.execute(
            "DELETE FROM oauth_flows WHERE expires_at < ?1",
            params![prune_before],
        );
        conn.execute(
            "INSERT INTO oauth_flows
                (state, provider, code_verifier, nonce, client_type, redirect_uri, device_name, device_os, mesh_node_id, created_at, expires_at, consumed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL)",
            params![
                state,
                provider,
                code_verifier,
                nonce,
                client_type,
                redirect_uri,
                device_name,
                device_os,
                mesh_node_id,
                created_at,
                expires_at
            ],
        )?;

        Ok(OAuthFlowRecord {
            state,
            provider: provider.to_string(),
            code_verifier,
            nonce,
            client_type: client_type.to_string(),
            redirect_uri: redirect_uri.to_string(),
            device_name,
            device_os,
            mesh_node_id,
            created_at,
            expires_at,
        })
    }

    /// Atomically consumes an `oauth_flows` row once inside `BEGIN IMMEDIATE`.
    /// Rejects unknown, already-consumed (replay), or expired state values.
    pub fn consume_oauth_flow(&self, state: &str) -> AccountStoreResult<OAuthFlowRecord> {
        let trimmed = state.trim();
        if trimmed.is_empty() {
            return Err(AccountStoreError::BadRequest(
                "missing OAuth state parameter".to_string(),
            ));
        }
        let now_dt = Utc::now();
        let now_str = format_rfc3339(now_dt);

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(OAuthFlowRecord, Option<String>)> = tx
            .query_row(
                "SELECT state, provider, code_verifier, nonce, client_type, redirect_uri,
                        device_name, device_os, mesh_node_id, created_at, expires_at, consumed_at
                 FROM oauth_flows WHERE state = ?1",
                params![trimmed],
                |r| {
                    Ok((
                        OAuthFlowRecord {
                            state: r.get(0)?,
                            provider: r.get(1)?,
                            code_verifier: r.get(2)?,
                            nonce: r.get(3)?,
                            client_type: r.get(4)?,
                            redirect_uri: r.get(5)?,
                            device_name: r.get(6)?,
                            device_os: r.get(7)?,
                            mesh_node_id: r.get(8)?,
                            created_at: r.get(9)?,
                            expires_at: r.get(10)?,
                        },
                        r.get(11)?,
                    ))
                },
            )
            .optional()?;

        let Some((record, consumed_at)) = row else {
            return Err(AccountStoreError::BadRequest(
                "unknown or invalid OAuth state".to_string(),
            ));
        };
        if consumed_at.is_some() {
            return Err(AccountStoreError::BadRequest(
                "OAuth state has already been used".to_string(),
            ));
        }
        if is_expired(&record.expires_at, now_dt) {
            return Err(AccountStoreError::BadRequest(
                "OAuth authorization flow expired; please restart sign-in".to_string(),
            ));
        }

        let updated = tx.execute(
            "UPDATE oauth_flows SET consumed_at = ?1 WHERE state = ?2 AND consumed_at IS NULL",
            params![now_str, trimmed],
        )?;
        if updated != 1 {
            return Err(AccountStoreError::BadRequest(
                "OAuth state replay rejected".to_string(),
            ));
        }
        tx.commit()?;
        Ok(record)
    }

    pub fn create_exchange_code(
        &self,
        user_id: &str,
        client_type: &str,
        device_name: Option<&str>,
        device_os: Option<&str>,
        mesh_node_id: Option<&str>,
    ) -> AccountStoreResult<String> {
        let client_type = normalize_client_type(client_type)?;
        let raw_code = generate_exchange_code();
        let code_hash = hash_token_blake3(&raw_code);
        let now_dt = Utc::now();
        let expires_at = format_rfc3339(now_dt + Duration::seconds(EXCHANGE_CODE_TTL_SECS));
        let prune_before = format_rfc3339(now_dt - Duration::hours(1));

        let conn = self.lock_conn()?;
        let _ = conn.execute(
            "DELETE FROM exchange_codes WHERE expires_at < ?1",
            params![prune_before],
        );
        conn.execute(
            "INSERT INTO exchange_codes
                (code_hash, user_id, client_type, device_name, device_os, mesh_node_id, expires_at, consumed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
            params![
                code_hash,
                user_id,
                client_type,
                clean_opt_str(device_name, 120),
                clean_opt_str(device_os, 64),
                clean_opt_str(mesh_node_id, 128),
                expires_at
            ],
        )?;
        Ok(raw_code)
    }

    /// Atomically consumes a one-time desktop/iOS exchange code inside `BEGIN IMMEDIATE`.
    pub fn consume_exchange_code(&self, raw_code: &str) -> AccountStoreResult<ConsumedExchangeCode> {
        let trimmed = raw_code.trim();
        if trimmed.is_empty() {
            return Err(AccountStoreError::BadRequest(
                "exchange code is required".to_string(),
            ));
        }
        let code_hash = hash_token_blake3(trimmed);
        let now_dt = Utc::now();
        let now_str = format_rfc3339(now_dt);

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(ConsumedExchangeCode, String, Option<String>)> = tx
            .query_row(
                "SELECT user_id, client_type, device_name, device_os, mesh_node_id, expires_at, consumed_at
                 FROM exchange_codes WHERE code_hash = ?1",
                params![code_hash],
                |r| {
                    Ok((
                        ConsumedExchangeCode {
                            user_id: r.get(0)?,
                            client_type: r.get(1)?,
                            device_name: r.get(2)?,
                            device_os: r.get(3)?,
                            mesh_node_id: r.get(4)?,
                        },
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;

        let Some((payload, expires_at, consumed_at)) = row else {
            return Err(AccountStoreError::Unauthorized(
                "invalid or unknown exchange code".to_string(),
            ));
        };
        if consumed_at.is_some() {
            return Err(AccountStoreError::Unauthorized(
                "exchange code has already been redeemed".to_string(),
            ));
        }
        if is_expired(&expires_at, now_dt) {
            return Err(AccountStoreError::Unauthorized(
                "exchange code has expired".to_string(),
            ));
        }

        let updated = tx.execute(
            "UPDATE exchange_codes SET consumed_at = ?1 WHERE code_hash = ?2 AND consumed_at IS NULL",
            params![now_str, code_hash],
        )?;
        if updated != 1 {
            return Err(AccountStoreError::Unauthorized(
                "exchange code replay rejected".to_string(),
            ));
        }
        tx.commit()?;
        Ok(payload)
    }

    pub fn list_mesh_devices(&self, user_id: &str) -> AccountStoreResult<Vec<AccountMeshDevice>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, mesh_id, node_id, device_name, role, os, arch, relay_url, capabilities_json, last_seen_at, created_at
             FROM account_mesh_devices
             WHERE user_id = ?1
             ORDER BY last_seen_at DESC",
        )?;
        let rows = stmt.query_map(params![user_id], |r| {
            let caps_json: String = r.get(8)?;
            let capabilities: Vec<String> =
                serde_json::from_str(&caps_json).unwrap_or_default();
            Ok(AccountMeshDevice {
                id: r.get(0)?,
                mesh_id: r.get(1)?,
                node_id: r.get(2)?,
                device_name: r.get(3)?,
                role: r.get(4)?,
                os: r.get(5)?,
                arch: r.get(6)?,
                relay_url: r.get(7)?,
                capabilities,
                last_seen_at: r.get(9)?,
                created_at: r.get(10)?,
            })
        })?;
        let mut devices = Vec::new();
        for item in rows {
            devices.push(item?);
        }
        Ok(devices)
    }

    pub fn count_mesh_devices(&self, user_id: &str) -> AccountStoreResult<u64> {
        let conn = self.lock_conn()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM account_mesh_devices WHERE user_id = ?1",
            params![user_id],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as u64)
    }

    pub fn upsert_mesh_device(
        &self,
        user_id: &str,
        input: RegisterMeshDeviceInput,
    ) -> AccountStoreResult<AccountMeshDevice> {
        let mesh_id = require_non_empty(&input.mesh_id, "meshId", 128)?;
        let node_id = require_non_empty(&input.node_id, "nodeId", 128)?;
        let device_name = require_non_empty(&input.device_name, "deviceName", 120)?;
        let role = require_non_empty(&input.role, "role", 64)?;
        let os = clean_opt_str(input.os.as_deref(), 64);
        let arch = clean_opt_str(input.arch.as_deref(), 64);
        let relay_url = clean_opt_str(input.relay_url.as_deref(), 512);
        let capabilities: Vec<String> = input
            .capabilities
            .into_iter()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty() && c.len() <= 64)
            .take(64)
            .collect();
        let capabilities_json = serde_json::to_string(&capabilities)
            .map_err(|e| AccountStoreError::Internal(e.to_string()))?;

        let now = now_rfc3339();
        let new_id = generate_prefixed_id("dev");

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO account_mesh_devices
                (id, user_id, mesh_id, node_id, device_name, role, os, arch, relay_url, capabilities_json, last_seen_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(user_id, node_id) DO UPDATE SET
                mesh_id = excluded.mesh_id,
                device_name = excluded.device_name,
                role = excluded.role,
                os = excluded.os,
                arch = excluded.arch,
                relay_url = excluded.relay_url,
                capabilities_json = excluded.capabilities_json,
                last_seen_at = excluded.last_seen_at",
            params![
                new_id,
                user_id,
                mesh_id,
                node_id,
                device_name,
                role,
                os,
                arch,
                relay_url,
                capabilities_json,
                now,
                now
            ],
        )?;

        let device = tx.query_row(
            "SELECT id, mesh_id, node_id, device_name, role, os, arch, relay_url, capabilities_json, last_seen_at, created_at
             FROM account_mesh_devices
             WHERE user_id = ?1 AND node_id = ?2",
            params![user_id, node_id],
            |r| {
                let caps_str: String = r.get(8)?;
                let caps: Vec<String> = serde_json::from_str(&caps_str).unwrap_or_default();
                Ok(AccountMeshDevice {
                    id: r.get(0)?,
                    mesh_id: r.get(1)?,
                    node_id: r.get(2)?,
                    device_name: r.get(3)?,
                    role: r.get(4)?,
                    os: r.get(5)?,
                    arch: r.get(6)?,
                    relay_url: r.get(7)?,
                    capabilities: caps,
                    last_seen_at: r.get(9)?,
                    created_at: r.get(10)?,
                })
            },
        )?;
        tx.commit()?;
        Ok(device)
    }

    pub fn delete_mesh_device(&self, user_id: &str, node_id: &str) -> AccountStoreResult<bool> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "DELETE FROM account_mesh_devices WHERE user_id = ?1 AND node_id = ?2",
            params![user_id, node_id.trim()],
        )?;
        Ok(changed > 0)
    }

    pub fn get_recovery_vault(
        &self,
        user_id: &str,
    ) -> AccountStoreResult<Option<RecoveryVaultRecord>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT mesh_id, mesh_fingerprint, mesh_name, vault_version, kdf_alg, kdf_iterations,
                        kdf_salt_b64, cipher_alg, nonce_b64, ciphertext_b64, updated_at
                 FROM mesh_recovery_vaults WHERE user_id = ?1",
                params![user_id],
                |r| {
                    Ok(RecoveryVaultRecord {
                        mesh_id: r.get(0)?,
                        mesh_fingerprint: r.get(1)?,
                        mesh_name: r.get(2)?,
                        vault_version: r.get::<_, i64>(3)? as u32,
                        kdf_alg: r.get(4)?,
                        kdf_iterations: r.get::<_, i64>(5)? as u32,
                        kdf_salt_b64: r.get(6)?,
                        cipher_alg: r.get(7)?,
                        nonce_b64: r.get(8)?,
                        ciphertext_b64: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn get_recovery_vault_meta(
        &self,
        user_id: &str,
    ) -> AccountStoreResult<Option<RecoveryVaultMeta>> {
        Ok(self.get_recovery_vault(user_id)?.map(|v| v.to_meta()))
    }

    pub fn upsert_recovery_vault(
        &self,
        user_id: &str,
        input: UpsertRecoveryVaultInput,
    ) -> AccountStoreResult<RecoveryVaultMeta> {
        let mesh_id = require_non_empty(&input.mesh_id, "meshId", 128)?;
        let mesh_fingerprint = require_non_empty(&input.mesh_fingerprint, "meshFingerprint", 128)?;
        let mesh_name = require_non_empty(&input.mesh_name, "meshName", 120)?;
        let kdf_alg = require_non_empty(&input.kdf_alg, "kdfAlg", 64)?;
        let cipher_alg = require_non_empty(&input.cipher_alg, "cipherAlg", 64)?;
        let kdf_salt_b64 = require_non_empty(&input.kdf_salt_b64, "kdfSaltB64", 512)?;
        let nonce_b64 = require_non_empty(&input.nonce_b64, "nonceB64", 512)?;
        let ciphertext_b64 =
            require_non_empty(&input.ciphertext_b64, "ciphertextB64", 1_048_576)?;
        if input.kdf_iterations == 0 {
            return Err(AccountStoreError::BadRequest(
                "kdfIterations must be greater than 0".to_string(),
            ));
        }
        let vault_version = if input.vault_version == 0 {
            1
        } else {
            input.vault_version
        };
        let now = now_rfc3339();

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO mesh_recovery_vaults
                (user_id, mesh_id, mesh_fingerprint, mesh_name, vault_version, kdf_alg, kdf_iterations,
                 kdf_salt_b64, cipher_alg, nonce_b64, ciphertext_b64, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(user_id) DO UPDATE SET
                mesh_id = excluded.mesh_id,
                mesh_fingerprint = excluded.mesh_fingerprint,
                mesh_name = excluded.mesh_name,
                vault_version = excluded.vault_version,
                kdf_alg = excluded.kdf_alg,
                kdf_iterations = excluded.kdf_iterations,
                kdf_salt_b64 = excluded.kdf_salt_b64,
                cipher_alg = excluded.cipher_alg,
                nonce_b64 = excluded.nonce_b64,
                ciphertext_b64 = excluded.ciphertext_b64,
                updated_at = excluded.updated_at",
            params![
                user_id,
                mesh_id,
                mesh_fingerprint,
                mesh_name,
                vault_version as i64,
                kdf_alg,
                input.kdf_iterations as i64,
                kdf_salt_b64,
                cipher_alg,
                nonce_b64,
                ciphertext_b64,
                now
            ],
        )?;

        Ok(RecoveryVaultMeta {
            mesh_id,
            mesh_fingerprint,
            mesh_name,
            vault_version,
            kdf_alg,
            kdf_iterations: input.kdf_iterations,
            cipher_alg,
            updated_at: now,
        })
    }

    pub fn delete_recovery_vault(&self, user_id: &str) -> AccountStoreResult<bool> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "DELETE FROM mesh_recovery_vaults WHERE user_id = ?1",
            params![user_id],
        )?;
        Ok(changed > 0)
    }
}

fn configure_connection(conn: &Connection, file_backed: bool) -> AccountStoreResult<()> {
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
    if file_backed {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
    }
    Ok(())
}

fn apply_migrations(conn: &Connection) -> AccountStoreResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS users (
            id TEXT PRIMARY KEY,
            email TEXT NOT NULL UNIQUE,
            email_verified INTEGER NOT NULL DEFAULT 0,
            display_name TEXT NOT NULL,
            avatar_url TEXT,
            password_hash TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS oauth_identities (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            provider TEXT NOT NULL,
            provider_sub TEXT NOT NULL,
            provider_email TEXT,
            provider_name TEXT,
            provider_avatar TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            UNIQUE(provider, provider_sub)
        );
        CREATE INDEX IF NOT EXISTS idx_oauth_identities_user_id ON oauth_identities(user_id);

        CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            token_hash TEXT NOT NULL UNIQUE,
            client_type TEXT NOT NULL,
            device_name TEXT,
            device_os TEXT,
            mesh_node_id TEXT,
            user_agent TEXT,
            created_at TEXT NOT NULL,
            last_seen_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            revoked_at TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);

        CREATE TABLE IF NOT EXISTS oauth_flows (
            state TEXT PRIMARY KEY,
            provider TEXT NOT NULL,
            code_verifier TEXT NOT NULL,
            nonce TEXT NOT NULL,
            client_type TEXT NOT NULL,
            redirect_uri TEXT NOT NULL,
            device_name TEXT,
            device_os TEXT,
            mesh_node_id TEXT,
            created_at TEXT NOT NULL,
            expires_at TEXT NOT NULL,
            consumed_at TEXT
        );

        CREATE TABLE IF NOT EXISTS exchange_codes (
            code_hash TEXT PRIMARY KEY,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            client_type TEXT NOT NULL,
            device_name TEXT,
            device_os TEXT,
            mesh_node_id TEXT,
            expires_at TEXT NOT NULL,
            consumed_at TEXT
        );

        CREATE TABLE IF NOT EXISTS account_mesh_devices (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            mesh_id TEXT NOT NULL,
            node_id TEXT NOT NULL,
            device_name TEXT NOT NULL,
            role TEXT NOT NULL,
            os TEXT,
            arch TEXT,
            relay_url TEXT,
            capabilities_json TEXT NOT NULL DEFAULT '[]',
            last_seen_at TEXT NOT NULL,
            created_at TEXT NOT NULL,
            UNIQUE(user_id, node_id)
        );
        CREATE INDEX IF NOT EXISTS idx_account_mesh_devices_user_id ON account_mesh_devices(user_id);

        CREATE TABLE IF NOT EXISTS mesh_recovery_vaults (
            user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
            mesh_id TEXT NOT NULL,
            mesh_fingerprint TEXT NOT NULL,
            mesh_name TEXT NOT NULL,
            vault_version INTEGER NOT NULL DEFAULT 1,
            kdf_alg TEXT NOT NULL,
            kdf_iterations INTEGER NOT NULL,
            kdf_salt_b64 TEXT NOT NULL,
            cipher_alg TEXT NOT NULL,
            nonce_b64 TEXT NOT NULL,
            ciphertext_b64 TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn query_user_by_id(conn: &Connection, user_id: &str) -> AccountStoreResult<Option<AccountUser>> {
    let row = conn
        .query_row(
            "SELECT id, email, email_verified, display_name, avatar_url, password_hash, created_at, updated_at
             FROM users WHERE id = ?1",
            params![user_id],
            |r| {
                let password_hash: Option<String> = r.get(5)?;
                Ok(AccountUser {
                    id: r.get(0)?,
                    email: r.get(1)?,
                    email_verified: r.get::<_, i64>(2)? != 0,
                    display_name: r.get(3)?,
                    avatar_url: r.get(4)?,
                    has_password: password_hash
                        .as_deref()
                        .is_some_and(|h| !h.trim().is_empty()),
                    created_at: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

fn query_providers_for_user(
    conn: &Connection,
    user_id: &str,
) -> AccountStoreResult<Vec<LinkedProviderView>> {
    let mut stmt = conn.prepare(
        "SELECT provider, provider_email, provider_name, provider_avatar, created_at
         FROM oauth_identities
         WHERE user_id = ?1
         ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map(params![user_id], |r| {
        Ok(LinkedProviderView {
            provider: r.get(0)?,
            provider_email: r.get(1)?,
            provider_name: r.get(2)?,
            provider_avatar: r.get(3)?,
            linked_at: r.get(4)?,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

/// Pure-Rust RFC 2898 / RFC 8018 PBKDF2-HMAC-SHA256 deriving a 32-byte key (block 1).
pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if password.len() > 64 {
        let digest = Sha256::digest(password);
        key_block[..32].copy_from_slice(digest.as_slice());
    } else {
        key_block[..password.len()].copy_from_slice(password);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner_base = Sha256::new();
    inner_base.update(ipad);
    let mut outer_base = Sha256::new();
    outer_base.update(opad);

    // U_1 = PRF(Password, Salt || INT(1))
    let mut inner = inner_base.clone();
    inner.update(salt);
    inner.update(1u32.to_be_bytes());
    let first_inner = inner.finalize();

    let mut outer = outer_base.clone();
    outer.update(first_inner.as_slice());
    let first_outer = outer.finalize();

    let mut u = [0u8; 32];
    u.copy_from_slice(first_outer.as_slice());
    let mut t = u;

    for _ in 1..iterations {
        let mut inner_round = inner_base.clone();
        inner_round.update(u);
        let inner_digest = inner_round.finalize();

        let mut outer_round = outer_base.clone();
        outer_round.update(inner_digest.as_slice());
        let outer_digest = outer_round.finalize();

        u.copy_from_slice(outer_digest.as_slice());
        for i in 0..32 {
            t[i] ^= u[i];
        }
    }

    t
}

/// Hashes a plaintext password using PBKDF2-HMAC-SHA256 (`120,000` iterations, 16-byte CSPRNG salt).
pub fn hash_password(password: &str) -> AccountStoreResult<String> {
    if password.len() < 8 {
        return Err(AccountStoreError::BadRequest(
            "Password must be at least 8 characters long".to_string(),
        ));
    }
    if password.len() > 128 {
        return Err(AccountStoreError::BadRequest(
            "Password must be at most 128 characters long".to_string(),
        ));
    }
    let salt = csprng_bytes::<16>();
    let dk = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_DEFAULT_ITERATIONS);
    Ok(format!(
        "pbkdf2_sha256${}${}${}",
        PBKDF2_DEFAULT_ITERATIONS,
        URL_SAFE_NO_PAD.encode(salt),
        URL_SAFE_NO_PAD.encode(dk)
    ))
}

/// Verifies a plaintext password against a stored PBKDF2-HMAC-SHA256 hash in constant time.
pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let parts: Vec<&str> = stored_hash.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2_sha256" {
        return false;
    }
    let Ok(iterations) = parts[1].parse::<u32>() else {
        return false;
    };
    if !(PBKDF2_MIN_ITERATIONS..=PBKDF2_MAX_ITERATIONS).contains(&iterations) {
        return false;
    }
    let Ok(salt) = URL_SAFE_NO_PAD.decode(parts[2]) else {
        return false;
    };
    if salt.len() < 16 {
        return false;
    }
    let Ok(expected_dk) = URL_SAFE_NO_PAD.decode(parts[3]) else {
        return false;
    };
    if expected_dk.len() != 32 {
        return false;
    }
    let derived = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iterations);
    bool::from(derived.ct_eq(expected_dk.as_slice()))
}

/// Computes the BLAKE3 hex digest used to store session tokens and exchange codes without plaintext.
pub fn hash_token_blake3(raw_token: &str) -> String {
    blake3::hash(raw_token.as_bytes()).to_hex().to_string()
}

/// Generates a CSPRNG session token in exact format `keel_acc_<64hex>`.
pub fn generate_session_token() -> String {
    format!("keel_acc_{}", hex::encode(csprng_bytes::<32>()))
}

/// Generates a CSPRNG one-time exchange code in exact format `keel_code_<64hex>`.
pub fn generate_exchange_code() -> String {
    format!("keel_code_{}", hex::encode(csprng_bytes::<32>()))
}

/// Computes the PKCE S256 code challenge: `BASE64URL-NOPAD(SHA256(code_verifier))`.
pub fn compute_pkce_s256_challenge(code_verifier: &str) -> String {
    let digest = Sha256::digest(code_verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest.as_slice())
}

pub fn normalize_email(raw: &str) -> AccountStoreResult<String> {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 254 {
        return Err(AccountStoreError::BadRequest(
            "Please provide a valid email address".to_string(),
        ));
    }
    let Some((local, domain)) = normalized.split_once('@') else {
        return Err(AccountStoreError::BadRequest(
            "Please provide a valid email address".to_string(),
        ));
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || normalized.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AccountStoreError::BadRequest(
            "Please provide a valid email address".to_string(),
        ));
    }
    Ok(normalized)
}

pub fn normalize_client_type(raw: &str) -> AccountStoreResult<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "web" => Ok("web"),
        "desktop" => Ok("desktop"),
        "ios" => Ok("ios"),
        other => Err(AccountStoreError::BadRequest(format!(
            "unsupported clientType '{other}' (expected web | desktop | ios)"
        ))),
    }
}

fn sanitize_display_name(raw: &str, email: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if !cleaned.is_empty() {
        return cleaned;
    }
    email
        .split('@')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Keel User")
        .chars()
        .take(80)
        .collect()
}

fn clean_opt_str(opt: Option<&str>, max_chars: usize) -> Option<String> {
    let s: String = opt?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn require_non_empty(raw: &str, field: &str, max_len: usize) -> AccountStoreResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AccountStoreError::BadRequest(format!(
            "{field} must not be empty"
        )));
    }
    if trimmed.len() > max_len {
        return Err(AccountStoreError::BadRequest(format!(
            "{field} exceeds maximum length of {max_len} bytes"
        )));
    }
    Ok(trimmed.to_string())
}

fn generate_prefixed_id(prefix: &str) -> String {
    format!("{prefix}_{}", hex::encode(csprng_bytes::<12>()))
}

fn now_rfc3339() -> String {
    format_rfc3339(Utc::now())
}

fn format_rfc3339(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn is_expired(expires_at: &str, now: DateTime<Utc>) -> bool {
    match DateTime::parse_from_rfc3339(expires_at) {
        Ok(parsed) => parsed.with_timezone(&Utc) <= now,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_hmac_sha256_matches_known_test_vectors() {
        // RFC 7914 / standard PBKDF2-HMAC-SHA256 test vectors
        let dk1 = pbkdf2_hmac_sha256(b"password", b"salt", 1);
        assert_eq!(
            hex::encode(dk1),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );

        let dk2 = pbkdf2_hmac_sha256(b"password", b"salt", 2);
        assert_eq!(
            hex::encode(dk2),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );

        let dk4096 = pbkdf2_hmac_sha256(b"password", b"salt", 4096);
        assert_eq!(
            hex::encode(dk4096),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    #[test]
    fn password_hash_and_constant_time_verify_roundtrip() {
        let hashed = hash_password("correct-horse-battery-staple").expect("hash password");
        assert!(hashed.starts_with("pbkdf2_sha256$120000$"));
        assert!(verify_password("correct-horse-battery-staple", &hashed));
        assert!(!verify_password("wrong-password", &hashed));
        assert!(!verify_password("", &hashed));
    }

    #[test]
    fn pkce_s256_matches_rfc7636_appendix_b_vector() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = compute_pkce_s256_challenge(verifier);
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn session_token_format_and_blake3_hashing() {
        let token = generate_session_token();
        assert!(token.starts_with("keel_acc_"));
        assert_eq!(token.len(), "keel_acc_".len() + 64);
        let digest = hash_token_blake3(&token);
        assert_eq!(digest.len(), 64);
        assert_ne!(digest, token);
    }
}

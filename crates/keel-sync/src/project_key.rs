use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::process::Command;

use chrono::Utc;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::error::SyncError;

/// Canonical cross-platform project identifier.
///
/// Formats:
/// - `git:<host>[:port]/<owner>/<repo>` for Git repositories with a network remote
/// - `local:<id>` for local-only repositories without a network remote
/// - `global` for the workspace-free conversation space
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectKey(pub String);

impl ProjectKey {
    /// Returns the reserved key for the project-free global conversation space.
    pub fn global() -> Self {
        Self("global".to_string())
    }

    /// Canonicalizes a Git remote URL (HTTPS, HTTP, SSH URL, SCP-like SSH, or `git://`)
    /// into a deterministic cross-platform `ProjectKey`.
    ///
    /// Credentials (`userinfo@`, `user:token@`) are ALWAYS stripped.
    pub fn from_git_remote(url: &str) -> Result<Self, SyncError> {
        canonicalize_git_remote(url).map(Self)
    }

    /// Generates a new random local-only project key (`local:<uuidv7>`).
    pub fn new_local() -> Self {
        Self(format!("local:{}", generate_uuidv7()))
    }

    /// Generates a deterministic local-only project key from a stable local seed
    /// (for example, canonical filesystem path + machine identifier).
    pub fn local_from_seed(seed: &str) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"keel.sync.v1.local-project\0");
        hasher.update(seed.as_bytes());
        let hash = hasher.finalize();
        let short_hex = hex::encode(&hash.as_bytes()[..16]);
        Self(format!("local:{short_hex}"))
    }

    /// Attempts to canonicalize an optional Git remote URL, falling back to a
    /// deterministic `local:<hash>` key if no valid network remote is provided.
    pub fn from_remote_or_local(remote_url: Option<&str>, fallback_seed: &str) -> Self {
        if let Some(url) = remote_url {
            if let Ok(key) = Self::from_git_remote(url) {
                return key;
            }
        }
        Self::local_from_seed(fallback_seed)
    }

    /// Resolves a `ProjectKey` from an existing Git repository directory on disk.
    ///
    /// Prefers the `origin` remote; otherwise selects the lexicographically first remote.
    /// Falls back to a deterministic `local:<hash>` key if no network remote exists.
    pub fn from_repo_dir(repo_path: &Path) -> Result<Self, SyncError> {
        let remotes_out = Command::new("git")
            .arg("-C")
            .arg(repo_path)
            .arg("remote")
            .output()?;

        if remotes_out.status.success() {
            let stdout = String::from_utf8_lossy(&remotes_out.stdout);
            let mut remotes: Vec<&str> = stdout
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            remotes.sort_unstable();

            let chosen = if remotes.contains(&"origin") {
                Some("origin")
            } else {
                remotes.first().copied()
            };

            if let Some(remote_name) = chosen {
                let url_out = Command::new("git")
                    .arg("-C")
                    .arg(repo_path)
                    .args(["remote", "get-url", remote_name])
                    .output()?;
                if url_out.status.success() {
                    let remote_url = String::from_utf8_lossy(&url_out.stdout).trim().to_string();
                    if let Ok(key) = Self::from_git_remote(&remote_url) {
                        return Ok(key);
                    }
                }
            }
        }

        let canonical_path = repo_path
            .canonicalize()
            .unwrap_or_else(|_| repo_path.to_path_buf());
        Ok(Self::local_from_seed(&canonical_path.to_string_lossy()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_git(&self) -> bool {
        self.0.starts_with("git:")
    }

    pub fn is_local(&self) -> bool {
        self.0.starts_with("local:")
    }

    pub fn is_global(&self) -> bool {
        self.0 == "global"
    }
}

impl fmt::Display for ProjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ProjectKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Sync policy governing how a project's metadata and WIP snapshots replicate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectSyncPolicy {
    /// Default: E2EE sync across authorized Personal Mesh devices.
    #[default]
    E2eeMesh,
    /// Cross-project memory isolation; forbids unencrypted remote WIP refs by default.
    FirewalledMesh,
    /// Strictly node-local; never leaves this device.
    LocalOnly,
}

/// Synchronized project catalog entry (never contains OS-specific local paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCatalogEntry {
    pub project_key: ProjectKey,
    pub display_name: String,
    pub short: String,
    pub accent: String,
    pub default_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_remote: Option<String>,
    #[serde(default)]
    pub aliases: BTreeSet<String>,
    #[serde(default)]
    pub firewall: bool,
    #[serde(default)]
    pub sync_policy: ProjectSyncPolicy,
    #[serde(default)]
    pub allow_remote_wip_refs: bool,
}

/// How a local node binds a synchronized `ProjectKey` to local storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectBindingMode {
    /// User's primary local repository checkout (never auto-GC'd).
    Primary,
    /// Ephemeral borrowed mirror/worktree subject to strict disk budget LRU GC.
    EphemeralBorrowed,
    /// Metadata-only (e.g. mobile companion or uncloned workstation, 0 B source footprint).
    MetadataOnly,
}

/// Node-local binding mapping a `ProjectKey` to local paths and disk budgets (never synced).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProjectBinding {
    pub project_key: ProjectKey,
    pub local_repo_id: String,
    pub binding_mode: ProjectBindingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_checkout_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bare_mirror_path: Option<String>,
    pub preferred_remote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_quota_bytes: Option<u64>,
    #[serde(default)]
    pub estimated_disk_bytes: u64,
    pub last_accessed_at: String,
}

/// Canonicalizes a Git remote URL into `git:<host>[:port]/<path>`.
///
/// Examples that all normalize identically to `git:git.example.com/dev/keel`:
/// - `https://git.example.com/dev/keel.git`
/// - `https://token@git.example.com:443/dev/keel/`
/// - `git@git.example.com:dev/keel.git`
/// - `ssh://git@git.example.com/dev/keel`
/// - `ssh://git@git.example.com:22/dev/keel.git`
pub fn canonicalize_git_remote(raw_url: &str) -> Result<String, SyncError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(SyncError::InvalidProjectKey(
            "remote URL cannot be empty".to_string(),
        ));
    }

    // Reject local filesystem paths / file:// URLs (caller should use local fallback key).
    if trimmed.starts_with("file://")
        || trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.starts_with('~')
        || looks_like_windows_drive_path(trimmed)
    {
        return Err(SyncError::InvalidProjectKey(format!(
            "local path `{trimmed}` is not a network git remote"
        )));
    }

    let (scheme, authority, raw_path) = if let Some(scheme_idx) = trimmed.find("://") {
        let scheme = trimmed[..scheme_idx].to_ascii_lowercase();
        let rest = &trimmed[scheme_idx + 3..];
        let (auth, path) = match rest.find('/') {
            Some(slash) => (&rest[..slash], &rest[slash + 1..]),
            None => {
                return Err(SyncError::InvalidProjectKey(format!(
                    "remote URL `{trimmed}` is missing repository path"
                )));
            }
        };
        (scheme, auth, path)
    } else {
        // SCP-like SSH syntax: `[user@]host:path/to/repo.git`
        let colon_idx = trimmed.find(':').ok_or_else(|| {
            SyncError::InvalidProjectKey(format!("unrecognized git remote format `{trimmed}`"))
        })?;
        let auth = &trimmed[..colon_idx];
        let path = &trimmed[colon_idx + 1..];
        if auth.contains('/') || auth.is_empty() {
            return Err(SyncError::InvalidProjectKey(format!(
                "invalid SCP-style git remote `{trimmed}`"
            )));
        }
        ("ssh".to_string(), auth, path)
    };

    if !matches!(scheme.as_str(), "https" | "http" | "ssh" | "git") {
        return Err(SyncError::InvalidProjectKey(format!(
            "unsupported git remote scheme `{scheme}`"
        )));
    }

    // Strictly strip ALL userinfo/credentials (`user@`, `user:token@`) from authority.
    let host_port = match authority.rsplit_once('@') {
        Some((_userinfo, hp)) => hp,
        None => authority,
    };
    if host_port.is_empty() {
        return Err(SyncError::InvalidProjectKey(format!(
            "missing hostname in git remote `{trimmed}`"
        )));
    }

    let (host, port) = split_host_port(host_port)?;
    let host_lower = host.to_ascii_lowercase();
    if host_lower.is_empty() || host_lower.contains(char::is_whitespace) {
        return Err(SyncError::InvalidProjectKey(format!(
            "invalid hostname `{host}` in git remote `{trimmed}`"
        )));
    }

    let normalized_port = port.filter(|&p| !is_default_port(&scheme, p));

    // Strip query / fragment if present, normalize separators, trim slashes, strip `.git`.
    let path_no_query = raw_path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .replace('\\', "/");
    let segments: Vec<&str> = path_no_query
        .split('/')
        .filter(|seg| !seg.is_empty())
        .collect();
    if segments.is_empty() {
        return Err(SyncError::InvalidProjectKey(format!(
            "empty repository path in git remote `{trimmed}`"
        )));
    }
    let mut joined_path = segments.join("/");
    if joined_path.len() > 4 && joined_path[joined_path.len() - 4..].eq_ignore_ascii_case(".git") {
        joined_path.truncate(joined_path.len() - 4);
    }
    let joined_path = joined_path.trim_end_matches('/');
    if joined_path.is_empty() {
        return Err(SyncError::InvalidProjectKey(format!(
            "repository path empty after stripping `.git` in `{trimmed}`"
        )));
    }

    // Normalize path case consistently for canonical cross-platform identity.
    let normalized_path = joined_path.to_ascii_lowercase();

    match normalized_port {
        Some(p) => Ok(format!("git:{host_lower}:{p}/{normalized_path}")),
        None => Ok(format!("git:{host_lower}/{normalized_path}")),
    }
}

fn looks_like_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_default_port(scheme: &str, port: u16) -> bool {
    matches!(
        (scheme, port),
        ("https", 443) | ("http", 80) | ("ssh", 22) | ("git", 9418)
    )
}

fn split_host_port(host_port: &str) -> Result<(&str, Option<u16>), SyncError> {
    if let Some(rest) = host_port.strip_prefix('[') {
        let close = rest.find(']').ok_or_else(|| {
            SyncError::InvalidProjectKey(format!("unclosed IPv6 bracket in `{host_port}`"))
        })?;
        let host = &host_port[..=close + 1];
        let after = &rest[close + 1..];
        if after.is_empty() {
            return Ok((host, None));
        }
        let port_str = after.strip_prefix(':').ok_or_else(|| {
            SyncError::InvalidProjectKey(format!("invalid port suffix in `{host_port}`"))
        })?;
        let port = port_str.parse::<u16>().map_err(|_| {
            SyncError::InvalidProjectKey(format!("invalid port `{port_str}` in `{host_port}`"))
        })?;
        return Ok((host, Some(port)));
    }

    if let Some((host, port_str)) = host_port.rsplit_once(':') {
        let port = port_str.parse::<u16>().map_err(|_| {
            SyncError::InvalidProjectKey(format!("invalid port `{port_str}` in `{host_port}`"))
        })?;
        Ok((host, Some(port)))
    } else {
        Ok((host_port, None))
    }
}

/// Generates an RFC 9562 UUIDv7 string using millisecond UTC timestamp + OS CSPRNG.
fn generate_uuidv7() -> String {
    let millis = Utc::now().timestamp_millis().max(0) as u64;
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);

    // 48-bit big-endian Unix timestamp in milliseconds
    bytes[0] = ((millis >> 40) & 0xff) as u8;
    bytes[1] = ((millis >> 32) & 0xff) as u8;
    bytes[2] = ((millis >> 24) & 0xff) as u8;
    bytes[3] = ((millis >> 16) & 0xff) as u8;
    bytes[4] = ((millis >> 8) & 0xff) as u8;
    bytes[5] = (millis & 0xff) as u8;

    // Version 7 (0111)
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    // RFC 4122 variant (10xx)
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let h = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

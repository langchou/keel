use crate::remote::capability_probe::{
    capability_tags_from_manifest, detect_arch, detect_hostname, detect_os,
};
use crate::remote::protocol::constant_time_eq;
use crate::store::Store;
use crate::types::{
    EngineId, LocalInboundPolicy, MeshAuditLogEntry, MeshCreateEnrollTicketRequest,
    MeshEnrollDeviceRequest, MeshEnrollTicketResult, MeshInitResult, MeshNodeRecord,
    MeshNodeTransportConfig, MeshPrebindServerSshRequest, MeshRevokeNodeRequest,
    MeshStatusSnapshot, MeshTransportMode, NodeCapabilityManifest, ProjectBindingRecord,
    SharedBotRecord, SshHostKeyPolicy, UpsertSharedBotRequest, DEFAULT_REMOTE_API_PORT,
};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const ENROLL_URI_PREFIX: &str = "keel://enroll?v=2&t=";

pub const SCOPE_READ: u32 = 1 << 0;
pub const SCOPE_INTERACT: u32 = 1 << 1;
pub const SCOPE_APPROVE: u32 = 1 << 2;
pub const SCOPE_EXEC: u32 = 1 << 3;
pub const SCOPE_TUNNEL: u32 = 1 << 4;
pub const SCOPE_REPO_SYNC: u32 = 1 << 5;
pub const SCOPE_DESKTOP_VIEW: u32 = 1 << 6;
pub const SCOPE_DESKTOP_CONTROL: u32 = 1 << 7;
pub const SCOPE_MESH_ADMIN: u32 = 1 << 8;

/// 256 distinct standard BIP-39 English words used to encode OS CSPRNG recovery phrases.
const RECOVERY_WORDLIST: [&str; 256] = [
    "abandon", "ability", "able", "about", "above", "absent", "absorb", "abstract",
    "absurd", "abuse", "access", "accident", "account", "accuse", "achieve", "acid",
    "acoustic", "acquire", "across", "act", "action", "actor", "actress", "actual",
    "adapt", "add", "addict", "address", "adjust", "admit", "adult", "advance",
    "advice", "aerobic", "affair", "afford", "afraid", "again", "age", "agent",
    "agree", "ahead", "aim", "air", "airport", "aisle", "alarm", "album",
    "alcohol", "alert", "alien", "all", "alley", "allow", "almost", "alone",
    "alpha", "already", "also", "alter", "always", "amateur", "amazing", "among",
    "amount", "amused", "analyst", "anchor", "ancient", "anger", "angle", "angry",
    "animal", "ankle", "announce", "annual", "another", "answer", "antenna", "antique",
    "anxiety", "any", "apart", "apology", "appear", "apple", "approve", "april",
    "arch", "arctic", "area", "arena", "argue", "arm", "armed", "armor",
    "army", "around", "arrange", "arrest", "arrive", "arrow", "art", "artefact",
    "artist", "artwork", "ask", "aspect", "assault", "asset", "assist", "assume",
    "asthma", "athlete", "atom", "attack", "attend", "attitude", "attract", "auction",
    "audit", "august", "aunt", "author", "auto", "autumn", "average", "avocado",
    "avoid", "awake", "aware", "away", "awesome", "awful", "awkward", "axis",
    "baby", "bachelor", "bacon", "badge", "bag", "balance", "balcony", "ball",
    "bamboo", "banana", "banner", "bar", "barely", "bargain", "barrel", "base",
    "basic", "basket", "battle", "beach", "bean", "beauty", "because", "become",
    "beef", "before", "begin", "behave", "behind", "believe", "below", "belt",
    "bench", "benefit", "best", "betray", "better", "between", "beyond", "bicycle",
    "bid", "bike", "bind", "biology", "bird", "birth", "bitter", "black",
    "blade", "blame", "blanket", "blast", "bleak", "bless", "blind", "blood",
    "blossom", "blouse", "blue", "blur", "blush", "board", "boat", "body",
    "boil", "bomb", "bone", "bonus", "book", "boost", "border", "boring",
    "borrow", "boss", "bottom", "bounce", "box", "boy", "bracket", "brain",
    "brand", "brass", "brave", "bread", "breeze", "brick", "bridge", "brief",
    "bright", "bring", "brisk", "broccoli", "broken", "bronze", "broom", "brother",
    "brown", "brush", "bubble", "buddy", "budget", "buffalo", "build", "bulb",
    "bulk", "bullet", "bundle", "bunker", "burden", "burger", "burst", "bus",
    "business", "busy", "butter", "buyer", "buzz", "cabbage", "cabin", "cable",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollTicketV2Payload {
    pub v: u8,
    pub mesh_id: String,
    pub mesh_name: String,
    pub enroller_node_id: String,
    pub token: String,
    pub target_role: String,
    pub scopes: Vec<String>,
    #[serde(default)]
    pub relay_url: Option<String>,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeEndpointMeta {
    #[serde(default)]
    os: String,
    #[serde(default)]
    arch: String,
    #[serde(default)]
    online: bool,
    #[serde(default)]
    path_kind: String,
    #[serde(default)]
    rtt_ms: Option<u32>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    bound_repos: Vec<String>,
    #[serde(default)]
    relay_url: Option<String>,
}

struct MeshIdentityRow {
    mesh_id: String,
    mesh_name: String,
    self_node_id: String,
    effective_revocation_epoch: i64,
    active_data_key_id: String,
}

/// Fill `buf` with cryptographically secure random bytes from the OS CSPRNG via `ring`.
#[allow(deprecated)]
pub fn fill_csprng(buf: &mut [u8]) -> Result<()> {
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(buf)
        .map_err(|_| anyhow!("OS CSPRNG failed to generate random bytes"))
}

fn generate_csprng_hex(num_bytes: usize) -> Result<String> {
    let mut bytes = vec![0u8; num_bytes];
    fill_csprng(&mut bytes)?;
    Ok(hex::encode(bytes))
}

fn generate_ed25519_pubkey_hex() -> Result<String> {
    let mut seed = [0u8; 32];
    fill_csprng(&mut seed)?;
    let key = iroh::SecretKey::from_bytes(&seed);
    Ok(hex::encode(key.public().as_bytes()))
}

fn generate_recovery_phrase() -> Result<Vec<String>> {
    let mut entropy = [0u8; 16];
    fill_csprng(&mut entropy)?;
    let mut words = Vec::with_capacity(12);
    for &b in &entropy[..12] {
        words.push(RECOVERY_WORDLIST[b as usize].to_string());
    }
    Ok(words)
}

fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for p in parts {
        hasher.update(p);
    }
    hex::encode(hasher.finalize())
}

pub fn normalize_node_role(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "admin" => Ok("admin"),
        "workstation" | "desktop" | "pc" => Ok("workstation"),
        "mobile" | "ios" | "android" => Ok("mobile"),
        "runner" | "headless" => Ok("runner"),
        "super_node" | "supernode" | "super-node" => Ok("super_node"),
        other => bail!("unsupported mesh node role: {other}"),
    }
}

pub fn normalize_privacy_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "direct_or_private_relay" | "direct_or_private_relay_only" | "private_relay" => {
            "direct_or_private_relay".to_string()
        }
        "lan_only" | "lan_direct_only" | "lan" => "lan_only".to_string(),
        _ => "auto".to_string(),
    }
}

pub fn normalize_scope_name(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "read" => Some("read"),
        "interact" | "chat" | "write" => Some("interact"),
        "approve" => Some("approve"),
        "exec" | "terminal" => Some("exec"),
        "tunnel" => Some("tunnel"),
        "repo_sync" | "reposync" => Some("repo_sync"),
        "desktop_view" | "desktop:view" => Some("desktop_view"),
        "desktop_control" | "desktop:control" => Some("desktop_control"),
        "mesh_admin" | "admin" => Some("mesh_admin"),
        _ => None,
    }
}

/// Hard protocol privilege ceiling: scopes that a role may NEVER receive.
pub fn forbidden_scopes_for_role(role: &str) -> &'static [&'static str] {
    match role {
        "super_node" => &["mesh_admin", "approve", "desktop_view", "desktop_control"],
        "mobile" => &["mesh_admin", "exec", "desktop_control"],
        "runner" => &["mesh_admin", "approve", "desktop_view", "desktop_control"],
        "workstation" => &["mesh_admin"],
        _ => &[],
    }
}

pub fn default_scopes_for_role(role: &str) -> Vec<String> {
    let raw: &[&str] = match role {
        "admin" => &[
            "read",
            "interact",
            "approve",
            "exec",
            "tunnel",
            "repo_sync",
            "mesh_admin",
        ],
        "workstation" => &["read", "interact", "approve", "exec", "tunnel", "repo_sync"],
        "mobile" => &["read", "interact", "approve", "tunnel"],
        "runner" => &["read", "interact", "exec", "tunnel", "repo_sync"],
        "super_node" => &["read", "interact", "tunnel", "repo_sync"],
        _ => &["read"],
    };
    raw.iter().map(|s| (*s).to_string()).collect()
}

/// Validate that `scopes` does not assert any protocol-forbidden scope for `role`.
pub fn validate_scopes_for_role(role: &str, scopes: &[String]) -> Result<()> {
    let canonical_role = normalize_node_role(role)?;
    let forbidden = forbidden_scopes_for_role(canonical_role);
    for raw in scopes {
        if let Some(norm) = normalize_scope_name(raw) {
            if forbidden.contains(&norm) {
                bail!(
                    "protocol violation: role '{}' is forbidden from holding scope '{}'",
                    canonical_role,
                    norm
                );
            }
        }
    }
    Ok(())
}

/// Sanitize and clamp `scopes` to the protocol privilege ceiling for `role`.
/// Guarantees `SuperNode` NEVER receives `mesh_admin`, `approve`, `desktop_view`, or `desktop_control`.
pub fn enforce_role_scope_ceiling(role: &str, scopes: &[String]) -> Vec<String> {
    let canonical_role = normalize_node_role(role).unwrap_or("workstation");
    let forbidden = forbidden_scopes_for_role(canonical_role);
    let mut out = Vec::new();
    for raw in scopes {
        if let Some(norm) = normalize_scope_name(raw) {
            if !forbidden.contains(&norm) && !out.iter().any(|s| s == norm) {
                out.push(norm.to_string());
            }
        }
    }
    if out.is_empty() {
        out.push("read".to_string());
    }
    out
}

pub fn scopes_to_mask(scopes: &[String]) -> u32 {
    let mut mask = 0u32;
    for raw in scopes {
        match normalize_scope_name(raw) {
            Some("read") => mask |= SCOPE_READ,
            Some("interact") => mask |= SCOPE_INTERACT,
            Some("approve") => mask |= SCOPE_APPROVE,
            Some("exec") => mask |= SCOPE_EXEC,
            Some("tunnel") => mask |= SCOPE_TUNNEL,
            Some("repo_sync") => mask |= SCOPE_REPO_SYNC,
            Some("desktop_view") => mask |= SCOPE_DESKTOP_VIEW,
            Some("desktop_control") => mask |= SCOPE_DESKTOP_CONTROL,
            Some("mesh_admin") => mask |= SCOPE_MESH_ADMIN,
            _ => {}
        }
    }
    mask
}

pub fn mask_to_scopes(mask: u32) -> Vec<String> {
    let table: &[(u32, &str)] = &[
        (SCOPE_READ, "read"),
        (SCOPE_INTERACT, "interact"),
        (SCOPE_APPROVE, "approve"),
        (SCOPE_EXEC, "exec"),
        (SCOPE_TUNNEL, "tunnel"),
        (SCOPE_REPO_SYNC, "repo_sync"),
        (SCOPE_DESKTOP_VIEW, "desktop_view"),
        (SCOPE_DESKTOP_CONTROL, "desktop_control"),
        (SCOPE_MESH_ADMIN, "mesh_admin"),
    ];
    let mut out = Vec::new();
    for &(bit, name) in table {
        if mask & bit != 0 {
            out.push(name.to_string());
        }
    }
    out
}

/// Compute a deterministic 6-digit SAS verification code bound to the enroll ticket fields.
pub fn compute_enroll_sas_code(
    mesh_id: &str,
    enroller_node_id: &str,
    token: &str,
    target_role: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"keel.mesh.v2.sas\0");
    hasher.update(mesh_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(enroller_node_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(token.as_bytes());
    hasher.update(b"\0");
    hasher.update(target_role.as_bytes());
    let digest = hasher.finalize();
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{num:06}")
}

impl EnrollTicketV2Payload {
    pub fn to_uri(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        Ok(format!("{ENROLL_URI_PREFIX}{encoded}"))
    }

    pub fn from_uri(uri: &str) -> Result<Self> {
        let trimmed = uri.trim();
        let encoded = trimmed
            .strip_prefix(ENROLL_URI_PREFIX)
            .ok_or_else(|| anyhow!("invalid enroll ticket URI (expected prefix `{ENROLL_URI_PREFIX}`)"))?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| anyhow!("invalid enroll ticket base64: {e}"))?;
        let ticket: Self = serde_json::from_slice(&bytes)
            .map_err(|e| anyhow!("invalid enroll ticket payload JSON: {e}"))?;
        if ticket.v != 2 {
            bail!("unsupported enroll ticket version v{}", ticket.v);
        }
        if ticket.mesh_id.trim().is_empty() || ticket.token.trim().is_empty() {
            bail!("enroll ticket missing meshId or token");
        }
        Ok(ticket)
    }

    pub fn sas_code(&self) -> String {
        compute_enroll_sas_code(
            &self.mesh_id,
            &self.enroller_node_id,
            &self.token,
            &self.target_role,
        )
    }
}

fn normalize_bot_handle(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let body = trimmed.trim_start_matches('@').trim();
    if body.is_empty() {
        bail!("shared bot handle cannot be empty");
    }
    Ok(format!("@{}", body.to_ascii_lowercase()))
}

fn normalize_bot_status(raw: Option<&str>) -> String {
    match raw.unwrap_or("online").trim().to_ascii_lowercase().as_str() {
        "running" => "running".to_string(),
        "idle" => "idle".to_string(),
        "paused" => "paused".to_string(),
        "offline" => "offline".to_string(),
        "error" => "error".to_string(),
        _ => "online".to_string(),
    }
}

fn normalize_policy(mut policy: LocalInboundPolicy) -> LocalInboundPolicy {
    policy.privacy_mode = normalize_privacy_mode(&policy.privacy_mode);
    policy.ephemeral_disk_budget_gb = policy.ephemeral_disk_budget_gb.min(256);
    policy.allow_tunnel_ports.retain(|&p| p > 0);
    policy.allow_tunnel_ports.sort_unstable();
    policy.allow_tunnel_ports.dedup();
    policy
}

fn normalize_platform(raw: Option<&str>, fallback_os: &str) -> String {
    match raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_os)
        .to_ascii_lowercase()
        .as_str()
    {
        "macos" | "darwin" | "mac" => "macos".to_string(),
        "windows" | "win32" | "win" => "windows".to_string(),
        "linux" => "linux".to_string(),
        "ios" | "iphone" | "ipad" => "ios".to_string(),
        "android" => "android".to_string(),
        _ => "unknown".to_string(),
    }
}

fn format_unix_ts_iso(ts: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339())
}

fn load_identity_conn(conn: &Connection) -> Result<Option<MeshIdentityRow>> {
    conn.query_row(
        r#"
        SELECT mesh_id, mesh_name, self_node_id, effective_revocation_epoch, active_data_key_id
        FROM mesh_identity
        WHERE id = 1
        "#,
        [],
        |row| {
            Ok(MeshIdentityRow {
                mesh_id: row.get(0)?,
                mesh_name: row.get(1)?,
                self_node_id: row.get(2)?,
                effective_revocation_epoch: row.get(3)?,
                active_data_key_id: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn load_inbound_policy_conn(conn: &Connection) -> Result<LocalInboundPolicy> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT policy_json FROM mesh_inbound_policy WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    match raw {
        Some(json_str) => {
            let parsed: LocalInboundPolicy =
                serde_json::from_str(&json_str).unwrap_or_else(|_| LocalInboundPolicy::default());
            Ok(normalize_policy(parsed))
        }
        None => Ok(LocalInboundPolicy::default()),
    }
}

fn save_inbound_policy_conn(conn: &Connection, policy: &LocalInboundPolicy) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    let policy_json = serde_json::to_string(policy)?;
    conn.execute(
        r#"
        INSERT INTO mesh_inbound_policy (id, policy_json, updated_at)
        VALUES (1, ?1, ?2)
        ON CONFLICT(id) DO UPDATE SET
            policy_json = excluded.policy_json,
            updated_at = excluded.updated_at
        "#,
        params![policy_json, now],
    )?;
    Ok(())
}

fn append_audit_log_conn(
    conn: &Connection,
    event_kind: &str,
    actor_node_id: Option<&str>,
    target_node_id: Option<&str>,
    scope_mask: Option<u32>,
    detail: serde_json::Value,
) -> Result<()> {
    let now_ts = chrono::Utc::now().timestamp();
    let detail_json = serde_json::to_string(&detail)?;
    conn.execute(
        r#"
        INSERT INTO mesh_audit_log
            (timestamp, event_kind, actor_node_id, target_node_id, scope_mask, detail_json)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        "#,
        params![
            now_ts,
            event_kind,
            actor_node_id,
            target_node_id,
            scope_mask.map(|m| m as i64),
            detail_json,
        ],
    )?;
    Ok(())
}

fn load_node_transports_map_conn(
    conn: &Connection,
) -> Result<HashMap<String, MeshNodeTransportConfig>> {
    let mut stmt = conn.prepare(
        r#"
        SELECT node_id, transport_mode, ssh_target, ssh_port, ssh_identity_file,
               remote_api_port, host_key_policy
        FROM mesh_node_transports
        "#,
    )?;
    let rows = stmt.query_map([], |row| {
        let node_id: String = row.get(0)?;
        let mode_raw: String = row.get(1)?;
        let ssh_target: Option<String> = row.get(2)?;
        let ssh_port: Option<i64> = row.get(3)?;
        let ssh_identity_file: Option<String> = row.get(4)?;
        let remote_api_port: i64 = row.get(5)?;
        let host_key_raw: String = row.get(6)?;
        Ok(MeshNodeTransportConfig {
            node_id,
            transport_mode: MeshTransportMode::from_str_lossy(&mode_raw),
            ssh_target,
            ssh_port: ssh_port.and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0),
            ssh_identity_file,
            remote_api_port: u16::try_from(remote_api_port)
                .ok()
                .filter(|&p| p > 0)
                .unwrap_or(DEFAULT_REMOTE_API_PORT),
            host_key_policy: SshHostKeyPolicy::from_str_lossy(&host_key_raw),
        })
    })?;

    let mut map = HashMap::new();
    for item in rows {
        let cfg = item?;
        map.insert(cfg.node_id.clone(), cfg);
    }
    Ok(map)
}

fn list_nodes_conn(
    conn: &Connection,
    self_node_id: Option<&str>,
    self_caps: Option<&NodeCapabilityManifest>,
) -> Result<Vec<MeshNodeRecord>> {
    let transports_map = load_node_transports_map_conn(conn).unwrap_or_default();
    let mut stmt = conn.prepare(
        r#"
        SELECT node_id, role, platform, display_name, granted_scopes_mask,
               last_endpoint_addr_json, last_seen_at, is_revoked, issued_at
        FROM mesh_node_certs
        ORDER BY CASE WHEN node_id = COALESCE(?1, '') THEN 0 ELSE 1 END ASC,
                 is_revoked ASC,
                 issued_at ASC
        "#,
    )?;
    let rows = stmt.query_map(params![self_node_id], |row| {
        let node_id: String = row.get(0)?;
        let role: String = row.get(1)?;
        let platform: String = row.get(2)?;
        let display_name: String = row.get(3)?;
        let mask: i64 = row.get(4)?;
        let meta_json: Option<String> = row.get(5)?;
        let last_seen_ts: Option<i64> = row.get(6)?;
        let is_revoked: i64 = row.get(7)?;
        let issued_at: i64 = row.get(8)?;
        Ok((
            node_id,
            role,
            platform,
            display_name,
            mask as u32,
            meta_json,
            last_seen_ts.unwrap_or(issued_at),
            is_revoked != 0,
        ))
    })?;

    let mut out = Vec::new();
    for item in rows {
        let (node_id, role, platform, display_name, mask, meta_json, last_seen_ts, is_revoked) =
            item?;
        let is_self = self_node_id.is_some_and(|s| s == node_id);
        let raw_scopes = mask_to_scopes(mask);
        // Defense-in-depth: always enforce protocol role ceiling on read too.
        let scopes = enforce_role_scope_ceiling(&role, &raw_scopes);
        let meta: NodeEndpointMeta = meta_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();

        let (os, arch, online, path_kind, rtt_ms, capabilities, bound_repos) =
            if is_self {
                if let Some(caps) = self_caps {
                    (
                        caps.os.clone(),
                        caps.arch.clone(),
                        !is_revoked,
                        if is_revoked {
                            "offline".to_string()
                        } else {
                            "local".to_string()
                        },
                        if is_revoked { None } else { Some(0) },
                        capability_tags_from_manifest(caps),
                        caps.bound_repos.clone(),
                    )
                } else {
                    (
                        if meta.os.is_empty() {
                            detect_os().to_string()
                        } else {
                            meta.os
                        },
                        if meta.arch.is_empty() {
                            detect_arch().to_string()
                        } else {
                            meta.arch
                        },
                        !is_revoked,
                        if is_revoked {
                            "offline".to_string()
                        } else {
                            "local".to_string()
                        },
                        if is_revoked { None } else { Some(0) },
                        meta.capabilities,
                        meta.bound_repos,
                    )
                }
            } else {
                let online = !is_revoked && meta.online;
                let path_kind = if is_revoked || !online {
                    "offline".to_string()
                } else if meta.path_kind.is_empty() {
                    "lan_direct".to_string()
                } else {
                    meta.path_kind
                };
                let os = if meta.os.is_empty() {
                    platform.clone()
                } else {
                    meta.os
                };
                let arch = if meta.arch.is_empty() {
                    "unknown".to_string()
                } else {
                    meta.arch
                };
                (
                    os,
                    arch,
                    online,
                    path_kind,
                    if online { meta.rtt_ms } else { None },
                    meta.capabilities,
                    meta.bound_repos,
                )
            };

        let transport = transports_map.get(&node_id);
        let transport_mode = if is_self {
            None
        } else {
            Some(
                transport
                    .map(|t| t.transport_mode)
                    .unwrap_or(MeshTransportMode::P2p),
            )
        };

        out.push(MeshNodeRecord {
            node_id,
            display_name,
            role,
            platform,
            os,
            arch,
            online,
            path_kind,
            rtt_ms,
            scopes,
            capabilities,
            bound_repos,
            is_self,
            is_revoked,
            last_seen_at: format_unix_ts_iso(last_seen_ts),
            transport_mode,
            ssh_target: transport.and_then(|t| t.ssh_target.clone()),
            ssh_port: transport.and_then(|t| t.ssh_port),
            ssh_identity_file: transport.and_then(|t| t.ssh_identity_file.clone()),
            remote_api_port: transport.map(|t| t.remote_api_port),
            host_key_policy: transport.map(|t| t.host_key_policy),
            transport_diag_code: None,
            transport_warning: None,
        });
    }
    Ok(out)
}

fn row_to_shared_bot(row: &Row<'_>) -> rusqlite::Result<SharedBotRecord> {
    let is_supervisor_col: i64 = row.get(16).unwrap_or(0);
    Ok(SharedBotRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        handle: row.get(2)?,
        description: row.get(3)?,
        host_node_id: row.get(4)?,
        host_node_name: row.get(5)?,
        engine: row.get(6)?,
        model_id: row.get(7)?,
        effort: row.get(8)?,
        schedule_cron: row.get(9)?,
        status: row.get(10)?,
        scope_summary: row.get(11)?,
        thread_id: row.get(12)?,
        last_run_at: row.get(13)?,
        last_summary: row.get(14)?,
        is_native: false,
        is_supervisor: is_supervisor_col != 0,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
    })
}

fn stream_json_has_messages(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "[]" || trimmed == "null" {
        return false;
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Array(items)) => !items.is_empty(),
        Ok(serde_json::Value::Null) => false,
        // Conservatively treat any non-empty or non-array legacy payload as containing messages
        // so migration archives rather than permanently deleting user history.
        Ok(_) | Err(_) => true,
    }
}

impl Store {
    /* ── Personal Mesh Identity, Governance & Inbound Policy ── */

    pub fn get_inbound_policy(&self) -> Result<LocalInboundPolicy> {
        let conn = self.read_conn()?;
        load_inbound_policy_conn(&conn)
    }

    pub fn update_inbound_policy(&self, policy: LocalInboundPolicy) -> Result<LocalInboundPolicy> {
        let normalized = normalize_policy(policy);
        let conn = self.lock_conn()?;
        let actor = load_identity_conn(&conn)?.map(|id| id.self_node_id);
        save_inbound_policy_conn(&conn, &normalized)?;
        append_audit_log_conn(
            &conn,
            "inbound_policy_updated",
            actor.as_deref(),
            None,
            None,
            serde_json::to_value(&normalized)?,
        )?;
        Ok(normalized)
    }

    pub fn get_mesh_status(
        &self,
        self_caps: NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshStatusSnapshot> {
        let conn = self.read_conn()?;
        Self::build_mesh_status_conn(&conn, self_caps, relay_url)
    }

    fn build_mesh_status_conn(
        conn: &Connection,
        self_caps: NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshStatusSnapshot> {
        let policy = load_inbound_policy_conn(conn)?;
        let identity = load_identity_conn(conn)?;
        match identity {
            Some(ident) => {
                let nodes = list_nodes_conn(conn, Some(&ident.self_node_id), Some(&self_caps))?;
                let self_role = nodes
                    .iter()
                    .find(|n| n.is_self)
                    .map(|n| n.role.clone())
                    .unwrap_or_else(|| "admin".to_string());
                let online_count = nodes.iter().filter(|n| n.online && !n.is_revoked).count();
                let total_count = nodes.len();
                Ok(MeshStatusSnapshot {
                    initialized: true,
                    mesh_id: Some(ident.mesh_id),
                    mesh_name: ident.mesh_name,
                    self_node_id: Some(ident.self_node_id),
                    self_role,
                    privacy_mode: policy.privacy_mode.clone(),
                    relay_url,
                    online_count,
                    total_count,
                    nodes,
                    self_capabilities: self_caps,
                    inbound_policy: policy,
                })
            }
            None => Ok(MeshStatusSnapshot {
                initialized: false,
                mesh_id: None,
                mesh_name: String::new(),
                self_node_id: None,
                self_role: "workstation".to_string(),
                privacy_mode: policy.privacy_mode.clone(),
                relay_url,
                online_count: 0,
                total_count: 0,
                nodes: Vec::new(),
                self_capabilities: self_caps,
                inbound_policy: policy,
            }),
        }
    }

    /// Idempotently initialize this node's Personal Mesh root identity, self cert,
    /// initial key rotation record, and default safe `LocalInboundPolicy`.
    ///
    /// On first initialization, returns the newly generated 12-word recovery phrase.
    /// On subsequent calls (already initialized), preserves the existing identity without
    /// regenerating keys and returns an empty `recovery_phrase`.
    pub fn init_mesh_identity(
        &self,
        mesh_name: Option<String>,
        self_caps: NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshInitResult> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now();
        let now_iso = now.to_rfc3339();
        let now_ts = now.timestamp();

        if let Some(existing) = load_identity_conn(&conn)? {
            if let Some(new_name) = mesh_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != existing.mesh_name)
            {
                conn.execute(
                    "UPDATE mesh_identity SET mesh_name = ?1, updated_at = ?2 WHERE id = 1",
                    params![new_name, now_iso],
                )?;
            }
            // Ensure safe default inbound policy row exists
            let has_policy: Option<i64> = conn
                .query_row(
                    "SELECT id FROM mesh_inbound_policy WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if has_policy.is_none() {
                save_inbound_policy_conn(&conn, &LocalInboundPolicy::default())?;
            }
            let status = Self::build_mesh_status_conn(&conn, self_caps, relay_url)?;
            return Ok(MeshInitResult {
                status,
                recovery_phrase: Vec::new(),
            });
        }

        let resolved_mesh_name = mesh_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}'s Mesh", self_caps.hostname));

        // Full 256-bit OS CSPRNG identities
        let mesh_id = generate_ed25519_pubkey_hex()?;
        let root_recovery_pubkey = generate_csprng_hex(32)?;
        let self_node_id = generate_ed25519_pubkey_hex()?;
        let self_enc_pubkey = generate_csprng_hex(32)?;
        let active_data_key_id = generate_csprng_hex(16)?;
        let recovery_phrase = generate_recovery_phrase()?;

        let self_scopes = default_scopes_for_role("admin");
        let self_scopes_mask = scopes_to_mask(&self_scopes);
        let expires_at = now_ts + 90 * 86_400;

        let cert_bundle_blob = serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "meshId": mesh_id,
            "nodeId": self_node_id,
            "encPubkey": self_enc_pubkey,
            "rootRecoveryPubkey": root_recovery_pubkey,
            "issuer": "root",
            "role": "admin",
            "platform": self_caps.os,
            "displayName": self_caps.hostname,
            "grantedScopes": self_scopes,
            "issuedAt": now_ts,
            "expiresAt": expires_at,
            "epoch": 1,
        }))?;

        let endpoint_meta_json = serde_json::to_string(&NodeEndpointMeta {
            os: self_caps.os.clone(),
            arch: self_caps.arch.clone(),
            online: true,
            path_kind: "local".to_string(),
            rtt_ms: Some(0),
            capabilities: capability_tags_from_manifest(&self_caps),
            bound_repos: self_caps.bound_repos.clone(),
            relay_url: relay_url.clone(),
        })?;

        let krot_blob = serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "meshId": mesh_id,
            "revocationEpoch": 1,
            "dataKeyId": active_data_key_id,
            "issuedAt": now_ts,
            "issuer": "root",
            "recipients": [self_node_id, "root_recovery"],
        }))?;
        let krot_hash = sha256_hex(&[b"keel.mesh.v2.key_rotation\0", &krot_blob]);

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        tx.execute(
            r#"
            INSERT INTO mesh_identity (
                id, mesh_id, mesh_name, root_recovery_pubkey, self_node_id, self_enc_pubkey,
                self_cert_bundle_blob, effective_revocation_epoch, active_data_key_id,
                last_revocation_sync_at, created_at, updated_at
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10)
            "#,
            params![
                mesh_id,
                resolved_mesh_name,
                root_recovery_pubkey,
                self_node_id,
                self_enc_pubkey,
                cert_bundle_blob,
                active_data_key_id,
                now_ts,
                now_iso,
                now_iso,
            ],
        )?;

        tx.execute(
            r#"
            INSERT INTO mesh_node_certs (
                node_id, mesh_id, enc_pubkey, role, platform, display_name,
                granted_scopes_mask, issuer_node_id, issued_at, expires_at,
                cert_epoch, cert_bundle_blob, last_endpoint_addr_json, last_seen_at, is_revoked
            ) VALUES (?1, ?2, ?3, 'admin', ?4, ?5, ?6, NULL, ?7, ?8, 1, ?9, ?10, ?11, 0)
            "#,
            params![
                self_node_id,
                mesh_id,
                self_enc_pubkey,
                self_caps.os,
                self_caps.hostname,
                self_scopes_mask as i64,
                now_ts,
                expires_at,
                cert_bundle_blob,
                endpoint_meta_json,
                now_ts,
            ],
        )?;

        tx.execute(
            r#"
            INSERT INTO mesh_key_rotations (
                bundle_hash, mesh_id, revocation_epoch, data_key_id, issued_at, bundle_blob
            ) VALUES (?1, ?2, 1, ?3, ?4, ?5)
            "#,
            params![krot_hash, mesh_id, active_data_key_id, now_ts, krot_blob],
        )?;

        let has_policy: Option<i64> = tx
            .query_row(
                "SELECT id FROM mesh_inbound_policy WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if has_policy.is_none() {
            save_inbound_policy_conn(&tx, &LocalInboundPolicy::default())?;
        }

        append_audit_log_conn(
            &tx,
            "mesh_initialized",
            Some(&self_node_id),
            Some(&self_node_id),
            Some(self_scopes_mask),
            serde_json::json!({
                "meshId": mesh_id,
                "meshName": resolved_mesh_name,
                "role": "admin",
            }),
        )?;

        tx.commit()?;

        let status = Self::build_mesh_status_conn(&conn, self_caps, relay_url)?;
        Ok(MeshInitResult {
            status,
            recovery_phrase,
        })
    }

    pub fn create_enroll_ticket(
        &self,
        req: Option<MeshCreateEnrollTicketRequest>,
    ) -> Result<MeshEnrollTicketResult> {
        let req = req.unwrap_or_default();
        let conn = self.lock_conn()?;
        let ident = load_identity_conn(&conn)?
            .ok_or_else(|| anyhow!("personal mesh identity not initialized"))?;

        let target_role = normalize_node_role(
            req.target_role
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("workstation"),
        )?;

        let requested_scopes = req
            .scopes
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_scopes_for_role(target_role));

        // Enforce protocol privilege ceiling: SuperNode NEVER receives mesh_admin, approve, desktop_view, desktop_control.
        let effective_scopes = enforce_role_scope_ceiling(target_role, &requested_scopes);
        let scopes_mask = scopes_to_mask(&effective_scopes);

        let ttl_secs = req.ttl_secs.unwrap_or(300).clamp(30, 600) as i64;
        let now = chrono::Utc::now();
        let expires_ts = now.timestamp() + ttl_secs;
        let expires_iso = format_unix_ts_iso(expires_ts);

        let mut token_raw = [0u8; 32];
        fill_csprng(&mut token_raw)?;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token_raw);
        let token_hash = sha256_hex(&[b"keel.mesh.v2.enroll-token\0", token.as_bytes()]);

        let payload = EnrollTicketV2Payload {
            v: 2,
            mesh_id: ident.mesh_id.clone(),
            mesh_name: ident.mesh_name.clone(),
            enroller_node_id: ident.self_node_id.clone(),
            token,
            target_role: target_role.to_string(),
            scopes: effective_scopes.clone(),
            relay_url: req
                .relay_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            expires_at: expires_ts,
        };

        let sas_code = payload.sas_code();
        let ticket_uri = payload.to_uri()?;

        conn.execute(
            r#"
            INSERT INTO mesh_enroll_tickets (
                token_hash, mesh_id, target_role, scopes_mask, sas_code, relay_url,
                expires_at, created_at, consumed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)
            "#,
            params![
                token_hash,
                ident.mesh_id,
                target_role,
                scopes_mask as i64,
                sas_code,
                payload.relay_url,
                expires_ts,
                now.to_rfc3339(),
            ],
        )?;

        append_audit_log_conn(
            &conn,
            "enroll_ticket_created",
            Some(&ident.self_node_id),
            None,
            Some(scopes_mask),
            serde_json::json!({
                "targetRole": target_role,
                "scopes": effective_scopes,
                "expiresAt": expires_iso,
            }),
        )?;

        Ok(MeshEnrollTicketResult {
            ticket_uri,
            sas_code,
            expires_at: expires_iso,
            target_role: target_role.to_string(),
        })
    }

    pub fn enroll_device(
        &self,
        req: MeshEnrollDeviceRequest,
        self_caps: NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshStatusSnapshot> {
        let ticket = EnrollTicketV2Payload::from_uri(&req.ticket_uri)?;
        let now = chrono::Utc::now();
        let now_ts = now.timestamp();
        let now_iso = now.to_rfc3339();

        if now_ts > ticket.expires_at {
            bail!("enroll ticket expired at {}", format_unix_ts_iso(ticket.expires_at));
        }

        let target_role = normalize_node_role(&ticket.target_role)?;
        // Protocol rule enforcement: reject tampered tickets that assert forbidden scopes for SuperNode / Mobile / etc.
        validate_scopes_for_role(target_role, &ticket.scopes)?;
        let granted_scopes = enforce_role_scope_ceiling(target_role, &ticket.scopes);
        let granted_scopes_mask = scopes_to_mask(&granted_scopes);

        // Verify deterministic 6-digit SAS code when supplied
        let expected_sas = ticket.sas_code();
        if let Some(provided_sas) = req.sas_code.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            let clean_provided: String = provided_sas
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            if !constant_time_eq(&clean_provided, &expected_sas) {
                bail!("SAS verification code mismatch");
            }
        }

        let cert_ttl_days: i64 = match target_role {
            "runner" | "super_node" => 30,
            _ => 90,
        };
        let cert_expires_at = now_ts + cert_ttl_days * 86_400;

        let mut conn = self.lock_conn()?;
        let existing_ident = load_identity_conn(&conn)?;
        let token_hash = sha256_hex(&[b"keel.mesh.v2.enroll-token\0", ticket.token.as_bytes()]);

        match existing_ident {
            Some(ident) => {
                if ident.mesh_id != ticket.mesh_id {
                    bail!(
                        "this node already belongs to mesh '{}' and cannot enroll into '{}'",
                        ident.mesh_id,
                        ticket.mesh_id
                    );
                }

                // Single-use ticket check if ticket was minted by this node
                let ticket_row: Option<(Option<String>, i64)> = conn
                    .query_row(
                        "SELECT consumed_at, expires_at FROM mesh_enroll_tickets WHERE token_hash = ?1",
                        params![token_hash],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;

                if let Some((consumed_at, stored_expires)) = ticket_row {
                    if consumed_at.is_some() {
                        bail!("enroll ticket has already been consumed");
                    }
                    if now_ts > stored_expires {
                        bail!("enroll ticket has expired");
                    }
                }

                let enrolled_node_id = generate_ed25519_pubkey_hex()?;
                let enrolled_enc_pubkey = generate_csprng_hex(32)?;
                let platform = normalize_platform(req.platform.as_deref(), &self_caps.os);
                let display_name = req
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{target_role}-{}", &enrolled_node_id[..6]));

                let cert_blob = serde_json::to_vec(&serde_json::json!({
                    "version": 2,
                    "meshId": ident.mesh_id,
                    "nodeId": enrolled_node_id,
                    "encPubkey": enrolled_enc_pubkey,
                    "issuer": { "kind": "delegated_admin", "issuerNodeId": ident.self_node_id },
                    "role": target_role,
                    "platform": platform,
                    "displayName": display_name,
                    "grantedScopes": granted_scopes,
                    "issuedAt": now_ts,
                    "expiresAt": cert_expires_at,
                    "epoch": ident.effective_revocation_epoch,
                }))?;

                let default_arch = match platform.as_str() {
                    "macos" | "ios" | "android" => "arm64",
                    "windows" => "x86_64",
                    _ => detect_arch(),
                };
                let endpoint_meta_json = serde_json::to_string(&NodeEndpointMeta {
                    os: platform.clone(),
                    arch: default_arch.to_string(),
                    online: true,
                    path_kind: if ticket.relay_url.is_some() {
                        "private_relay".to_string()
                    } else {
                        "lan_direct".to_string()
                    },
                    rtt_ms: Some(12),
                    capabilities: vec![
                        format!("os:{platform}"),
                        format!("arch:{default_arch}"),
                    ],
                    bound_repos: Vec::new(),
                    relay_url: ticket.relay_url.clone(),
                })?;

                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

                tx.execute(
                    "UPDATE mesh_enroll_tickets SET consumed_at = ?1 WHERE token_hash = ?2",
                    params![now_iso, token_hash],
                )?;

                tx.execute(
                    r#"
                    INSERT INTO mesh_node_certs (
                        node_id, mesh_id, enc_pubkey, role, platform, display_name,
                        granted_scopes_mask, issuer_node_id, issued_at, expires_at,
                        cert_epoch, cert_bundle_blob, last_endpoint_addr_json, last_seen_at, is_revoked
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0)
                    "#,
                    params![
                        enrolled_node_id,
                        ident.mesh_id,
                        enrolled_enc_pubkey,
                        target_role,
                        platform,
                        display_name,
                        granted_scopes_mask as i64,
                        ident.self_node_id,
                        now_ts,
                        cert_expires_at,
                        ident.effective_revocation_epoch,
                        cert_blob,
                        endpoint_meta_json,
                        now_ts,
                    ],
                )?;

                append_audit_log_conn(
                    &tx,
                    "device_enrolled",
                    Some(&ident.self_node_id),
                    Some(&enrolled_node_id),
                    Some(granted_scopes_mask),
                    serde_json::json!({
                        "displayName": display_name,
                        "role": target_role,
                        "platform": platform,
                        "sasVerified": req.sas_code.is_some(),
                        "scopes": granted_scopes,
                    }),
                )?;

                tx.commit()?;
            }
            None => {
                // Joiner-side flow: fresh node joins an existing mesh via enroll ticket URI.
                let self_node_id = generate_ed25519_pubkey_hex()?;
                let self_enc_pubkey = generate_csprng_hex(32)?;
                let root_recovery_pubkey = generate_csprng_hex(32)?;
                let active_data_key_id = generate_csprng_hex(16)?;
                let platform = normalize_platform(req.platform.as_deref(), &self_caps.os);
                let display_name = req
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| self_caps.hostname.clone());

                let self_cert_blob = serde_json::to_vec(&serde_json::json!({
                    "version": 2,
                    "meshId": ticket.mesh_id,
                    "nodeId": self_node_id,
                    "encPubkey": self_enc_pubkey,
                    "issuer": { "kind": "delegated_admin", "issuerNodeId": ticket.enroller_node_id },
                    "role": target_role,
                    "platform": platform,
                    "displayName": display_name,
                    "grantedScopes": granted_scopes,
                    "issuedAt": now_ts,
                    "expiresAt": cert_expires_at,
                    "epoch": 1,
                }))?;

                let self_meta_json = serde_json::to_string(&NodeEndpointMeta {
                    os: self_caps.os.clone(),
                    arch: self_caps.arch.clone(),
                    online: true,
                    path_kind: "local".to_string(),
                    rtt_ms: Some(0),
                    capabilities: capability_tags_from_manifest(&self_caps),
                    bound_repos: self_caps.bound_repos.clone(),
                    relay_url: ticket.relay_url.clone().or_else(|| relay_url.clone()),
                })?;

                let enroller_scopes = default_scopes_for_role("admin");
                let enroller_mask = scopes_to_mask(&enroller_scopes);
                let enroller_enc = generate_csprng_hex(32)?;
                let enroller_cert_blob = serde_json::to_vec(&serde_json::json!({
                    "version": 2,
                    "meshId": ticket.mesh_id,
                    "nodeId": ticket.enroller_node_id,
                    "issuer": "root",
                    "role": "admin",
                    "grantedScopes": enroller_scopes,
                    "issuedAt": now_ts,
                    "expiresAt": now_ts + 90 * 86_400,
                    "epoch": 1,
                }))?;
                let enroller_meta_json = serde_json::to_string(&NodeEndpointMeta {
                    os: "unknown".to_string(),
                    arch: "unknown".to_string(),
                    online: true,
                    path_kind: if ticket.relay_url.is_some() {
                        "private_relay".to_string()
                    } else {
                        "wan_direct".to_string()
                    },
                    rtt_ms: Some(18),
                    capabilities: Vec::new(),
                    bound_repos: Vec::new(),
                    relay_url: ticket.relay_url.clone(),
                })?;

                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

                tx.execute(
                    r#"
                    INSERT INTO mesh_identity (
                        id, mesh_id, mesh_name, root_recovery_pubkey, self_node_id, self_enc_pubkey,
                        self_cert_bundle_blob, effective_revocation_epoch, active_data_key_id,
                        last_revocation_sync_at, created_at, updated_at
                    ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10)
                    "#,
                    params![
                        ticket.mesh_id,
                        ticket.mesh_name,
                        root_recovery_pubkey,
                        self_node_id,
                        self_enc_pubkey,
                        self_cert_blob,
                        active_data_key_id,
                        now_ts,
                        now_iso,
                        now_iso,
                    ],
                )?;

                tx.execute(
                    r#"
                    INSERT INTO mesh_node_certs (
                        node_id, mesh_id, enc_pubkey, role, platform, display_name,
                        granted_scopes_mask, issuer_node_id, issued_at, expires_at,
                        cert_epoch, cert_bundle_blob, last_endpoint_addr_json, last_seen_at, is_revoked
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?12, ?13, 0)
                    "#,
                    params![
                        self_node_id,
                        ticket.mesh_id,
                        self_enc_pubkey,
                        target_role,
                        platform,
                        display_name,
                        granted_scopes_mask as i64,
                        ticket.enroller_node_id,
                        now_ts,
                        cert_expires_at,
                        self_cert_blob,
                        self_meta_json,
                        now_ts,
                    ],
                )?;

                if ticket.enroller_node_id != self_node_id {
                    tx.execute(
                        r#"
                        INSERT OR IGNORE INTO mesh_node_certs (
                            node_id, mesh_id, enc_pubkey, role, platform, display_name,
                            granted_scopes_mask, issuer_node_id, issued_at, expires_at,
                            cert_epoch, cert_bundle_blob, last_endpoint_addr_json, last_seen_at, is_revoked
                        ) VALUES (?1, ?2, ?3, 'admin', 'unknown', ?4, ?5, NULL, ?6, ?7, 1, ?8, ?9, ?10, 0)
                        "#,
                        params![
                            ticket.enroller_node_id,
                            ticket.mesh_id,
                            enroller_enc,
                            format!("{} Admin", ticket.mesh_name),
                            enroller_mask as i64,
                            now_ts,
                            now_ts + 90 * 86_400,
                            enroller_cert_blob,
                            enroller_meta_json,
                            now_ts,
                        ],
                    )?;
                }

                let has_policy: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM mesh_inbound_policy WHERE id = 1",
                        [],
                        |row| row.get(0),
                    )
                    .optional()?;
                if has_policy.is_none() {
                    save_inbound_policy_conn(&tx, &LocalInboundPolicy::default())?;
                }

                append_audit_log_conn(
                    &tx,
                    "joined_mesh",
                    Some(&self_node_id),
                    Some(&ticket.enroller_node_id),
                    Some(granted_scopes_mask),
                    serde_json::json!({
                        "meshId": ticket.mesh_id,
                        "meshName": ticket.mesh_name,
                        "role": target_role,
                        "sasVerified": req.sas_code.is_some(),
                    }),
                )?;

                tx.commit()?;
            }
        }

        let effective_relay = ticket.relay_url.or(relay_url);
        Self::build_mesh_status_conn(&conn, self_caps, effective_relay)
    }

    pub fn list_mesh_nodes(
        &self,
        self_caps: Option<&NodeCapabilityManifest>,
    ) -> Result<Vec<MeshNodeRecord>> {
        let conn = self.read_conn()?;
        let self_node_id = load_identity_conn(&conn)?.map(|i| i.self_node_id);
        list_nodes_conn(&conn, self_node_id.as_deref(), self_caps)
    }

    pub fn revoke_mesh_node(
        &self,
        req: MeshRevokeNodeRequest,
        self_caps: NodeCapabilityManifest,
        relay_url: Option<String>,
    ) -> Result<MeshStatusSnapshot> {
        let target_node_id = req.node_id.trim();
        if target_node_id.is_empty() {
            bail!("nodeId cannot be empty");
        }
        let reason = req
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("retired")
            .to_string();
        let cascade = req.cascade.unwrap_or(true);

        let mut conn = self.lock_conn()?;
        let ident = load_identity_conn(&conn)?
            .ok_or_else(|| anyhow!("personal mesh identity not initialized"))?;

        if target_node_id == ident.self_node_id {
            bail!("cannot revoke local self node");
        }

        let target_info: Option<(i64, i64)> = conn
            .query_row(
                "SELECT granted_scopes_mask, expires_at FROM mesh_node_certs WHERE node_id = ?1",
                params![target_node_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        let (target_scopes_mask, target_expires_at) =
            target_info.ok_or_else(|| anyhow!("mesh node not found: {target_node_id}"))?;

        let now = chrono::Utc::now();
        let now_ts = now.timestamp();
        let now_iso = now.to_rfc3339();
        let next_epoch = ident.effective_revocation_epoch + 1;
        let new_data_key_id = generate_csprng_hex(16)?;

        let rev_bundle_blob = serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "meshId": ident.mesh_id,
            "revocationEpoch": next_epoch,
            "targetNodeId": target_node_id,
            "targetCertExpiresAt": target_expires_at,
            "revokedAt": now_ts,
            "reason": reason,
            "cascadeIssuedCerts": cascade,
            "issuerNodeId": ident.self_node_id,
        }))?;
        let record_hash = sha256_hex(&[b"keel.mesh.v2.revocation\0", &rev_bundle_blob]);

        let krot_blob = serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "meshId": ident.mesh_id,
            "revocationEpoch": next_epoch,
            "dataKeyId": new_data_key_id,
            "issuedAt": now_ts,
            "issuerNodeId": ident.self_node_id,
            "excludedNodeId": target_node_id,
        }))?;
        let krot_hash = sha256_hex(&[b"keel.mesh.v2.key_rotation\0", &krot_blob]);

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // Find cascaded leaf certs issued by target before updating them
        let mut cascaded_ids: Vec<String> = Vec::new();
        if cascade {
            let mut stmt = tx.prepare(
                "SELECT node_id FROM mesh_node_certs WHERE issuer_node_id = ?1 AND is_revoked = 0",
            )?;
            let rows = stmt.query_map(params![target_node_id], |r| r.get::<_, String>(0))?;
            for r in rows {
                let nid = r?;
                if nid != ident.self_node_id {
                    cascaded_ids.push(nid);
                }
            }
        }

        tx.execute(
            r#"
            INSERT OR IGNORE INTO mesh_revocations (
                record_hash, mesh_id, revocation_epoch, target_node_id,
                target_cert_expires_at, revoked_at, reason, cascade_issued_certs,
                issuer_node_id, bundle_blob
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            "#,
            params![
                record_hash,
                ident.mesh_id,
                next_epoch,
                target_node_id,
                target_expires_at,
                now_ts,
                reason,
                if cascade { 1i64 } else { 0i64 },
                ident.self_node_id,
                rev_bundle_blob,
            ],
        )?;

        tx.execute(
            "UPDATE mesh_node_certs SET is_revoked = 1 WHERE node_id = ?1",
            params![target_node_id],
        )?;

        for leaf_id in &cascaded_ids {
            tx.execute(
                "UPDATE mesh_node_certs SET is_revoked = 1 WHERE node_id = ?1",
                params![leaf_id],
            )?;
        }

        tx.execute(
            r#"
            UPDATE mesh_identity
            SET effective_revocation_epoch = ?1,
                active_data_key_id = ?2,
                last_revocation_sync_at = ?3,
                updated_at = ?4
            WHERE id = 1
            "#,
            params![next_epoch, new_data_key_id, now_ts, now_iso],
        )?;

        tx.execute(
            r#"
            INSERT OR IGNORE INTO mesh_key_rotations (
                bundle_hash, mesh_id, revocation_epoch, data_key_id, issued_at, bundle_blob
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![krot_hash, ident.mesh_id, next_epoch, new_data_key_id, now_ts, krot_blob],
        )?;

        append_audit_log_conn(
            &tx,
            "node_revoked",
            Some(&ident.self_node_id),
            Some(target_node_id),
            Some(target_scopes_mask as u32),
            serde_json::json!({
                "reason": reason,
                "cascade": cascade,
                "revocationEpoch": next_epoch,
                "recordHash": record_hash,
                "cascadedNodeIds": cascaded_ids,
                "previousDataKeyId": ident.active_data_key_id,
                "newDataKeyId": new_data_key_id,
            }),
        )?;

        tx.commit()?;

        Self::build_mesh_status_conn(&conn, self_caps, relay_url)
    }

    pub fn list_mesh_audit_log(&self, limit: usize) -> Result<Vec<MeshAuditLogEntry>> {
        let conn = self.read_conn()?;
        let cap = limit.clamp(1, 500) as i64;
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT id, timestamp, event_kind, actor_node_id, target_node_id, scope_mask, detail_json
            FROM mesh_audit_log
            ORDER BY id DESC
            LIMIT ?1
            "#,
        )?;
        let rows = stmt.query_map(params![cap], |row| {
            Ok(MeshAuditLogEntry {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                event_kind: row.get(2)?,
                actor_node_id: row.get(3)?,
                target_node_id: row.get(4)?,
                scope_mask: row.get(5)?,
                detail_json: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /* ── Project Catalog & Local Bindings ── */

    pub fn upsert_project_binding(
        &self,
        project_key: &str,
        display_name: &str,
        local_repo_id: Option<&str>,
        local_path: Option<&str>,
        binding_role: &str,
    ) -> Result<ProjectBindingRecord> {
        let key = project_key.trim();
        if key.is_empty() {
            bail!("project_key cannot be empty");
        }
        let role = match binding_role.trim().to_ascii_lowercase().as_str() {
            "primary" => "primary",
            "ephemeral_borrowed" => "ephemeral_borrowed",
            "metadata_only" => "metadata_only",
            other => bail!("invalid project binding role: {other}"),
        };
        let now = chrono::Utc::now().to_rfc3339();
        let name = if display_name.trim().is_empty() {
            key
        } else {
            display_name.trim()
        };
        let short = name
            .chars()
            .next()
            .unwrap_or('P')
            .to_uppercase()
            .to_string();

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        tx.execute(
            r#"
            INSERT INTO project_catalog (
                project_key, display_name, short, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(project_key) DO UPDATE SET
                display_name = excluded.display_name,
                updated_at = excluded.updated_at
            "#,
            params![key, name, short, now, now],
        )?;

        tx.execute(
            r#"
            INSERT INTO project_bindings (
                project_key, local_repo_id, local_path, binding_role,
                last_accessed_at, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(project_key) DO UPDATE SET
                local_repo_id = excluded.local_repo_id,
                local_path = excluded.local_path,
                binding_role = excluded.binding_role,
                last_accessed_at = excluded.last_accessed_at,
                updated_at = excluded.updated_at
            "#,
            params![key, local_repo_id, local_path, role, now, now, now],
        )?;

        tx.commit()?;

        Ok(ProjectBindingRecord {
            project_key: key.to_string(),
            local_repo_id: local_repo_id.map(str::to_string),
            local_path: local_path.map(str::to_string),
            binding_role: role.to_string(),
            preferred_remote: "origin".to_string(),
            disk_quota_bytes: None,
            estimated_disk_bytes: 0,
            last_accessed_at: now,
        })
    }

    pub fn list_project_bindings(&self) -> Result<Vec<ProjectBindingRecord>> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT project_key, local_repo_id, local_path, binding_role, preferred_remote,
                   disk_quota_bytes, estimated_disk_bytes, last_accessed_at
            FROM project_bindings
            ORDER BY last_accessed_at DESC, project_key ASC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ProjectBindingRecord {
                project_key: row.get(0)?,
                local_repo_id: row.get(1)?,
                local_path: row.get(2)?,
                binding_role: row.get(3)?,
                preferred_remote: row.get(4)?,
                disk_quota_bytes: row.get(5)?,
                estimated_disk_bytes: row.get(6)?,
                last_accessed_at: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /* ── Mesh-Native Shared BOTs CRUD & Legacy Native Bot Retirement ── */

    /// Idempotent one-time startup migration retiring the built-in native `@keel` companion Bot:
    /// 1. Ensures `thread_flags` exists before any archive writes on fresh/never-exported DBs.
    /// 2. Deletes ONLY `shared_bots` rows matching `id = 'keel-native-mascot' OR COALESCE(is_native, 0) != 0`
    ///    (never matching by `handle = '@keel'`, protecting user-created custom `@keel` Bots).
    /// 3. For threads owned by the removed native Bot (skipping handle lookup whenever a surviving
    ///    custom `is_native = 0` Bot owns that handle):
    ///    - Empty shell threads (no rows in `thread_messages` and empty `stream_json`) are physically deleted.
    ///    - Non-empty historical threads have `thread_source` and `delegated_agent_handle` cleared and
    ///      are silently archived (`thread_flags.archived = 1`) without mutating `threads.updated_at`.
    /// 4. Drops retired `mascot_insight_cache` and `mascot_adaptation_history` tables.
    /// 5. Leaves historical `bot_todos` / `bot_todo_activities` intact and readable.
    pub(crate) fn prune_native_keel_bot_once(&self) -> Result<()> {
        const MIGRATION_KEY: &str = "pruned_native_keel_bot_v1";

        let mut conn = self.lock_conn()?;
        let already: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![MIGRATION_KEY],
                |row| row.get(0),
            )
            .optional()?;
        if already.as_deref() == Some("1") {
            return Ok(());
        }

        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .context("begin immediate prune_native_keel_bot_once tx")?;

        let already_in_tx: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params![MIGRATION_KEY],
                |row| row.get(0),
            )
            .optional()?;
        if already_in_tx.as_deref() == Some("1") {
            return Ok(());
        }

        // 1. Ensure `thread_flags` exists before archiving any non-empty native chat threads.
        tx.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS thread_flags (
                thread_id TEXT PRIMARY KEY,
                pinned INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_thread_flags_pinned_archived
                ON thread_flags(pinned, archived);
            "#,
        )
        .context("ensure thread_flags table in prune_native_keel_bot_once")?;

        // 2. Snapshot and remove ONLY system-native rows (never delete by handle = '@keel').
        let native_rows: Vec<(String, String, Option<String>)> = {
            let mut stmt = tx.prepare(
                r#"
                SELECT id, handle, thread_id
                FROM shared_bots
                WHERE id = 'keel-native-mascot' OR COALESCE(is_native, 0) != 0
                "#,
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            let mut acc = Vec::new();
            for r in rows {
                acc.push(r?);
            }
            acc
        };

        tx.execute(
            "DELETE FROM shared_bots WHERE id = 'keel-native-mascot' OR COALESCE(is_native, 0) != 0",
            [],
        )
        .context("delete native shared_bots rows")?;

        // 3. Collect surviving custom user bots so we never touch any user-created `@keel` Bot
        //    or its threads.
        let mut custom_handles: HashSet<String> = HashSet::new();
        let mut custom_bot_thread_ids: HashSet<String> = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT handle, thread_id FROM shared_bots WHERE COALESCE(is_native, 0) = 0",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            for r in rows {
                let (handle, tid) = r?;
                let norm = handle.trim().trim_start_matches('@').to_ascii_lowercase();
                if !norm.is_empty() {
                    custom_handles.insert(norm);
                }
                if let Some(t) = tid.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    custom_bot_thread_ids.insert(t.to_string());
                }
            }
        }

        // 4. Locate candidate threads owned by the retired native Bot(s).
        let mut candidate_thread_ids: BTreeSet<String> = BTreeSet::new();
        if !custom_bot_thread_ids.contains("bot-direct:keel-native-mascot") {
            candidate_thread_ids.insert("bot-direct:keel-native-mascot".to_string());
        }
        for (native_id, native_handle, native_thread_id) in &native_rows {
            if let Some(tid) = native_thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !custom_bot_thread_ids.contains(tid) {
                    candidate_thread_ids.insert(tid.to_string());
                }
            }
            let direct_tid = format!("bot-direct:{}", native_id.trim());
            if !custom_bot_thread_ids.contains(&direct_tid) {
                candidate_thread_ids.insert(direct_tid);
            }

            let norm_bare = native_handle
                .trim()
                .trim_start_matches('@')
                .to_ascii_lowercase();
            if !norm_bare.is_empty() && !custom_handles.contains(&norm_bare) {
                let with_at = format!("@{norm_bare}");
                let mut stmt = tx.prepare(
                    r#"
                    SELECT id
                    FROM threads
                    WHERE thread_source = 'bot'
                      AND (
                          LOWER(TRIM(COALESCE(delegated_agent_handle, ''))) = ?1
                          OR LOWER(TRIM(COALESCE(delegated_agent_handle, ''))) = ?2
                      )
                    "#,
                )?;
                let rows = stmt.query_map(params![with_at, norm_bare], |row| {
                    row.get::<_, String>(0)
                })?;
                for r in rows {
                    let tid = r?;
                    if !custom_bot_thread_ids.contains(&tid) {
                        candidate_thread_ids.insert(tid);
                    }
                }
            }
        }

        // 5. Reconcile each candidate thread: delete empty shells; strip & silently archive non-empty history.
        let now_iso = chrono::Utc::now().to_rfc3339();
        for tid in candidate_thread_ids {
            let Some(stream_json): Option<String> = tx
                .query_row(
                    "SELECT stream_json FROM threads WHERE id = ?1",
                    params![&tid],
                    |row| row.get(0),
                )
                .optional()?
            else {
                continue;
            };

            let has_normalized_messages: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM thread_messages WHERE thread_id = ?1 LIMIT 1)",
                    params![&tid],
                    |row| row.get::<_, i64>(0),
                )
                .context("check normalized thread_messages existence")?
                != 0;
            let has_real_messages =
                has_normalized_messages || stream_json_has_messages(&stream_json);

            if !has_real_messages {
                tx.execute("DELETE FROM threads WHERE id = ?1", params![&tid])?;
                crate::store::messages::delete_thread_messages_conn(&tx, &tid)?;
                tx.execute("DELETE FROM thread_flags WHERE thread_id = ?1", params![&tid])?;
                tx.execute(
                    "DELETE FROM thread_queue_state WHERE thread_id = ?1",
                    params![&tid],
                )?;
                tx.execute(
                    "DELETE FROM thread_queued_messages WHERE thread_id = ?1",
                    params![&tid],
                )?;
                tx.execute(
                    "DELETE FROM thread_queue_edit_leases WHERE thread_id = ?1",
                    params![&tid],
                )?;
            } else {
                tx.execute(
                    "UPDATE threads SET thread_source = NULL, delegated_agent_handle = NULL WHERE id = ?1",
                    params![&tid],
                )?;
                tx.execute(
                    r#"
                    INSERT INTO thread_flags (thread_id, pinned, archived, updated_at)
                    VALUES (?1, 0, 1, ?2)
                    ON CONFLICT(thread_id) DO UPDATE SET
                        archived = 1,
                        updated_at = excluded.updated_at
                    "#,
                    params![&tid, &now_iso],
                )?;
            }
        }

        // 6. Drop retired mascot analytics & adaptation undo tables (Option 1-A).
        tx.execute_batch(
            r#"
            DROP TABLE IF EXISTS mascot_insight_cache;
            DROP TABLE IF EXISTS mascot_adaptation_history;
            "#,
        )
        .context("drop retired mascot tables")?;

        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
            params![MIGRATION_KEY],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_shared_bots(&self) -> Result<Vec<SharedBotRecord>> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT id, name, handle, description, host_node_id, host_node_name, engine,
                   model_id, effort, schedule_cron, status, scope_summary, thread_id,
                   last_run_at, last_summary, 0 AS is_native, COALESCE(is_supervisor, 0),
                   created_at, updated_at
            FROM shared_bots
            WHERE COALESCE(is_native, 0) = 0
            ORDER BY COALESCE(is_supervisor, 0) DESC,
                     created_at ASC,
                     name ASC
            "#,
        )?;
        let rows = stmt.query_map([], row_to_shared_bot)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_shared_bot(&self, bot_id: &str) -> Result<Option<SharedBotRecord>> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT id, name, handle, description, host_node_id, host_node_name, engine,
                   model_id, effort, schedule_cron, status, scope_summary, thread_id,
                   last_run_at, last_summary, 0 AS is_native, COALESCE(is_supervisor, 0),
                   created_at, updated_at
            FROM shared_bots
            WHERE id = ?1 AND COALESCE(is_native, 0) = 0
            "#,
        )?;
        stmt.query_row(params![bot_id], row_to_shared_bot)
            .optional()
            .map_err(Into::into)
    }

    pub fn upsert_shared_bot(&self, req: UpsertSharedBotRequest) -> Result<SharedBotRecord> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            bail!("shared bot name cannot be empty");
        }
        let handle = normalize_bot_handle(&req.handle)?;
        let engine = EngineId::from_str_lossy(&req.engine).as_str().to_string();
        let description = req.description.unwrap_or_default().trim().to_string();
        let status = normalize_bot_status(req.status.as_deref());
        let scope_summary = req.scope_summary.unwrap_or_default().trim().to_string();
        let model_id = req
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let effort = req
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let schedule_cron = req
            .schedule_cron
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let thread_id = req
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let last_run_at = req
            .last_run_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let last_summary = req
            .last_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let now = chrono::Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;

        // Default host node resolution: fall back to self mesh node or local hostname
        let self_ident = load_identity_conn(&conn)?;
        let host_node_id = req
            .host_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self_ident.as_ref().map(|i| i.self_node_id.clone()))
            .unwrap_or_else(|| "local".to_string());

        let host_node_name = req
            .host_node_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                conn.query_row(
                    "SELECT display_name FROM mesh_node_certs WHERE node_id = ?1",
                    params![host_node_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
            })
            .unwrap_or_else(detect_hostname);

        let requested_id = req
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let existing: Option<(String, String, bool)> = if let Some(ref bid) = requested_id {
            conn.query_row(
                "SELECT id, created_at, COALESCE(is_supervisor, 0) FROM shared_bots WHERE id = ?1",
                params![bid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2).unwrap_or(0) != 0)),
            )
            .optional()?
        } else {
            None
        };

        let (final_id, created_at, existing_is_supervisor) = match existing {
            Some((eid, ca, was_sup)) => {
                // Check handle uniqueness against other bots
                let conflict: Option<String> = conn
                    .query_row(
                        "SELECT id FROM shared_bots WHERE LOWER(handle) = LOWER(?1) AND id != ?2",
                        params![handle, eid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if conflict.is_some() {
                    bail!("shared bot with handle {handle} already exists");
                }
                (eid, ca, was_sup)
            }
            None => {
                let conflict: Option<String> = conn
                    .query_row(
                        "SELECT id FROM shared_bots WHERE LOWER(handle) = LOWER(?1)",
                        params![handle],
                        |r| r.get(0),
                    )
                    .optional()?;
                if conflict.is_some() {
                    bail!("shared bot with handle {handle} already exists");
                }
                let id = requested_id.unwrap_or_else(|| {
                    let suffix = generate_csprng_hex(4).unwrap_or_else(|_| {
                        uuid::Uuid::new_v4().to_string()[..8].to_string()
                    });
                    format!("bot-{suffix}")
                });
                (id, now.clone(), false)
            }
        };

        // Preserve existing is_supervisor when callers (e.g. scheduler) omit it.
        let is_supervisor = req.is_supervisor.unwrap_or(existing_is_supervisor);
        let is_supervisor_int: i64 = if is_supervisor { 1 } else { 0 };

        if is_supervisor {
            conn.execute(
                "UPDATE shared_bots SET is_supervisor = 0 WHERE id != ?1 AND COALESCE(is_supervisor, 0) != 0",
                params![final_id],
            )
            .context("clear previous default supervisor bot flag")?;
        }

        conn.execute(
            r#"
            INSERT INTO shared_bots (
                id, name, handle, description, host_node_id, host_node_name, engine,
                model_id, effort, schedule_cron, status, scope_summary, thread_id,
                last_run_at, last_summary, is_native, is_supervisor, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 0, ?16, ?17, ?18)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                handle = excluded.handle,
                description = excluded.description,
                host_node_id = excluded.host_node_id,
                host_node_name = excluded.host_node_name,
                engine = excluded.engine,
                model_id = excluded.model_id,
                effort = excluded.effort,
                schedule_cron = excluded.schedule_cron,
                status = excluded.status,
                scope_summary = excluded.scope_summary,
                thread_id = excluded.thread_id,
                last_run_at = excluded.last_run_at,
                last_summary = excluded.last_summary,
                is_native = 0,
                is_supervisor = excluded.is_supervisor,
                updated_at = excluded.updated_at
            "#,
            params![
                final_id,
                name,
                handle,
                description,
                host_node_id,
                host_node_name,
                engine,
                model_id,
                effort,
                schedule_cron,
                status,
                scope_summary,
                thread_id,
                last_run_at,
                last_summary,
                is_supervisor_int,
                created_at,
                now,
            ],
        )
        .context("upsert shared_bots row")?;

        self.bump_firewall_epoch();
        Ok(SharedBotRecord {
            id: final_id,
            name,
            handle,
            description,
            host_node_id,
            host_node_name,
            engine,
            model_id,
            effort,
            schedule_cron,
            status,
            scope_summary,
            thread_id,
            last_run_at,
            last_summary,
            is_native: false,
            is_supervisor,
            created_at,
            updated_at: now,
        })
    }

    pub fn delete_shared_bot(&self, bot_id: &str) -> Result<bool> {
        let trimmed = bot_id.trim();
        let conn = self.lock_conn()?;
        let affected = conn.execute("DELETE FROM shared_bots WHERE id = ?1", params![trimmed])?;
        if affected > 0 {
            self.bump_firewall_epoch();
        }
        Ok(affected > 0)
    }

    /// Synchronizes SQLite `mesh_identity` and this node's self row in `mesh_node_certs`
    /// with the live `keel_mesh::MeshNode` cryptographic identity (`mesh_id`, `self_node_id`,
    /// `self_enc_pubkey`, `role`, and `scopes`).
    ///
    /// When joining an existing PC's mesh (so `mesh_id` changes from a local auto-init mesh),
    /// stale peer rows belonging to the previous unrelated mesh are cleaned up while keeping
    /// the user's `mesh_inbound_policy` intact.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_live_self_identity(
        &self,
        mesh_id: &str,
        mesh_name: &str,
        self_node_id: &str,
        self_enc_pubkey: &str,
        role: &str,
        scopes: &[String],
        self_caps: &NodeCapabilityManifest,
        relay_url: Option<String>,
        issued_at: i64,
        expires_at: i64,
        cert_epoch: u64,
    ) -> Result<()> {
        let canonical_role = normalize_node_role(role).unwrap_or("workstation");
        let effective_scopes = enforce_role_scope_ceiling(canonical_role, scopes);
        let scopes_mask = scopes_to_mask(&effective_scopes);
        let resolved_mesh_name = {
            let trimmed = mesh_name.trim();
            if trimmed.is_empty() {
                "Keel Connect".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let now = chrono::Utc::now();
        let now_iso = now.to_rfc3339();
        let now_ts = now.timestamp();
        let epoch_i64 = (cert_epoch.max(1)) as i64;

        let cert_blob = serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "meshId": mesh_id,
            "nodeId": self_node_id,
            "encPubkey": self_enc_pubkey,
            "role": canonical_role,
            "platform": self_caps.os,
            "displayName": self_caps.hostname,
            "grantedScopes": effective_scopes,
            "issuedAt": issued_at,
            "expiresAt": expires_at,
            "epoch": epoch_i64,
            "source": "live_mesh_node",
        }))?;

        let self_meta_json = serde_json::to_string(&NodeEndpointMeta {
            os: self_caps.os.clone(),
            arch: self_caps.arch.clone(),
            online: true,
            path_kind: "local".to_string(),
            rtt_ms: Some(0),
            capabilities: capability_tags_from_manifest(self_caps),
            bound_repos: self_caps.bound_repos.clone(),
            relay_url,
        })?;

        let mut conn = self.lock_conn()?;
        let existing = load_identity_conn(&conn)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        if let Some(prev) = existing {
            if prev.self_node_id != self_node_id {
                tx.execute(
                    "DELETE FROM mesh_node_certs WHERE node_id = ?1",
                    params![prev.self_node_id],
                )?;
                // Migrate local Bots previously bound to the old self_node_id
                // so joining/re-keying a Mesh never orphans local Bots as "offline remote nodes".
                tx.execute(
                    r#"
                    UPDATE shared_bots
                    SET host_node_id = ?1, host_node_name = ?2, updated_at = ?3
                    WHERE host_node_id = ?4
                    "#,
                    params![self_node_id, self_caps.hostname, now_iso, prev.self_node_id],
                )?;
            } else {
                tx.execute(
                    r#"
                    UPDATE shared_bots
                    SET host_node_name = ?1, updated_at = ?2
                    WHERE host_node_id = ?3
                    "#,
                    params![self_caps.hostname, now_iso, self_node_id],
                )?;
            }
            if prev.mesh_id != mesh_id {
                tx.execute(
                    "DELETE FROM mesh_node_certs WHERE mesh_id != ?1",
                    params![mesh_id],
                )?;
            }
            tx.execute(
                r#"
                UPDATE mesh_identity
                SET mesh_id = ?1,
                    mesh_name = ?2,
                    self_node_id = ?3,
                    self_enc_pubkey = ?4,
                    self_cert_bundle_blob = ?5,
                    effective_revocation_epoch = ?6,
                    updated_at = ?7
                WHERE id = 1
                "#,
                params![
                    mesh_id,
                    resolved_mesh_name,
                    self_node_id,
                    self_enc_pubkey,
                    cert_blob,
                    epoch_i64,
                    now_iso,
                ],
            )?;
        } else {
            let root_recovery_pubkey = generate_csprng_hex(32)?;
            let active_data_key_id = generate_csprng_hex(16)?;
            tx.execute(
                r#"
                INSERT INTO mesh_identity (
                    id, mesh_id, mesh_name, root_recovery_pubkey, self_node_id, self_enc_pubkey,
                    self_cert_bundle_blob, effective_revocation_epoch, active_data_key_id,
                    last_revocation_sync_at, created_at, updated_at
                ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                "#,
                params![
                    mesh_id,
                    resolved_mesh_name,
                    root_recovery_pubkey,
                    self_node_id,
                    self_enc_pubkey,
                    cert_blob,
                    epoch_i64,
                    active_data_key_id,
                    now_ts,
                    now_iso,
                    now_iso,
                ],
            )?;
        }

        tx.execute(
            r#"
            INSERT INTO mesh_node_certs (
                node_id, mesh_id, enc_pubkey, role, platform, display_name,
                granted_scopes_mask, issuer_node_id, issued_at, expires_at,
                cert_epoch, cert_bundle_blob, last_endpoint_addr_json, last_seen_at, is_revoked
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9, ?10, ?11, ?12, ?13, 0)
            ON CONFLICT(node_id) DO UPDATE SET
                mesh_id = excluded.mesh_id,
                enc_pubkey = excluded.enc_pubkey,
                role = excluded.role,
                platform = excluded.platform,
                display_name = excluded.display_name,
                granted_scopes_mask = excluded.granted_scopes_mask,
                issued_at = excluded.issued_at,
                expires_at = excluded.expires_at,
                cert_epoch = excluded.cert_epoch,
                cert_bundle_blob = excluded.cert_bundle_blob,
                last_endpoint_addr_json = excluded.last_endpoint_addr_json,
                last_seen_at = excluded.last_seen_at,
                is_revoked = 0
            "#,
            params![
                self_node_id,
                mesh_id,
                self_enc_pubkey,
                canonical_role,
                self_caps.os,
                self_caps.hostname,
                scopes_mask as i64,
                issued_at,
                expires_at,
                epoch_i64,
                cert_blob,
                self_meta_json,
                now_ts,
            ],
        )?;

        let has_policy: Option<i64> = tx
            .query_row(
                "SELECT id FROM mesh_inbound_policy WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if has_policy.is_none() {
            save_inbound_policy_conn(&tx, &LocalInboundPolicy::default())?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Startup & enrollment self-healing:
    /// 1. Replaces a generic `localhost` display_name on this device's own cert row with the real
    ///    canonical machine hostname (e.g. macOS `LocalHostName`).
    /// 2. Rebinds any orphaned local Bot whose `host_node_id` is no longer present in
    ///    `mesh_node_certs` and whose `host_node_name` matches one of this machine's local
    ///    hostname aliases back to the current `self_node_id`.
    pub fn reconcile_local_self_identity_and_bots(
        &self,
        canonical_hostname: &str,
        local_name_aliases: &[String],
    ) -> Result<usize> {
        let clean_host = canonical_hostname.trim();
        let mut conn = self.lock_conn()?;
        let Some(identity) = load_identity_conn(&conn)? else {
            return Ok(0);
        };
        let self_node_id = identity.self_node_id;
        let now_iso = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        if !clean_host.is_empty() && !clean_host.eq_ignore_ascii_case("localhost") {
            tx.execute(
                r#"
                UPDATE mesh_node_certs
                SET display_name = ?1
                WHERE node_id = ?2
                  AND (TRIM(display_name) = '' OR LOWER(TRIM(display_name)) IN ('localhost', 'localhost.localdomain', 'bogon'))
                "#,
                params![clean_host, self_node_id],
            )?;
        }

        let current_self_name: String = tx
            .query_row(
                "SELECT display_name FROM mesh_node_certs WHERE node_id = ?1",
                params![self_node_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if clean_host.is_empty() {
                    "localhost".to_string()
                } else {
                    clean_host.to_string()
                }
            });

        // Collect all known node_ids in `mesh_node_certs`
        let known_node_ids: std::collections::HashSet<String> = {
            let mut stmt = tx.prepare("SELECT node_id FROM mesh_node_certs")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };

        let bots: Vec<(String, String, String)> = {
            let mut stmt =
                tx.prepare("SELECT id, host_node_id, host_node_name FROM shared_bots")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.filter_map(|r| r.ok()).collect()
        };

        let mut migrated = 0usize;
        for (bot_id, host_node_id, host_node_name) in bots {
            let trimmed_id = host_node_id.trim();
            let is_orphan_local_name = !known_node_ids.contains(trimmed_id)
                && (trimmed_id.is_empty()
                    || trimmed_id.eq_ignore_ascii_case("local")
                    || local_name_aliases
                        .iter()
                        .any(|alias| alias.eq_ignore_ascii_case(host_node_name.trim())));
            let needs_id_fix = is_orphan_local_name;
            let needs_name_fix = trimmed_id == self_node_id
                && !current_self_name.eq_ignore_ascii_case("localhost")
                && host_node_name.trim().eq_ignore_ascii_case("localhost");

            if needs_id_fix || needs_name_fix {
                tx.execute(
                    "UPDATE shared_bots SET host_node_id = ?1, host_node_name = ?2, updated_at = ?3 WHERE id = ?4",
                    params![self_node_id, current_self_name, now_iso, bot_id],
                )?;
                migrated += 1;
            }
        }

        tx.commit()?;
        Ok(migrated)
    }

    /// Upsert a peer discovered or enrolled via the live `keel_mesh::MeshNode` QUIC runtime
    /// into `mesh_node_certs` so Keel Connect reflects live headless Linux servers & P2P devices.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_live_mesh_peer(
        &self,
        mesh_id: &str,
        node_id: &str,
        role: &str,
        platform: &str,
        display_name: &str,
        scopes: &[String],
        os: &str,
        arch: &str,
        online: bool,
        path_kind: &str,
        rtt_ms: Option<u32>,
        capabilities: &[String],
        bound_repos: &[String],
        issued_at: i64,
        expires_at: i64,
        cert_epoch: u64,
    ) -> Result<()> {
        let canonical_role = normalize_node_role(role).unwrap_or("workstation");
        let effective_scopes = enforce_role_scope_ceiling(canonical_role, scopes);
        let scopes_mask = scopes_to_mask(&effective_scopes);
        let norm_platform = normalize_platform(Some(platform), os);
        let now_ts = chrono::Utc::now().timestamp();
        let epoch_i64 = (cert_epoch.max(1)) as i64;

        let meta_json = serde_json::to_string(&NodeEndpointMeta {
            os: os.to_string(),
            arch: arch.to_string(),
            online,
            path_kind: path_kind.to_string(),
            rtt_ms,
            capabilities: capabilities.to_vec(),
            bound_repos: bound_repos.to_vec(),
            relay_url: None,
        })?;

        let conn = self.lock_conn()?;
        let effective_mesh_id = if !mesh_id.trim().is_empty() {
            mesh_id.trim().to_string()
        } else {
            load_identity_conn(&conn)?
                .map(|id| id.mesh_id)
                .unwrap_or_else(|| "live-mesh".to_string())
        };

        let existing_revoked: Option<i64> = conn
            .query_row(
                "SELECT is_revoked FROM mesh_node_certs WHERE node_id = ?1",
                params![node_id],
                |r| r.get(0),
            )
            .optional()?;
        if existing_revoked == Some(1) {
            return Ok(());
        }

        let cert_blob = serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "meshId": effective_mesh_id,
            "nodeId": node_id,
            "role": canonical_role,
            "scopes": effective_scopes,
            "epoch": epoch_i64,
            "source": "live_mesh_node",
        }))?;

        conn.execute(
            r#"
            INSERT INTO mesh_node_certs (
                node_id, mesh_id, enc_pubkey, role, platform, display_name, granted_scopes_mask,
                cert_bundle_blob, issued_at, expires_at, cert_epoch, last_endpoint_addr_json, last_seen_at, is_revoked
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0)
            ON CONFLICT(node_id) DO UPDATE SET
                mesh_id = excluded.mesh_id,
                role = excluded.role,
                platform = excluded.platform,
                display_name = excluded.display_name,
                granted_scopes_mask = excluded.granted_scopes_mask,
                cert_epoch = excluded.cert_epoch,
                cert_bundle_blob = excluded.cert_bundle_blob,
                last_endpoint_addr_json = excluded.last_endpoint_addr_json,
                last_seen_at = excluded.last_seen_at
            WHERE mesh_node_certs.is_revoked = 0
            "#,
            params![
                node_id,
                effective_mesh_id,
                node_id,
                canonical_role,
                norm_platform,
                display_name,
                scopes_mask as i64,
                cert_blob,
                issued_at,
                expires_at,
                epoch_i64,
                meta_json,
                now_ts,
            ],
        )?;
        Ok(())
    }

    /* ── Per-Node Transport Configuration (`mesh_node_transports` & SSH Pre-Binds) ── */

    pub fn get_node_transport(&self, node_id: &str) -> Result<Option<MeshNodeTransportConfig>> {
        let trimmed = node_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare_cached(
            r#"
            SELECT node_id, transport_mode, ssh_target, ssh_port, ssh_identity_file,
                   remote_api_port, host_key_policy
            FROM mesh_node_transports
            WHERE node_id = ?1
            "#,
        )?;
        stmt.query_row(params![trimmed], |row| {
                let node_id: String = row.get(0)?;
                let mode_raw: String = row.get(1)?;
                let ssh_target: Option<String> = row.get(2)?;
                let ssh_port: Option<i64> = row.get(3)?;
                let ssh_identity_file: Option<String> = row.get(4)?;
                let remote_api_port: i64 = row.get(5)?;
                let host_key_raw: String = row.get(6)?;
                Ok(MeshNodeTransportConfig {
                    node_id,
                    transport_mode: MeshTransportMode::from_str_lossy(&mode_raw),
                    ssh_target,
                    ssh_port: ssh_port.and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0),
                    ssh_identity_file,
                    remote_api_port: u16::try_from(remote_api_port)
                        .ok()
                        .filter(|&p| p > 0)
                        .unwrap_or(DEFAULT_REMOTE_API_PORT),
                    host_key_policy: SshHostKeyPolicy::from_str_lossy(&host_key_raw),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_node_transports(&self) -> Result<Vec<MeshNodeTransportConfig>> {
        let conn = self.read_conn()?;
        let map = load_node_transports_map_conn(&conn)?;
        Ok(map.into_values().collect())
    }

    pub fn upsert_node_transport(
        &self,
        cfg: &MeshNodeTransportConfig,
    ) -> Result<MeshNodeTransportConfig> {
        let node_id = cfg.node_id.trim();
        if node_id.is_empty() {
            bail!("node_id is required to save transport config");
        }
        let now = chrono::Utc::now().to_rfc3339();
        let ssh_target = cfg
            .ssh_target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let ssh_identity_file = cfg
            .ssh_identity_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let remote_api_port = if cfg.remote_api_port == 0 {
            DEFAULT_REMOTE_API_PORT
        } else {
            cfg.remote_api_port
        };
        let saved = MeshNodeTransportConfig {
            node_id: node_id.to_string(),
            transport_mode: cfg.transport_mode,
            ssh_target,
            ssh_port: cfg.ssh_port.filter(|&p| p > 0),
            ssh_identity_file,
            remote_api_port,
            host_key_policy: cfg.host_key_policy,
        };

        let conn = self.lock_conn()?;
        conn.execute(
            r#"
            INSERT INTO mesh_node_transports (
                node_id, transport_mode, ssh_target, ssh_port, ssh_identity_file,
                remote_api_port, host_key_policy, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(node_id) DO UPDATE SET
                transport_mode = excluded.transport_mode,
                ssh_target = excluded.ssh_target,
                ssh_port = excluded.ssh_port,
                ssh_identity_file = excluded.ssh_identity_file,
                remote_api_port = excluded.remote_api_port,
                host_key_policy = excluded.host_key_policy,
                updated_at = excluded.updated_at
            "#,
            params![
                saved.node_id,
                saved.transport_mode.as_str(),
                saved.ssh_target,
                saved.ssh_port.map(i64::from),
                saved.ssh_identity_file,
                i64::from(saved.remote_api_port),
                saved.host_key_policy.as_str(),
                now,
            ],
        )?;
        Ok(saved)
    }

    pub fn delete_node_transport(&self, node_id: &str) -> Result<bool> {
        let conn = self.lock_conn()?;
        let affected = conn.execute(
            "DELETE FROM mesh_node_transports WHERE node_id = ?1",
            params![node_id.trim()],
        )?;
        Ok(affected > 0)
    }

    pub fn set_pending_ssh_prebind(&self, req: &MeshPrebindServerSshRequest) -> Result<()> {
        let target = req.ssh_target.trim();
        if target.is_empty() {
            let conn = self.lock_conn()?;
            conn.execute("DELETE FROM mesh_pending_ssh_prebinds WHERE id = 1", [])?;
            return Ok(());
        }
        let now = chrono::Utc::now().to_rfc3339();
        let identity = req
            .ssh_identity_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let remote_api_port = req
            .remote_api_port
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_REMOTE_API_PORT);
        let policy = req.host_key_policy.unwrap_or_default();
        let conn = self.lock_conn()?;
        conn.execute(
            r#"
            INSERT INTO mesh_pending_ssh_prebinds (
                id, ssh_target, ssh_port, ssh_identity_file, remote_api_port, host_key_policy, created_at
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(id) DO UPDATE SET
                ssh_target = excluded.ssh_target,
                ssh_port = excluded.ssh_port,
                ssh_identity_file = excluded.ssh_identity_file,
                remote_api_port = excluded.remote_api_port,
                host_key_policy = excluded.host_key_policy,
                created_at = excluded.created_at
            "#,
            params![
                target,
                req.ssh_port.filter(|&p| p > 0).map(i64::from),
                identity,
                i64::from(remote_api_port),
                policy.as_str(),
                now,
            ],
        )?;
        Ok(())
    }

    /// Consumes the pending SSH pre-bind if present and younger than 30 minutes.
    pub fn take_pending_ssh_prebind(&self) -> Result<Option<MeshPrebindServerSshRequest>> {
        let conn = self.lock_conn()?;
        let row: Option<(String, Option<i64>, Option<String>, i64, String, String)> = conn
            .query_row(
                r#"
                SELECT ssh_target, ssh_port, ssh_identity_file, remote_api_port, host_key_policy, created_at
                FROM mesh_pending_ssh_prebinds
                WHERE id = 1
                "#,
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((target, port, id_file, remote_port, policy_raw, created_at)) = row else {
            return Ok(None);
        };
        conn.execute("DELETE FROM mesh_pending_ssh_prebinds WHERE id = 1", [])?;
        let fresh = chrono::DateTime::parse_from_rfc3339(&created_at)
            .map(|dt| {
                chrono::Utc::now()
                    .signed_duration_since(dt.with_timezone(&chrono::Utc))
                    .num_seconds()
                    <= 1800
            })
            .unwrap_or(false);
        if !fresh {
            return Ok(None);
        }
        Ok(Some(MeshPrebindServerSshRequest {
            ssh_target: target,
            ssh_port: port.and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0),
            ssh_identity_file: id_file,
            remote_api_port: u16::try_from(remote_port)
                .ok()
                .filter(|&p| p > 0)
                .or(Some(DEFAULT_REMOTE_API_PORT)),
            host_key_policy: Some(SshHostKeyPolicy::from_str_lossy(&policy_raw)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::StoreApi;
    use tempfile::TempDir;

    fn sample_caps() -> NodeCapabilityManifest {
        NodeCapabilityManifest {
            os: "macos".to_string(),
            arch: "arm64".to_string(),
            hostname: "macbook-pro".to_string(),
            tools: vec!["cargo".to_string(), "git".to_string(), "xcodebuild".to_string()],
            engines: vec!["agy".to_string(), "claude".to_string()],
            bound_repos: vec!["keel".to_string()],
            free_disk_gb: 120.5,
            disk_budget_gb: 8,
            probed_at: chrono::Utc::now().to_rfc3339(),
        }
    }

    #[test]
    fn test_mesh_schema_tables_and_project_bindings_idempotent() -> Result<()> {
        let tmp = TempDir::new()?;
        let dir = tmp.path().join(".keel");
        let store = Store::open_in_dir(dir.clone())?;

        // Verify all required SQLite tables exist
        {
            let conn = store.lock_conn()?;
            let expected_tables = [
                "mesh_identity",
                "mesh_node_certs",
                "mesh_revocations",
                "mesh_key_rotations",
                "mesh_inbound_policy",
                "mesh_audit_log",
                "project_catalog",
                "project_bindings",
                "shared_bots",
            ];
            for tbl in expected_tables {
                let exists: Option<String> = conn
                    .query_row(
                        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
                        params![tbl],
                        |r| r.get(0),
                    )
                    .optional()?;
                assert!(exists.is_some(), "missing expected SQLite table: {tbl}");
            }
        }

        // Verify project_catalog & project_bindings persistence for primary & ephemeral_borrowed
        let primary = store.upsert_project_binding(
            "git:git.example.com/dev/keel",
            "Keel",
            Some("keel"),
            Some("/Users/dev/code/keel"),
            "primary",
        )?;
        assert_eq!(primary.binding_role, "primary");

        let borrowed = store.upsert_project_binding(
            "git:git.example.com/dev/ios-app",
            "iOS App",
            None,
            Some("/Users/dev/.keel/ephemeral-repos/worktrees/t-1"),
            "ephemeral_borrowed",
        )?;
        assert_eq!(borrowed.binding_role, "ephemeral_borrowed");

        // Invalid role must fail cleanly
        assert!(store
            .upsert_project_binding("local:bad", "Bad", None, None, "invalid_role")
            .is_err());

        // Re-opening store is idempotent and preserves bindings
        drop(store);
        let reopened = Store::open_in_dir(dir)?;
        let bindings = reopened.list_project_bindings()?;
        assert_eq!(bindings.len(), 2);
        Ok(())
    }

    #[test]
    fn test_mesh_identity_init_idempotent_and_safe_defaults() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;

        // Before init
        let before = store.get_mesh_status(sample_caps(), None)?;
        assert!(!before.initialized);
        assert!(before.mesh_id.is_none());
        assert!(before.self_node_id.is_none());
        assert!(!before.inbound_policy.allow_desktop_view);
        assert!(!before.inbound_policy.allow_desktop_control);
        assert_eq!(before.inbound_policy.ephemeral_disk_budget_gb, 8);
        assert_eq!(before.inbound_policy.privacy_mode, "auto");

        // First init creates CSPRNG 32-byte mesh root ID, node ID, 12-word recovery phrase, self cert
        let init1 = store.init_mesh_identity(
            Some("My Personal Mesh".to_string()),
            sample_caps(),
            None,
        )?;
        assert!(init1.status.initialized);
        assert_eq!(init1.recovery_phrase.len(), 12);
        assert!(init1.recovery_phrase.iter().all(|w| !w.is_empty()));

        let mesh_id = init1.status.mesh_id.as_ref().expect("meshId set");
        let self_node_id = init1.status.self_node_id.as_ref().expect("selfNodeId set");
        assert_eq!(mesh_id.len(), 64, "32-byte hex mesh_id");
        assert_eq!(self_node_id.len(), 64, "32-byte hex self_node_id");
        assert_ne!(mesh_id, self_node_id);
        assert_eq!(init1.status.mesh_name, "My Personal Mesh");
        assert_eq!(init1.status.self_role, "admin");
        assert_eq!(init1.status.online_count, 1);
        assert_eq!(init1.status.total_count, 1);
        assert_eq!(init1.status.nodes.len(), 1);
        assert!(init1.status.nodes[0].is_self);
        assert!(!init1.status.nodes[0].is_revoked);
        assert!(!init1.status.inbound_policy.allow_desktop_view);
        assert!(!init1.status.inbound_policy.allow_desktop_control);
        assert_eq!(init1.status.inbound_policy.ephemeral_disk_budget_gb, 8);
        assert_eq!(init1.status.inbound_policy.privacy_mode, "auto");

        // Second init is idempotent (keeps identical mesh_id & self_node_id, does not leak/re-emit phrase)
        let init2 = store.init_mesh_identity(None, sample_caps(), None)?;
        assert_eq!(init2.status.mesh_id.as_deref(), Some(mesh_id.as_str()));
        assert_eq!(
            init2.status.self_node_id.as_deref(),
            Some(self_node_id.as_str())
        );
        assert!(init2.recovery_phrase.is_empty());

        // Verify inbound policy update persists cleanly
        let updated_policy = store.update_inbound_policy(LocalInboundPolicy {
            allow_remote_exec: false,
            allow_tunnel_ports: vec![5173, 3000, 5173, 0],
            allow_desktop_view: true,
            allow_desktop_control: false,
            privacy_mode: "direct_or_private_relay".to_string(),
            ephemeral_disk_budget_gb: 16,
        })?;
        assert!(!updated_policy.allow_remote_exec);
        assert_eq!(updated_policy.allow_tunnel_ports, vec![3000, 5173]);
        assert!(updated_policy.allow_desktop_view);
        assert!(!updated_policy.allow_desktop_control);
        assert_eq!(updated_policy.privacy_mode, "direct_or_private_relay");
        assert_eq!(updated_policy.ephemeral_disk_budget_gb, 16);

        let reloaded_policy = store.get_inbound_policy()?;
        assert_eq!(reloaded_policy, updated_policy);

        Ok(())
    }

    #[test]
    fn test_enroll_ticket_sas_roundtrip_and_single_use_replay_protection() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        store.init_mesh_identity(Some("Lab Mesh".into()), sample_caps(), None)?;

        let ticket = store.create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("workstation".into()),
            ttl_secs: Some(300),
            scopes: None,
            relay_url: Some("https://relay.keel.example.com".into()),
        }))?;

        assert!(ticket.ticket_uri.starts_with(ENROLL_URI_PREFIX));
        assert_eq!(ticket.sas_code.len(), 6);
        assert!(ticket.sas_code.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(ticket.target_role, "workstation");

        // Wrong SAS must be rejected without consuming ticket
        let bad_sas = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri.clone(),
                display_name: Some("Windows GPU Box".into()),
                platform: Some("windows".into()),
                sas_code: Some(if ticket.sas_code == "000000" {
                    "999999".into()
                } else {
                    "000000".into()
                }),
            },
            sample_caps(),
            None,
        );
        assert!(bad_sas.is_err());

        // Correct SAS enrolls the device cleanly
        let after = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri.clone(),
                display_name: Some("Windows GPU Box".into()),
                platform: Some("windows".into()),
                sas_code: Some(ticket.sas_code.clone()),
            },
            sample_caps(),
            None,
        )?;
        assert_eq!(after.total_count, 2);
        assert_eq!(after.online_count, 2);
        let enrolled = after
            .nodes
            .iter()
            .find(|n| !n.is_self)
            .expect("enrolled peer present");
        assert_eq!(enrolled.display_name, "Windows GPU Box");
        assert_eq!(enrolled.role, "workstation");
        assert_eq!(enrolled.platform, "windows");
        assert!(!enrolled.scopes.contains(&"mesh_admin".to_string()));

        // Replaying the same ticket must fail (single-use consumption)
        let replay = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri.clone(),
                display_name: Some("Replay Attacker".into()),
                platform: Some("linux".into()),
                sas_code: Some(ticket.sas_code.clone()),
            },
            sample_caps(),
            None,
        );
        assert!(replay.is_err());

        // Joiner-side flow on a brand-new uninitialized store works with the same URI + SAS
        let tmp2 = TempDir::new()?;
        let joiner_store = Store::open_in_dir(tmp2.path().join(".keel"))?;
        let joined = joiner_store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri,
                display_name: Some("Windows Fresh Node".into()),
                platform: Some("windows".into()),
                sas_code: Some(ticket.sas_code),
            },
            sample_caps(),
            None,
        )?;
        assert!(joined.initialized);
        assert_eq!(joined.mesh_id, after.mesh_id);
        assert_eq!(joined.self_role, "workstation");
        assert_eq!(joined.total_count, 2);

        Ok(())
    }

    #[test]
    fn test_super_node_scope_ceiling_hard_enforcement() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        store.init_mesh_identity(Some("Ceiling Mesh".into()), sample_caps(), None)?;

        // Attempt to mint a SuperNode ticket requesting forbidden high-privilege scopes
        let ticket = store.create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("SuperNode".into()),
            ttl_secs: Some(300),
            scopes: Some(vec![
                "read".into(),
                "interact".into(),
                "tunnel".into(),
                "repo_sync".into(),
                "mesh_admin".into(),
                "approve".into(),
                "desktop_view".into(),
                "desktop_control".into(),
            ]),
            relay_url: None,
        }))?;
        assert_eq!(ticket.target_role, "super_node");

        let parsed = EnrollTicketV2Payload::from_uri(&ticket.ticket_uri)?;
        for forbidden in ["mesh_admin", "approve", "desktop_view", "desktop_control"] {
            assert!(
                !parsed.scopes.iter().any(|s| s == forbidden),
                "SuperNode ticket MUST NEVER contain {forbidden}: {:?}",
                parsed.scopes
            );
        }

        // Enroll the sanitized SuperNode ticket and confirm persisted node scopes obey ceiling
        let status = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri,
                display_name: Some("SG-Oracle 4C24G".into()),
                platform: Some("linux".into()),
                sas_code: Some(ticket.sas_code),
            },
            sample_caps(),
            None,
        )?;
        let super_node = status
            .nodes
            .iter()
            .find(|n| n.role == "super_node")
            .expect("super_node enrolled");
        for forbidden in ["mesh_admin", "approve", "desktop_view", "desktop_control"] {
            assert!(
                !super_node.scopes.iter().any(|s| s == forbidden),
                "Persisted SuperNode MUST NEVER hold {forbidden}: {:?}",
                super_node.scopes
            );
        }

        // Tampered SuperNode ticket asserting mesh_admin / desktop_control MUST be rejected at enrollment!
        let mut tampered = parsed;
        tampered.scopes.push("desktop_control".into());
        let tampered_uri = tampered.to_uri()?;
        let tampered_res = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: tampered_uri,
                display_name: Some("Tampered SuperNode".into()),
                platform: Some("linux".into()),
                sas_code: None,
            },
            sample_caps(),
            None,
        );
        assert!(
            tampered_res.is_err(),
            "tampered SuperNode ticket with desktop_control must be rejected"
        );

        Ok(())
    }

    #[test]
    fn test_revocation_audit_log_and_cascade_flag() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        let init = store.init_mesh_identity(Some("Revoke Mesh".into()), sample_caps(), None)?;
        let mesh_id = init.status.mesh_id.clone().unwrap();

        // Enroll a delegated admin peer and insert a leaf cert issued by that delegated admin
        let ticket = store.create_enroll_ticket(Some(MeshCreateEnrollTicketRequest {
            target_role: Some("admin".into()),
            ttl_secs: Some(300),
            scopes: None,
            relay_url: None,
        }))?;
        let after_enroll = store.enroll_device(
            MeshEnrollDeviceRequest {
                ticket_uri: ticket.ticket_uri,
                display_name: Some("Backup Admin Mac".into()),
                platform: Some("macos".into()),
                sas_code: Some(ticket.sas_code),
            },
            sample_caps(),
            None,
        )?;
        let backup_admin_id = after_enroll
            .nodes
            .iter()
            .find(|n| !n.is_self)
            .unwrap()
            .node_id
            .clone();

        // Seed a leaf cert issued by backup_admin_id so we verify cascade revocation
        let leaf_node_id = generate_ed25519_pubkey_hex()?;
        {
            let conn = store.lock_conn()?;
            let now_ts = chrono::Utc::now().timestamp();
            conn.execute(
                r#"
                INSERT INTO mesh_node_certs (
                    node_id, mesh_id, enc_pubkey, role, platform, display_name,
                    granted_scopes_mask, issuer_node_id, issued_at, expires_at,
                    cert_epoch, cert_bundle_blob, last_endpoint_addr_json, last_seen_at, is_revoked
                ) VALUES (?1, ?2, ?3, 'mobile', 'ios', 'iPhone Leaf', ?4, ?5, ?6, ?7, 1, X'7B7D', '{}', ?6, 0)
                "#,
                params![
                    leaf_node_id,
                    mesh_id,
                    generate_csprng_hex(32)?,
                    SCOPE_READ as i64,
                    backup_admin_id,
                    now_ts,
                    now_ts + 90 * 86_400,
                ],
            )?;
        }

        // Revoking self node must fail
        assert!(store
            .revoke_mesh_node(
                MeshRevokeNodeRequest {
                    node_id: init.status.self_node_id.clone().unwrap(),
                    reason: Some("test".into()),
                    cascade: Some(true),
                },
                sample_caps(),
                None,
            )
            .is_err());

        // Revoke backup_admin with cascade = true
        let after_revoke = store.revoke_mesh_node(
            MeshRevokeNodeRequest {
                node_id: backup_admin_id.clone(),
                reason: Some("lost_or_stolen".into()),
                cascade: Some(true),
            },
            sample_caps(),
            None,
        )?;

        let revoked_admin = after_revoke
            .nodes
            .iter()
            .find(|n| n.node_id == backup_admin_id)
            .expect("revoked admin record retained");
        assert!(revoked_admin.is_revoked);
        assert!(!revoked_admin.online);

        let cascaded_leaf = after_revoke
            .nodes
            .iter()
            .find(|n| n.node_id == leaf_node_id)
            .expect("cascaded leaf record present");
        assert!(
            cascaded_leaf.is_revoked,
            "cascade=true must revoke leaf certs issued by revoked admin"
        );
        assert_eq!(after_revoke.online_count, 1);

        // Verify mesh_revocations, mesh_key_rotations, and mesh_audit_log were written
        let audits = store.list_mesh_audit_log(20)?;
        let rev_audit = audits
            .iter()
            .find(|a| a.event_kind == "node_revoked")
            .expect("node_revoked audit log present");
        assert_eq!(rev_audit.target_node_id.as_deref(), Some(backup_admin_id.as_str()));
        let detail: serde_json::Value = serde_json::from_str(&rev_audit.detail_json)?;
        assert_eq!(detail["reason"], "lost_or_stolen");
        assert_eq!(detail["cascade"], true);
        assert_eq!(detail["revocationEpoch"], 2);
        assert!(detail["cascadedNodeIds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(leaf_node_id.as_str())));

        {
            let conn = store.lock_conn()?;
            let rev_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM mesh_revocations", [], |r| r.get(0))?;
            let krot_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM mesh_key_rotations", [], |r| r.get(0))?;
            assert_eq!(rev_count, 1);
            assert_eq!(krot_count, 2, "genesis + post-revocation key rotation");
        }

        Ok(())
    }

    #[test]
    fn test_shared_bots_full_crud_and_camel_case_dto() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;

        // Fresh store starts with ZERO pre-seeded bots
        let initial_bots = store.list_shared_bots()?;
        assert!(initial_bots.is_empty(), "fresh store must have 0 shared bots");
        assert!(store.get_shared_bot("keel-native-mascot")?.is_none());

        // Create
        let created = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "Public Ops Guardian".into(),
            handle: "Ops-Bot".into(),
            description: Some("24x7 SG-Oracle monitoring & triage bot".into()),
            host_node_id: Some("node-sg-oracle".into()),
            host_node_name: Some("SG-Oracle Linux".into()),
            engine: "claude".into(),
            model_id: Some("claude-sonnet-4-5".into()),
            effort: Some("high".into()),
            schedule_cron: Some("*/15 * * * *".into()),
            status: Some("online".into()),
            scope_summary: Some("read · interact · tunnel".into()),
            thread_id: Some("thr-ops-1".into()),
            last_run_at: Some("2026-12-11T10:00:00Z".into()),
            last_summary: Some("All 4 containers healthy".into()),
            is_supervisor: None,
        })?;

        assert!(created.id.starts_with("bot-"));
        assert_eq!(created.handle, "@ops-bot");
        assert_eq!(created.engine, "CLAUDE");
        assert_eq!(created.host_node_name, "SG-Oracle Linux");
        assert_eq!(created.schedule_cron.as_deref(), Some("*/15 * * * *"));

        // Verify exact camelCase JSON keys required by frontend IPC contract
        let json = serde_json::to_value(&created)?;
        assert_eq!(json["hostNodeId"], "node-sg-oracle");
        assert_eq!(json["hostNodeName"], "SG-Oracle Linux");
        assert_eq!(json["modelId"], "claude-sonnet-4-5");
        assert_eq!(json["scheduleCron"], "*/15 * * * *");
        assert_eq!(json["scopeSummary"], "read · interact · tunnel");
        assert_eq!(json["threadId"], "thr-ops-1");
        assert_eq!(json["lastRunAt"], "2026-12-11T10:00:00Z");
        assert_eq!(json["lastSummary"], "All 4 containers healthy");
        assert!(json["createdAt"].is_string());
        assert!(json["updatedAt"].is_string());

        // Duplicate handle on a new bot must fail
        assert!(store
            .upsert_shared_bot(UpsertSharedBotRequest {
                id: None,
                name: "Dup".into(),
                handle: "@ops-bot".into(),
                description: None,
                host_node_id: None,
                host_node_name: None,
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: None,
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: None,
            })
            .is_err());

        // Update existing bot preserves created_at and updates mutable fields
        let updated = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some(created.id.clone()),
            name: "Public Ops Guardian v2".into(),
            handle: "@ops-bot".into(),
            description: Some("Updated ops description".into()),
            host_node_id: Some("node-sg-oracle".into()),
            host_node_name: Some("SG-Oracle 4C24G".into()),
            engine: "CDX".into(),
            model_id: Some("gpt-5.2-codex".into()),
            effort: Some("medium".into()),
            schedule_cron: Some("0 * * * *".into()),
            status: Some("running".into()),
            scope_summary: Some("read · interact".into()),
            thread_id: Some("thr-ops-1".into()),
            last_run_at: Some("2026-12-11T11:00:00Z".into()),
            last_summary: Some("Staging API 500 triaged".into()),
            is_supervisor: None,
        })?;
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.created_at, created.created_at);
        assert_eq!(updated.name, "Public Ops Guardian v2");
        assert_eq!(updated.engine, "CDX");
        assert_eq!(updated.status, "running");

        let listed = store.list_shared_bots()?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Public Ops Guardian v2");
        assert!(!listed[0].is_native);

        // Delete
        assert!(store.delete_shared_bot(&created.id)?);
        assert!(!store.delete_shared_bot(&created.id)?);
        let remaining = store.list_shared_bots()?;
        assert!(remaining.is_empty());

        Ok(())
    }

    #[test]
    fn test_mesh_dto_exact_camel_case_ipc_contract() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        let init = store.init_mesh_identity(
            Some("Contract Mesh".into()),
            sample_caps(),
            Some("https://relay.keel.example.com".into()),
        )?;

        let init_json = serde_json::to_value(&init)?;
        assert!(init_json.get("status").is_some());
        assert_eq!(init_json["recoveryPhrase"].as_array().unwrap().len(), 12);

        let status = &init_json["status"];
        for key in [
            "initialized",
            "meshId",
            "meshName",
            "selfNodeId",
            "selfRole",
            "privacyMode",
            "relayUrl",
            "onlineCount",
            "totalCount",
            "nodes",
            "selfCapabilities",
            "inboundPolicy",
        ] {
            assert!(
                status.get(key).is_some(),
                "MeshStatusSnapshot missing camelCase field '{key}'"
            );
        }

        let node = &status["nodes"][0];
        for key in [
            "nodeId",
            "displayName",
            "role",
            "platform",
            "os",
            "arch",
            "online",
            "pathKind",
            "rttMs",
            "scopes",
            "capabilities",
            "boundRepos",
            "isSelf",
            "isRevoked",
            "lastSeenAt",
        ] {
            assert!(
                node.get(key).is_some(),
                "MeshNodeRecord missing camelCase field '{key}'"
            );
        }

        let policy = &status["inboundPolicy"];
        for key in [
            "allowRemoteExec",
            "allowTunnelPorts",
            "allowDesktopView",
            "allowDesktopControl",
            "privacyMode",
            "ephemeralDiskBudgetGb",
        ] {
            assert!(
                policy.get(key).is_some(),
                "LocalInboundPolicy missing camelCase field '{key}'"
            );
        }

        let caps = &status["selfCapabilities"];
        for key in [
            "os",
            "arch",
            "hostname",
            "tools",
            "engines",
            "boundRepos",
            "freeDiskGb",
            "diskBudgetGb",
            "probedAt",
        ] {
            assert!(
                caps.get(key).is_some(),
                "NodeCapabilityManifest missing camelCase field '{key}'"
            );
        }

        let ticket = store.create_enroll_ticket(None)?;
        let ticket_json = serde_json::to_value(&ticket)?;
        for key in ["ticketUri", "sasCode", "expiresAt", "targetRole"] {
            assert!(
                ticket_json.get(key).is_some(),
                "MeshEnrollTicketResult missing camelCase field '{key}'"
            );
        }

        // Verify alias-level SuperNode ceiling enforcement (admin, desktop:view, desktop:control)
        let stripped = enforce_role_scope_ceiling(
            "super_node",
            &[
                "read".into(),
                "admin".into(),
                "approve".into(),
                "desktop:view".into(),
                "desktop:control".into(),
                "tunnel".into(),
            ],
        );
        assert_eq!(stripped, vec!["read".to_string(), "tunnel".to_string()]);

        Ok(())
    }

    #[test]
    fn test_sync_live_self_identity_and_upsert_live_mesh_peer_satisfy_schema() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        let caps = sample_caps();

        // Pre-initialize a solitary local mesh (simulating UI auto-init before joining another PC)
        let solitary = store.init_mesh_identity(Some("Keel Connect".into()), caps.clone(), None)?;
        assert_eq!(solitary.status.nodes.len(), 1);

        // Now sync into a new live mesh_id + real device_keys node_id
        let now = chrono::Utc::now().timestamp();
        store.sync_live_self_identity(
            "mesh_live_001",
            "My Desktop Mesh",
            "node_self_real",
            "enc_self_real",
            "workstation",
            &["read".into(), "interact".into(), "exec".into()],
            &caps,
            None,
            now,
            now + 86_400,
            2,
        )?;

        // Upsert a live remote PC peer (previously failed on NOT NULL mesh_id / cert_epoch!)
        store.upsert_live_mesh_peer(
            "mesh_live_001",
            "node_admin_pc",
            "admin",
            "windows",
            "Home-PC",
            &["read".into(), "interact".into(), "mesh_admin".into()],
            "windows",
            "x86_64",
            true,
            "lan_direct",
            Some(4),
            &["os:windows".into()],
            &[],
            now,
            now + 86_400,
            2,
        )?;

        let status = store.get_mesh_status(caps, None)?;
        assert_eq!(status.mesh_id.as_deref(), Some("mesh_live_001"));
        assert_eq!(status.self_node_id.as_deref(), Some("node_self_real"));
        assert_eq!(status.self_role, "workstation");
        assert_eq!(status.nodes.len(), 2);
        assert_eq!(status.online_count, 2);
        let remote = status.nodes.iter().find(|n| !n.is_self).unwrap();
        assert_eq!(remote.display_name, "Home-PC");
        assert_eq!(remote.platform, "windows");
        assert!(remote.online);

        Ok(())
    }

    #[test]
    fn test_sync_live_self_identity_migrates_local_bots_and_heals_localhost() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().join(".keel"))?;
        let mut caps = sample_caps();
        caps.hostname = "dev-macbook".to_string();

        // 1. Seed initial local identity + local bot bound to old self_node_id
        let init = store.init_mesh_identity(Some("Keel Connect".into()), caps.clone(), None)?;
        let old_self_id = init.status.self_node_id.clone().unwrap();
        let local_bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "PR 审查".into(),
            handle: "@pr-review".into(),
            description: Some("local".into()),
            host_node_id: Some(old_self_id.clone()),
            host_node_name: Some("dev-macbook".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: None,
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;

        // 2. Sync to a new live self_node_id while hostname temporarily glitched to "localhost"
        let now = chrono::Utc::now().timestamp();
        let mut glitch_caps = caps.clone();
        glitch_caps.hostname = "localhost".to_string();
        store.sync_live_self_identity(
            "mesh_live_002",
            "Keel Connect",
            "node_self_new_hex",
            "enc_self_new",
            "workstation",
            &["read".into(), "interact".into(), "exec".into()],
            &glitch_caps,
            None,
            now,
            now + 86_400,
            2,
        )?;

        // Bot previously bound to `old_self_id` must already be migrated to `node_self_new_hex`
        let bots_after_sync = store.list_shared_bots()?;
        let migrated_bot = bots_after_sync.iter().find(|b| b.id == local_bot.id).unwrap();
        assert_eq!(migrated_bot.host_node_id, "node_self_new_hex");

        // 3. Also simulate a pre-existing orphaned local bot from an older build + a real remote bot
        store.upsert_live_mesh_peer(
            "mesh_live_002",
            "node_remote_srv",
            "super_node",
            "linux",
            "prod-linux",
            &["read".into(), "exec".into()],
            "linux",
            "x86_64",
            true,
            "wan_direct",
            Some(20),
            &["os:linux".into()],
            &[],
            now,
            now + 86_400,
            2,
        )?;
        let orphan_bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "孤儿本地Bot".into(),
            handle: "@orphan-local".into(),
            description: Some("orphan".into()),
            host_node_id: Some("dead_previous_self_node_id".into()),
            host_node_name: Some("dev-macbook".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: None,
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;
        let remote_bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "远端服务器管家".into(),
            handle: "@srv-admin".into(),
            description: Some("remote".into()),
            host_node_id: Some("node_remote_srv".into()),
            host_node_name: Some("prod-linux".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: None,
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: None,
        })?;

        // 4. Startup self-healing must restore self display_name from `localhost` -> real hostname,
        //    rebind orphan_bot to `node_self_new_hex`, and leave `remote_bot` untouched!
        let healed = store.reconcile_local_self_identity_and_bots(
            "dev-macbook",
            &["dev-macbook".into(), "localhost".into()],
        )?;
        assert!(healed >= 2);

        let nodes = store.list_mesh_nodes(None)?;
        let self_node = nodes.iter().find(|n| n.is_self).unwrap();
        assert_eq!(self_node.display_name, "dev-macbook");

        let bots = store.list_shared_bots()?;
        let healed_orphan = bots.iter().find(|b| b.id == orphan_bot.id).unwrap();
        assert_eq!(healed_orphan.host_node_id, "node_self_new_hex");
        assert_eq!(healed_orphan.host_node_name, "dev-macbook");

        let untouched_remote = bots.iter().find(|b| b.id == remote_bot.id).unwrap();
        assert_eq!(untouched_remote.host_node_id, "node_remote_srv");
        assert_eq!(untouched_remote.host_node_name, "prod-linux");

        Ok(())
    }

    #[test]
    fn supervisor_bot_flag_exclusivity_and_native_guard() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open_in_dir(dir.path().to_path_buf())?;

        // 1. Create Supervisor Bot A
        let bot_a = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "研发主管 A".into(),
            handle: "@chief-a".into(),
            description: Some("Supervisor A".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("本机".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })?;
        assert!(bot_a.is_supervisor);

        // 2. Runtime status update with `is_supervisor: None` preserves existing supervisor flag
        let bot_a_updated = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some(bot_a.id.clone()),
            name: bot_a.name.clone(),
            handle: bot_a.handle.clone(),
            description: Some(bot_a.description.clone()),
            host_node_id: Some(bot_a.host_node_id.clone()),
            host_node_name: Some(bot_a.host_node_name.clone()),
            engine: bot_a.engine.as_str().to_string(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("running".into()),
            scope_summary: None,
            thread_id: Some("thr-chief-a".into()),
            last_run_at: Some("now".into()),
            last_summary: Some("working".into()),
            is_supervisor: None,
        })?;
        assert!(bot_a_updated.is_supervisor);

        // 3. Promoting Bot B clears Bot A so at most one default supervisor exists
        let bot_b = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "研发主管 B".into(),
            handle: "@chief-b".into(),
            description: Some("Supervisor B".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("本机".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })?;
        assert!(bot_b.is_supervisor);

        let all = store.list_shared_bots()?;
        let a_after = all.iter().find(|b| b.id == bot_a.id).unwrap();
        let b_after = all.iter().find(|b| b.id == bot_b.id).unwrap();
        assert!(!a_after.is_supervisor, "previous supervisor A must be cleared");
        assert!(b_after.is_supervisor, "new supervisor B must be active");

        // 4. User-created custom `@keel` bot can be created, promoted to supervisor, and deleted
        let custom_keel = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: None,
            name: "Custom Keel Supervisor".into(),
            handle: "@keel".into(),
            description: Some("User-created @keel bot".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("本机".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: None,
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })?;
        assert!(!custom_keel.is_native);
        assert!(custom_keel.is_supervisor);
        assert_eq!(custom_keel.handle, "@keel");
        let b_after_keel = store.get_shared_bot(&bot_b.id)?.unwrap();
        assert!(
            !b_after_keel.is_supervisor,
            "promoting user-created @keel must clear previous supervisor B"
        );
        assert!(store.delete_shared_bot(&custom_keel.id)?);
        assert!(store.get_shared_bot(&custom_keel.id)?.is_none());

        Ok(())
    }

    #[test]
    fn node_transport_config_survives_repeated_live_peer_upserts() -> Result<()> {
        let dir = TempDir::new()?;
        let store = Store::open_in_dir(dir.path().to_path_buf())?;
        let caps = NodeCapabilityManifest {
            os: "macos".to_string(),
            arch: "arm64".to_string(),
            hostname: "mac-admin".to_string(),
            tools: Vec::new(),
            engines: Vec::new(),
            bound_repos: Vec::new(),
            free_disk_gb: 50.0,
            disk_budget_gb: 8,
            probed_at: chrono::Utc::now().to_rfc3339(),
        };
        store.init_mesh_identity(Some("Test Mesh".to_string()), caps.clone(), None)?;
        let status = store.get_mesh_status(caps.clone(), None)?;
        let mesh_id = status.mesh_id.unwrap();
        let peer_id = "a".repeat(64);
        let now = chrono::Utc::now().timestamp();

        store.upsert_live_mesh_peer(
            &mesh_id,
            &peer_id,
            "super_node",
            "linux",
            "hk-server",
            &["read".into(), "interact".into()],
            "linux",
            "x86_64",
            true,
            "public_relay",
            Some(210),
            &["super-node".into()],
            &[],
            now,
            now + 86_400,
            1,
        )?;

        store.upsert_node_transport(&MeshNodeTransportConfig {
            node_id: peer_id.clone(),
            transport_mode: MeshTransportMode::Auto,
            ssh_target: Some("ubuntu@203.0.113.10".to_string()),
            ssh_port: Some(2222),
            ssh_identity_file: None,
            remote_api_port: 8790,
            host_key_policy: SshHostKeyPolicy::AcceptNew,
        })?;

        for round in 0..3 {
            store.upsert_live_mesh_peer(
                &mesh_id,
                &peer_id,
                "super_node",
                "linux",
                "hk-server",
                &["read".into(), "interact".into()],
                "linux",
                "x86_64",
                true,
                "public_relay",
                Some(200 + round),
                &["super-node".into()],
                &[],
                now,
                now + 86_400,
                1,
            )?;
        }

        let after = store.get_mesh_status(caps, None)?;
        let peer = after
            .nodes
            .iter()
            .find(|n| n.node_id == peer_id)
            .expect("peer present");
        assert_eq!(peer.transport_mode, Some(MeshTransportMode::Auto));
        assert_eq!(peer.ssh_target.as_deref(), Some("ubuntu@203.0.113.10"));
        assert_eq!(peer.ssh_port, Some(2222));
        assert_eq!(peer.remote_api_port, Some(8790));
        assert_eq!(peer.host_key_policy, Some(SshHostKeyPolicy::AcceptNew));
        Ok(())
    }

    /// Helper: simulate an existing v0.4.24 database before `pruned_native_keel_bot_v1` ran.
    fn reset_prune_native_migration_sentinel(conn: &Connection) -> Result<()> {
        conn.execute(
            "DELETE FROM meta WHERE key = 'pruned_native_keel_bot_v1'",
            [],
        )?;
        Ok(())
    }

    fn insert_raw_shared_bot(
        conn: &Connection,
        id: &str,
        name: &str,
        handle: &str,
        thread_id: Option<&str>,
        is_native: i64,
        is_supervisor: i64,
    ) -> Result<()> {
        let now = "2026-01-10T08:00:00Z";
        conn.execute(
            r#"
            INSERT INTO shared_bots (
                id, name, handle, description, host_node_id, host_node_name, engine,
                model_id, effort, schedule_cron, status, scope_summary, thread_id,
                last_run_at, last_summary, is_native, is_supervisor, created_at, updated_at
            ) VALUES (?1, ?2, ?3, '', 'local', 'MacBook', 'AGY', NULL, NULL, NULL,
                      'online', '', ?4, NULL, NULL, ?5, ?6, ?7, ?7)
            "#,
            params![id, name, handle, thread_id, is_native, is_supervisor, now],
        )?;
        Ok(())
    }

    fn insert_raw_thread(
        conn: &Connection,
        id: &str,
        slug: &str,
        thread_source: Option<&str>,
        delegated_agent_handle: Option<&str>,
        stream_json: &str,
        updated_at: &str,
    ) -> Result<()> {
        conn.execute(
            r#"
            INSERT INTO threads (
                id, slug, repo, project_state, ambient, thread_source,
                delegated_agent_handle, stream_json, sort_order, created_at, updated_at
            ) VALUES (?1, ?2, 'global', 'chat', 'emerald', ?3, ?4, ?5, 0, ?6, ?6)
            "#,
            params![
                id,
                slug,
                thread_source,
                delegated_agent_handle,
                stream_json,
                updated_at
            ],
        )?;
        Ok(())
    }

    #[test]
    fn fresh_store_has_zero_bots_zero_threads_and_no_mascot_tables() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let store = Store::open_in_dir(data_dir)?;

        assert!(store.list_shared_bots()?.is_empty());
        assert!(store.list_threads()?.is_empty());
        assert!(store.get_shared_bot("keel-native-mascot")?.is_none());

        let conn = store.lock_conn()?;
        let bot_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM shared_bots", [], |r| r.get(0))?;
        assert_eq!(bot_count, 0);

        let mascot_tables: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('mascot_insight_cache', 'mascot_adaptation_history')",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(mascot_tables, 0);

        let sentinel: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'pruned_native_keel_bot_v1'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        assert_eq!(sentinel.as_deref(), Some("1"));
        Ok(())
    }

    #[test]
    fn prune_native_keel_bot_deletes_empty_shells_and_drops_mascot_tables() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let conn = store.lock_conn()?;
            reset_prune_native_migration_sentinel(&conn)?;
            // Simulate a DB where `thread_flags` has never been lazily created and legacy mascot tables exist
            conn.execute_batch(
                r#"
                DROP TABLE IF EXISTS thread_flags;
                CREATE TABLE mascot_insight_cache (id INTEGER PRIMARY KEY, summary TEXT);
                CREATE TABLE mascot_adaptation_history (id TEXT PRIMARY KEY, title TEXT);
                "#,
            )?;
            insert_raw_shared_bot(
                &conn,
                "keel-native-mascot",
                "Keel",
                "@keel",
                Some("bot-chat-empty"),
                1,
                0,
            )?;
            insert_raw_thread(
                &conn,
                "bot-chat-empty",
                "Keel (@keel)",
                Some("bot"),
                Some("@keel"),
                "[]",
                "2026-01-11T09:00:00Z",
            )?;
            insert_raw_thread(
                &conn,
                "bot-chat-secondary-empty",
                "Keel · 新对话",
                Some("bot"),
                Some("@keel"),
                "   ",
                "2026-01-11T09:05:00Z",
            )?;
            insert_raw_thread(
                &conn,
                "bot-direct:keel-native-mascot",
                "Keel",
                Some("bot"),
                Some("@keel"),
                "[]",
                "2026-01-11T09:10:00Z",
            )?;
            // Also seed queue rows for the empty shell to verify full cleanup
            conn.execute(
                "INSERT INTO thread_queue_state (thread_id, queue_seq, updated_at) VALUES ('bot-chat-empty', 1, '2026-01-11T09:00:00Z')",
                [],
            )?;
            // Unrelated regular thread must survive untouched
            insert_raw_thread(
                &conn,
                "thr-normal-keep",
                "Regular Chat",
                Some("user"),
                None,
                "[]",
                "2026-01-11T10:00:00Z",
            )?;
        }

        let upgraded = Store::open_in_dir(data_dir)?;
        assert!(upgraded.list_shared_bots()?.is_empty());
        assert!(upgraded.get_thread("bot-chat-empty")?.is_none());
        assert!(upgraded.get_thread("bot-chat-secondary-empty")?.is_none());
        assert!(upgraded.get_thread("bot-direct:keel-native-mascot")?.is_none());
        assert!(upgraded.get_thread("thr-normal-keep")?.is_some());

        let conn = upgraded.lock_conn()?;
        let raw_bot_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM shared_bots", [], |r| r.get(0))?;
        assert_eq!(raw_bot_count, 0);
        let flag_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM thread_flags", [], |r| r.get(0))?;
        assert_eq!(flag_count, 0, "deleted empty shells must not leave orphan thread_flags");
        let queue_state_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM thread_queue_state WHERE thread_id = 'bot-chat-empty'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(queue_state_count, 0);
        let mascot_tables: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('mascot_insight_cache', 'mascot_adaptation_history')",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(mascot_tables, 0);
        Ok(())
    }

    #[test]
    fn prune_native_keel_bot_archives_non_empty_history_without_mutating_updated_at() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let original_updated_at = "2026-01-15T08:30:00Z";
        let sample_stream = serde_json::json!([
            {"kind": "user", "id": "u1", "time": "08:30", "text": "hello keel"},
            {"kind": "assistant", "id": "a1", "time": "08:30", "text": "hi there"}
        ])
        .to_string();

        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let conn = store.lock_conn()?;
            reset_prune_native_migration_sentinel(&conn)?;
            // Drop thread_flags to prove migration creates it before archiving on fresh DBs
            conn.execute_batch("DROP TABLE IF EXISTS thread_flags;")?;

            insert_raw_shared_bot(
                &conn,
                "keel-native-mascot",
                "Keel",
                "@keel",
                Some("thr-keel-legacy-json"),
                1,
                0,
            )?;
            // 1. Thread with messages in legacy stream_json
            insert_raw_thread(
                &conn,
                "thr-keel-legacy-json",
                "Keel (@keel)",
                Some("bot"),
                Some("@keel"),
                &sample_stream,
                original_updated_at,
            )?;
            // 2. Thread with empty stream_json but normalized rows in thread_messages
            insert_raw_thread(
                &conn,
                "thr-keel-normalized",
                "Keel · 新对话",
                Some("bot"),
                Some("@keel"),
                "[]",
                original_updated_at,
            )?;
            conn.execute(
                r#"
                INSERT INTO thread_messages (id, thread_id, seq, payload_json, created_at)
                VALUES ('m1', 'thr-keel-normalized', 1, '{"kind":"user","id":"u1","time":"08:30","text":"hi"}', ?1)
                "#,
                params![original_updated_at],
            )?;
        }

        let upgraded = Store::open_in_dir(data_dir.clone())?;
        assert!(upgraded.list_shared_bots()?.is_empty());

        for tid in ["thr-keel-legacy-json", "thr-keel-normalized"] {
            let thread = upgraded
                .get_thread(tid)?
                .unwrap_or_else(|| panic!("non-empty thread {tid} must be preserved"));
            assert_eq!(thread.thread_source, None, "thread_source must be cleared");
            assert_eq!(
                thread.delegated_agent_handle, None,
                "delegated_agent_handle must be cleared"
            );

            let conn = upgraded.lock_conn()?;
            let updated_at: String = conn.query_row(
                "SELECT updated_at FROM threads WHERE id = ?1",
                params![tid],
                |r| r.get(0),
            )?;
            assert_eq!(
                updated_at, original_updated_at,
                "migration must not mutate threads.updated_at"
            );
            let archived: i64 = conn.query_row(
                "SELECT archived FROM thread_flags WHERE thread_id = ?1",
                params![tid],
                |r| r.get(0),
            )?;
            assert_eq!(archived, 1, "non-empty thread {tid} must be archived");
        }

        let flags = crate::commands::search_export::list_thread_flags_in_dir(&data_dir)
            .map_err(|e| anyhow!(e))?;
        assert_eq!(flags.len(), 2);
        assert!(flags.iter().all(|f| f.archived && !f.pinned));
        Ok(())
    }

    #[test]
    fn prune_native_keel_bot_preserves_user_custom_keel_bot_and_its_threads() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let conn = store.lock_conn()?;
            reset_prune_native_migration_sentinel(&conn)?;

            // User-created custom `@keel` bot (is_native = 0) alongside native fallback (`@keel-native`)
            insert_raw_shared_bot(
                &conn,
                "bot-user-1",
                "My Custom Keel",
                "@keel",
                Some("thr-user-keel"),
                0,
                0,
            )?;
            insert_raw_shared_bot(
                &conn,
                "keel-native-mascot",
                "Keel",
                "@keel-native",
                Some("thr-native-empty"),
                1,
                0,
            )?;

            // Empty shell thread owned by user custom `@keel` + secondary unbound chat for custom `@keel`
            insert_raw_thread(
                &conn,
                "thr-user-keel",
                "My Custom Keel (@keel)",
                Some("bot"),
                Some("@keel"),
                "[]",
                "2026-01-12T10:00:00Z",
            )?;
            insert_raw_thread(
                &conn,
                "thr-user-keel-extra",
                "My Custom Keel · 新对话",
                Some("bot"),
                Some("@keel"),
                "[]",
                "2026-01-12T10:05:00Z",
            )?;
            // Empty shell thread owned by native `@keel-native`
            insert_raw_thread(
                &conn,
                "thr-native-empty",
                "Keel (@keel-native)",
                Some("bot"),
                Some("@keel-native"),
                "[]",
                "2026-01-12T10:10:00Z",
            )?;
        }

        let upgraded = Store::open_in_dir(data_dir.clone())?;
        let bots = upgraded.list_shared_bots()?;
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].id, "bot-user-1");
        assert_eq!(bots[0].handle, "@keel");
        assert!(!bots[0].is_native);

        // Native empty thread removed; both user custom `@keel` threads completely intact and unarchived
        assert!(upgraded.get_thread("thr-native-empty")?.is_none());
        for tid in ["thr-user-keel", "thr-user-keel-extra"] {
            let t = upgraded
                .get_thread(tid)?
                .unwrap_or_else(|| panic!("custom @keel thread {tid} must be preserved"));
            assert_eq!(t.thread_source.as_deref(), Some("bot"));
            assert_eq!(t.delegated_agent_handle.as_deref(), Some("@keel"));
        }
        let flags = crate::commands::search_export::list_thread_flags_in_dir(&data_dir)
            .map_err(|e| anyhow!(e))?;
        assert!(
            flags.is_empty(),
            "user custom @keel threads must not be archived: {flags:?}"
        );

        // Custom `@keel` bot supports promotion to supervisor and normal deletion
        let promoted = upgraded.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-user-1".into()),
            name: "My Custom Keel".into(),
            handle: "@keel".into(),
            description: Some("Updated".into()),
            host_node_id: Some("local".into()),
            host_node_name: Some("MacBook".into()),
            engine: "AGY".into(),
            model_id: None,
            effort: None,
            schedule_cron: None,
            status: Some("online".into()),
            scope_summary: None,
            thread_id: Some("thr-user-keel".into()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(true),
        })?;
        assert!(!promoted.is_native);
        assert!(promoted.is_supervisor);
        assert!(upgraded.delete_shared_bot("bot-user-1")?);
        assert!(upgraded.list_shared_bots()?.is_empty());

        // Extreme case-variant collision (`@Keel` custom vs `@keel` native) + pre-existing `thread_flags`
        {
            let conn = upgraded.lock_conn()?;
            reset_prune_native_migration_sentinel(&conn)?;
            insert_raw_shared_bot(
                &conn,
                "bot-user-case",
                "User Case Keel",
                "@Keel",
                Some("thr-user-case"),
                0,
                0,
            )?;
            insert_raw_shared_bot(
                &conn,
                "keel-native-mascot",
                "Keel",
                "@keel",
                Some("thr-native-pinned"),
                1,
                0,
            )?;
            insert_raw_thread(
                &conn,
                "thr-user-case",
                "User Case Keel (@Keel)",
                Some("bot"),
                Some("@Keel"),
                "[]",
                "2026-01-13T10:00:00Z",
            )?;
            insert_raw_thread(
                &conn,
                "thr-user-case-extra",
                "User Case Keel · 新对话",
                Some("bot"),
                Some("@Keel"),
                "[]",
                "2026-01-13T10:05:00Z",
            )?;
            insert_raw_thread(
                &conn,
                "thr-native-pinned",
                "Keel (@keel)",
                Some("bot"),
                Some("@keel"),
                r#"[{"kind":"user","id":"u1","time":"10:00","text":"pinned history"}]"#,
                "2026-01-13T10:10:00Z",
            )?;
            conn.execute(
                "INSERT INTO thread_flags (thread_id, pinned, archived, updated_at) VALUES ('thr-native-pinned', 1, 0, '2026-01-13T10:10:00Z')",
                [],
            )?;
        }

        let reopened = Store::open_in_dir(data_dir.clone())?;
        let bots_case = reopened.list_shared_bots()?;
        assert_eq!(bots_case.len(), 1);
        assert_eq!(bots_case[0].id, "bot-user-case");
        assert!(reopened.get_thread("thr-user-case")?.is_some());
        assert!(reopened.get_thread("thr-user-case-extra")?.is_some());
        let archived_pinned = reopened
            .get_thread("thr-native-pinned")?
            .expect("non-empty native thread must be kept and archived");
        assert_eq!(archived_pinned.thread_source, None);
        assert_eq!(archived_pinned.delegated_agent_handle, None);
        let flags_case = crate::commands::search_export::list_thread_flags_in_dir(&data_dir)
            .map_err(|e| anyhow!(e))?;
        let pinned_flag = flags_case
            .iter()
            .find(|f| f.thread_id == "thr-native-pinned")
            .expect("pre-existing thread_flags row must be updated on conflict");
        assert!(pinned_flag.archived, "ON CONFLICT must set archived = 1");
        assert!(pinned_flag.pinned, "ON CONFLICT must preserve existing pinned = 1");
        Ok(())
    }

    #[test]
    fn prune_native_keel_bot_is_idempotent_across_repeated_opens_and_never_reseeds() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let sample_stream = serde_json::json!([
            {"kind": "user", "id": "u1", "time": "10:00", "text": "ping"}
        ])
        .to_string();

        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let conn = store.lock_conn()?;
            reset_prune_native_migration_sentinel(&conn)?;
            insert_raw_shared_bot(
                &conn,
                "keel-native-mascot",
                "Keel",
                "@keel",
                Some("thr-native-hist"),
                1,
                0,
            )?;
            insert_raw_thread(
                &conn,
                "thr-native-hist",
                "Keel (@keel)",
                Some("bot"),
                Some("@keel"),
                &sample_stream,
                "2026-01-20T10:00:00Z",
            )?;
        }

        // Open 3 times consecutively -> idempotent, never resurrects native bot
        for round in 0..3 {
            let s = Store::open_in_dir(data_dir.clone())?;
            assert!(
                s.list_shared_bots()?.is_empty(),
                "round {round}: native bot must not resurrect"
            );
            assert!(
                s.get_shared_bot("keel-native-mascot")?.is_none(),
                "round {round}: get_shared_bot must not resurrect native bot"
            );
            let hist = s.get_thread("thr-native-hist")?.expect("history kept");
            assert_eq!(hist.thread_source, None);
            assert_eq!(hist.delegated_agent_handle, None);
        }

        // Creating a new custom `@keel` bot after migration survives subsequent reopens untouched
        {
            let s = Store::open_in_dir(data_dir.clone())?;
            let created = s.upsert_shared_bot(UpsertSharedBotRequest {
                id: None,
                name: "User Keel".into(),
                handle: "@keel".into(),
                description: None,
                host_node_id: Some("local".into()),
                host_node_name: Some("Local".into()),
                engine: "AGY".into(),
                model_id: None,
                effort: None,
                schedule_cron: None,
                status: None,
                scope_summary: None,
                thread_id: None,
                last_run_at: None,
                last_summary: None,
                is_supervisor: Some(true),
            })?;
            assert!(!created.is_native);
            assert!(created.is_supervisor);
        }

        let reopened = Store::open_in_dir(data_dir)?;
        let bots = reopened.list_shared_bots()?;
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].handle, "@keel");
        assert!(!bots[0].is_native);
        assert!(bots[0].is_supervisor);
        Ok(())
    }

    #[test]
    fn legacy_native_bot_todos_remain_readable_after_pruning() -> Result<()> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join(".keel");
        let todo_id: String;
        {
            let store = Store::open_in_dir(data_dir.clone())?;
            let outcome = store.bot_todo_create(crate::types::CreateBotTodoParams {
                bot_id: "keel-native-mascot".into(),
                bot_handle: "@keel".into(),
                bot_name: "Keel".into(),
                thread_id: "thr-legacy-keel".into(),
                repo_id: None,
                title: "Legacy native bot todo".into(),
                acceptance_criteria: "Still readable after native bot removal".into(),
                status: None,
                priority: Some("P2".into()),
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: Some("Keel".into()),
                actor_handle: Some("@keel".into()),
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: false,
            })?;
            todo_id = outcome.detail.todo.id.clone();

            let conn = store.lock_conn()?;
            reset_prune_native_migration_sentinel(&conn)?;
            insert_raw_shared_bot(
                &conn,
                "keel-native-mascot",
                "Keel",
                "@keel",
                Some("thr-legacy-keel"),
                1,
                0,
            )?;
            insert_raw_thread(
                &conn,
                "thr-legacy-keel",
                "Keel (@keel)",
                Some("bot"),
                Some("@keel"),
                "[]",
                "2026-01-21T10:00:00Z",
            )?;
        }

        let upgraded = Store::open_in_dir(data_dir)?;
        assert!(upgraded.list_shared_bots()?.is_empty());

        let listed =
            upgraded.bot_todo_list(crate::types::ListBotTodosParams::default())?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, todo_id);
        assert_eq!(listed[0].bot_id, "keel-native-mascot");

        let detail = upgraded
            .bot_todo_get_detail(&todo_id, None)?
            .expect("legacy bot_todo detail must remain readable");
        assert_eq!(detail.todo.title, "Legacy native bot todo");
        assert!(!detail.activities.is_empty());
        Ok(())
    }
}

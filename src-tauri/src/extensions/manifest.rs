use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use url::Url;

pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
pub const MAX_WORKER_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PANEL_TOTAL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtError {
    pub code: &'static str,
    pub message: String,
    pub detail: Option<Value>,
}

impl ExtError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(code: &'static str, message: impl Into<String>, detail: Value) -> Self {
        Self {
            code,
            message: message.into(),
            detail: Some(detail),
        }
    }

    pub fn to_ipc_string(&self) -> String {
        format!("{}: {}", self.code, self.message)
    }
}

impl std::fmt::Display for ExtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ExtError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionSourceKind {
    Builtin,
    Directory,
    LocalLink,
    Archive,
    GitUrl,
}

impl ExtensionSourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Directory => "directory",
            Self::LocalLink => "local_link",
            Self::Archive => "archive",
            Self::GitUrl => "git_url",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim() {
            "builtin" => Self::Builtin,
            "local_link" => Self::LocalLink,
            "archive" => Self::Archive,
            "git_url" => Self::GitUrl,
            _ => Self::Directory,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionManifestFormat {
    Builtin,
    TomlLegacy,
    BundleV1,
}

impl ExtensionManifestFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::TomlLegacy => "toml_legacy",
            Self::BundleV1 => "bundle_v1",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim() {
            "builtin" => Self::Builtin,
            "toml_legacy" => Self::TomlLegacy,
            _ => Self::BundleV1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionGrantStatus {
    NotRequired,
    Granted,
    GrantPending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretProtectionKind {
    OsKeyring,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedOriginEntry {
    pub origin: String,
    pub methods: Vec<String>,
    pub setting_key: Option<String>,
    pub approved_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingOriginPrompt {
    pub setting_key: String,
    pub origin: String,
    pub methods: Vec<String>,
}

fn default_category() -> String {
    "ADE 扩展".to_string()
}

fn default_author() -> String {
    "local".to_string()
}

fn default_stage_icon() -> String {
    "blocks".to_string()
}

fn default_status_tone() -> String {
    "neutral".to_string()
}

fn default_command_action() -> String {
    "worker_command".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestStageTab {
    pub title: String,
    #[serde(default = "default_stage_icon")]
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestStatusBar {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default = "default_status_tone")]
    pub tone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestCommand {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keywords: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keybinding: Option<String>,
    #[serde(default = "default_command_action")]
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestSettingField {
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(rename = "type")]
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(rename = "enum", default, skip_serializing_if = "Option::is_none")]
    pub r#enum: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enum_labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    pub default: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum ManifestCapability {
    #[serde(rename = "storage:own")]
    StorageOwn,
    #[serde(rename = "secrets:own")]
    SecretsOwn,
    #[serde(rename = "settings:own")]
    SettingsOwn,
    #[serde(rename = "notifications:show")]
    NotificationsShow,
    #[serde(rename = "shell:openExternal")]
    ShellOpenExternal,
    #[serde(rename = "navigation:open")]
    NavigationOpen,
    #[serde(rename = "bots:list")]
    BotsList,
    #[serde(rename = "network:http", rename_all = "camelCase")]
    NetworkHttp {
        #[serde(default)]
        allow_setting_origins: Vec<String>,
        #[serde(default)]
        allow_static_origins: Vec<String>,
        methods: Vec<String>,
    },
    #[serde(rename = "bots:dispatch", rename_all = "camelCase")]
    BotsDispatch {
        #[serde(default = "default_true")]
        allow_todo_create: bool,
    },
}

impl ManifestCapability {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::StorageOwn => "storage:own",
            Self::SecretsOwn => "secrets:own",
            Self::SettingsOwn => "settings:own",
            Self::NotificationsShow => "notifications:show",
            Self::ShellOpenExternal => "shell:openExternal",
            Self::NavigationOpen => "navigation:open",
            Self::BotsList => "bots:list",
            Self::NetworkHttp { .. } => "network:http",
            Self::BotsDispatch { .. } => "bots:dispatch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionManifestV1 {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub manifest_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_logo: Option<String>,
    pub execution: String,
    pub entry: ManifestEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_tab: Option<ManifestStageTab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_bar: Option<ManifestStatusBar>,
    #[serde(default)]
    pub commands: Vec<ManifestCommand>,
    #[serde(default)]
    pub settings: Vec<ManifestSettingField>,
    pub capabilities: Vec<ManifestCapability>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionDescriptor {
    pub id: String,
    pub name: String,
    pub version: String,
    pub category: String,
    pub author: String,
    pub desc: String,
    pub vendor_logo: Option<String>,
    pub source_kind: ExtensionSourceKind,
    pub manifest_format: ExtensionManifestFormat,
    pub source_path: Option<String>,
    pub is_symlink: bool,
    pub has_shadowed_directory: bool,
    pub bundle_sha256: Option<String>,
    pub last_reloaded_at: Option<String>,
    pub installed: bool,
    pub connected: Option<bool>,
    pub panel_enabled: Option<bool>,
    pub grant_status: ExtensionGrantStatus,
    pub capability_fingerprint: Option<String>,
    pub granted_capabilities: Vec<ManifestCapability>,
    pub approved_origins: Vec<ApprovedOriginEntry>,
    pub pending_origins: Vec<PendingOriginPrompt>,
    pub secret_protection: SecretProtectionKind,
    pub manifest: Option<ExtensionManifestV1>,
    pub load_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtReloadResult {
    pub descriptor: ExtensionDescriptor,
    pub bundle_changed: bool,
    pub reconsent_required: bool,
    pub previous_capabilities: Vec<ManifestCapability>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtRemoveRequest {
    pub ext_id: String,
    #[serde(default)]
    pub purge_data_and_secrets: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtRemoveResult {
    pub ext_id: String,
    pub removed_source_kind: ExtensionSourceKind,
    pub files_deleted: bool,
    pub data_purged: bool,
    pub fallback_descriptor: Option<ExtensionDescriptor>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtToggleRequest {
    pub ext_id: String,
    pub installed: bool,
    #[serde(default)]
    pub approve_capabilities: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtApproveOriginRequest {
    pub ext_id: String,
    pub origin: String,
    pub setting_key: Option<String>,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub revoke: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionGrantRecord {
    pub ext_id: String,
    pub capability_fingerprint: String,
    pub approved_origins: Vec<ApprovedOriginEntry>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtBundleTarget {
    Worker,
    Panel,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtReadBundleRequest {
    pub ext_id: String,
    pub target: ExtBundleTarget,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtBundlePayload {
    pub ext_id: String,
    pub version: String,
    pub target: ExtBundleTarget,
    pub entry_path: String,
    pub content: String,
    pub mime_type: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtCallerSurface {
    Worker,
    Panel,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtHostCallRequest {
    pub ext_id: String,
    pub caller: ExtCallerSurface,
    pub request_id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub user_gesture: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtHostError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtHostCallResponse {
    pub ok: bool,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ExtHostError>,
}

impl ExtHostCallResponse {
    pub fn ok(request_id: impl Into<String>, result: Value) -> Self {
        Self {
            ok: true,
            request_id: request_id.into(),
            result: Some(result),
            error: None,
        }
    }

    pub fn err(request_id: impl Into<String>, err: ExtError) -> Self {
        Self {
            ok: false,
            request_id: request_id.into(),
            result: None,
            error: Some(ExtHostError {
                code: err.code.to_string(),
                message: err.message,
                detail: err.detail,
            }),
        }
    }
}

pub fn builtin_extension_ids() -> HashSet<String> {
    crate::store::seed::seed_extensions()
        .into_iter()
        .map(|e| e.id)
        .collect()
}

pub fn is_reserved_extension_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.starts_with("builtin-") {
        return true;
    }
    builtin_extension_ids().contains(trimmed)
}

pub fn is_valid_extension_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.len() < 2 || bytes.len() > 64 {
        return false;
    }
    let is_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum(bytes[0]) || !is_alnum(bytes[bytes.len() - 1]) {
        return false;
    }
    bytes.iter().all(|&b| is_alnum(b) || b == b'-')
}

pub fn is_valid_semver(version: &str) -> bool {
    let (core, pre) = match version.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (version, None),
    };
    let mut parts = core.split('.');
    for _ in 0..3 {
        let Some(p) = parts.next() else {
            return false;
        };
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    if parts.next().is_some() {
        return false;
    }
    if let Some(p) = pre {
        if p.is_empty()
            || !p
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return false;
        }
    }
    true
}

pub fn is_valid_setting_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_valid_status_bar_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 48 {
        return false;
    }
    let is_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum(bytes[0]) {
        return false;
    }
    bytes
        .iter()
        .all(|&b| is_alnum(b) || b == b'_' || b == b'-')
}

fn is_valid_command_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.len() < 2 || bytes.len() > 96 {
        return false;
    }
    let is_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum(bytes[0]) {
        return false;
    }
    bytes
        .iter()
        .all(|&b| is_alnum(b) || b == b'.' || b == b'_' || b == b'-')
}

/// Shared SSRF IP classifier used by manifest validation, origin approval, and live `network.fetch`.
/// Unconditionally blocks loopback (`127.0.0.0/8`, `::1`), unspecified (`0.0.0.0`, `::`),
/// link-local / cloud metadata (`169.254.0.0/16`, `fe80::/10`, AWS IPv6 IMDS `fd00:ec2::254`),
/// IPv4-embedding IPv6 transition prefixes (IPv4-mapped, IPv4-compatible, NAT64 `64:ff9b::/96` &
/// `64:ff9b:1::/48`, 6to4 `2002::/16`), and multicast/broadcast ranges, while allowing explicitly
/// authorized public and RFC 1918 / `100.64.0.0/10` intranet hosts.
pub fn is_ssrf_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_ssrf_blocked_v4(v4),
        IpAddr::V6(v6) => is_ssrf_blocked_v6(v6),
    }
}

fn is_ssrf_blocked_v4(v4: Ipv4Addr) -> bool {
    v4.is_loopback()
        || v4.is_unspecified()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.octets()[0] == 0
}

fn is_ssrf_blocked_v6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_ssrf_blocked_v4(mapped);
    }
    if let Some(compat) = v6.to_ipv4() {
        if !v6.is_unspecified() && !v6.is_loopback() && is_ssrf_blocked_v4(compat) {
            return true;
        }
    }
    let segs = v6.segments();
    // NAT64 well-known prefix (64:ff9b::/96) & local-use (64:ff9b:1::/48)
    let is_nat64_wk = segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0;
    let is_nat64_local = segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001;
    if is_nat64_wk || is_nat64_local {
        let embedded = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        if is_ssrf_blocked_v4(embedded) {
            return true;
        }
    }
    // 6to4 prefix (2002::/16) embeds IPv4 in segments[1..=2]
    if segs[0] == 0x2002 {
        let embedded = Ipv4Addr::new(
            (segs[1] >> 8) as u8,
            (segs[1] & 0xff) as u8,
            (segs[2] >> 8) as u8,
            (segs[2] & 0xff) as u8,
        );
        if is_ssrf_blocked_v4(embedded) {
            return true;
        }
    }
    // AWS IPv6 IMDS (`fd00:ec2::254`)
    if segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254] {
        return true;
    }
    let is_unicast_link_local = (segs[0] & 0xffc0) == 0xfe80;
    v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || is_unicast_link_local
}

/// Parse legacy/obfuscated IPv4 host forms (decimal integer, octal integer, hex integer,
/// dotted octal/hex/short forms such as `0177.0.0.1` or `127.1`).
fn parse_noncanonical_ipv4(host: &str) -> Option<Ipv4Addr> {
    let parse_part = |part: &str| -> Option<u32> {
        if part.is_empty() {
            return None;
        }
        if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).ok()
        } else if part.len() > 1 && part.starts_with('0') {
            u32::from_str_radix(part, 8).ok()
        } else {
            part.parse::<u32>().ok()
        }
    };

    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let nums: Option<Vec<u32>> = parts.iter().map(|p| parse_part(p)).collect();
    let nums = nums?;
    let val = match nums.as_slice() {
        [a] => *a,
        [a, b] if *a <= 0xff && *b <= 0xff_ffff => (a << 24) | b,
        [a, b, c] if *a <= 0xff && *b <= 0xff && *c <= 0xffff => (a << 24) | (b << 16) | c,
        [a, b, c, d] if *a <= 0xff && *b <= 0xff && *c <= 0xff && *d <= 0xff => {
            (a << 24) | (b << 16) | (c << 8) | d
        }
        _ => return None,
    };
    Some(Ipv4Addr::from(val))
}

pub fn strip_ipv6_brackets(host: &str) -> &str {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
}

pub fn is_ssrf_blocked_host(host: &str) -> bool {
    let trimmed = strip_ipv6_brackets(host)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed == "localhost"
        || trimmed.ends_with(".localhost")
        || trimmed == "ip6-localhost"
        || trimmed == "ip6-loopback"
    {
        return true;
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return is_ssrf_blocked_ip(ip);
    }
    if let Some(v4) = parse_noncanonical_ipv4(&trimmed) {
        return is_ssrf_blocked_v4(v4);
    }
    false
}

/// Parse and normalize an HTTP(S) origin string (`http://host[:port]` or `https://host[:port]`).
/// Rejects paths (other than empty/`/`), query strings, fragments, and userinfo.
pub fn normalize_http_origin(raw: &str) -> Result<String, ExtError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ExtError::new("ERR_INVALID_PARAMS", "Origin 不能为空"));
    }
    let parsed = Url::parse(trimmed).map_err(|err| {
        ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("非法的 HTTP Origin '{trimmed}': {err}"),
        )
    })?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("Origin 仅允许 http:// 或 https:// 协议，收到 '{scheme}'"),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "Origin 不允许包含用户名或密码",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "Origin 不允许包含查询参数或锚点",
        ));
    }
    if !parsed.path().is_empty() && parsed.path() != "/" {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("Origin 不允许包含路径 '{}'", parsed.path()),
        ));
    }
    extract_url_origin(&parsed)
}

/// Extract canonical `scheme://host[:port]` from an already-parsed HTTP(S) URL.
pub fn extract_url_origin(parsed: &Url) -> Result<String, ExtError> {
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("仅支持 http/https URL，收到 '{scheme}'"),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ExtError::new("ERR_INVALID_PARAMS", "URL 缺少合法主机名"))?
        .to_ascii_lowercase();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let origin = match parsed.port() {
        Some(port) if port != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    };
    Ok(origin)
}

pub fn validate_http_method(method: &str) -> Result<String, ExtError> {
    let upper = method.trim().to_ascii_uppercase();
    match upper.as_str() {
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" => Ok(upper),
        other => Err(ExtError::new(
            "ERR_METHOD_NOT_ALLOWED",
            format!("不支持的 HTTP 方法 '{other}'"),
        )),
    }
}

pub fn validate_setting_value(field: &ManifestSettingField, val: &Value) -> Result<(), ExtError> {
    match field.r#type.as_str() {
        "string" => {
            let s = val.as_str().ok_or_else(|| {
                ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' 必须为字符串", field.key),
                )
            })?;
            if let Some(ref allowed) = field.r#enum {
                if !allowed.iter().any(|opt| opt == s) {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 的值不在允许枚举范围内", field.key),
                    ));
                }
            }
            if field.format.as_deref() == Some("http-origin") && !s.trim().is_empty() {
                let normalized = normalize_http_origin(s)?;
                if let Ok(parsed) = Url::parse(&normalized) {
                    if let Some(host) = parsed.host_str() {
                        if is_ssrf_blocked_host(host) {
                            return Err(ExtError::new(
                                "ERR_SSRF_BLOCKED",
                                format!("设置项 '{}' 的 Origin '{normalized}' 命中 SSRF 封禁规则", field.key),
                            ));
                        }
                    }
                }
            }
        }
        "integer" => {
            let n = if let Some(i) = val.as_i64() {
                i as f64
            } else if let Some(u) = val.as_u64() {
                u as f64
            } else {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' 必须为整数", field.key),
                ));
            };
            if let Some(min) = field.minimum {
                if n < min {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 不能小于 {min}", field.key),
                    ));
                }
            }
            if let Some(max) = field.maximum {
                if n > max {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 不能大于 {max}", field.key),
                    ));
                }
            }
        }
        "number" => {
            let n = val
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 必须为有限数字", field.key),
                    )
                })?;
            if let Some(min) = field.minimum {
                if n < min {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 不能小于 {min}", field.key),
                    ));
                }
            }
            if let Some(max) = field.maximum {
                if n > max {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 不能大于 {max}", field.key),
                    ));
                }
            }
        }
        "boolean" => {
            if !val.is_boolean() {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' 必须为布尔值", field.key),
                ));
            }
        }
        other => {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("设置项 '{}' 声明了不支持的类型 '{other}'", field.key),
            ));
        }
    }
    Ok(())
}

/// Parse raw JSON bytes into `ExtensionManifestV1` and run full Schema + cross-field validation.
pub fn parse_and_validate_manifest_bytes(
    raw_bytes: &[u8],
    expected_dir_name: Option<&str>,
) -> Result<ExtensionManifestV1, ExtError> {
    if raw_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!(
                "keel-extension.json 大小超出上限（{} > {} 字节）",
                raw_bytes.len(),
                MAX_MANIFEST_BYTES
            ),
        ));
    }
    let manifest: ExtensionManifestV1 = serde_json::from_slice(raw_bytes).map_err(|err| {
        ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("keel-extension.json 解析失败: {err}"),
        )
    })?;
    validate_manifest(&manifest, expected_dir_name)?;
    Ok(manifest)
}

pub fn validate_manifest(
    manifest: &ExtensionManifestV1,
    expected_dir_name: Option<&str>,
) -> Result<(), ExtError> {
    if manifest.manifest_version != 1 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!(
                "不支持的 manifestVersion={}，当前仅支持 1",
                manifest.manifest_version
            ),
        ));
    }
    if !is_valid_extension_id(&manifest.id) {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!(
                "扩展 id '{}' 非法（要求 2..=64 位小写字母、数字或连字符，首尾为字母或数字）",
                manifest.id
            ),
        ));
    }
    if is_reserved_extension_id(&manifest.id) {
        return Err(ExtError::new(
            "ERR_RESERVED_EXTENSION_ID",
            format!(
                "外部扩展禁止使用官方内置或保留前缀 ID '{}'",
                manifest.id
            ),
        ));
    }
    if let Some(dir_name) = expected_dir_name {
        if dir_name != manifest.id {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!(
                    "目录名 '{}' 与清单 id '{}' 不一致",
                    dir_name, manifest.id
                ),
            ));
        }
    }
    let name_len = manifest.name.trim().chars().count();
    if name_len == 0 || name_len > 80 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "扩展 name 长度必须在 1..=80 字符之间",
        ));
    }
    if !is_valid_semver(&manifest.version) {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("扩展 version '{}' 不符合 SemVer 规范", manifest.version),
        ));
    }
    if manifest.description.chars().count() > 400 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "扩展 description 长度不能超过 400 字符",
        ));
    }
    if !matches!(
        manifest.category.as_str(),
        "ADE 扩展" | "连接器" | "MCP" | "Skill"
    ) {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("扩展 category '{}' 非法", manifest.category),
        ));
    }
    let author_len = manifest.author.trim().chars().count();
    if author_len == 0 || author_len > 80 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "扩展 author 长度必须在 1..=80 字符之间",
        ));
    }
    if let Some(ref logo) = manifest.vendor_logo {
        if logo.chars().count() > 40 {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                "vendorLogo 长度不能超过 40 字符",
            ));
        }
    }
    if manifest.execution != "web-worker" {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            format!(
                "不支持的 execution '{}'，当前仅支持 \"web-worker\"",
                manifest.execution
            ),
        ));
    }

    // Entry validation
    if manifest.entry.worker.is_none() && manifest.entry.panel.is_none() {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "entry.worker 与 entry.panel 至少需要声明其一",
        ));
    }
    if let Some(ref w) = manifest.entry.worker {
        validate_relative_entry_str(w, "entry.worker")?;
    }
    if let Some(ref p) = manifest.entry.panel {
        validate_relative_entry_str(p, "entry.panel")?;
    }

    // StageTab validation
    if let Some(ref tab) = manifest.stage_tab {
        if manifest.entry.panel.is_none() {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                "声明 stageTab 时必须提供 entry.panel",
            ));
        }
        let title_len = tab.title.trim().chars().count();
        if title_len == 0 || title_len > 32 {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                "stageTab.title 长度必须在 1..=32 字符之间",
            ));
        }
        if !matches!(
            tab.icon.as_str(),
            "layers" | "blocks" | "plug" | "kanban" | "globe" | "terminal" | "book-open"
        ) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("stageTab.icon '{}' 非法", tab.icon),
            ));
        }
    }

    // Commands validation
    if manifest.commands.len() > 16 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "commands 数量不能超过 16 项",
        ));
    }
    let expected_prefix = format!("{}.", manifest.id);
    let mut cmd_ids = HashSet::new();
    for cmd in &manifest.commands {
        if !is_valid_command_id(&cmd.id)
            || !cmd.id.starts_with(&expected_prefix)
            || cmd.id.len() <= expected_prefix.len()
        {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!(
                    "命令 id '{}' 非法（必须以 '{}' 开头且后缀非空）",
                    cmd.id, expected_prefix
                ),
            ));
        }
        if !cmd_ids.insert(cmd.id.as_str()) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("存在重复的命令 id '{}'", cmd.id),
            ));
        }
        let title_len = cmd.title.trim().chars().count();
        if title_len == 0 || title_len > 80 {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("命令 '{}' 标题长度必须在 1..=80 字符之间", cmd.id),
            ));
        }
        if let Some(ref kw) = cmd.keywords {
            if kw.chars().count() > 160 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("命令 '{}' keywords 不能超过 160 字符", cmd.id),
                ));
            }
        }
        if let Some(ref kb) = cmd.keybinding {
            if kb.chars().count() > 32 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("命令 '{}' keybinding 不能超过 32 字符", cmd.id),
                ));
            }
        }
        if !matches!(
            cmd.action.as_str(),
            "open_stage_tab" | "open_settings" | "worker_command"
        ) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("命令 '{}' action '{}' 非法", cmd.id, cmd.action),
            ));
        }
    }

    // StatusBar validation
    if let Some(ref sb) = manifest.status_bar {
        if !is_valid_status_bar_id(&sb.id) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("statusBar.id '{}' 非法", sb.id),
            ));
        }
        let text_len = sb.text.trim().chars().count();
        if text_len == 0 || text_len > 64 {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                "statusBar.text 长度必须在 1..=64 字符之间",
            ));
        }
        if let Some(ref tip) = sb.tooltip {
            if tip.chars().count() > 160 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    "statusBar.tooltip 不能超过 160 字符",
                ));
            }
        }
        if !matches!(
            sb.tone.as_str(),
            "neutral" | "accent" | "warning" | "danger"
        ) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("statusBar.tone '{}' 非法", sb.tone),
            ));
        }
        if let Some(ref cmd_id) = sb.command {
            if !cmd_ids.contains(cmd_id.as_str()) {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("statusBar.command '{}' 未在 commands 中声明", cmd_id),
                ));
            }
        }
    }

    // Settings validation
    if manifest.settings.len() > 32 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "settings 项数不能超过 32",
        ));
    }
    let mut setting_keys = HashSet::new();
    for field in &manifest.settings {
        if !is_valid_setting_key(&field.key) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("设置项 key '{}' 非法", field.key),
            ));
        }
        if !setting_keys.insert(field.key.as_str()) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("存在重复的设置项 key '{}'", field.key),
            ));
        }
        let tlen = field.title.trim().chars().count();
        if tlen == 0 || tlen > 80 {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("设置项 '{}' title 长度必须在 1..=80 字符之间", field.key),
            ));
        }
        if let Some(ref desc) = field.description {
            if desc.chars().count() > 300 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' description 超过 300 字符", field.key),
                ));
            }
        }
        if let Some(ref ph) = field.placeholder {
            if ph.chars().count() > 160 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' placeholder 超过 160 字符", field.key),
                ));
            }
        }
        if let Some(ref fmt) = field.format {
            if !matches!(fmt.as_str(), "text" | "http-origin" | "regex") {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' format '{}' 非法", field.key, fmt),
                ));
            }
        }
        if let Some(ref opts) = field.r#enum {
            if field.r#type != "string" {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' 的 enum 仅允许用于 string 类型", field.key),
                ));
            }
            if opts.is_empty() || opts.len() > 16 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' enum 长度必须在 1..=16 之间", field.key),
                ));
            }
        }
        if let Some(ref labels) = field.enum_labels {
            if labels.is_empty() || labels.len() > 16 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' enumLabels 长度必须在 1..=16 之间", field.key),
                ));
            }
            match field.r#enum {
                Some(ref opts) if opts.len() == labels.len() => {}
                _ => {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("设置项 '{}' 的 enumLabels 长度必须与 enum 一致", field.key),
                    ));
                }
            }
        }
        if let (Some(min), Some(max)) = (field.minimum, field.maximum) {
            if min > max {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("设置项 '{}' minimum 不能大于 maximum", field.key),
                ));
            }
        }
        validate_setting_value(field, &field.default)?;
    }

    // Capabilities validation (reject duplicate capability kinds to prevent silent shadowing)
    if manifest.capabilities.len() > 16 {
        return Err(ExtError::new(
            "ERR_INVALID_PARAMS",
            "capabilities 数量不能超过 16 项",
        ));
    }
    let mut cap_kinds = HashSet::new();
    for cap in &manifest.capabilities {
        if !cap_kinds.insert(cap.kind_name()) {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("capabilities 中存在重复声明的权限 '{}'", cap.kind_name()),
            ));
        }
        if let ManifestCapability::NetworkHttp {
            allow_setting_origins,
            allow_static_origins,
            methods,
        } = cap
        {
            if allow_setting_origins.len() > 8 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    "network:http.allowSettingOrigins 最多 8 项",
                ));
            }
            if allow_static_origins.len() > 8 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    "network:http.allowStaticOrigins 最多 8 项",
                ));
            }
            if methods.is_empty() || methods.len() > 6 {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    "network:http.methods 必须包含 1..=6 个合法 HTTP 方法",
                ));
            }
            for m in methods {
                validate_http_method(m)?;
            }
            for key in allow_setting_origins {
                if !is_valid_setting_key(key) {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        format!("allowSettingOrigins 包含非法设置键 '{key}'"),
                    ));
                }
                let matched = manifest.settings.iter().find(|s| s.key == *key);
                match matched {
                    Some(f)
                        if f.r#type == "string"
                            && f.format.as_deref() == Some("http-origin") => {}
                    _ => {
                        return Err(ExtError::new(
                            "ERR_INVALID_PARAMS",
                            format!(
                                "allowSettingOrigins 引用了 '{}'，但该设置项未声明为 type=string & format=http-origin",
                                key
                            ),
                        ));
                    }
                }
            }
            for static_origin in allow_static_origins {
                if static_origin.chars().count() > 200 {
                    return Err(ExtError::new(
                        "ERR_INVALID_PARAMS",
                        "allowStaticOrigins 单项不能超过 200 字符",
                    ));
                }
                let normalized = normalize_http_origin(static_origin)?;
                let parsed = Url::parse(&normalized).map_err(|e| {
                    ExtError::new("ERR_INVALID_PARAMS", format!("Origin 解析失败: {e}"))
                })?;
                if let Some(host) = parsed.host_str() {
                    if is_ssrf_blocked_host(host) {
                        return Err(ExtError::new(
                            "ERR_SSRF_BLOCKED",
                            format!("静态 Origin '{normalized}' 命中回环/链路本地封禁规则"),
                        ));
                    }
                }
            }
        }
    }

    Ok(())
}

fn validate_relative_entry_str(raw: &str, label: &str) -> Result<(), ExtError> {
    if raw.is_empty() || raw.chars().count() > 200 {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("{label} 路径长度必须在 1..=200 字符之间"),
        ));
    }
    if raw.contains('\0') || raw.starts_with('/') || raw.starts_with('\\') {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("{label} 禁止使用绝对路径或控制字符: '{raw}'"),
        ));
    }
    if raw.as_bytes().get(1) == Some(&b':') {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("{label} 禁止使用盘符绝对路径: '{raw}'"),
        ));
    }
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ExtError::new(
                    "ERR_INVALID_BUNDLE_PATH",
                    format!("{label} 路径越界（禁止 '..' 或根路径）: '{raw}'"),
                ));
            }
        }
    }
    Ok(())
}

/// Resolve a bundle-relative path under `ext_root_real`, rejecting `..`, absolute paths,
/// NUL bytes, and symlinks escaping `ext_root_real`.
pub fn resolve_safe_bundle_path(
    ext_root_real: &Path,
    base_dir_real: &Path,
    rel: &str,
) -> Result<PathBuf, ExtError> {
    validate_relative_entry_str(rel, "bundle asset")?;
    let candidate = base_dir_real.join(rel);
    let resolved = std::fs::canonicalize(&candidate).map_err(|_| {
        ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("扩展资源文件不存在或无法访问: '{rel}'"),
        )
    })?;
    if !resolved.starts_with(ext_root_real) {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("扩展资源路径逃逸扩展根目录: '{rel}'"),
        ));
    }
    if !resolved.is_file() {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("扩展资源必须是普通文件: '{rel}'"),
        ));
    }
    Ok(resolved)
}

#[derive(Debug, Clone)]
pub struct ValidatedBundleSummary {
    pub manifest: ExtensionManifestV1,
    pub bundle_sha256: String,
    pub ext_root_real: PathBuf,
}

/// Lightweight manifest-only validation used during passive registry syncs and cache warmup
/// (avoids reading/hashing multi-MiB worker & panel bundles on every call).
pub fn load_manifest_only(
    ext_dir: &Path,
    expected_dir_name: Option<&str>,
) -> Result<(ExtensionManifestV1, PathBuf, Vec<u8>), ExtError> {
    let ext_root_real = std::fs::canonicalize(ext_dir).map_err(|err| {
        ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            format!("扩展目录不可访问: {err}"),
        )
    })?;
    if !ext_root_real.is_dir() {
        return Err(ExtError::new(
            "ERR_INVALID_BUNDLE_PATH",
            "扩展路径不是有效目录",
        ));
    }
    let manifest_path =
        resolve_safe_bundle_path(&ext_root_real, &ext_root_real, "keel-extension.json")?;
    let manifest_meta = std::fs::metadata(&manifest_path).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取清单元数据失败: {e}"))
    })?;
    if manifest_meta.len() as usize > MAX_MANIFEST_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            "keel-extension.json 超过 64 KiB 上限",
        ));
    }
    let manifest_bytes = std::fs::read(&manifest_path).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取清单失败: {e}"))
    })?;
    let manifest = parse_and_validate_manifest_bytes(&manifest_bytes, expected_dir_name)?;
    // Verify declared entry files exist safely within `ext_root_real` without reading full payloads.
    if let Some(ref w) = manifest.entry.worker {
        let _ = resolve_safe_bundle_path(&ext_root_real, &ext_root_real, w)?;
    }
    if let Some(ref p) = manifest.entry.panel {
        let _ = resolve_safe_bundle_path(&ext_root_real, &ext_root_real, p)?;
    }
    Ok((manifest, ext_root_real, manifest_bytes))
}

pub fn load_and_validate_bundle(
    ext_dir: &Path,
    expected_dir_name: Option<&str>,
) -> Result<ValidatedBundleSummary, ExtError> {
    let (manifest, ext_root_real, manifest_bytes) =
        load_manifest_only(ext_dir, expected_dir_name)?;

    let worker_bytes = if let Some(ref worker_rel) = manifest.entry.worker {
        Some(read_worker_bundle(&ext_root_real, worker_rel)?.into_bytes())
    } else {
        None
    };

    let panel_bytes = if let Some(ref panel_rel) = manifest.entry.panel {
        Some(read_and_inline_panel_html(&ext_root_real, panel_rel)?.into_bytes())
    } else {
        None
    };

    let bundle_sha256 = compute_bundle_sha256(
        &manifest_bytes,
        worker_bytes.as_deref(),
        panel_bytes.as_deref(),
    );

    Ok(ValidatedBundleSummary {
        manifest,
        bundle_sha256,
        ext_root_real,
    })
}

pub fn compute_bundle_sha256(
    manifest_bytes: &[u8],
    worker_bytes: Option<&[u8]>,
    inlined_panel_bytes: Option<&[u8]>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(manifest_bytes);
    if let Some(w) = worker_bytes {
        hasher.update(w);
    }
    if let Some(p) = inlined_panel_bytes {
        hasher.update(p);
    }
    hex::encode(hasher.finalize())
}

pub fn read_worker_bundle(ext_root_real: &Path, worker_rel: &str) -> Result<String, ExtError> {
    let worker_real = resolve_safe_bundle_path(ext_root_real, ext_root_real, worker_rel)?;
    let meta = std::fs::metadata(&worker_real).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取 Worker 元数据失败: {e}"))
    })?;
    if meta.len() as usize > MAX_WORKER_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!("Worker 入口文件超过 {} 字节上限", MAX_WORKER_BYTES),
        ));
    }
    let bytes = std::fs::read(&worker_real).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取 Worker 文件失败: {e}"))
    })?;
    if bytes.len() > MAX_WORKER_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!("Worker 入口文件超过 {} 字节上限", MAX_WORKER_BYTES),
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", "Worker 文件必须是合法 UTF-8 文本")
    })
}

/// Read panel HTML and inline same-bundle relative `<script src="./...">` and
/// `<link rel="stylesheet" href="./...">` tags in a single rawtext-aware HTML scan that
/// skips `<!-- ... -->` comments, inline `<script>` / `<style>` bodies, and quoted `>` in
/// attribute values, enforcing `ext_root_real` containment and the `4 MiB` cumulative budget.
pub fn read_and_inline_panel_html(
    ext_root_real: &Path,
    panel_rel: &str,
) -> Result<String, ExtError> {
    let panel_real = resolve_safe_bundle_path(ext_root_real, ext_root_real, panel_rel)?;
    let panel_dir_real = panel_real
        .parent()
        .ok_or_else(|| ExtError::new("ERR_INVALID_BUNDLE_PATH", "Panel 目录无效"))?;
    let meta = std::fs::metadata(&panel_real).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取 Panel 元数据失败: {e}"))
    })?;
    if meta.len() as usize > MAX_PANEL_TOTAL_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!("Panel 文件超过 {} 字节上限", MAX_PANEL_TOTAL_BYTES),
        ));
    }
    let raw_bytes = std::fs::read(&panel_real).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取 Panel HTML 失败: {e}"))
    })?;
    let html = String::from_utf8(raw_bytes).map_err(|_| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", "Panel HTML 必须是合法 UTF-8 文本")
    })?;

    let mut total_bytes = html.len();
    if total_bytes > MAX_PANEL_TOTAL_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            "Panel HTML 超过 4 MiB 上限",
        ));
    }

    let inlined = inline_panel_assets_single_pass(&html, ext_root_real, panel_dir_real, &mut total_bytes)?;
    if inlined.len() > MAX_PANEL_TOTAL_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            "内联静态资源后 Panel HTML 超过 4 MiB 上限",
        ));
    }
    Ok(inlined)
}

fn is_local_relative_asset_href(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
        || lower.starts_with("javascript:")
    {
        return false;
    }
    true
}

fn strip_query_and_fragment(raw: &str) -> &str {
    let trimmed = raw.trim();
    let end = trimmed
        .find(|c: char| c == '?' || c == '#')
        .unwrap_or(trimmed.len());
    &trimmed[..end]
}

/// Find the closing `>` of an HTML opening tag starting at `start`, ignoring `>` inside quoted attribute values.
fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Find a closing rawtext tag like `</script>` or `</style>` (case-insensitive, allowing optional whitespace before `>`).
fn find_closing_rawtext_tag(html: &str, from: usize, tag_name: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let needle = tag_name.as_bytes();
    let mut i = from;
    while i + 2 + needle.len() < bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1] == b'/'
            && bytes[i + 2..i + 2 + needle.len()].eq_ignore_ascii_case(needle)
        {
            let mut j = i + 2 + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'>' {
                return Some(j + 1);
            }
        }
        i += 1;
    }
    None
}

fn extract_html_attr(tag: &str, attr_name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let needle = attr_name.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if i + needle.len() < bytes.len()
            && bytes[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if prev_ok && j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                let quote = bytes[j];
                if quote == b'"' || quote == b'\'' {
                    let start = j + 1;
                    if let Some(end_rel) = tag[start..].find(quote as char) {
                        return Some(tag[start..start + end_rel].to_string());
                    }
                    return None;
                } else {
                    let start = j;
                    let end_rel = tag[start..]
                        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                        .unwrap_or(tag.len() - start);
                    return Some(tag[start..start + end_rel].to_string());
                }
            }
        }
        i += 1;
    }
    None
}

fn escape_closing_tag(content: &str, tag_name: &str) -> String {
    let needle = format!("</{tag_name}");
    let lower = content.to_ascii_lowercase();
    if !lower.contains(&needle) {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len() + 16);
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(&needle) {
        let pos = cursor + rel;
        out.push_str(&content[cursor..pos]);
        out.push_str("<\\/");
        out.push_str(&content[pos + 2..pos + needle.len()]);
        cursor = pos + needle.len();
    }
    out.push_str(&content[cursor..]);
    out
}

fn read_inlined_asset(
    ext_root_real: &Path,
    panel_dir_real: &Path,
    raw_ref: &str,
    label: &str,
    total_bytes: &mut usize,
) -> Result<String, ExtError> {
    let clean_rel = strip_query_and_fragment(raw_ref);
    let asset_real = resolve_safe_bundle_path(ext_root_real, panel_dir_real, clean_rel)?;
    let asset_meta = std::fs::metadata(&asset_real).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取{label}元数据失败: {e}"))
    })?;
    if total_bytes.saturating_add(asset_meta.len() as usize) > MAX_PANEL_TOTAL_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!("内联{label}资源超出 4 MiB 上限"),
        ));
    }
    let bytes = std::fs::read(&asset_real).map_err(|e| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("读取内联{label}失败: {e}"))
    })?;
    *total_bytes = total_bytes.saturating_add(bytes.len());
    if *total_bytes > MAX_PANEL_TOTAL_BYTES {
        return Err(ExtError::new(
            "ERR_QUOTA_EXCEEDED",
            format!("内联{label}资源超出 4 MiB 上限"),
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        ExtError::new("ERR_INVALID_BUNDLE_PATH", format!("内联{label}必须是合法 UTF-8 文本"))
    })
}

fn inline_panel_assets_single_pass(
    html: &str,
    ext_root_real: &Path,
    panel_dir_real: &Path,
    total_bytes: &mut usize,
) -> Result<String, ExtError> {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;

    while let Some(rel_lt) = html[cursor..].find('<') {
        let pos = cursor + rel_lt;
        out.push_str(&html[cursor..pos]);

        // 1. HTML comment: copy verbatim through `-->`
        if html[pos..].starts_with("<!--") {
            let end = html[pos + 4..]
                .find("-->")
                .map(|r| pos + 4 + r + 3)
                .unwrap_or(html.len());
            out.push_str(&html[pos..end]);
            cursor = end;
            continue;
        }

        // 2. `<script ...> ... </script>`: always consume through closing `</script>` so JS rawtext is never scanned
        if bytes.len() > pos + 7
            && bytes[pos + 1..pos + 7].eq_ignore_ascii_case(b"script")
            && matches!(bytes[pos + 7], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')
        {
            let Some(open_end) = find_tag_end(html, pos) else {
                out.push_str(&html[pos..]);
                return Ok(out);
            };
            let open_tag = &html[pos..open_end];
            let close_end = find_closing_rawtext_tag(html, open_end, "script");

            if let Some(src_val) = extract_html_attr(open_tag, "src") {
                if is_local_relative_asset_href(&src_val) {
                    let close_end = close_end.ok_or_else(|| {
                        ExtError::new(
                            "ERR_INVALID_BUNDLE_PATH",
                            format!("Panel HTML 中的 <script src=\"{src_val}\"> 缺少闭合 </script> 标签"),
                        )
                    })?;
                    let js_text = read_inlined_asset(
                        ext_root_real,
                        panel_dir_real,
                        &src_val,
                        "脚本",
                        total_bytes,
                    )?;
                    let safe_js = escape_closing_tag(&js_text, "script");
                    if extract_html_attr(open_tag, "type")
                        .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"))
                    {
                        out.push_str("<script type=\"module\">");
                    } else {
                        out.push_str("<script>");
                    }
                    out.push_str(&safe_js);
                    out.push_str("</script>");
                    cursor = close_end;
                    continue;
                }
            }

            // Inline or external `<script>`: copy entire rawtext block untouched.
            let skip_to = close_end.unwrap_or(open_end);
            out.push_str(&html[pos..skip_to]);
            cursor = skip_to;
            continue;
        }

        // 3. `<style ...> ... </style>`: skip CSS rawtext untouched
        if bytes.len() > pos + 6
            && bytes[pos + 1..pos + 6].eq_ignore_ascii_case(b"style")
            && matches!(bytes[pos + 6], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')
        {
            let Some(open_end) = find_tag_end(html, pos) else {
                out.push_str(&html[pos..]);
                return Ok(out);
            };
            let skip_to = find_closing_rawtext_tag(html, open_end, "style").unwrap_or(open_end);
            out.push_str(&html[pos..skip_to]);
            cursor = skip_to;
            continue;
        }

        // 4. `<link ... rel="stylesheet" ... href="./...">`
        if bytes.len() > pos + 5
            && bytes[pos + 1..pos + 5].eq_ignore_ascii_case(b"link")
            && matches!(bytes[pos + 5], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'/')
        {
            let Some(open_end) = find_tag_end(html, pos) else {
                out.push_str(&html[pos..]);
                return Ok(out);
            };
            let tag = &html[pos..open_end];
            let is_stylesheet = extract_html_attr(tag, "rel")
                .is_some_and(|r| r.trim().eq_ignore_ascii_case("stylesheet"));
            if is_stylesheet {
                if let Some(href_val) = extract_html_attr(tag, "href") {
                    if is_local_relative_asset_href(&href_val) {
                        let css_text = read_inlined_asset(
                            ext_root_real,
                            panel_dir_real,
                            &href_val,
                            "样式",
                            total_bytes,
                        )?;
                        let safe_css = escape_closing_tag(&css_text, "style");
                        out.push_str("<style>");
                        out.push_str(&safe_css);
                        out.push_str("</style>");
                        cursor = open_end;
                        continue;
                    }
                }
            }
            out.push_str(tag);
            cursor = open_end;
            continue;
        }

        // 5. Any other HTML tag (`<div ...>`, `<meta ...>`, `</...>`, `<!DOCTYPE ...>`):
        // skip the entire tag respecting quoted attributes so `<link>`/`<script>` literals
        // inside attribute values are never mistaken for real tags.
        if pos + 1 < bytes.len()
            && (bytes[pos + 1].is_ascii_alphabetic()
                || bytes[pos + 1] == b'/'
                || bytes[pos + 1] == b'!')
        {
            if let Some(open_end) = find_tag_end(html, pos) {
                out.push_str(&html[pos..open_end]);
                cursor = open_end;
                continue;
            }
            out.push_str(&html[pos..]);
            return Ok(out);
        }

        // Any other bare `<` (e.g. prose `a < b`): copy `<` and advance by 1 byte
        out.push('<');
        cursor = pos + 1;
    }

    out.push_str(&html[cursor..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::grants::compute_capability_fingerprint;
    use tempfile::TempDir;

    fn sample_valid_manifest_json(id: &str) -> String {
        format!(
            r#"{{
  "manifestVersion": 1,
  "id": "{id}",
  "name": "Sample Board",
  "version": "0.1.0",
  "description": "Generic third-party sample extension",
  "category": "ADE 扩展",
  "author": "community",
  "execution": "web-worker",
  "entry": {{
    "worker": "worker.js",
    "panel": "panel/index.html"
  }},
  "stageTab": {{
    "title": "Board",
    "icon": "layers"
  }},
  "statusBar": {{
    "id": "board-pill",
    "text": "Board",
    "tone": "neutral",
    "command": "{id}.open"
  }},
  "commands": [
    {{
      "id": "{id}.open",
      "title": "Open Board",
      "action": "open_stage_tab"
    }}
  ],
  "settings": [
    {{
      "key": "baseUrl",
      "title": "Service Origin",
      "type": "string",
      "format": "http-origin",
      "default": ""
    }},
    {{
      "key": "pollSeconds",
      "title": "Poll Interval",
      "type": "integer",
      "minimum": 10,
      "maximum": 3600,
      "default": 60
    }}
  ],
  "capabilities": [
    {{ "kind": "storage:own" }},
    {{ "kind": "settings:own" }},
    {{ "kind": "network:http", "allowSettingOrigins": ["baseUrl"], "methods": ["GET"] }},
    {{ "kind": "bots:dispatch", "allowTodoCreate": true }}
  ]
}}"#
        )
    }

    #[test]
    fn test_manifest_valid_parse_and_panel_inlining_preserves_js_link_strings() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("sample-board");
        std::fs::create_dir_all(root.join("panel")).unwrap();
        std::fs::write(
            root.join("keel-extension.json"),
            sample_valid_manifest_json("sample-board"),
        )
        .unwrap();
        std::fs::write(root.join("worker.js"), "console.log('worker');").unwrap();
        std::fs::write(root.join("panel/style.css"), "body { color: red; }").unwrap();
        // Regression for P0-3: JS containing `<link rel="stylesheet" href="./missing.css">` MUST NOT be scanned!
        std::fs::write(
            root.join("panel/app.js"),
            r#"const tpl = '<link rel="stylesheet" href="./missing.css">'; const s = '</script>'; console.log(tpl, s);"#,
        )
        .unwrap();
        std::fs::write(
            root.join("panel/index.html"),
            r#"<!doctype html><html><head><!-- <link rel="stylesheet" href="./commented.css"> --><link rel="stylesheet" href="./style.css?v=1"></head><body><div data-tpl='<link rel="stylesheet" href="./missing.css">' data-js='<script src="./missing.js"></script>'>ok</div><script src="./app.js?v=2"></script ></body></html>"#,
        )
        .unwrap();

        let summary = load_and_validate_bundle(&root, Some("sample-board")).unwrap();
        assert_eq!(summary.manifest.id, "sample-board");
        assert_eq!(summary.bundle_sha256.len(), 64);

        let inlined =
            read_and_inline_panel_html(&summary.ext_root_real, "panel/index.html").unwrap();
        assert!(inlined.contains("<style>body { color: red; }</style>"));
        assert!(inlined.contains(r#"const tpl = '<link rel="stylesheet" href="./missing.css">';"#));
        assert!(inlined.contains(r#"const s = '<\/script>';"#));
        assert!(inlined.contains("<!-- <link rel=\"stylesheet\" href=\"./commented.css\"> -->"));
        assert!(inlined.contains(
            r#"<div data-tpl='<link rel="stylesheet" href="./missing.css">' data-js='<script src="./missing.js"></script>'>ok</div>"#
        ));
    }

    #[test]
    fn test_manifest_rejects_reserved_builtin_ids_and_duplicate_capabilities() {
        let err1 = parse_and_validate_manifest_bytes(
            sample_valid_manifest_json("swarm-orchestrator").as_bytes(),
            None,
        )
        .unwrap_err();
        assert_eq!(err1.code, "ERR_RESERVED_EXTENSION_ID");

        let err2 = parse_and_validate_manifest_bytes(
            sample_valid_manifest_json("builtin-custom").as_bytes(),
            None,
        )
        .unwrap_err();
        assert_eq!(err2.code, "ERR_RESERVED_EXTENSION_ID");

        let dup_cap = sample_valid_manifest_json("sample-board").replace(
            r#"{ "kind": "storage:own" },"#,
            r#"{ "kind": "storage:own" }, { "kind": "storage:own" },"#,
        );
        let err3 = parse_and_validate_manifest_bytes(dup_cap.as_bytes(), None).unwrap_err();
        assert_eq!(err3.code, "ERR_INVALID_PARAMS");
    }

    #[test]
    fn test_ssrf_ipv6_transition_and_octal_ipv4_blocked() {
        assert!(is_ssrf_blocked_host("64:ff9b::127.0.0.1"));
        assert!(is_ssrf_blocked_host("64:ff9b::169.254.169.254"));
        assert!(is_ssrf_blocked_host("2002:7f00:0001::1"));
        assert!(is_ssrf_blocked_host("fd00:ec2::254"));
        assert!(is_ssrf_blocked_host("0177.0.0.1"));
        assert!(is_ssrf_blocked_host("017700000001"));
        assert!(is_ssrf_blocked_host("127.1"));
        assert!(!is_ssrf_blocked_host("10.20.30.40"));
        assert!(!is_ssrf_blocked_host("wiki.example.test"));
    }

    #[test]
    fn test_manifest_rejects_bad_command_prefix() {
        let bad = sample_valid_manifest_json("sample-board")
            .replace("sample-board.open", "other-ext.open");
        let err = parse_and_validate_manifest_bytes(bad.as_bytes(), None).unwrap_err();
        assert_eq!(err.code, "ERR_INVALID_PARAMS");

        let empty_suffix = sample_valid_manifest_json("sample-board")
            .replace("sample-board.open", "sample-board.");
        let err2 = parse_and_validate_manifest_bytes(empty_suffix.as_bytes(), None).unwrap_err();
        assert_eq!(err2.code, "ERR_INVALID_PARAMS");
    }

    #[test]
    fn test_bundle_path_rejects_traversal_absolute_and_symlink_escape() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("ext-a");
        let outside = tmp.path().join("outside.js");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&outside, "secret").unwrap();
        let root_real = std::fs::canonicalize(&root).unwrap();

        assert_eq!(
            resolve_safe_bundle_path(&root_real, &root_real, "../outside.js")
                .unwrap_err()
                .code,
            "ERR_INVALID_BUNDLE_PATH"
        );
        assert_eq!(
            resolve_safe_bundle_path(&root_real, &root_real, "/etc/passwd")
                .unwrap_err()
                .code,
            "ERR_INVALID_BUNDLE_PATH"
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("escape.js")).unwrap();
            assert_eq!(
                resolve_safe_bundle_path(&root_real, &root_real, "escape.js")
                    .unwrap_err()
                    .code,
                "ERR_INVALID_BUNDLE_PATH"
            );
        }
    }

    #[test]
    fn test_capability_fingerprint_deterministic_ordering() {
        let caps_a = vec![
            ManifestCapability::BotsDispatch {
                allow_todo_create: true,
            },
            ManifestCapability::NetworkHttp {
                allow_setting_origins: vec!["secondaryUrl".into(), "baseUrl".into()],
                allow_static_origins: vec![
                    "HTTPS://API.EXAMPLE.TEST:443".into(),
                    "http://docs.example.test:80".into(),
                ],
                methods: vec!["post".into(), "GET".into(), "GET".into()],
            },
            ManifestCapability::StorageOwn,
        ];
        let caps_b = vec![
            ManifestCapability::StorageOwn,
            ManifestCapability::NetworkHttp {
                allow_setting_origins: vec![
                    "baseUrl".into(),
                    "secondaryUrl".into(),
                    "baseUrl".into(),
                ],
                allow_static_origins: vec![
                    "http://docs.example.test".into(),
                    "https://api.example.test".into(),
                ],
                methods: vec!["GET".into(), "POST".into()],
            },
            ManifestCapability::BotsDispatch {
                allow_todo_create: true,
            },
        ];

        let fp_a = compute_capability_fingerprint("sample-board", &caps_a);
        let fp_b = compute_capability_fingerprint("sample-board", &caps_b);
        assert_eq!(fp_a, fp_b);
        assert_eq!(fp_a.len(), 64);

        let fp_other = compute_capability_fingerprint("other-board", &caps_a);
        assert_ne!(fp_a, fp_other);
    }
}

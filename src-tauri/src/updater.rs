use crate::traits::EventSink;
use crate::types::{
    AppSettings, PendingUpdateRecord, UpdateAssetInfo, UpdateCheckRequest, UpdateCheckResult,
    UpdateInstallRequest, UpdateInstallResult, UpdateProgressEvent, UpdateRelaunchRequest,
    UpdateRelaunchResult, UpdateSourceKind, UpdaterStateSnapshot, DEFAULT_UPDATE_REPO,
    DEFAULT_UPDATE_URL,
};
use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

const API_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HTTP_REDIRECTS: usize = 10;
const GITHUB_API_ACCEPT: &str = "application/vnd.github+json";
const GITHUB_API_VERSION: &str = "2022-11-28";
#[cfg(unix)]
const GIT_CREDENTIAL_TIMEOUT: Duration = Duration::from_secs(3);

/// Resolved update source authentication credential and its source.
/// Custom `Debug` intentionally redacts the token so it can never be logged or printed.
#[derive(Clone)]
pub struct ResolvedToken {
    pub token: Option<String>,
    pub username: Option<String>,
    pub auth_source: String,
}

impl std::fmt::Debug for ResolvedToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedToken")
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("username", &self.username)
            .field("auth_source", &self.auth_source)
            .finish()
    }
}

/* ── SemVer 2.0 Parsing & Comparison ── */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    pub fn display_clean(&self) -> String {
        match &self.prerelease {
            Some(pre) => format!("{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

/// Parse a SemVer string (optionally prefixed with `v`/`V`, ignoring `+build` metadata).
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    // SemVer 2.0 build metadata after '+' does not affect precedence.
    let without_build = stripped.split('+').next().unwrap_or(stripped).trim();
    if without_build.is_empty() {
        return None;
    }

    let (core, pre_raw) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }

    let major = parts[0].parse::<u64>().ok()?;
    let minor = parts[1].parse::<u64>().ok()?;
    let patch = if parts.len() == 3 {
        parts[2].parse::<u64>().ok()?
    } else {
        0
    };

    let prerelease = match pre_raw {
        Some(p) => {
            let p_trim = p.trim();
            if p_trim.is_empty() {
                return None;
            }
            Some(p_trim.to_string())
        }
        None => None,
    };

    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_iter = a.split('.');
    let mut b_iter = b.split('.');
    loop {
        match (a_iter.next(), b_iter.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ai), Some(bi)) => {
                if ai == bi {
                    continue;
                }
                let ord = match (ai.parse::<u64>(), bi.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    // Per SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ai.cmp(bi),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                // Stable release has higher precedence than prerelease of same major.minor.patch.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Returns true iff `candidate` is strictly newer than `current` according to SemVer 2.0.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(curr), Some(cand)) => cand > curr,
        _ => false,
    }
}

/* ── Release API & Static Manifest DTOs ── */

#[derive(Debug, Clone, Deserialize)]
struct ReleaseAssetDto {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct ReleaseDto {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAssetDto>,
}

#[derive(Debug, Clone, Deserialize)]
struct StaticLatestPlatformDto {
    #[serde(default)]
    name: String,
    url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct StaticLatestManifestDto {
    version: String,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: HashMap<String, StaticLatestPlatformDto>,
}

/* ── Update Source Classification & Endpoint Resolution ── */

fn effective_default_update_url() -> &'static str {
    let trimmed = DEFAULT_UPDATE_URL.trim();
    if trimmed.is_empty() {
        "https://github.com"
    } else {
        trimmed
    }
}

fn effective_default_update_repo() -> &'static str {
    let trimmed = DEFAULT_UPDATE_REPO.trim().trim_matches('/');
    if trimmed.is_empty() {
        "langchou/keel"
    } else {
        trimmed
    }
}

fn normalize_update_base_url(settings: &AppSettings) -> String {
    let raw = settings.update_gitea_url.trim();
    let effective = if raw.is_empty() {
        effective_default_update_url()
    } else {
        raw
    };
    effective.trim_end_matches('/').to_string()
}

fn normalize_update_repo(settings: &AppSettings) -> String {
    let raw = settings.update_gitea_repo.trim().trim_matches('/');
    if raw.is_empty() {
        effective_default_update_repo().to_string()
    } else {
        raw.to_string()
    }
}

fn is_github_official_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("github.com")
        || host.eq_ignore_ascii_case("www.github.com")
        || host.eq_ignore_ascii_case("api.github.com")
}

/// Classify a configured update source URL into official GitHub, a GitHub mirror prefix
/// (or direct `latest.json` static manifest mirror), or self-hosted Gitea.
pub fn classify_update_source(base_url: &str) -> UpdateSourceKind {
    let Ok(parsed) = url::Url::parse(base_url.trim()) else {
        return UpdateSourceKind::Gitea;
    };
    let path_trimmed = parsed.path().trim_end_matches('/');
    let path_lower = path_trimmed.to_ascii_lowercase();

    if let Some(host) = parsed.host_str() {
        if is_github_official_host(host) && path_lower.is_empty() {
            return UpdateSourceKind::Github;
        }
    }

    if path_lower.ends_with("/latest.json")
        || path_lower == "/https://github.com"
        || path_lower == "/http://github.com"
        || path_lower == "/https:/github.com"
        || path_lower == "/http:/github.com"
        || path_lower == "/github.com"
    {
        return UpdateSourceKind::GithubMirror;
    }

    UpdateSourceKind::Gitea
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MirrorRewriteRule {
    /// Prepends `<prefix>` (including trailing `/`) directly before `https://github.com/...`.
    FullUrlPrefix(String),
    /// Replaces `https://github.com` with `<host_path_base>` (no trailing `/`).
    HostPathBase(String),
}

impl MirrorRewriteRule {
    fn rewrite_github_url(&self, raw_url: &str) -> String {
        let trimmed = raw_url.trim();
        let lower = trimmed.to_ascii_lowercase();
        let rest = if lower.starts_with("https://github.com/") {
            Some(&trimmed["https://github.com".len()..])
        } else if lower.starts_with("http://github.com/") {
            Some(&trimmed["http://github.com".len()..])
        } else {
            None
        };
        let Some(path_and_query) = rest else {
            return trimmed.to_string();
        };
        match self {
            MirrorRewriteRule::FullUrlPrefix(prefix) => format!("{prefix}{trimmed}"),
            MirrorRewriteRule::HostPathBase(base) => format!("{base}{path_and_query}"),
        }
    }
}

fn infer_mirror_rewrite_rule(base_url: &str) -> Option<MirrorRewriteRule> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with("/latest.json") {
        return None;
    }
    for marker in ["/https://github.com", "/http://github.com"] {
        if let Some(pos) = lower.find(marker) {
            // Keep trailing slash on the proxy prefix so `prefix + "https://github.com/..."` is valid.
            let prefix = format!("{}/", &trimmed[..pos]);
            return Some(MirrorRewriteRule::FullUrlPrefix(prefix));
        }
    }
    for marker in ["/https:/github.com", "/http:/github.com"] {
        if let Some(pos) = lower.find(marker) {
            let prefix = format!("{}/", &trimmed[..pos]);
            return Some(MirrorRewriteRule::FullUrlPrefix(prefix));
        }
    }
    if lower.ends_with("/github.com") {
        return Some(MirrorRewriteRule::HostPathBase(trimmed.to_string()));
    }
    None
}

#[derive(Debug, Clone)]
struct ResolvedUpdateEndpoints {
    kind: UpdateSourceKind,
    base_url: String,
    repo: String,
    github_web_base: String,
    github_api_base: String,
    mirror_rewrite: Option<MirrorRewriteRule>,
    is_direct_manifest_url: bool,
}

impl ResolvedUpdateEndpoints {
    fn from_base_and_repo(base_url: String, repo: String) -> Self {
        let kind = classify_update_source(&base_url);
        let is_direct_manifest_url =
            kind == UpdateSourceKind::GithubMirror && base_url.to_ascii_lowercase().ends_with("/latest.json");
        let mirror_rewrite = if kind == UpdateSourceKind::GithubMirror {
            infer_mirror_rewrite_rule(&base_url)
        } else {
            None
        };
        Self {
            kind,
            base_url,
            repo,
            github_web_base: "https://github.com".to_string(),
            github_api_base: "https://api.github.com".to_string(),
            mirror_rewrite,
            is_direct_manifest_url,
        }
    }

    fn static_latest_manifest_url(&self) -> String {
        match self.kind {
            UpdateSourceKind::Github => {
                format!(
                    "{}/{}/releases/latest/download/latest.json",
                    self.github_web_base.trim_end_matches('/'),
                    self.repo
                )
            }
            UpdateSourceKind::GithubMirror => {
                if self.is_direct_manifest_url {
                    self.base_url.clone()
                } else {
                    format!(
                        "{}/{}/releases/latest/download/latest.json",
                        self.base_url.trim_end_matches('/'),
                        self.repo
                    )
                }
            }
            UpdateSourceKind::Gitea => {
                format!(
                    "{}/{}/releases/latest/download/latest.json",
                    self.base_url.trim_end_matches('/'),
                    self.repo
                )
            }
        }
    }

    fn static_tag_download_url(&self, tag: &str, filename: &str) -> Result<String> {
        let clean_tag = validate_release_tag(tag)?;
        let base = match self.kind {
            UpdateSourceKind::Github => self.github_web_base.trim_end_matches('/'),
            UpdateSourceKind::GithubMirror | UpdateSourceKind::Gitea => {
                self.base_url.trim_end_matches('/')
            }
        };
        Ok(format!(
            "{base}/{}/releases/download/{clean_tag}/{filename}",
            self.repo
        ))
    }

    fn release_html_url(&self, tag: &str) -> String {
        let clean_tag = tag.trim();
        match self.kind {
            UpdateSourceKind::Github | UpdateSourceKind::GithubMirror => {
                format!(
                    "{}/{}/releases/tag/{clean_tag}",
                    self.github_web_base.trim_end_matches('/'),
                    self.repo
                )
            }
            UpdateSourceKind::Gitea => {
                format!(
                    "{}/{}/releases/tag/{clean_tag}",
                    self.base_url.trim_end_matches('/'),
                    self.repo
                )
            }
        }
    }

    fn rewrite_asset_url(&self, raw_url: &str) -> String {
        match &self.mirror_rewrite {
            Some(rule) => rule.rewrite_github_url(raw_url),
            None => raw_url.trim().to_string(),
        }
    }

    fn allow_loopback(&self) -> bool {
        url::Url::parse(&self.base_url)
            .ok()
            .is_some_and(|u| is_loopback_url(&u))
            || url::Url::parse(&self.github_web_base)
                .ok()
                .is_some_and(|u| is_loopback_url(&u))
            || url::Url::parse(&self.github_api_base)
                .ok()
                .is_some_and(|u| is_loopback_url(&u))
    }

    fn require_https(&self) -> bool {
        let effective = match self.kind {
            UpdateSourceKind::Github => &self.github_web_base,
            UpdateSourceKind::GithubMirror | UpdateSourceKind::Gitea => &self.base_url,
        };
        url::Url::parse(effective)
            .ok()
            .is_some_and(|u| u.scheme().eq_ignore_ascii_case("https"))
    }
}

/* ── Token Resolution ── */

fn is_loopback_url(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            let lower = d.trim_end_matches('.').to_ascii_lowercase();
            lower == "localhost" || lower.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            #[allow(deprecated)]
            let embedded_loopback = ip
                .to_ipv4_mapped()
                .or_else(|| ip.to_ipv4())
                .is_some_and(|v4| v4.is_loopback());
            ip.is_loopback() || embedded_loopback
        }
        None => false,
    }
}

fn is_blocked_ipv4(ip: std::net::Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        // Alibaba Cloud metadata endpoint (100.100.100.200)
        || ip == std::net::Ipv4Addr::new(100, 100, 100, 200)
}

fn is_blocked_public_redirect_target(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            let lower = d.trim_end_matches('.').to_ascii_lowercase();
            lower.is_empty()
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower == "metadata.google.internal"
                || lower.ends_with(".metadata.google.internal")
                || lower == "metadata.goog"
                || lower.ends_with(".metadata.goog")
        }
        Some(url::Host::Ipv4(ip)) => is_blocked_ipv4(ip),
        Some(url::Host::Ipv6(ip)) => {
            let seg0 = ip.segments()[0];
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            // Unique Local Address fc00::/7 (includes AWS IPv6 IMDS fd00:ec2::254)
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            #[allow(deprecated)]
            let embedded_v4_blocked = ip
                .to_ipv4_mapped()
                .or_else(|| ip.to_ipv4())
                .is_some_and(is_blocked_ipv4);
            ip.is_loopback() || ip.is_unspecified() || is_link_local || is_ula || embedded_v4_blocked
        }
        None => true,
    }
}

fn validate_outbound_url(
    url: &url::Url,
    require_https: bool,
    allow_loopback: bool,
) -> Result<()> {
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        bail!("拒绝不安全的 URL 协议: {scheme}");
    }
    if require_https && scheme != "https" {
        bail!("安全校验失败：拒绝从 HTTPS 降级至明文 HTTP ({url})");
    }
    if !allow_loopback && is_blocked_public_redirect_target(url) {
        bail!(
            "安全校验失败：公共更新源禁止访问或重定向至本地/链路本地地址 ({})",
            url.host_str().unwrap_or("unknown")
        );
    }
    Ok(())
}

/// Resolve update source access token in provider-aware precedence order:
/// 1) `settings.update_gitea_token` -> `"settings"`
/// 2) `KEEL_UPDATE_TOKEN` -> `"env"`
/// 3) Provider-scoped ambient credentials (only for non-loopback hosts):
///    - GitHub: `GITHUB_TOKEN` / `GH_TOKEN` -> `"env"`
///    - GitHub Mirror: never sends ambient GitHub/Gitea env or keychain tokens to third-party mirrors
///    - Gitea: `GITEA_TOKEN` / `FORGEJO_TOKEN` -> `"env"`, `~/.config/tea/config.yml` -> `"tea-config"`,
///      `~/.netrc` -> `"netrc"`, Unix `git credential fill` -> `"git-credential"`
/// 4) Anonymous -> `"none"`
pub async fn resolve_gitea_token(settings: &AppSettings) -> ResolvedToken {
    if let Some(tok) = settings
        .update_gitea_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return ResolvedToken {
            token: Some(tok.to_string()),
            username: None,
            auth_source: "settings".to_string(),
        };
    }

    if let Ok(env_tok) = std::env::var("KEEL_UPDATE_TOKEN") {
        let trimmed = env_tok.trim();
        if !trimmed.is_empty() {
            return ResolvedToken {
                token: Some(trimmed.to_string()),
                username: None,
                auth_source: "env".to_string(),
            };
        }
    }

    let base_url = normalize_update_base_url(settings);
    let repo = normalize_update_repo(settings);
    let source_kind = classify_update_source(&base_url);
    let parsed_url = url::Url::parse(&base_url).ok();
    let is_non_loopback = parsed_url.as_ref().is_some_and(|u| !is_loopback_url(u));
    let parsed_host = parsed_url
        .as_ref()
        .and_then(|u| u.host_str().map(str::to_string));

    match source_kind {
        UpdateSourceKind::Github => {
            if is_non_loopback {
                for env_key in ["GITHUB_TOKEN", "GH_TOKEN"] {
                    if let Ok(env_tok) = std::env::var(env_key) {
                        let trimmed = env_tok.trim();
                        if !trimmed.is_empty() {
                            return ResolvedToken {
                                token: Some(trimmed.to_string()),
                                username: None,
                                auth_source: "env".to_string(),
                            };
                        }
                    }
                }
            }
            return ResolvedToken {
                token: None,
                username: None,
                auth_source: "none".to_string(),
            };
        }
        UpdateSourceKind::GithubMirror => {
            // Never leak ambient GITHUB_TOKEN / GITEA_TOKEN / keychain credentials to a mirror host.
            return ResolvedToken {
                token: None,
                username: None,
                auth_source: "none".to_string(),
            };
        }
        UpdateSourceKind::Gitea => {}
    }

    if let Some(host) = parsed_host.as_deref().filter(|_| is_non_loopback) {
        for env_key in ["GITEA_TOKEN", "FORGEJO_TOKEN"] {
            if let Ok(env_tok) = std::env::var(env_key) {
                let trimmed = env_tok.trim();
                if !trimmed.is_empty() {
                    return ResolvedToken {
                        token: Some(trimmed.to_string()),
                        username: None,
                        auth_source: "env".to_string(),
                    };
                }
            }
        }

        if let Some(tok) = try_tea_config_token(host) {
            return ResolvedToken {
                token: Some(tok),
                username: None,
                auth_source: "tea-config".to_string(),
            };
        }

        if let Some((user, pass)) = try_netrc_cred(host) {
            return ResolvedToken {
                token: Some(pass),
                username: user,
                auth_source: "netrc".to_string(),
            };
        }
    }

    #[cfg(unix)]
    {
        if let Some((user, pass)) = try_git_credential_fill(&base_url, &repo).await {
            return ResolvedToken {
                token: Some(pass),
                username: user,
                auth_source: "git-credential".to_string(),
            };
        }
    }
    #[cfg(not(unix))]
    let _ = (&base_url, &repo);

    ResolvedToken {
        token: None,
        username: None,
        auth_source: "none".to_string(),
    }
}

fn try_tea_config_token(target_host: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    for rel in [
        ".config/tea/config.yml",
        ".config/tea/config.yaml",
        "Library/Application Support/tea/config.yml",
    ] {
        let path = home.join(rel);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Some(tok) = parse_tea_config_token_for_host(&raw, target_host) {
                return Some(tok);
            }
        }
    }
    None
}

/// Lightweight parser for Gitea `tea` CLI `config.yml` logins list (extracts `token` whose `url` matches `target_host`).
fn parse_tea_config_token_for_host(raw: &str, target_host: &str) -> Option<String> {
    let mut current_url: Option<String> = None;
    let mut current_token: Option<String> = None;

    let check_entry = |url_opt: &Option<String>, tok_opt: &Option<String>| -> Option<String> {
        let u = url_opt.as_deref()?;
        let t = tok_opt.as_deref()?.trim();
        if t.is_empty() {
            return None;
        }
        let parsed = url::Url::parse(u).ok()?;
        let host = parsed.host_str()?;
        if host.eq_ignore_ascii_case(target_host) {
            Some(t.to_string())
        } else {
            None
        }
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("- ") {
            if let Some(found) = check_entry(&current_url, &current_token) {
                return Some(found);
            }
            current_url = None;
            current_token = None;
        }
        let body = trimmed.trim_start_matches("- ").trim();
        if let Some((k, v)) = body.split_once(':') {
            let key = k.trim();
            let val = v
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string();
            if key == "url" {
                current_url = Some(val);
            } else if key == "token" {
                current_token = Some(val);
            }
        }
    }
    check_entry(&current_url, &current_token)
}

fn try_netrc_cred(target_host: &str) -> Option<(Option<String>, String)> {
    let home = dirs::home_dir()?;
    let raw = std::fs::read_to_string(home.join(".netrc")).ok()?;
    parse_netrc_cred_for_host(&raw, target_host)
}

fn parse_netrc_cred_for_host(raw: &str, target_host: &str) -> Option<(Option<String>, String)> {
    let tokens: Vec<&str> = raw
        .lines()
        .map(|l| l.split('#').next().unwrap_or(l))
        .flat_map(|l| l.split_whitespace())
        .collect();
    let mut i = 0;
    let mut active_machine: Option<&str> = None;
    let mut login: Option<String> = None;
    let mut password: Option<String> = None;

    let flush = |mach: Option<&str>,
                 user: &Option<String>,
                 pass: &Option<String>|
     -> Option<(Option<String>, String)> {
        if mach.is_some_and(|m| m.eq_ignore_ascii_case(target_host)) {
            if let Some(p) = pass.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                return Some((user.clone(), p.to_string()));
            }
        }
        None
    };

    while i < tokens.len() {
        match tokens[i] {
            "machine" => {
                if let Some(found) = flush(active_machine, &login, &password) {
                    return Some(found);
                }
                active_machine = tokens.get(i + 1).copied();
                login = None;
                password = None;
                i += 2;
            }
            "default" => {
                if let Some(found) = flush(active_machine, &login, &password) {
                    return Some(found);
                }
                active_machine = None;
                login = None;
                password = None;
                i += 1;
            }
            "login" => {
                if let Some(v) = tokens.get(i + 1) {
                    login = Some((*v).to_string());
                }
                i += 2;
            }
            "password" => {
                if let Some(v) = tokens.get(i + 1) {
                    password = Some((*v).to_string());
                }
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }
    flush(active_machine, &login, &password)
}

#[cfg(unix)]
async fn try_git_credential_fill(base_url: &str, repo: &str) -> Option<(Option<String>, String)> {
    let parsed = url::Url::parse(base_url).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host_str = parsed.host_str()?;
    // Skip local loopback test servers so unit tests never touch host keychains.
    if is_loopback_url(&parsed) {
        return None;
    }
    let host_with_port = match parsed.port() {
        Some(port) => format!("{host_str}:{port}"),
        None => host_str.to_string(),
    };

    let clean_repo = repo.trim().trim_matches('/');
    let mut payloads = Vec::with_capacity(2);
    if !clean_repo.is_empty() {
        payloads.push(format!(
            "protocol={scheme}\nhost={host_with_port}\npath={clean_repo}.git\n\n"
        ));
    }
    payloads.push(format!("protocol={scheme}\nhost={host_with_port}\n\n"));

    let existing_path = std::env::var("PATH").unwrap_or_default();
    let enriched_path = if existing_path.is_empty() {
        "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin".to_string()
    } else {
        format!("/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:{existing_path}")
    };

    for stdin_payload in payloads {
        let mut cmd = tokio::process::Command::new("git");
        cmd.args(["credential", "fill"])
            .env("PATH", &enriched_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);

        let Ok(mut child) = cmd.spawn() else {
            return None;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(stdin_payload.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }

        let Ok(Ok(output)) =
            tokio::time::timeout(GIT_CREDENTIAL_TIMEOUT, child.wait_with_output()).await
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        let Ok(stdout) = String::from_utf8(output.stdout) else {
            continue;
        };
        let mut username: Option<String> = None;
        let mut password: Option<String> = None;
        for line in stdout.lines() {
            if let Some(u) = line.strip_prefix("username=") {
                let trimmed = u.trim();
                if !trimmed.is_empty() {
                    username = Some(trimmed.to_string());
                }
            } else if let Some(p) = line.strip_prefix("password=") {
                let trimmed = p.trim();
                if !trimmed.is_empty() {
                    password = Some(trimmed.to_string());
                }
            }
        }
        if let Some(pass) = password {
            return Some((username, pass));
        }
    }
    None
}

/* ── SHA256SUMS.txt Parsing & Platform Asset Matching ── */

/// Parse a `SHA256SUMS.txt` manifest (`<64-hex>  <filename>` or `<64-hex> *<filename>`).
/// Keys are normalized to the basename of each file.
pub fn parse_sha256sums(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = match parts.next() {
            Some(h) => h.trim(),
            None => continue,
        };
        let rest = match parts.next() {
            Some(r) => r.trim(),
            None => continue,
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let cleaned_name = rest
            .trim_start_matches('*')
            .trim_start_matches("./")
            .trim();
        if cleaned_name.is_empty() {
            continue;
        }
        let basename = Path::new(cleaned_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(cleaned_name)
            .to_string();
        map.insert(basename, hash.to_ascii_lowercase());
    }
    map
}

fn is_metadata_asset(lower: &str) -> bool {
    lower == "sha256sums.txt"
        || lower == "sha256sums"
        || lower == "latest.json"
        || lower.ends_with(".sha256")
        || lower.ends_with(".sha256sum")
        || lower.ends_with(".sig")
        || lower.ends_with(".asc")
}

fn has_arm64_token(lower: &str) -> bool {
    lower.contains("aarch64") || lower.contains("arm64")
}

fn has_x64_token(lower: &str) -> bool {
    lower.contains("x86_64") || lower.contains("amd64") || lower.contains("x64")
}

/// Select the best release asset for a given `(os, arch)` tuple.
pub fn select_platform_asset_for(
    assets: &[UpdateAssetInfo],
    os: &str,
    arch: &str,
) -> Option<UpdateAssetInfo> {
    let candidates: Vec<(&UpdateAssetInfo, String)> = assets
        .iter()
        .map(|a| (a, a.name.to_ascii_lowercase()))
        .filter(|(_, lower)| !is_metadata_asset(lower))
        .collect();

    let pick = |predicate: &dyn Fn(&str) -> bool| -> Option<UpdateAssetInfo> {
        candidates
            .iter()
            .find(|(_, lower)| predicate(lower))
            .map(|(asset, _)| (*asset).clone())
    };

    match (os, arch) {
        ("macos", "aarch64") => pick(&|n| n.ends_with(".app.tar.gz") && has_arm64_token(n))
            .or_else(|| {
                pick(&|n| {
                    n.ends_with(".app.tar.gz")
                        && !has_x64_token(n)
                        && !n.contains("linux")
                        && !n.contains("windows")
                })
            })
            .or_else(|| pick(&|n| n.ends_with(".dmg") && has_arm64_token(n)))
            .or_else(|| pick(&|n| n.ends_with(".dmg") && !has_x64_token(n)))
            .or_else(|| pick(&|n| n.ends_with(".dmg"))),

        ("macos", "x86_64") => pick(&|n| n.ends_with(".app.tar.gz") && has_x64_token(n))
            .or_else(|| {
                pick(&|n| {
                    n.ends_with(".app.tar.gz")
                        && !has_arm64_token(n)
                        && !n.contains("linux")
                        && !n.contains("windows")
                })
            })
            .or_else(|| pick(&|n| n.ends_with(".dmg") && has_x64_token(n)))
            .or_else(|| pick(&|n| n.ends_with(".dmg") && !has_arm64_token(n)))
            .or_else(|| pick(&|n| n.ends_with(".dmg"))),

        ("linux", "aarch64") => pick(&|n| {
            n.contains("keel-server")
                && n.contains("linux")
                && has_arm64_token(n)
                && n.ends_with(".tar.gz")
        })
        .or_else(|| {
            pick(&|n| n.contains("linux") && has_arm64_token(n) && n.ends_with(".tar.gz"))
        })
        .or_else(|| pick(&|n| n.ends_with(".appimage") && has_arm64_token(n)))
        .or_else(|| pick(&|n| n.ends_with(".deb") && has_arm64_token(n)))
        .or_else(|| pick(&|n| n.ends_with(".appimage") && !has_x64_token(n)))
        .or_else(|| pick(&|n| n.ends_with(".deb") && !has_x64_token(n))),

        ("linux", "x86_64") => pick(&|n| {
            n.contains("keel-server")
                && n.contains("linux")
                && has_x64_token(n)
                && n.ends_with(".tar.gz")
        })
        .or_else(|| pick(&|n| n.contains("linux") && has_x64_token(n) && n.ends_with(".tar.gz")))
        .or_else(|| pick(&|n| n.ends_with(".appimage") && has_x64_token(n)))
        .or_else(|| pick(&|n| n.ends_with(".deb") && has_x64_token(n)))
        .or_else(|| pick(&|n| n.ends_with(".appimage") && !has_arm64_token(n)))
        .or_else(|| pick(&|n| n.ends_with(".deb") && !has_arm64_token(n))),

        ("windows", "aarch64") => pick(&|n| n.ends_with(".msi") && has_arm64_token(n))
            .or_else(|| pick(&|n| n.ends_with(".exe") && has_arm64_token(n)))
            .or_else(|| pick(&|n| n.ends_with(".msi")))
            .or_else(|| pick(&|n| n.ends_with(".exe"))),

        ("windows", _) => pick(&|n| n.ends_with(".msi") && has_x64_token(n))
            .or_else(|| pick(&|n| n.ends_with(".msi")))
            .or_else(|| pick(&|n| n.ends_with(".exe") && has_x64_token(n)))
            .or_else(|| pick(&|n| n.ends_with(".exe"))),

        _ => None,
    }
}

pub fn select_platform_asset(assets: &[UpdateAssetInfo]) -> Option<UpdateAssetInfo> {
    select_platform_asset_for(assets, std::env::consts::OS, std::env::consts::ARCH)
}

/* ── HTTP Helpers (Manual Safe Redirects & Strict Auth Origin Isolation) ── */

#[allow(deprecated)]
fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn build_api_client() -> Result<reqwest::Client> {
    ensure_rustls_provider();
    reqwest::Client::builder()
        .user_agent(format!("Keel/{}", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(API_TIMEOUT)
        .build()
        .context("failed to build HTTP client")
}

fn build_download_client() -> Result<reqwest::Client> {
    ensure_rustls_provider();
    reqwest::Client::builder()
        .user_agent(format!("Keel/{}", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
        .read_timeout(DOWNLOAD_READ_TIMEOUT)
        .build()
        .context("failed to build download HTTP client")
}

fn is_same_origin(a: &url::Url, b: &url::Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HttpAuthMode {
    None,
    GiteaTokenOrBasic,
    GithubBearer,
}

#[derive(Debug, Clone, Copy)]
struct SafeGetOptions<'a> {
    auth_origin: Option<&'a url::Url>,
    auth_mode: HttpAuthMode,
    github_api_origin: Option<&'a url::Url>,
    accept_json: bool,
    allow_loopback: bool,
    require_https: bool,
}

/// Perform an HTTP GET with explicit redirect handling (max 10 hops) that:
/// - Rejects non-HTTP(S) schemes and HTTPS -> HTTP protocol downgrades
/// - Rejects SSRF redirects to loopback / link-local / metadata targets when the source is public
/// - Strictly scopes `Authorization` and GitHub API headers to `auth_origin` / `github_api_origin`
///   so cross-host CDN redirects (`objects.githubusercontent.com`, `release-assets.githubusercontent.com`)
///   NEVER receive credentials while anonymous public downloads pass through cleanly.
async fn send_safe_get(
    client: &reqwest::Client,
    target_url: &str,
    resolved: &ResolvedToken,
    opts: SafeGetOptions<'_>,
) -> Result<reqwest::Response> {
    let mut current_url =
        url::Url::parse(target_url).with_context(|| format!("无效的请求地址: {target_url}"))?;
    let require_https = opts.require_https || current_url.scheme().eq_ignore_ascii_case("https");

    for hop in 0..=MAX_HTTP_REDIRECTS {
        validate_outbound_url(&current_url, require_https, opts.allow_loopback)?;

        let send_auth = opts
            .auth_origin
            .is_some_and(|origin| is_same_origin(origin, &current_url));
        let send_github_api_headers = opts
            .github_api_origin
            .is_some_and(|origin| is_same_origin(origin, &current_url));

        let build_req = |use_basic: bool| -> reqwest::RequestBuilder {
            let mut req = client.get(current_url.as_str());
            if send_github_api_headers {
                req = req
                    .header(reqwest::header::ACCEPT, GITHUB_API_ACCEPT)
                    .header("X-GitHub-Api-Version", GITHUB_API_VERSION);
            } else if opts.accept_json {
                req = req.header(reqwest::header::ACCEPT, "application/json");
            }
            if send_auth {
                if let Some(tok) = resolved.token.as_deref() {
                    match opts.auth_mode {
                        HttpAuthMode::None => {}
                        HttpAuthMode::GithubBearer => {
                            req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {tok}"));
                        }
                        HttpAuthMode::GiteaTokenOrBasic => {
                            if use_basic {
                                if let Some(user) = resolved.username.as_deref() {
                                    req = req.basic_auth(user, Some(tok));
                                }
                            } else {
                                req = req.header(
                                    reqwest::header::AUTHORIZATION,
                                    format!("token {tok}"),
                                );
                            }
                        }
                    }
                }
            }
            req
        };

        let mut resp = build_req(false).send().await?;

        // If `git credential` or `.netrc` yielded a username + password (rather than a PAT),
        // `Authorization: token ...` gets 401/403 from Gitea; transparently retry once with HTTP Basic.
        if opts.auth_mode == HttpAuthMode::GiteaTokenOrBasic
            && send_auth
            && matches!(resp.status().as_u16(), 401 | 403)
            && resolved.username.is_some()
            && resolved.token.is_some()
        {
            resp = build_req(true).send().await?;
        }

        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            if hop >= MAX_HTTP_REDIRECTS {
                bail!("HTTP 重定向次数超过上限 ({MAX_HTTP_REDIRECTS})");
            }
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("HTTP {} 响应缺少 Location 重定向头", resp.status().as_u16()))?;
            let next_url = current_url
                .join(location)
                .with_context(|| format!("无效的重定向目标地址: {location}"))?;
            current_url = next_url;
            continue;
        }

        return Ok(resp);
    }

    bail!("HTTP 重定向次数超过上限 ({MAX_HTTP_REDIRECTS})")
}

const MAX_METADATA_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;

async fn read_bounded_text(mut resp: reqwest::Response, max_bytes: usize) -> Result<String> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            bail!("响应体超过安全上限 ({max_bytes} 字节)");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

async fn read_bounded_error_body(mut resp: reqwest::Response) -> String {
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = MAX_ERROR_BODY_BYTES.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= MAX_ERROR_BODY_BYTES {
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn extract_api_error_message(body: &str) -> Option<String> {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
            let clean = msg.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn format_gitea_http_error(status: u16, body: &str, has_token: bool) -> String {
    let server_msg = extract_api_error_message(body);
    let lower_msg = server_msg
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    if status == 403
        && !has_token
        && (lower_msg.contains("only signed in user")
            || lower_msg.contains("sign in")
            || lower_msg.contains("login"))
    {
        return "该 Gitea 实例开启了「仅登录用户可访问」（HTTP 403），无法匿名检查更新。请在下方填写只读访问 Token（read:repository），或在服务端关闭 REQUIRE_SIGNIN_VIEW 并公开仓库。".to_string();
    }

    if matches!(status, 401 | 403) {
        let detail = server_msg
            .as_deref()
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        if has_token {
            return format!(
                "Gitea 认证被拒绝（HTTP {status}{detail}），请检查下方访问 Token 是否有效或具备 read:repository 权限。"
            );
        }
        return format!(
            "无权访问该 Gitea 仓库（HTTP {status}{detail}），请在下方填写只读访问 Token（read:repository）。"
        );
    }

    if status == 404 {
        if !has_token {
            return "未找到已发布的 Release，或该仓库为私有仓库（HTTP 404）。私有仓库请在下方填写访问 Token。".to_string();
        }
        return "仓库尚无已发布的正式版本（HTTP 404）".to_string();
    }

    match server_msg {
        Some(msg) => format!("Gitea API 返回 HTTP {status}（{msg}）"),
        None => format!("Gitea API 返回 HTTP {status}"),
    }
}

fn format_github_http_error(
    status: u16,
    body: &str,
    has_token: bool,
    rate_limit_remaining: Option<u64>,
) -> String {
    let server_msg = extract_api_error_message(body);
    let lower_msg = server_msg
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    if status == 403
        && (rate_limit_remaining == Some(0) || lower_msg.contains("rate limit"))
    {
        return "GitHub API 触发访问频次限制（HTTP 403）。稳定通道默认走静态 latest.json（不消耗 API 配额）；如需查询预发布或指定标签，请稍后重试或在更新源设置中填写只读 GitHub Token。".to_string();
    }

    if matches!(status, 401 | 403) {
        let detail = server_msg
            .as_deref()
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        if has_token {
            return format!(
                "GitHub 认证被拒绝（HTTP {status}{detail}），请检查下方访问 Token 是否有效。"
            );
        }
        return format!(
            "无权访问该 GitHub 仓库（HTTP {status}{detail}），私有仓库请在下方填写只读访问 Token。"
        );
    }

    if status == 404 {
        if !has_token {
            return "未找到对应的 GitHub Release（HTTP 404）。若为私有仓库，请在下方填写访问 Token。".to_string();
        }
        return "GitHub 仓库尚无匹配的已发布 Release（HTTP 404）".to_string();
    }

    match server_msg {
        Some(msg) => format!("GitHub 返回 HTTP {status}（{msg}）"),
        None => format!("GitHub 返回 HTTP {status}"),
    }
}

fn format_provider_http_error(
    kind: UpdateSourceKind,
    status: u16,
    body: &str,
    has_token: bool,
    rate_limit_remaining: Option<u64>,
) -> String {
    match kind {
        UpdateSourceKind::Gitea => format_gitea_http_error(status, body, has_token),
        UpdateSourceKind::Github | UpdateSourceKind::GithubMirror => {
            format_github_http_error(status, body, has_token, rate_limit_remaining)
        }
    }
}

fn parse_rate_limit_remaining(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn response_looks_like_login_html(resp: &reqwest::Response) -> bool {
    let path_lower = resp.url().path().to_ascii_lowercase();
    if path_lower.contains("/user/login") || path_lower == "/login" || path_lower.starts_with("/login?") {
        return true;
    }
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/html"))
}

fn validate_release_tag(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        bail!("无效的 Release 标签名");
    }
    if trimmed == "." || trimmed == ".." {
        bail!("无效的 Release 标签名: {trimmed}");
    }
    if trimmed.chars().any(|c| {
        c == '/' || c == '\\' || c == '?' || c == '#' || c == '%' || c.is_whitespace() || c.is_control()
    }) {
        bail!("Release 标签名包含非法字符: {trimmed}");
    }
    Ok(trimmed.to_string())
}

fn build_gitea_release_tag_endpoint(base_url: &str, repo: &str, tag: &str) -> Result<String> {
    let clean_tag = validate_release_tag(tag)?;
    let mut url = url::Url::parse(base_url)
        .with_context(|| format!("无效的 Gitea 服务器地址: {base_url}"))?;
    let repo_parts: Vec<&str> = repo.split('/').filter(|s| !s.is_empty()).collect();
    if repo_parts.len() < 2 {
        bail!("无效的 Gitea 仓库路径（应为 owner/repo）: {repo}");
    }
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| anyhow!("无效的 Gitea 基础 URL: {base_url}"))?;
        segs.pop_if_empty();
        segs.push("api").push("v1").push("repos");
        for part in repo_parts {
            segs.push(part);
        }
        segs.push("releases").push("tags").push(&clean_tag);
    }
    Ok(url.to_string())
}

fn build_github_release_tag_endpoint(api_base: &str, repo: &str, tag: &str) -> Result<String> {
    let clean_tag = validate_release_tag(tag)?;
    let mut url = url::Url::parse(api_base)
        .with_context(|| format!("无效的 GitHub API 地址: {api_base}"))?;
    let repo_parts: Vec<&str> = repo.split('/').filter(|s| !s.is_empty()).collect();
    if repo_parts.len() < 2 {
        bail!("无效的仓库路径（应为 owner/repo）: {repo}");
    }
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| anyhow!("无效的 GitHub API 基础 URL: {api_base}"))?;
        segs.pop_if_empty();
        segs.push("repos");
        for part in repo_parts {
            segs.push(part);
        }
        segs.push("releases").push("tags").push(&clean_tag);
    }
    Ok(url.to_string())
}

fn pick_highest_semver_non_draft(releases: Vec<ReleaseDto>) -> Result<ReleaseDto> {
    let non_drafts: Vec<ReleaseDto> = releases.into_iter().filter(|r| !r.draft).collect();
    if non_drafts.is_empty() {
        bail!("仓库尚无已发布的 Release");
    }
    // Pick the highest SemVer non-draft release, preserving API recency order on ties.
    let mut best: Option<ReleaseDto> = None;
    for cand in non_drafts {
        match &best {
            None => best = Some(cand),
            Some(curr) => {
                let replace = match (parse_semver(&curr.tag_name), parse_semver(&cand.tag_name)) {
                    (Some(cv), Some(nv)) => nv > cv,
                    (None, Some(_)) => true,
                    _ => false,
                };
                if replace {
                    best = Some(cand);
                }
            }
        }
    }
    best.ok_or_else(|| anyhow!("仓库尚无已发布的 Release"))
}

fn target_manifest_platform_keys(os: &str, arch: &str) -> &'static [&'static str] {
    match (os, arch) {
        ("macos", "aarch64") => &["darwin-aarch64", "darwin-aarch64-dmg"],
        ("macos", "x86_64") => &["darwin-x86_64", "darwin-x86_64-dmg"],
        ("linux", "aarch64") => &["linux-aarch64", "linux-arm64"],
        ("linux", "x86_64") => &["linux-x86_64", "linux-amd64"],
        ("windows", "aarch64") => &["windows-aarch64", "windows-aarch64-nsis"],
        ("windows", _) => &["windows-x86_64", "windows-x86_64-nsis"],
        _ => &[],
    }
}

fn infer_asset_name_from_url(raw_url: &str, fallback_key: &str) -> String {
    if let Ok(parsed) = url::Url::parse(raw_url) {
        if let Some(last) = parsed
            .path_segments()
            .and_then(|mut s| s.next_back())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return last.to_string();
        }
    }
    fallback_key.to_string()
}

fn static_manifest_to_check_result(
    manifest: StaticLatestManifestDto,
    endpoints: &ResolvedUpdateEndpoints,
    extra_checksums: &HashMap<String, String>,
    current_version: &str,
    auth_source: String,
    checked_at: String,
) -> Result<UpdateCheckResult> {
    let clean_current = clean_version_str(current_version);
    let version_source = manifest
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(manifest.version.trim());
    if version_source.is_empty() {
        bail!("静态 latest.json 缺少有效的 version/tag 字段");
    }
    let latest_version = clean_version_str(version_source);
    let raw_release_tag = match manifest
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(t) => t.to_string(),
        None => format!("v{latest_version}"),
    };
    let release_tag = validate_release_tag(&raw_release_tag)?;
    let has_update = is_newer_version(current_version, &release_tag);

    let require_https = endpoints.require_https();
    let allow_loopback = endpoints.allow_loopback();

    let mut sorted_entries: Vec<(String, StaticLatestPlatformDto)> =
        manifest.platforms.into_iter().collect();
    sorted_entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut by_platform_key: HashMap<String, UpdateAssetInfo> = HashMap::new();
    let mut all_assets: Vec<UpdateAssetInfo> = Vec::with_capacity(sorted_entries.len());

    for (platform_key, dto) in sorted_entries {
        let rewritten_url = endpoints.rewrite_asset_url(&dto.url);
        if rewritten_url.is_empty() {
            continue;
        }
        let parsed_asset_url = url::Url::parse(&rewritten_url)
            .with_context(|| format!("latest.json 中平台 {platform_key} 的下载地址无效"))?;
        validate_outbound_url(&parsed_asset_url, require_https, allow_loopback)?;

        let name = if dto.name.trim().is_empty() {
            infer_asset_name_from_url(&rewritten_url, &platform_key)
        } else {
            dto.name.trim().to_string()
        };
        let sha256 = dto
            .sha256
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .or_else(|| extra_checksums.get(&name).cloned());

        let info = UpdateAssetInfo {
            name,
            download_url: rewritten_url,
            size_bytes: dto.size,
            sha256,
        };
        by_platform_key.insert(platform_key.to_ascii_lowercase(), info.clone());
        all_assets.push(info);
    }

    let mut matched_asset = None;
    for key in target_manifest_platform_keys(std::env::consts::OS, std::env::consts::ARCH) {
        if let Some(found) = by_platform_key.get(*key) {
            matched_asset = Some(found.clone());
            break;
        }
    }
    if matched_asset.is_none() {
        matched_asset = select_platform_asset(&all_assets);
    }

    let html_url = Some(endpoints.release_html_url(&release_tag));

    Ok(UpdateCheckResult {
        current_version: clean_current,
        latest_version,
        release_tag: release_tag.clone(),
        has_update,
        release_name: format!("Keel {release_tag}"),
        release_notes: manifest.notes,
        published_at: manifest.pub_date,
        html_url,
        matched_asset,
        all_assets,
        auth_source,
        checked_at,
        error: None,
        source_kind: Some(endpoints.kind),
    })
}

async fn fetch_gitea_release_dto(
    client: &reqwest::Client,
    endpoints: &ResolvedUpdateEndpoints,
    include_prerelease: bool,
    release_tag: Option<&str>,
    resolved: &ResolvedToken,
) -> Result<ReleaseDto> {
    let has_token = resolved.token.is_some();
    let base_url = &endpoints.base_url;
    let repo = &endpoints.repo;
    let origin = url::Url::parse(base_url)
        .with_context(|| format!("无效的 Gitea 服务器地址: {base_url}"))?;
    let opts = SafeGetOptions {
        auth_origin: Some(&origin),
        auth_mode: HttpAuthMode::GiteaTokenOrBasic,
        github_api_origin: None,
        accept_json: true,
        allow_loopback: endpoints.allow_loopback(),
        require_https: endpoints.require_https(),
    };

    if let Some(tag) = release_tag.map(str::trim).filter(|s| !s.is_empty()) {
        let endpoint = build_gitea_release_tag_endpoint(base_url, repo, tag)?;
        let resp = send_safe_get(client, &endpoint, resolved, opts)
            .await
            .with_context(|| format!("请求 Gitea Release 标签 {tag} 失败"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_bounded_error_body(resp).await;
            bail!("{}", format_gitea_http_error(status.as_u16(), &body, has_token));
        }
        let body = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
            .await
            .context("读取 Gitea Release JSON 失败")?;
        let dto: ReleaseDto = serde_json::from_str(&body)
            .context("解析 Gitea Release JSON 失败")?;
        return Ok(dto);
    }

    if include_prerelease {
        let endpoint = format!("{base_url}/api/v1/repos/{repo}/releases?limit=10");
        let resp = send_safe_get(client, &endpoint, resolved, opts)
            .await
            .context("请求 Gitea Releases 列表失败")?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_bounded_error_body(resp).await;
            bail!("{}", format_gitea_http_error(status.as_u16(), &body, has_token));
        }
        let body = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
            .await
            .context("读取 Gitea Releases 列表 JSON 失败")?;
        let releases: Vec<ReleaseDto> = serde_json::from_str(&body)
            .context("解析 Gitea Releases 列表 JSON 失败")?;
        pick_highest_semver_non_draft(releases)
    } else {
        let endpoint = format!("{base_url}/api/v1/repos/{repo}/releases/latest");
        let resp = send_safe_get(client, &endpoint, resolved, opts)
            .await
            .context("请求 Gitea 最新 Release 失败")?;
        let status = resp.status();
        if !status.is_success() {
            let body = read_bounded_error_body(resp).await;
            bail!("{}", format_gitea_http_error(status.as_u16(), &body, has_token));
        }
        let body = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
            .await
            .context("读取 Gitea Release JSON 失败")?;
        let dto: ReleaseDto = serde_json::from_str(&body)
            .context("解析 Gitea Release JSON 失败")?;
        if dto.draft {
            bail!("最新 Release 处于草稿状态");
        }
        Ok(dto)
    }
}

async fn fetch_github_api_release_dto(
    client: &reqwest::Client,
    endpoints: &ResolvedUpdateEndpoints,
    include_prerelease: bool,
    release_tag: Option<&str>,
    resolved: &ResolvedToken,
) -> Result<ReleaseDto> {
    let has_token = resolved.token.is_some();
    let api_base = endpoints.github_api_base.trim_end_matches('/');
    let api_origin = url::Url::parse(api_base)
        .with_context(|| format!("无效的 GitHub API 地址: {api_base}"))?;
    // Never forward a third-party mirror token to api.github.com.
    let send_api_auth = endpoints.kind == UpdateSourceKind::Github;
    let opts = SafeGetOptions {
        auth_origin: send_api_auth.then_some(&api_origin),
        auth_mode: if send_api_auth {
            HttpAuthMode::GithubBearer
        } else {
            HttpAuthMode::None
        },
        github_api_origin: Some(&api_origin),
        accept_json: true,
        allow_loopback: endpoints.allow_loopback(),
        require_https: api_origin.scheme().eq_ignore_ascii_case("https"),
    };

    if let Some(tag) = release_tag.map(str::trim).filter(|s| !s.is_empty()) {
        let endpoint = build_github_release_tag_endpoint(api_base, &endpoints.repo, tag)?;
        let resp = send_safe_get(client, &endpoint, resolved, opts)
            .await
            .with_context(|| format!("请求 GitHub Release 标签 {tag} 失败"))?;
        let status = resp.status();
        let rl = parse_rate_limit_remaining(&resp);
        if !status.is_success() {
            let body = read_bounded_error_body(resp).await;
            bail!("{}", format_github_http_error(status.as_u16(), &body, has_token && send_api_auth, rl));
        }
        let body = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
            .await
            .context("读取 GitHub Release JSON 失败")?;
        let dto: ReleaseDto = serde_json::from_str(&body)
            .context("解析 GitHub Release JSON 失败")?;
        return Ok(dto);
    }

    if include_prerelease {
        let endpoint = format!("{api_base}/repos/{}/releases?per_page=10", endpoints.repo);
        let resp = send_safe_get(client, &endpoint, resolved, opts)
            .await
            .context("请求 GitHub Releases 列表失败")?;
        let status = resp.status();
        let rl = parse_rate_limit_remaining(&resp);
        if !status.is_success() {
            let body = read_bounded_error_body(resp).await;
            bail!("{}", format_github_http_error(status.as_u16(), &body, has_token && send_api_auth, rl));
        }
        let body = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
            .await
            .context("读取 GitHub Releases 列表 JSON 失败")?;
        let releases: Vec<ReleaseDto> = serde_json::from_str(&body)
            .context("解析 GitHub Releases 列表 JSON 失败")?;
        pick_highest_semver_non_draft(releases)
    } else {
        let endpoint = format!("{api_base}/repos/{}/releases/latest", endpoints.repo);
        let resp = send_safe_get(client, &endpoint, resolved, opts)
            .await
            .context("请求 GitHub 最新 Release 失败")?;
        let status = resp.status();
        let rl = parse_rate_limit_remaining(&resp);
        if !status.is_success() {
            let body = read_bounded_error_body(resp).await;
            bail!("{}", format_github_http_error(status.as_u16(), &body, has_token && send_api_auth, rl));
        }
        let body = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
            .await
            .context("读取 GitHub Release JSON 失败")?;
        let dto: ReleaseDto = serde_json::from_str(&body)
            .context("解析 GitHub Release JSON 失败")?;
        if dto.draft {
            bail!("最新 Release 处于草稿状态");
        }
        Ok(dto)
    }
}

async fn fetch_sha256_manifest_from_url(
    client: &reqwest::Client,
    endpoints: &ResolvedUpdateEndpoints,
    checksums_url: &str,
    resolved: &ResolvedToken,
) -> HashMap<String, String> {
    if checksums_url.trim().is_empty() {
        return HashMap::new();
    }
    let auth_origin = match endpoints.kind {
        UpdateSourceKind::Gitea => url::Url::parse(&endpoints.base_url).ok(),
        UpdateSourceKind::Github => {
            if resolved.token.is_some() && resolved.auth_source == "settings" {
                url::Url::parse(&endpoints.github_web_base).ok()
            } else {
                None
            }
        }
        UpdateSourceKind::GithubMirror => {
            if resolved.token.is_some() {
                url::Url::parse(&endpoints.base_url).ok()
            } else {
                None
            }
        }
    };
    let auth_mode = match endpoints.kind {
        UpdateSourceKind::Gitea => HttpAuthMode::GiteaTokenOrBasic,
        UpdateSourceKind::Github | UpdateSourceKind::GithubMirror => {
            if auth_origin.is_some() {
                HttpAuthMode::GithubBearer
            } else {
                HttpAuthMode::None
            }
        }
    };
    let opts = SafeGetOptions {
        auth_origin: auth_origin.as_ref(),
        auth_mode,
        github_api_origin: None,
        accept_json: false,
        allow_loopback: endpoints.allow_loopback(),
        require_https: endpoints.require_https(),
    };

    match send_safe_get(client, checksums_url, resolved, opts).await {
        Ok(resp) if resp.status().is_success() && !response_looks_like_login_html(&resp) => {
            match read_bounded_text(resp, MAX_METADATA_BODY_BYTES).await {
                Ok(text) => parse_sha256sums(&text),
                Err(err) => {
                    tracing::warn!("Failed to read SHA256SUMS.txt body: {err}");
                    HashMap::new()
                }
            }
        }
        Ok(resp) => {
            tracing::warn!(
                "Failed to fetch SHA256SUMS.txt: HTTP {} (url={})",
                resp.status().as_u16(),
                resp.url()
            );
            HashMap::new()
        }
        Err(err) => {
            tracing::warn!("Failed to fetch SHA256SUMS.txt: {err}");
            HashMap::new()
        }
    }
}

async fn fetch_sha256_manifest(
    client: &reqwest::Client,
    endpoints: &ResolvedUpdateEndpoints,
    assets: &[ReleaseAssetDto],
    resolved: &ResolvedToken,
) -> HashMap<String, String> {
    let checksum_asset = assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        lower == "sha256sums.txt" || lower == "sha256sums"
    });
    let Some(asset) = checksum_asset else {
        return HashMap::new();
    };
    let target_url = endpoints.rewrite_asset_url(&asset.browser_download_url);
    fetch_sha256_manifest_from_url(client, endpoints, &target_url, resolved).await
}

fn release_to_check_result(
    release: ReleaseDto,
    endpoints: &ResolvedUpdateEndpoints,
    checksums: &HashMap<String, String>,
    current_version: &str,
    auth_source: String,
    checked_at: String,
) -> Result<UpdateCheckResult> {
    let clean_current = clean_version_str(current_version);
    let latest_version = clean_version_str(&release.tag_name);
    let has_update = is_newer_version(current_version, &release.tag_name);

    let require_https = endpoints.require_https();
    let allow_loopback = endpoints.allow_loopback();

    let mut all_assets: Vec<UpdateAssetInfo> = Vec::with_capacity(release.assets.len());
    for a in release.assets {
        let rewritten_url = endpoints.rewrite_asset_url(&a.browser_download_url);
        if !rewritten_url.is_empty() {
            if let Ok(parsed) = url::Url::parse(&rewritten_url) {
                validate_outbound_url(&parsed, require_https, allow_loopback)?;
            }
        }
        let sha256 = checksums.get(&a.name).cloned();
        all_assets.push(UpdateAssetInfo {
            name: a.name,
            download_url: rewritten_url,
            size_bytes: a.size,
            sha256,
        });
    }

    let matched_asset = select_platform_asset(&all_assets);
    let release_name = if release.name.trim().is_empty() {
        release.tag_name.clone()
    } else {
        release.name
    };
    let _is_prerelease = release.prerelease;

    Ok(UpdateCheckResult {
        current_version: clean_current,
        latest_version,
        release_tag: release.tag_name,
        has_update,
        release_name,
        release_notes: release.body,
        published_at: release.published_at,
        html_url: release.html_url,
        matched_asset,
        all_assets,
        auth_source,
        checked_at,
        error: None,
        source_kind: Some(endpoints.kind),
    })
}

async fn try_fetch_static_latest_manifest(
    client: &reqwest::Client,
    endpoints: &ResolvedUpdateEndpoints,
    manifest_url: &str,
    resolved: &ResolvedToken,
) -> Result<std::result::Result<StaticLatestManifestDto, (u16, String, Option<u64>)>> {
    let origin_str = match endpoints.kind {
        UpdateSourceKind::Github => endpoints.github_web_base.as_str(),
        UpdateSourceKind::GithubMirror | UpdateSourceKind::Gitea => endpoints.base_url.as_str(),
    };
    let allow_static_auth = resolved.token.is_some()
        && (endpoints.kind == UpdateSourceKind::GithubMirror || resolved.auth_source == "settings");
    let auth_origin = if allow_static_auth {
        url::Url::parse(origin_str).ok()
    } else {
        None
    };
    let opts = SafeGetOptions {
        auth_origin: auth_origin.as_ref(),
        auth_mode: if auth_origin.is_some() {
            HttpAuthMode::GithubBearer
        } else {
            HttpAuthMode::None
        },
        github_api_origin: None,
        accept_json: true,
        allow_loopback: endpoints.allow_loopback(),
        require_https: endpoints.require_https(),
    };

    let resp = send_safe_get(client, manifest_url, resolved, opts)
        .await
        .with_context(|| format!("请求静态更新清单失败: {manifest_url}"))?;
    let status = resp.status();
    let rl = parse_rate_limit_remaining(&resp);
    if !status.is_success() {
        let body = read_bounded_error_body(resp).await;
        return Ok(Err((status.as_u16(), body, rl)));
    }
    if response_looks_like_login_html(&resp) {
        return Ok(Err((403, r#"{"message":"login required"}"#.to_string(), rl)));
    }
    let text = read_bounded_text(resp, MAX_METADATA_BODY_BYTES)
        .await
        .context("读取静态 latest.json 响应失败")?;
    let manifest: StaticLatestManifestDto =
        serde_json::from_str(&text).context("解析静态 latest.json 失败")?;
    Ok(Ok(manifest))
}

async fn fetch_update_check_result(
    client: &reqwest::Client,
    endpoints: &ResolvedUpdateEndpoints,
    include_prerelease: bool,
    requested_tag: Option<&str>,
    resolved: &ResolvedToken,
    current_version: &str,
    checked_at: String,
) -> Result<UpdateCheckResult> {
    let has_token = resolved.token.is_some();
    match endpoints.kind {
        UpdateSourceKind::Gitea => {
            let release = fetch_gitea_release_dto(
                client,
                endpoints,
                include_prerelease,
                requested_tag,
                resolved,
            )
            .await?;
            let checksums =
                fetch_sha256_manifest(client, endpoints, &release.assets, resolved).await;
            release_to_check_result(
                release,
                endpoints,
                &checksums,
                current_version,
                resolved.auth_source.clone(),
                checked_at,
            )
        }
        UpdateSourceKind::Github => {
            // Stable channel & explicit tag downloads try static latest.json FIRST (0 GitHub API calls).
            // Falls back to GitHub REST API only on HTTP 401/403/404 (e.g., private repo or legacy tag).
            if !include_prerelease {
                let manifest_url = match requested_tag {
                    Some(tag) => endpoints.static_tag_download_url(tag, "latest.json")?,
                    None => endpoints.static_latest_manifest_url(),
                };
                match try_fetch_static_latest_manifest(client, endpoints, &manifest_url, resolved)
                    .await?
                {
                    Ok(manifest) => {
                        let mut result = static_manifest_to_check_result(
                            manifest,
                            endpoints,
                            &HashMap::new(),
                            current_version,
                            resolved.auth_source.clone(),
                            checked_at.clone(),
                        )?;
                        // If static manifest omitted sha256 for the matched asset, enrich via static SHA256SUMS.txt (still 0 API calls).
                        if result
                            .matched_asset
                            .as_ref()
                            .is_some_and(|a| a.sha256.is_none())
                        {
                            if let Ok(sums_url) = endpoints
                                .static_tag_download_url(&result.release_tag, "SHA256SUMS.txt")
                            {
                                let sums = fetch_sha256_manifest_from_url(
                                    client, endpoints, &sums_url, resolved,
                                )
                                .await;
                                if !sums.is_empty() {
                                    for a in &mut result.all_assets {
                                        if a.sha256.is_none() {
                                            a.sha256 = sums.get(&a.name).cloned();
                                        }
                                    }
                                    if let Some(ref mut matched) = result.matched_asset {
                                        if matched.sha256.is_none() {
                                            matched.sha256 = sums.get(&matched.name).cloned();
                                        }
                                    }
                                }
                            }
                        }
                        return Ok(result);
                    }
                    Err((status, body, rl)) if matches!(status, 401 | 403 | 404) => {
                        tracing::info!(
                            "Static GitHub latest.json returned HTTP {status}; falling back to GitHub Releases API"
                        );
                        let _ = (body, rl);
                    }
                    Err((status, body, rl)) => {
                        bail!("{}", format_github_http_error(status, &body, has_token, rl));
                    }
                }
            }

            // Prerelease, explicit tag, or static manifest fallback -> GitHub REST API.
            let release = fetch_github_api_release_dto(
                client,
                endpoints,
                include_prerelease,
                requested_tag,
                resolved,
            )
            .await?;
            let checksums =
                fetch_sha256_manifest(client, endpoints, &release.assets, resolved).await;
            release_to_check_result(
                release,
                endpoints,
                &checksums,
                current_version,
                resolved.auth_source.clone(),
                checked_at,
            )
        }
        UpdateSourceKind::GithubMirror => {
            if endpoints.is_direct_manifest_url {
                let manifest_url = endpoints.static_latest_manifest_url();
                return match try_fetch_static_latest_manifest(
                    client,
                    endpoints,
                    &manifest_url,
                    resolved,
                )
                .await?
                {
                    Ok(manifest) => static_manifest_to_check_result(
                        manifest,
                        endpoints,
                        &HashMap::new(),
                        current_version,
                        resolved.auth_source.clone(),
                        checked_at,
                    ),
                    Err((status, body, rl)) => {
                        bail!("{}", format_github_http_error(status, &body, has_token, rl));
                    }
                };
            }

            if !include_prerelease {
                let manifest_url = match requested_tag {
                    Some(tag) => endpoints.static_tag_download_url(tag, "latest.json")?,
                    None => endpoints.static_latest_manifest_url(),
                };
                match try_fetch_static_latest_manifest(client, endpoints, &manifest_url, resolved)
                    .await?
                {
                    Ok(manifest) => {
                        let mut result = static_manifest_to_check_result(
                            manifest,
                            endpoints,
                            &HashMap::new(),
                            current_version,
                            resolved.auth_source.clone(),
                            checked_at,
                        )?;
                        if result
                            .matched_asset
                            .as_ref()
                            .is_some_and(|a| a.sha256.is_none())
                        {
                            if let Ok(sums_url) = endpoints
                                .static_tag_download_url(&result.release_tag, "SHA256SUMS.txt")
                            {
                                let sums = fetch_sha256_manifest_from_url(
                                    client, endpoints, &sums_url, resolved,
                                )
                                .await;
                                if !sums.is_empty() {
                                    for a in &mut result.all_assets {
                                        if a.sha256.is_none() {
                                            a.sha256 = sums.get(&a.name).cloned();
                                        }
                                    }
                                    if let Some(ref mut matched) = result.matched_asset {
                                        if matched.sha256.is_none() {
                                            matched.sha256 = sums.get(&matched.name).cloned();
                                        }
                                    }
                                }
                            }
                        }
                        return Ok(result);
                    }
                    Err((status, body, rl)) => {
                        bail!(
                            "镜像源静态清单请求失败：{}",
                            format_github_http_error(status, &body, has_token, rl)
                        );
                    }
                }
            }

            // Prerelease on mirror: query GitHub API and rewrite returned download URLs through mirror prefix.
            let release = fetch_github_api_release_dto(
                client,
                endpoints,
                include_prerelease,
                requested_tag,
                resolved,
            )
            .await?;
            let checksums =
                fetch_sha256_manifest(client, endpoints, &release.assets, resolved).await;
            release_to_check_result(
                release,
                endpoints,
                &checksums,
                current_version,
                resolved.auth_source.clone(),
                checked_at,
            )
        }
    }
}

/* ── Public Update Check API ── */

/// Check the configured update source (GitHub static `latest.json` / GitHub API / GitHub mirror /
/// self-hosted Gitea) for a newer version of Keel.
/// Network / API errors are surfaced cleanly inside `UpdateCheckResult.error` so UI always
/// receives `currentVersion`, `authSource`, and `checkedAt`.
pub async fn check_for_updates(
    settings: &AppSettings,
    current_version: &str,
    req: Option<UpdateCheckRequest>,
) -> UpdateCheckResult {
    let base_url = normalize_update_base_url(settings);
    let repo = normalize_update_repo(settings);
    let endpoints = ResolvedUpdateEndpoints::from_base_and_repo(base_url, repo);
    check_for_updates_with_endpoints(settings, current_version, req, endpoints).await
}

async fn check_for_updates_with_endpoints(
    settings: &AppSettings,
    current_version: &str,
    req: Option<UpdateCheckRequest>,
    endpoints: ResolvedUpdateEndpoints,
) -> UpdateCheckResult {
    let checked_at = chrono::Utc::now().to_rfc3339();
    let clean_current = clean_version_str(current_version);
    let requested_tag = req
        .and_then(|r| r.release_tag)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let resolved = resolve_gitea_token(settings).await;
    let source_kind = endpoints.kind;

    let make_err = |msg: String| UpdateCheckResult {
        current_version: clean_current.clone(),
        latest_version: clean_current.clone(),
        release_tag: String::new(),
        has_update: false,
        release_name: String::new(),
        release_notes: String::new(),
        published_at: None,
        html_url: None,
        matched_asset: None,
        all_assets: Vec::new(),
        auth_source: resolved.auth_source.clone(),
        checked_at: checked_at.clone(),
        error: Some(msg),
        source_kind: Some(source_kind),
    };

    if url::Url::parse(&endpoints.base_url).is_err() {
        return make_err(format!("无效的更新源地址: {}", endpoints.base_url));
    }
    if !endpoints.is_direct_manifest_url
        && endpoints.repo.split('/').filter(|s| !s.is_empty()).count() < 2
    {
        return make_err(format!("无效的仓库路径（应为 owner/repo）: {}", endpoints.repo));
    }

    let client = match build_api_client() {
        Ok(c) => c,
        Err(err) => return make_err(err.to_string()),
    };

    match fetch_update_check_result(
        &client,
        &endpoints,
        settings.update_include_prerelease,
        requested_tag.as_deref(),
        &resolved,
        current_version,
        checked_at.clone(),
    )
    .await
    {
        Ok(result) => result,
        Err(err) => make_err(err.to_string()),
    }
}

/* ── Persistent Updater State (lastSeenVersion + pendingUpdate metadata) & Concurrency Lock ── */

const UPDATER_STATE_FILENAME: &str = "state.json";

static UPDATER_STATE_LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
static UPDATER_OP_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

fn state_file_lock() -> &'static StdMutex<()> {
    UPDATER_STATE_LOCK.get_or_init(|| StdMutex::new(()))
}

/// Process-wide RAII guard ensuring only one update download or relaunch swap runs at a time.
pub struct UpdaterOpGuard {
    active: bool,
}

impl UpdaterOpGuard {
    fn try_acquire() -> Result<Self> {
        if UPDATER_OP_IN_FLIGHT
            .compare_exchange(false, true, AtomicOrdering::AcqRel, AtomicOrdering::Acquire)
            .is_err()
        {
            bail!("已有更新下载或重启操作正在进行，请稍候");
        }
        Ok(Self { active: true })
    }
}

impl Drop for UpdaterOpGuard {
    fn drop(&mut self) {
        if self.active {
            UPDATER_OP_IN_FLIGHT.store(false, AtomicOrdering::Release);
            self.active = false;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedUpdaterState {
    #[serde(default)]
    last_seen_version: Option<String>,
    #[serde(default)]
    pending_update: Option<PendingUpdateRecord>,
}

fn clean_version_str(raw: &str) -> String {
    parse_semver(raw)
        .map(|v| v.display_clean())
        .unwrap_or_else(|| raw.trim().trim_start_matches(['v', 'V']).to_string())
}

fn updater_state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("updates").join(UPDATER_STATE_FILENAME)
}

fn load_persisted_state_unlocked(data_dir: &Path) -> PersistedUpdaterState {
    let path = updater_state_path(data_dir);
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return PersistedUpdaterState::default(),
    };
    serde_json::from_str::<PersistedUpdaterState>(&raw).unwrap_or_default()
}

fn save_persisted_state_unlocked(data_dir: &Path, state: &PersistedUpdaterState) -> Result<()> {
    let updates_dir = data_dir.join("updates");
    std::fs::create_dir_all(&updates_dir)
        .with_context(|| format!("创建更新状态目录失败: {}", updates_dir.display()))?;
    let target = updater_state_path(data_dir);
    let tmp = updates_dir.join(format!(
        "{UPDATER_STATE_FILENAME}.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    let body = serde_json::to_string_pretty(state).context("序列化更新状态失败")?;
    std::fs::write(&tmp, body)
        .with_context(|| format!("写入临时更新状态文件失败: {}", tmp.display()))?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("持久化更新状态失败: {}", target.display()));
    }
    Ok(())
}

fn load_persisted_state(data_dir: &Path) -> PersistedUpdaterState {
    let _lock = state_file_lock().lock().unwrap_or_else(|e| e.into_inner());
    load_persisted_state_unlocked(data_dir)
}

fn with_persisted_state_mut<F, T>(data_dir: &Path, f: F) -> Result<T>
where
    F: FnOnce(&mut PersistedUpdaterState) -> Result<T>,
{
    let _lock = state_file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load_persisted_state_unlocked(data_dir);
    let out = f(&mut state)?;
    save_persisted_state_unlocked(data_dir, &state)?;
    Ok(out)
}

fn sanitize_pending_record_for_runtime(
    data_dir: &Path,
    current_version: &str,
    running_app: Option<&Path>,
    mut record: PendingUpdateRecord,
) -> PendingUpdateRecord {
    if record.ready_to_restart {
        let still_upgrade = is_newer_version(current_version, &record.version);
        let staged_valid = match record.staged_app_path.as_deref() {
            Some(path_str) => validate_staged_app_under_updates(data_dir, Path::new(path_str)).is_ok(),
            None => false,
        };
        #[cfg(target_os = "macos")]
        let bundle_matches = match running_app {
            Some(curr_bundle) => match record.target_app_path.as_deref() {
                Some(recorded_target) => {
                    let a = std::fs::canonicalize(curr_bundle).unwrap_or_else(|_| curr_bundle.to_path_buf());
                    let b = std::fs::canonicalize(recorded_target)
                        .unwrap_or_else(|_| PathBuf::from(recorded_target));
                    a == b
                }
                None => true,
            },
            None => false,
        };
        #[cfg(not(target_os = "macos"))]
        let bundle_matches = {
            let _ = running_app;
            false
        };
        if !still_upgrade || !staged_valid || !bundle_matches {
            record.ready_to_restart = false;
        }
    }
    record
}

/// Read persisted updater state (`lastSeenVersion` + cached/staged `pendingUpdate`) for startup hydration.
pub fn read_updater_state_snapshot(data_dir: &Path, current_version: &str) -> UpdaterStateSnapshot {
    let running_app = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(detect_running_app_bundle);
    read_updater_state_snapshot_with_bundle(data_dir, current_version, running_app.as_deref())
}

fn read_updater_state_snapshot_with_bundle(
    data_dir: &Path,
    current_version: &str,
    running_app: Option<&Path>,
) -> UpdaterStateSnapshot {
    let clean_current = clean_version_str(current_version);
    let persisted = load_persisted_state(data_dir);
    let pending_update = persisted
        .pending_update
        .map(|rec| sanitize_pending_record_for_runtime(data_dir, &clean_current, running_app, rec));
    UpdaterStateSnapshot {
        current_version: clean_current,
        last_seen_version: persisted
            .last_seen_version
            .as_deref()
            .map(clean_version_str)
            .filter(|s| !s.is_empty()),
        pending_update,
    }
}

/// Persist `lastSeenVersion` after a fresh install or once the user dismisses the What's New dialog.
/// Never downgrades an already-higher `lastSeenVersion`, and preserves cached release notes.
pub fn mark_version_seen(
    data_dir: &Path,
    current_version: &str,
    seen_version: &str,
) -> Result<UpdaterStateSnapshot> {
    let clean_current = clean_version_str(current_version);
    let clean_seen = clean_version_str(seen_version);
    with_persisted_state_mut(data_dir, |persisted| {
        if !clean_seen.is_empty() {
            let should_advance = match persisted.last_seen_version.as_deref() {
                None => true,
                Some(prev) => prev.trim().is_empty() || is_newer_version(prev, &clean_seen),
            };
            if should_advance {
                persisted.last_seen_version = Some(clean_seen.clone());
            }
        }
        if let Some(ref mut pending) = persisted.pending_update {
            if !is_newer_version(&clean_current, &pending.version) {
                pending.ready_to_restart = false;
            }
        }
        Ok(())
    })?;
    Ok(read_updater_state_snapshot(data_dir, &clean_current))
}

fn validate_staged_app_under_updates(data_dir: &Path, staged_app: &Path) -> Result<PathBuf> {
    let updates_root = data_dir.join("updates");
    let canonical_root = std::fs::canonicalize(&updates_root).with_context(|| {
        format!(
            "更新目录不存在或无法访问: {}",
            updates_root.display()
        )
    })?;
    let canonical_staged = std::fs::canonicalize(staged_app).with_context(|| {
        format!(
            "已下载的更新应用包不存在或已被清理: {}",
            staged_app.display()
        )
    })?;
    if !canonical_staged.starts_with(&canonical_root) {
        bail!(
            "安全校验失败：暂存应用包路径越界 ({})",
            canonical_staged.display()
        );
    }
    verify_app_bundle(&canonical_staged)?;
    Ok(canonical_staged)
}

/* ── Install / Staging / macOS Atomic Bundle Swap ── */

fn emit_progress(
    events: &Arc<dyn EventSink>,
    stage: &str,
    version: Option<&str>,
    percent: Option<f64>,
    downloaded_bytes: Option<u64>,
    total_bytes: Option<u64>,
    message: impl Into<String>,
) {
    let payload = UpdateProgressEvent {
        stage: stage.to_string(),
        version: version.map(str::to_string),
        percent,
        downloaded_bytes,
        total_bytes,
        message: message.into(),
    };
    if let Ok(val) = serde_json::to_value(payload) {
        events.emit_json("updater:progress", val);
    }
}

fn sanitize_path_segment(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let cleaned = out.trim_matches(|c| c == '.' || c == '_');
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

/// If `exe_path` points to `<Name>.app/Contents/MacOS/<bin>`, returns `Some(<Name>.app)`.
/// Returns `None` in dev mode (e.g. `target/debug/keel`) or for non-bundle binaries.
pub fn detect_running_app_bundle(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    let app_name = app_dir.file_name()?.to_str()?;
    if app_name.ends_with(".app") {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

async fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("创建解压目录失败: {}", dest_dir.display()))?;
    let output = tokio::process::Command::new("tar")
        .arg("-xzf")
        .arg(archive_path)
        .arg("-C")
        .arg(dest_dir)
        .output()
        .await
        .context("调用 tar 解压安装包失败")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("解压安装包失败: {}", stderr.trim());
    }
    Ok(())
}

fn find_extracted_app_bundle(root: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".app"))
            {
                return Some(path);
            }
            // Also check one level deeper in case tarball wrapped a top-level folder.
            if let Ok(sub_entries) = std::fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if sub_path.is_dir()
                        && sub_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.ends_with(".app"))
                    {
                        return Some(sub_path);
                    }
                }
            }
        }
    }
    None
}

fn verify_app_bundle(app_dir: &Path) -> Result<()> {
    let info_plist = app_dir.join("Contents").join("Info.plist");
    let macos_dir = app_dir.join("Contents").join("MacOS");
    if !info_plist.is_file() || !macos_dir.is_dir() {
        bail!(
            "无效的 macOS .app 应用包（缺少 Contents/Info.plist 或 Contents/MacOS）: {}",
            app_dir.display()
        );
    }
    Ok(())
}

/// Atomically replace `target_app` with `new_app`, retaining a `.bak` backup beside `target_app`.
/// Restores the backup automatically if moving the new bundle into place fails.
pub fn swap_app_bundle_atomic(target_app: &Path, new_app: &Path) -> Result<PathBuf> {
    verify_app_bundle(new_app)?;
    let parent = target_app
        .parent()
        .ok_or_else(|| anyhow!("无法确定应用包所在目录: {}", target_app.display()))?;
    let app_name = target_app
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("无效的应用包路径: {}", target_app.display()))?;
    let backup_path = parent.join(format!("{app_name}.bak"));

    if let Ok(meta) = std::fs::symlink_metadata(&backup_path) {
        if meta.file_type().is_dir() {
            let _ = std::fs::remove_dir_all(&backup_path);
        } else {
            let _ = std::fs::remove_file(&backup_path);
        }
    }

    // Step 1: Move existing bundle to `.bak`
    std::fs::rename(target_app, &backup_path).with_context(|| {
        format!(
            "备份当前应用包失败（请确认对 {} 有写权限）",
            parent.display()
        )
    })?;

    // Step 2: Move (or copy on cross-device rename) new bundle into `target_app`
    let install_res: Result<()> = match std::fs::rename(new_app, target_app) {
        Ok(()) => Ok(()),
        Err(_cross_dev_err) => {
            // Cross-volume fallback (e.g. ~/.keel on another volume vs /Applications)
            let status = std::process::Command::new("cp")
                .arg("-a")
                .arg(new_app)
                .arg(target_app)
                .status();
            match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(anyhow!("复制新应用包失败 (exit {})", s)),
                Err(e) => Err(anyhow!("复制新应用包失败: {e}")),
            }
        }
    };

    if let Err(err) = install_res {
        // Rollback cleanly so the user is never left without a working app!
        let _ = std::fs::remove_dir_all(target_app);
        let _ = std::fs::rename(&backup_path, target_app);
        return Err(err);
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(target_app)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    Ok(backup_path)
}

/// Shell script run in a detached process group on macOS to wait for the old Keel PID
/// to finish exiting before opening the atomically replaced `.app` bundle.
/// Avoids `open -n` while the old process is still alive (which opened a duplicate window).
pub fn build_macos_relaunch_script() -> &'static str {
    concat!(
        "app=\"$1\"; pid=\"$2\"; i=0; ",
        "while [ \"$i\" -lt 80 ]; do ",
        "if ! kill -0 \"$pid\" 2>/dev/null; then break; fi; ",
        "sleep 0.1; i=$((i + 1)); ",
        "done; ",
        "sleep 0.2; ",
        "open \"$app\""
    )
}

#[cfg(target_os = "macos")]
fn spawn_macos_relaunch(app_path: &Path, old_pid: u32) -> Result<()> {
    use std::os::unix::process::CommandExt;

    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(build_macos_relaunch_script())
        .arg("_")
        .arg(app_path)
        .arg(old_pid.to_string())
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("启动重开辅助进程失败")?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn spawn_macos_open_dmg(dmg_path: &Path) -> Result<()> {
    std::process::Command::new("open")
        .arg(dmg_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("打开 DMG 安装镜像失败")?;
    Ok(())
}

/// Download, SHA-256 verify, and stage a Release update without automatically restarting.
pub async fn install_update(
    settings: &AppSettings,
    data_dir: &Path,
    current_version: &str,
    req: Option<UpdateInstallRequest>,
    events: Arc<dyn EventSink>,
) -> Result<UpdateInstallResult> {
    let _op_guard = UpdaterOpGuard::try_acquire()?;
    install_update_internal(
        settings,
        data_dir,
        current_version,
        req,
        events,
        true,
        None,
        None,
    )
    .await
}

async fn install_update_internal(
    settings: &AppSettings,
    data_dir: &Path,
    current_version: &str,
    req: Option<UpdateInstallRequest>,
    events: Arc<dyn EventSink>,
    allow_system_actions: bool,
    running_app_override: Option<PathBuf>,
    endpoints_override: Option<ResolvedUpdateEndpoints>,
) -> Result<UpdateInstallResult> {
    let requested_tag = req
        .and_then(|r| r.release_tag)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    emit_progress(
        &events,
        "checking",
        requested_tag.as_deref(),
        Some(0.0),
        None,
        None,
        "正在检查 Release 更新信息...",
    );

    let res = install_update_inner(
        settings,
        data_dir,
        current_version,
        requested_tag.as_deref(),
        &events,
        allow_system_actions,
        running_app_override,
        endpoints_override,
    )
    .await;

    if let Err(ref err) = res {
        emit_progress(
            &events,
            "error",
            requested_tag.as_deref(),
            None,
            None,
            None,
            err.to_string(),
        );
    }

    res
}

async fn install_update_inner(
    settings: &AppSettings,
    data_dir: &Path,
    current_version: &str,
    requested_tag: Option<&str>,
    events: &Arc<dyn EventSink>,
    allow_system_actions: bool,
    running_app_override: Option<PathBuf>,
    endpoints_override: Option<ResolvedUpdateEndpoints>,
) -> Result<UpdateInstallResult> {
    let resolved = resolve_gitea_token(settings).await;
    let endpoints = endpoints_override.unwrap_or_else(|| {
        ResolvedUpdateEndpoints::from_base_and_repo(
            normalize_update_base_url(settings),
            normalize_update_repo(settings),
        )
    });

    if url::Url::parse(&endpoints.base_url).is_err() {
        bail!("无效的更新源地址: {}", endpoints.base_url);
    }
    if !endpoints.is_direct_manifest_url
        && endpoints.repo.split('/').filter(|s| !s.is_empty()).count() < 2
    {
        bail!("无效的仓库路径（应为 owner/repo）: {}", endpoints.repo);
    }

    let api_client = build_api_client()?;
    let check = fetch_update_check_result(
        &api_client,
        &endpoints,
        settings.update_include_prerelease,
        requested_tag,
        &resolved,
        current_version,
        chrono::Utc::now().to_rfc3339(),
    )
    .await?;

    let version = if check.latest_version.is_empty() {
        check.release_tag.clone()
    } else {
        check.latest_version.clone()
    };

    let asset = check.matched_asset.ok_or_else(|| {
        anyhow!(
            "当前平台 ({}/{}) 在 Release {} 中没有匹配的安装包",
            std::env::consts::OS,
            std::env::consts::ARCH,
            check.release_tag
        )
    })?;

    if asset.download_url.trim().is_empty() {
        bail!("安装包 {} 缺少有效的下载地址", asset.name);
    }

    let safe_version = sanitize_path_segment(&version, "latest");
    let safe_asset_name = sanitize_path_segment(&asset.name, "keel-update.bin");
    let update_dir = data_dir.join("updates").join(&safe_version);
    std::fs::create_dir_all(&update_dir)
        .with_context(|| format!("创建更新目录失败: {}", update_dir.display()))?;

    let final_path = update_dir.join(&safe_asset_name);
    let part_path = update_dir.join(format!("{safe_asset_name}.part"));

    // Stream download with strict redirect auth isolation, incremental SHA-256, and throttled progress.
    let dl_client = build_download_client()?;
    let dl_auth_origin = match endpoints.kind {
        UpdateSourceKind::Gitea => {
            if resolved.token.is_some() {
                url::Url::parse(&endpoints.base_url).ok()
            } else {
                None
            }
        }
        UpdateSourceKind::Github => {
            if resolved.token.is_some() && resolved.auth_source == "settings" {
                url::Url::parse(&endpoints.github_web_base).ok()
            } else {
                None
            }
        }
        UpdateSourceKind::GithubMirror => {
            if resolved.token.is_some() {
                url::Url::parse(&endpoints.base_url).ok()
            } else {
                None
            }
        }
    };
    let dl_auth_mode = match endpoints.kind {
        UpdateSourceKind::Gitea => HttpAuthMode::GiteaTokenOrBasic,
        UpdateSourceKind::Github | UpdateSourceKind::GithubMirror => {
            if dl_auth_origin.is_some() {
                HttpAuthMode::GithubBearer
            } else {
                HttpAuthMode::None
            }
        }
    };
    let dl_opts = SafeGetOptions {
        auth_origin: dl_auth_origin.as_ref(),
        auth_mode: dl_auth_mode,
        github_api_origin: None,
        accept_json: false,
        allow_loopback: endpoints.allow_loopback(),
        require_https: endpoints.require_https(),
    };
    let resp = send_safe_get(&dl_client, &asset.download_url, &resolved, dl_opts)
        .await
        .with_context(|| format!("下载安装包 {} 失败", asset.name))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let rl = parse_rate_limit_remaining(&resp);
        let body = read_bounded_error_body(resp).await;
        bail!(
            "下载安装包 {} 失败：{}",
            asset.name,
            format_provider_http_error(endpoints.kind, code, &body, dl_auth_origin.is_some(), rl)
        );
    }
    if response_looks_like_login_html(&resp) {
        bail!(
            "下载安装包 {} 被重定向至登录页，请确认访问 Token 具备下载 Release 附件权限或服务端允许直接下载。",
            asset.name
        );
    }

    let total_bytes = resp
        .content_length()
        .or_else(|| (asset.size_bytes > 0).then_some(asset.size_bytes));

    emit_progress(
        events,
        "downloading",
        Some(&version),
        Some(0.0),
        Some(0),
        total_bytes,
        format!("正在下载 {}...", asset.name),
    );

    let mut file = tokio::fs::File::create(&part_path)
        .await
        .with_context(|| format!("创建临时下载文件失败: {}", part_path.display()))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();
    let mut last_pct: f64 = 0.0;

    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(err) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(anyhow!("下载流中断: {err}"));
            }
        };
        if let Err(err) = file.write_all(&chunk).await {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(anyhow!("写入更新文件失败: {err}"));
        }
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        let pct = total_bytes.and_then(|tot| {
            if tot > 0 {
                Some(((downloaded as f64 / tot as f64) * 100.0).min(100.0))
            } else {
                None
            }
        });
        let should_emit = last_emit.elapsed() >= Duration::from_millis(150)
            || pct.is_some_and(|p| p - last_pct >= 2.0);
        if should_emit {
            last_emit = Instant::now();
            if let Some(p) = pct {
                last_pct = p;
            }
            emit_progress(
                events,
                "downloading",
                Some(&version),
                pct,
                Some(downloaded),
                total_bytes,
                format!("正在下载 {}...", asset.name),
            );
        }
    }

    file.flush().await?;
    drop(file);

    emit_progress(
        events,
        "downloading",
        Some(&version),
        Some(100.0),
        Some(downloaded),
        total_bytes.or(Some(downloaded)),
        format!("下载完成 ({} 字节)", downloaded),
    );

    // SHA-256 verification
    emit_progress(
        events,
        "verifying",
        Some(&version),
        Some(100.0),
        Some(downloaded),
        total_bytes.or(Some(downloaded)),
        "正在校验安装包 SHA-256 完整性...",
    );

    let actual_sha256 = hex::encode(hasher.finalize());
    let sha256_verified = if let Some(expected) = asset.sha256.as_deref() {
        let expected_clean = expected.trim().to_ascii_lowercase();
        if actual_sha256 != expected_clean {
            let _ = std::fs::remove_file(&part_path);
            bail!(
                "SHA-256 校验失败：期望 {expected_clean}，实际 {actual_sha256}（已删除损坏文件）"
            );
        }
        true
    } else {
        false
    };

    if final_path.exists() {
        let _ = std::fs::remove_file(&final_path);
    }
    std::fs::rename(&part_path, &final_path)
        .with_context(|| format!("落盘安装包失败: {}", final_path.display()))?;

    // Install or stage according to runtime environment & asset type
    emit_progress(
        events,
        "installing",
        Some(&version),
        Some(100.0),
        Some(downloaded),
        total_bytes.or(Some(downloaded)),
        "正在准备安装更新...",
    );

    let lower_name = asset.name.to_ascii_lowercase();
    let current_exe = std::env::current_exe().ok();
    let running_app = running_app_override.or_else(|| {
        if allow_system_actions {
            current_exe
                .as_deref()
                .and_then(detect_running_app_bundle)
        } else {
            None
        }
    });

    let persist_pending = |staged_app_path: Option<String>,
                           target_app_path: Option<String>,
                           ready_to_restart: bool|
     -> Result<()> {
        with_persisted_state_mut(data_dir, |persisted| {
            persisted.pending_update = Some(PendingUpdateRecord {
                version: version.clone(),
                release_tag: check.release_tag.clone(),
                release_name: check.release_name.clone(),
                notes: check.release_notes.clone(),
                pub_date: check.published_at.clone(),
                html_url: check.html_url.clone(),
                downloaded_path: final_path.display().to_string(),
                staged_app_path,
                target_app_path,
                ready_to_restart,
                sha256_verified,
                saved_at: chrono::Utc::now().to_rfc3339(),
            });
            Ok(())
        })
    };

    let release_tag_opt = (!check.release_tag.trim().is_empty()).then(|| check.release_tag.clone());
    let release_name_opt =
        (!check.release_name.trim().is_empty()).then(|| check.release_name.clone());
    let release_notes_opt =
        (!check.release_notes.trim().is_empty()).then(|| check.release_notes.clone());

    #[cfg(target_os = "macos")]
    if let Some(app_bundle_path) = running_app {
        if lower_name.ends_with(".app.tar.gz") || lower_name.ends_with(".tar.gz") {
            let staged_dir = update_dir.join("staged");
            if staged_dir.exists() {
                let _ = tokio::fs::remove_dir_all(&staged_dir).await;
            }
            let extract_res = extract_tar_gz(&final_path, &staged_dir).await;
            if let Err(err) = extract_res {
                let _ = tokio::fs::remove_dir_all(&staged_dir).await;
                return Err(err);
            }

            let extracted_app = match find_extracted_app_bundle(&staged_dir) {
                Some(p) => p,
                None => {
                    let _ = tokio::fs::remove_dir_all(&staged_dir).await;
                    bail!("更新压缩包中未找到有效的 .app 应用包");
                }
            };
            if let Err(err) = verify_app_bundle(&extracted_app) {
                let _ = tokio::fs::remove_dir_all(&staged_dir).await;
                return Err(err);
            }

            // Stage ready and persist release metadata WITHOUT swapping or restarting yet.
            // User explicitly confirms restart via `updater_relaunch`.
            persist_pending(
                Some(extracted_app.display().to_string()),
                Some(app_bundle_path.display().to_string()),
                true,
            )?;

            let message = format!("v{version} 已下载并校验就绪，等待确认重启以完成更新");
            emit_progress(
                events,
                "ready_to_restart",
                Some(&version),
                Some(100.0),
                Some(downloaded),
                total_bytes.or(Some(downloaded)),
                &message,
            );

            return Ok(UpdateInstallResult {
                ok: true,
                version,
                downloaded_path: final_path.display().to_string(),
                installed_path: Some(extracted_app.display().to_string()),
                relaunch_triggered: false,
                ready_to_restart: true,
                sha256_verified,
                release_tag: release_tag_opt,
                release_name: release_name_opt,
                release_notes: release_notes_opt,
                published_at: check.published_at,
                html_url: check.html_url,
                message,
            });
        }
    }

    #[cfg(not(target_os = "macos"))]
    let _ = running_app;

    // Dev / self-host mode or DMG / tarball staging
    if lower_name.ends_with(".tar.gz") {
        let staged_dir = update_dir.join("staged");
        if staged_dir.exists() {
            let _ = tokio::fs::remove_dir_all(&staged_dir).await;
        }
        extract_tar_gz(&final_path, &staged_dir).await?;
        let installed_target = find_extracted_app_bundle(&staged_dir).unwrap_or(staged_dir);

        let _ = persist_pending(None, None, false);

        let message = format!(
            "已下载并解压 v{version} 到 {}（当前为开发/独立运行模式，未强制替换正在运行的二进制）",
            installed_target.display()
        );
        emit_progress(
            events,
            "done",
            Some(&version),
            Some(100.0),
            Some(downloaded),
            total_bytes.or(Some(downloaded)),
            &message,
        );

        return Ok(UpdateInstallResult {
            ok: true,
            version,
            downloaded_path: final_path.display().to_string(),
            installed_path: Some(installed_target.display().to_string()),
            relaunch_triggered: false,
            ready_to_restart: false,
            sha256_verified,
            release_tag: release_tag_opt,
            release_name: release_name_opt,
            release_notes: release_notes_opt,
            published_at: check.published_at,
            html_url: check.html_url,
            message,
        });
    }

    #[cfg(target_os = "macos")]
    if lower_name.ends_with(".dmg") {
        let _ = persist_pending(None, None, false);
        if allow_system_actions {
            spawn_macos_open_dmg(&final_path)?;
        }
        let message = format!(
            "已下载 v{version} 安装镜像并打开：{}",
            final_path.display()
        );
        emit_progress(
            events,
            "done",
            Some(&version),
            Some(100.0),
            Some(downloaded),
            total_bytes.or(Some(downloaded)),
            &message,
        );
        return Ok(UpdateInstallResult {
            ok: true,
            version,
            downloaded_path: final_path.display().to_string(),
            installed_path: None,
            relaunch_triggered: false,
            ready_to_restart: false,
            sha256_verified,
            release_tag: release_tag_opt,
            release_name: release_name_opt,
            release_notes: release_notes_opt,
            published_at: check.published_at,
            html_url: check.html_url,
            message,
        });
    }

    let _ = persist_pending(None, None, false);

    let message = format!("已下载 v{version} 安装包到 {}", final_path.display());
    emit_progress(
        events,
        "done",
        Some(&version),
        Some(100.0),
        Some(downloaded),
        total_bytes.or(Some(downloaded)),
        &message,
    );

    Ok(UpdateInstallResult {
        ok: true,
        version,
        downloaded_path: final_path.display().to_string(),
        installed_path: None,
        relaunch_triggered: false,
        ready_to_restart: false,
        sha256_verified,
        release_tag: release_tag_opt,
        release_name: release_name_opt,
        release_notes: release_notes_opt,
        published_at: check.published_at,
        html_url: check.html_url,
        message,
    })
}

pub struct RelaunchOutcome {
    pub result: UpdateRelaunchResult,
    pub op_guard: Option<UpdaterOpGuard>,
}

/// Apply the previously staged update bundle (atomic swap on macOS) and prepare process relaunch.
/// Always persists `version` / `notes` / `pubDate` before restarting so the upgraded launch can
/// display the What's New dialog cleanly.
pub fn apply_staged_update_and_prepare_relaunch(
    data_dir: &Path,
    current_version: &str,
    req: Option<UpdateRelaunchRequest>,
    events: Arc<dyn EventSink>,
) -> Result<RelaunchOutcome> {
    let op_guard = UpdaterOpGuard::try_acquire()?;
    let mut outcome =
        apply_staged_update_internal(data_dir, current_version, req, events, None, true)?;
    outcome.op_guard = Some(op_guard);
    Ok(outcome)
}

#[cfg(target_os = "macos")]
fn cleanup_staged_ancestor_dir(data_dir: &Path, canonical_staged: &Path) {
    let Ok(canonical_root) = std::fs::canonicalize(data_dir.join("updates")) else {
        return;
    };
    for ancestor in canonical_staged.ancestors().skip(1) {
        if !ancestor.starts_with(&canonical_root) || ancestor == canonical_root {
            break;
        }
        if ancestor.file_name().and_then(|n| n.to_str()) == Some("staged") {
            let _ = std::fs::remove_dir_all(ancestor);
            break;
        }
    }
}

fn apply_staged_update_internal(
    data_dir: &Path,
    current_version: &str,
    req: Option<UpdateRelaunchRequest>,
    events: Arc<dyn EventSink>,
    running_app_override: Option<PathBuf>,
    spawn_relaunch_process: bool,
) -> Result<RelaunchOutcome> {
    let clean_current = clean_version_str(current_version);
    let persisted = load_persisted_state(data_dir);
    let mut pending = persisted
        .pending_update
        .ok_or_else(|| anyhow!("当前没有已下载就绪的更新包，请先检查并下载更新"))?;

    if !pending.ready_to_restart {
        bail!("当前更新包尚未处于待重启状态，请先完成下载并校验");
    }

    // Merge optional non-empty metadata passed from frontend before restart
    if let Some(r) = req {
        if let Some(v) = r.version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if pending.version.trim().is_empty() {
                pending.version = clean_version_str(v);
            }
        }
        if let Some(tag) = r
            .release_tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if pending.release_tag.trim().is_empty() {
                pending.release_tag = tag.to_string();
            }
        }
        if let Some(name) = r
            .release_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if pending.release_name.trim().is_empty() {
                pending.release_name = name.to_string();
            }
        }
        if let Some(notes) = r.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if pending.notes.trim().is_empty() {
                pending.notes = notes.to_string();
            }
        }
        if let Some(pub_date) = r.pub_date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if pending.pub_date.is_none() {
                pending.pub_date = Some(pub_date.to_string());
            }
        }
        if let Some(url) = r.html_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if pending.html_url.is_none() {
                pending.html_url = Some(url.to_string());
            }
        }
    }

    let version = clean_version_str(&pending.version);
    if version.is_empty() || !is_newer_version(&clean_current, &version) {
        let _ = with_persisted_state_mut(data_dir, |st| {
            if let Some(ref mut p) = st.pending_update {
                p.ready_to_restart = false;
            }
            Ok(())
        });
        bail!(
            "当前运行版本（v{clean_current}）已不低于暂存更新包（v{}），已取消应用以避免降级",
            if version.is_empty() { "unknown" } else { &version }
        );
    }

    pending.version = version.clone();
    pending.saved_at = chrono::Utc::now().to_rfc3339();

    #[cfg(target_os = "macos")]
    {
        let current_exe = std::env::current_exe().ok();
        let target_app = running_app_override.or_else(|| {
            current_exe
                .as_deref()
                .and_then(detect_running_app_bundle)
        });

        let Some(app_bundle_path) = target_app else {
            let hint = if pending.downloaded_path.trim().is_empty() {
                String::new()
            } else {
                format!("：{}", pending.downloaded_path)
            };
            bail!(
                "当前为非 .app 应用包运行模式，无法自动替换正在运行的二进制，请手动安装更新包{hint}"
            );
        };

        let Some(staged_str) = pending.staged_app_path.clone() else {
            let _ = with_persisted_state_mut(data_dir, |st| {
                if let Some(ref mut p) = st.pending_update {
                    p.ready_to_restart = false;
                }
                Ok(())
            });
            bail!("未找到已暂存的应用包路径，请重新下载更新");
        };

        let staged_path = PathBuf::from(&staged_str);
        let canonical_staged = validate_staged_app_under_updates(data_dir, &staged_path)?;

        // Persist cached release notes BEFORE swapping & relaunching so the new process reads them.
        let mut next_pending = pending.clone();
        next_pending.ready_to_restart = false;
        with_persisted_state_mut(data_dir, |st| {
            st.pending_update = Some(next_pending);
            Ok(())
        })?;

        emit_progress(
            &events,
            "relaunching",
            Some(&version),
            Some(100.0),
            None,
            None,
            format!("正在应用更新 v{version} 并重新启动 Keel..."),
        );

        if let Err(err) = swap_app_bundle_atomic(&app_bundle_path, &canonical_staged) {
            // Rollback persisted ready flag so the user can retry without re-downloading.
            let _ = with_persisted_state_mut(data_dir, |st| {
                st.pending_update = Some(pending);
                Ok(())
            });
            emit_progress(
                &events,
                "error",
                Some(&version),
                None,
                None,
                None,
                err.to_string(),
            );
            return Err(err);
        }

        cleanup_staged_ancestor_dir(data_dir, &canonical_staged);

        if spawn_relaunch_process {
            spawn_macos_relaunch(&app_bundle_path, std::process::id())?;
        }

        return Ok(RelaunchOutcome {
            result: UpdateRelaunchResult {
                ok: true,
                version: version.clone(),
                relaunch_triggered: true,
                message: format!(
                    "已原子替换 {} 并触发重启（v{version}）",
                    app_bundle_path.display()
                ),
            },
            op_guard: None,
        });
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (running_app_override, spawn_relaunch_process, events);
        let _ = with_persisted_state_mut(data_dir, |st| {
            if let Some(ref mut p) = st.pending_update {
                p.ready_to_restart = false;
            }
            Ok(())
        });
        let hint = if pending.downloaded_path.trim().is_empty() {
            String::new()
        } else {
            format!("：{}", pending.downloaded_path)
        };
        bail!("当前平台暂不支持自动原子替换应用包，请手动安装已下载的更新包{hint}");
    }
}

/* ── Unit Tests ── */

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State as AxumState;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use std::sync::Mutex;

    struct RecordingSink {
        events: Mutex<Vec<(String, Value)>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }

        fn stages(&self) -> Vec<String> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, _)| name == "updater:progress")
                .filter_map(|(_, val)| val.get("stage").and_then(Value::as_str).map(str::to_string))
                .collect()
        }
    }

    impl EventSink for RecordingSink {
        fn emit_json(&self, event: &str, payload: Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    #[test]
    fn test_semver_comparisons() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(!is_newer_version("0.1.1", "v0.1.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));

        // Prerelease vs stable
        assert!(is_newer_version("0.2.0-beta.1", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0-beta.1"));
        assert!(is_newer_version("0.1.9", "0.2.0-beta.1"));

        // Prerelease numeric & lexicographic ordering
        assert!(is_newer_version("0.2.0-beta.2", "0.2.0-beta.10"));
        assert!(is_newer_version("0.2.0-alpha.1", "0.2.0-beta.1"));
        assert!(is_newer_version("0.2.0-alpha", "0.2.0-alpha.1"));

        // Build metadata ignored
        assert!(!is_newer_version("0.2.0+build.1", "0.2.0+build.2"));

        // Invalid versions fail safely
        assert!(!is_newer_version("0.1.0", "not-a-version"));
        assert!(parse_semver("").is_none());
        assert!(parse_semver("1.2.3-").is_none());
    }

    #[test]
    fn test_parse_sha256sums() {
        let valid_a = "a".repeat(64);
        let valid_b = "B".repeat(64);
        let content = format!(
            "# comment line\n\
             {valid_a}  Keel_0.2.0_aarch64.app.tar.gz\n\
             {valid_b} *./dist/keel-server-0.2.0-linux-arm64.tar.gz\n\
             short-hash invalid.dmg\n"
        );
        let map = parse_sha256sums(&content);
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("Keel_0.2.0_aarch64.app.tar.gz").map(String::as_str),
            Some(valid_a.as_str())
        );
        assert_eq!(
            map.get("keel-server-0.2.0-linux-arm64.tar.gz")
                .map(String::as_str),
            Some("b".repeat(64).as_str())
        );
    }

    #[test]
    fn test_select_platform_asset_matrix() {
        let make = |name: &str| UpdateAssetInfo {
            name: name.to_string(),
            download_url: format!("https://git.example.com/dl/{name}"),
            size_bytes: 1024,
            sha256: None,
        };
        let assets = vec![
            make("SHA256SUMS.txt"),
            make("latest.json"),
            make("Keel_0.2.0_aarch64.dmg"),
            make("Keel_0.2.0_aarch64.app.tar.gz"),
            make("Keel_0.2.0_x64.app.tar.gz"),
            make("keel-server-0.2.0-linux-arm64.tar.gz"),
            make("Keel_0.2.0_amd64.AppImage"),
            make("Keel_0.2.0_x64_en-US.msi"),
        ];

        assert_eq!(
            select_platform_asset_for(&assets, "macos", "aarch64")
                .map(|a| a.name)
                .as_deref(),
            Some("Keel_0.2.0_aarch64.app.tar.gz")
        );
        assert_eq!(
            select_platform_asset_for(&assets, "macos", "x86_64")
                .map(|a| a.name)
                .as_deref(),
            Some("Keel_0.2.0_x64.app.tar.gz")
        );
        assert_eq!(
            select_platform_asset_for(&assets, "linux", "aarch64")
                .map(|a| a.name)
                .as_deref(),
            Some("keel-server-0.2.0-linux-arm64.tar.gz")
        );
        assert_eq!(
            select_platform_asset_for(&assets, "linux", "x86_64")
                .map(|a| a.name)
                .as_deref(),
            Some("Keel_0.2.0_amd64.AppImage")
        );
        assert_eq!(
            select_platform_asset_for(&assets, "windows", "x86_64")
                .map(|a| a.name)
                .as_deref(),
            Some("Keel_0.2.0_x64_en-US.msi")
        );
    }

    #[test]
    fn test_detect_running_app_bundle() {
        assert_eq!(
            detect_running_app_bundle(Path::new("/Applications/Keel.app/Contents/MacOS/keel")),
            Some(PathBuf::from("/Applications/Keel.app"))
        );
        assert_eq!(
            detect_running_app_bundle(Path::new("/Users/dev/keel/src-tauri/target/debug/keel")),
            None
        );
    }

    #[test]
    fn test_swap_app_bundle_atomic() {
        let tmp = tempfile::tempdir().unwrap();
        let old_app = tmp.path().join("Keel.app");
        let new_app = tmp.path().join("staged").join("Keel.app");

        std::fs::create_dir_all(old_app.join("Contents/MacOS")).unwrap();
        std::fs::write(old_app.join("Contents/Info.plist"), "old-plist").unwrap();
        std::fs::write(old_app.join("Contents/MacOS/keel"), "old-bin").unwrap();

        std::fs::create_dir_all(new_app.join("Contents/MacOS")).unwrap();
        std::fs::write(new_app.join("Contents/Info.plist"), "new-plist").unwrap();
        std::fs::write(new_app.join("Contents/MacOS/keel"), "new-bin").unwrap();

        let backup = swap_app_bundle_atomic(&old_app, &new_app).unwrap();
        assert!(backup.exists());
        assert_eq!(
            std::fs::read_to_string(old_app.join("Contents/Info.plist")).unwrap(),
            "new-plist"
        );
        assert_eq!(
            std::fs::read_to_string(backup.join("Contents/Info.plist")).unwrap(),
            "old-plist"
        );
    }

    #[derive(Clone)]
    struct MockGiteaState {
        base_url: String,
        expected_token: String,
        asset_name: String,
        asset_bytes: Vec<u8>,
        checksums_txt: String,
    }

    fn current_platform_test_asset_name() -> String {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => "Keel_0.2.0_aarch64.app.tar.gz".to_string(),
            ("macos", "x86_64") => "Keel_0.2.0_x64.app.tar.gz".to_string(),
            ("linux", "aarch64") => "keel-server-0.2.0-linux-arm64.tar.gz".to_string(),
            ("linux", "x86_64") => "keel-server-0.2.0-linux-x86_64.tar.gz".to_string(),
            ("windows", "aarch64") => "Keel_0.2.0_arm64.msi".to_string(),
            ("windows", _) => "Keel_0.2.0_x64.msi".to_string(),
            _ => "Keel_0.2.0_aarch64.app.tar.gz".to_string(),
        }
    }

    fn build_valid_test_tar_gz() -> Vec<u8> {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("Keel.app");
        std::fs::create_dir_all(app_root.join("Contents/MacOS")).unwrap();
        std::fs::write(app_root.join("Contents/Info.plist"), "<plist>0.2.0</plist>").unwrap();
        std::fs::write(app_root.join("Contents/MacOS/keel"), "#!/bin/sh\necho ok\n").unwrap();

        let archive_path = tmp.path().join("payload.tar.gz");
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive_path)
            .arg("-C")
            .arg(tmp.path())
            .arg("Keel.app")
            .status()
            .expect("tar must be available for test fixture");
        assert!(status.success());
        std::fs::read(&archive_path).unwrap()
    }

    async fn spawn_mock_gitea(
        expected_token: &str,
        asset_name: String,
        asset_bytes: Vec<u8>,
        checksums_txt: String,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let state = Arc::new(MockGiteaState {
            base_url: base_url.clone(),
            expected_token: expected_token.to_string(),
            asset_name,
            asset_bytes,
            checksums_txt,
        });

        let check_auth = |headers: &HeaderMap, expected: &str| -> Result<(), StatusCode> {
            let got = headers
                .get(axum::http::header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok());
            if got == Some(&format!("token {expected}")) {
                Ok(())
            } else {
                Err(StatusCode::UNAUTHORIZED)
            }
        };

        let make_release_json = |st: &MockGiteaState, tag: &str, prerelease: bool, draft: bool| {
            json!({
                "tag_name": tag,
                "name": format!("Keel {tag}"),
                "body": "Bug fixes and online updater.",
                "draft": draft,
                "prerelease": prerelease,
                "published_at": "2026-12-11T00:00:00Z",
                "html_url": format!("{}/acme/keel/releases/tag/{tag}", st.base_url),
                "assets": [
                    {
                        "name": st.asset_name,
                        "browser_download_url": format!("{}/attachments/pkg", st.base_url),
                        "size": st.asset_bytes.len() as u64
                    },
                    {
                        "name": "SHA256SUMS.txt",
                        "browser_download_url": format!("{}/attachments/SHA256SUMS.txt", st.base_url),
                        "size": st.checksums_txt.len() as u64
                    }
                ]
            })
        };

        let app = Router::new()
            .route(
                "/api/v1/repos/acme/keel/releases/latest",
                get({
                    move |AxumState(st): AxumState<Arc<MockGiteaState>>, headers: HeaderMap| async move {
                        if let Err(code) = check_auth(&headers, &st.expected_token) {
                            return (code, Json(json!({ "message": "unauthorized" })));
                        }
                        (
                            StatusCode::OK,
                            Json(make_release_json(&st, "v0.2.0", false, false)),
                        )
                    }
                }),
            )
            .route(
                "/api/v1/repos/acme/keel/releases",
                get({
                    move |AxumState(st): AxumState<Arc<MockGiteaState>>, headers: HeaderMap| async move {
                        if let Err(code) = check_auth(&headers, &st.expected_token) {
                            return (code, Json(json!({ "message": "unauthorized" })));
                        }
                        (
                            StatusCode::OK,
                            Json(json!([
                                make_release_json(&st, "v0.4.0-draft", false, true),
                                make_release_json(&st, "v0.3.0-rc.1", true, false),
                                make_release_json(&st, "v0.2.0", false, false),
                            ])),
                        )
                    }
                }),
            )
            .route(
                "/attachments/SHA256SUMS.txt",
                get({
                    move |AxumState(st): AxumState<Arc<MockGiteaState>>, headers: HeaderMap| async move {
                        if let Err(code) = check_auth(&headers, &st.expected_token) {
                            return (code, String::new());
                        }
                        (StatusCode::OK, st.checksums_txt.clone())
                    }
                }),
            )
            .route(
                "/attachments/pkg",
                get({
                    move |AxumState(st): AxumState<Arc<MockGiteaState>>, headers: HeaderMap| async move {
                        if let Err(code) = check_auth(&headers, &st.expected_token) {
                            return (code, Vec::new());
                        }
                        (StatusCode::OK, st.asset_bytes.clone())
                    }
                }),
            )
            .with_state(state);

        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        (base_url, handle)
    }

    #[tokio::test]
    async fn test_gitea_check_and_install_sha256_pass_and_mismatch() {
        let asset_name = current_platform_test_asset_name();
        let payload = build_valid_test_tar_gz();
        let good_hash = hex::encode(Sha256::digest(&payload));
        let checksums_good = format!("{good_hash}  {asset_name}\n");

        let (base_url, server_handle) = spawn_mock_gitea(
            "gitea-test-secret",
            asset_name.clone(),
            payload.clone(),
            checksums_good,
        )
        .await;

        let mut settings = AppSettings::default();
        settings.update_gitea_url = base_url.clone();
        settings.update_gitea_repo = "acme/keel".to_string();
        settings.update_gitea_token = Some("gitea-test-secret".to_string());

        // 1. check_for_updates (stable)
        let res = check_for_updates(
            &settings,
            "0.1.0",
            Some(UpdateCheckRequest {
                force: Some(true),
                release_tag: None,
            }),
        )
        .await;
        assert_eq!(res.error, None);
        assert!(res.has_update);
        assert_eq!(res.source_kind, Some(UpdateSourceKind::Gitea));
        assert_eq!(res.current_version, "0.1.0");
        assert_eq!(res.latest_version, "0.2.0");
        assert_eq!(res.release_tag, "v0.2.0");
        assert_eq!(res.auth_source, "settings");
        let matched = res.matched_asset.expect("matched asset");
        assert_eq!(matched.name, asset_name);
        assert_eq!(matched.sha256.as_deref(), Some(good_hash.as_str()));

        // 2. check_for_updates (prerelease enabled skips draft v0.4.0-draft and picks v0.3.0-rc.1)
        let mut pre_settings = settings.clone();
        pre_settings.update_include_prerelease = true;
        let pre_res = check_for_updates(&pre_settings, "0.2.0", None).await;
        assert_eq!(pre_res.error, None);
        assert!(pre_res.has_update);
        assert_eq!(pre_res.release_tag, "v0.3.0-rc.1");

        // 3. install_update (valid SHA-256 -> succeeds & emits lifecycle stages)
        let tmp_data = tempfile::tempdir().unwrap();
        let sink = Arc::new(RecordingSink::new());
        let install_res = install_update_internal(
            &settings,
            tmp_data.path(),
            "0.1.0",
            None,
            sink.clone(),
            false,
            None,
            None,
        )
        .await
        .expect("install should succeed with matching sha256");

        assert!(install_res.ok);
        assert!(install_res.sha256_verified);
        assert!(!install_res.relaunch_triggered);
        assert!(!install_res.ready_to_restart);
        assert_eq!(install_res.version, "0.2.0");
        assert_eq!(
            install_res.release_notes.as_deref(),
            Some("Bug fixes and online updater.")
        );
        assert!(Path::new(&install_res.downloaded_path).is_file());
        let stages = sink.stages();
        assert!(stages.contains(&"checking".to_string()));
        assert!(stages.contains(&"downloading".to_string()));
        assert!(stages.contains(&"verifying".to_string()));
        assert!(stages.contains(&"installing".to_string()));
        assert!(stages.contains(&"done".to_string()));
        assert!(!stages.contains(&"relaunching".to_string()));

        server_handle.abort();

        // 4. install_update with mismatched SHA-256 -> fails safely & cleans up .part
        let bad_hash = "0".repeat(64);
        let checksums_bad = format!("{bad_hash}  {asset_name}\n");
        let (bad_url, bad_handle) = spawn_mock_gitea(
            "gitea-test-secret",
            asset_name.clone(),
            payload,
            checksums_bad,
        )
        .await;
        settings.update_gitea_url = bad_url;

        let tmp_bad = tempfile::tempdir().unwrap();
        let bad_sink = Arc::new(RecordingSink::new());
        let err = install_update_internal(
            &settings,
            tmp_bad.path(),
            "0.1.0",
            None,
            bad_sink.clone(),
            false,
            None,
            None,
        )
        .await
        .expect_err("SHA-256 mismatch must fail safely");

        assert!(err.to_string().contains("SHA-256"));
        assert!(bad_sink.stages().contains(&"error".to_string()));
        let bad_update_dir = tmp_bad.path().join("updates/0.2.0");
        assert!(!bad_update_dir.join(&asset_name).exists());
        assert!(!bad_update_dir.join(format!("{asset_name}.part")).exists());

        bad_handle.abort();
    }

    #[test]
    fn test_updater_error_diagnosis_and_credential_parsers() {
        // 1. Gitea REQUIRE_SIGNIN_VIEW 403 without token -> clear actionable message
        let msg = format_gitea_http_error(
            403,
            r#"{"message":"Only signed in user is allowed to call APIs."}"#,
            false,
        );
        assert!(msg.contains("仅登录用户可访问"));
        assert!(msg.contains("Token"));

        // 2. 403 with token -> points to invalid/insufficient token permissions
        let bad_tok = format_gitea_http_error(403, r#"{"message":"token does not have required scope"}"#, true);
        assert!(bad_tok.contains("认证被拒绝"));
        assert!(bad_tok.contains("read:repository"));

        // 3. tea config.yml host-matched token parser
        let tea_yaml = r#"
logins:
- name: other
  url: https://git.other.example
  token: other-tok
- name: selfhost
  url: https://git.example.com
  token: "tea-secret-42"
"#;
        assert_eq!(
            parse_tea_config_token_for_host(tea_yaml, "git.example.com").as_deref(),
            Some("tea-secret-42")
        );
        assert_eq!(parse_tea_config_token_for_host(tea_yaml, "unknown.host"), None);

        // 4. .netrc host-matched credential parser
        let netrc = r#"
machine github.com login ghuser password ghpass
machine git.example.com
  login devuser
  password gitea-netrc-tok
"#;
        assert_eq!(
            parse_netrc_cred_for_host(netrc, "git.example.com"),
            Some((Some("devuser".to_string()), "gitea-netrc-tok".to_string()))
        );

        // 5. GitHub rate-limit and auth error diagnosis
        let rl_msg = format_github_http_error(
            403,
            r#"{"message":"API rate limit exceeded for 203.0.113.10."}"#,
            false,
            Some(0),
        );
        assert!(rl_msg.contains("频次限制"));
        assert!(rl_msg.contains("latest.json"));

        let gh_auth = format_github_http_error(401, r#"{"message":"Bad credentials"}"#, true, None);
        assert!(gh_auth.contains("GitHub 认证被拒绝"));
    }

    #[test]
    fn test_macos_relaunch_script_waits_for_old_pid_without_duplicate_instance() {
        let script = build_macos_relaunch_script();
        assert!(
            script.contains("kill -0 \"$pid\""),
            "relaunch helper must wait for old process PID to exit: {script}"
        );
        assert!(
            script.contains("open \"$app\""),
            "relaunch helper must open the replaced app bundle: {script}"
        );
        assert!(
            !script.contains("open -n"),
            "relaunch helper must not spawn a duplicate window with `open -n`: {script}"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn test_two_stage_bundled_install_stages_without_relaunch_then_applies_on_confirm() {
        let asset_name = current_platform_test_asset_name();
        let payload = build_valid_test_tar_gz();
        let good_hash = hex::encode(Sha256::digest(&payload));
        let checksums_good = format!("{good_hash}  {asset_name}\n");

        let (base_url, server_handle) = spawn_mock_gitea(
            "gitea-two-stage-secret",
            asset_name,
            payload,
            checksums_good,
        )
        .await;

        let mut settings = AppSettings::default();
        settings.update_gitea_url = base_url;
        settings.update_gitea_repo = "acme/keel".to_string();
        settings.update_gitea_token = Some("gitea-two-stage-secret".to_string());

        let tmp_root = tempfile::tempdir().unwrap();
        let data_dir = tmp_root.path().join("data");
        let running_app = tmp_root.path().join("Applications").join("Keel.app");
        std::fs::create_dir_all(running_app.join("Contents/MacOS")).unwrap();
        std::fs::write(running_app.join("Contents/Info.plist"), "<plist>0.1.0</plist>").unwrap();
        std::fs::write(running_app.join("Contents/MacOS/keel"), "#!/bin/sh\necho old\n").unwrap();

        // Stage 1: install_update stages bundle & persists pending metadata, MUST NOT swap or relaunch.
        let sink = Arc::new(RecordingSink::new());
        let res = install_update_internal(
            &settings,
            &data_dir,
            "0.1.0",
            None,
            sink.clone(),
            true,
            Some(running_app.clone()),
            None,
        )
        .await
        .expect("bundled stage should succeed");

        assert!(res.ok);
        assert!(res.ready_to_restart);
        assert!(!res.relaunch_triggered);
        assert_eq!(res.version, "0.2.0");
        assert_eq!(
            res.release_notes.as_deref(),
            Some("Bug fixes and online updater.")
        );
        assert_eq!(
            res.published_at.as_deref(),
            Some("2026-12-11T00:00:00Z")
        );
        let stages = sink.stages();
        assert!(stages.contains(&"ready_to_restart".to_string()));
        assert!(!stages.contains(&"relaunching".to_string()));
        // Running .app MUST remain untouched until user confirms restart.
        assert_eq!(
            std::fs::read_to_string(running_app.join("Contents/Info.plist")).unwrap(),
            "<plist>0.1.0</plist>"
        );

        // Persisted state snapshot restores ready_to_restart only when running inside the matching .app bundle
        let snap = read_updater_state_snapshot_with_bundle(&data_dir, "0.1.0", Some(&running_app));
        assert_eq!(snap.last_seen_version, None);
        let pending = snap.pending_update.expect("pending update persisted");
        assert!(pending.ready_to_restart);
        assert_eq!(pending.version, "0.2.0");
        assert_eq!(pending.notes, "Bug fixes and online updater.");
        assert_eq!(pending.pub_date.as_deref(), Some("2026-12-11T00:00:00Z"));

        // Non-bundle dev process sharing data_dir must NOT see ready_to_restart = true
        let unbundled_snap = read_updater_state_snapshot_with_bundle(&data_dir, "0.1.0", None);
        assert!(
            !unbundled_snap.pending_update.as_ref().unwrap().ready_to_restart,
            "unbundled dev process must not claim ready_to_restart"
        );

        // Non-bundle process calling apply_staged_update_internal must fail explicitly, never silently restart
        let unbundled_err = apply_staged_update_internal(
            &data_dir,
            "0.1.0",
            None,
            Arc::new(RecordingSink::new()),
            None,
            false,
        )
        .err()
        .expect("unbundled relaunch must error instead of falsely succeeding");
        assert!(unbundled_err.to_string().contains("非 .app"));

        // Anti-downgrade guard: running >= staged version (0.2.0 or 0.3.0) must refuse to apply
        let downgrade_err = apply_staged_update_internal(
            &data_dir,
            "0.3.0",
            None,
            Arc::new(RecordingSink::new()),
            Some(running_app.clone()),
            false,
        )
        .err()
        .expect("downgrade relaunch must be rejected");
        assert!(downgrade_err.to_string().contains("降级"));
        // Restore ready_to_restart for Stage 2 verification below
        with_persisted_state_mut(&data_dir, |st| {
            st.pending_update.as_mut().unwrap().ready_to_restart = true;
            Ok(())
        })
        .unwrap();

        // Stage 2: user confirms restart -> swaps bundle atomically & preserves cached notes for post-restart What's New
        let relaunch_sink = Arc::new(RecordingSink::new());
        let outcome = apply_staged_update_internal(
            &data_dir,
            "0.1.0",
            None,
            relaunch_sink.clone(),
            Some(running_app.clone()),
            false,
        )
        .expect("confirmed relaunch should swap bundle");

        assert!(outcome.result.ok);
        assert!(outcome.result.relaunch_triggered);
        assert!(relaunch_sink.stages().contains(&"relaunching".to_string()));
        assert_eq!(
            std::fs::read_to_string(running_app.join("Contents/Info.plist")).unwrap(),
            "<plist>0.2.0</plist>"
        );

        // Post-restart on 0.2.0: cached notes remain intact while ready_to_restart is false
        let post_snap = read_updater_state_snapshot_with_bundle(&data_dir, "0.2.0", Some(&running_app));
        let post_pending = post_snap.pending_update.expect("cached notes preserved");
        assert!(!post_pending.ready_to_restart);
        assert_eq!(post_pending.version, "0.2.0");
        assert_eq!(post_pending.notes, "Bug fixes and online updater.");

        // Mark 0.2.0 seen -> last_seen_version persisted; attempting to mark lower version 0.1.0 never downgrades it
        let seen_snap = mark_version_seen(&data_dir, "0.2.0", "0.2.0").unwrap();
        assert_eq!(seen_snap.last_seen_version.as_deref(), Some("0.2.0"));
        let after_older = mark_version_seen(&data_dir, "0.1.0", "0.1.0").unwrap();
        assert_eq!(after_older.last_seen_version.as_deref(), Some("0.2.0"));
        assert_eq!(
            after_older.pending_update.as_ref().map(|p| p.notes.as_str()),
            Some("Bug fixes and online updater.")
        );

        server_handle.abort();
    }

    #[test]
    fn test_validate_staged_app_rejects_path_outside_updates_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(data_dir.join("updates")).unwrap();

        let outside_app = tmp.path().join("Evil.app");
        std::fs::create_dir_all(outside_app.join("Contents/MacOS")).unwrap();
        std::fs::write(outside_app.join("Contents/Info.plist"), "evil").unwrap();

        let err = validate_staged_app_under_updates(&data_dir, &outside_app)
            .expect_err("path outside updates dir must be rejected");
        assert!(err.to_string().contains("越界"));
    }

    #[test]
    fn test_validate_release_tag_and_url_builder_blocks_traversal() {
        assert_eq!(validate_release_tag("v0.4.20").unwrap(), "v0.4.20");
        assert_eq!(validate_release_tag("v0.4.20-rc.1").unwrap(), "v0.4.20-rc.1");
        assert!(validate_release_tag("../user").is_err());
        assert!(validate_release_tag("..").is_err());
        assert!(validate_release_tag("v1.0/../../admin").is_err());
        assert!(validate_release_tag("v1.0?token=1").is_err());
        assert!(validate_release_tag("v1.0#frag").is_err());
        assert!(validate_release_tag("v1.0%2f..").is_err());

        let url = build_gitea_release_tag_endpoint(
            "https://git.example.com",
            "acme/keel",
            "v0.4.20-rc.1",
        )
        .unwrap();
        assert_eq!(
            url,
            "https://git.example.com/api/v1/repos/acme/keel/releases/tags/v0.4.20-rc.1"
        );

        let gh_url = build_github_release_tag_endpoint(
            "https://api.github.com",
            "langchou/keel",
            "v0.4.23",
        )
        .unwrap();
        assert_eq!(
            gh_url,
            "https://api.github.com/repos/langchou/keel/releases/tags/v0.4.23"
        );
        assert!(build_github_release_tag_endpoint(
            "https://api.github.com",
            "langchou/keel",
            "../evil"
        )
        .is_err());
    }

    #[test]
    fn test_updater_op_guard_prevents_concurrent_operations() {
        let guard = UpdaterOpGuard::try_acquire().expect("first guard acquires");
        let second = UpdaterOpGuard::try_acquire();
        assert!(second.is_err(), "concurrent op must be rejected");
        drop(guard);
        let third = UpdaterOpGuard::try_acquire();
        assert!(third.is_ok(), "guard releases cleanly on drop");
    }

    #[test]
    fn test_default_update_source_is_github_and_classification() {
        let defaults = AppSettings::default();
        assert_eq!(defaults.update_gitea_url, DEFAULT_UPDATE_URL);
        assert_eq!(defaults.update_gitea_repo, DEFAULT_UPDATE_REPO);
        assert_eq!(effective_default_update_url(), "https://github.com");
        assert_eq!(effective_default_update_repo(), "langchou/keel");

        assert_eq!(
            classify_update_source("https://github.com"),
            UpdateSourceKind::Github
        );
        assert_eq!(
            classify_update_source("https://api.github.com/"),
            UpdateSourceKind::Github
        );
        assert_eq!(
            classify_update_source("https://mirror.example.com/https://github.com"),
            UpdateSourceKind::GithubMirror
        );
        assert_eq!(
            classify_update_source("https://mirror.example.com/github.com"),
            UpdateSourceKind::GithubMirror
        );
        assert_eq!(
            classify_update_source("https://cdn.example.com/keel/latest.json"),
            UpdateSourceKind::GithubMirror
        );
        assert_eq!(
            classify_update_source("https://git.example.com"),
            UpdateSourceKind::Gitea
        );

        let ep = ResolvedUpdateEndpoints::from_base_and_repo(
            "https://mirror.example.com/https://github.com".to_string(),
            "langchou/keel".to_string(),
        );
        assert_eq!(
            ep.static_latest_manifest_url(),
            "https://mirror.example.com/https://github.com/langchou/keel/releases/latest/download/latest.json"
        );
        assert_eq!(
            ep.rewrite_asset_url(
                "https://github.com/langchou/keel/releases/download/v0.4.23/Keel.dmg"
            ),
            "https://mirror.example.com/https://github.com/langchou/keel/releases/download/v0.4.23/Keel.dmg"
        );

        let ep_path = ResolvedUpdateEndpoints::from_base_and_repo(
            "https://mirror.example.com/github.com".to_string(),
            "langchou/keel".to_string(),
        );
        assert_eq!(
            ep_path.rewrite_asset_url(
                "https://github.com/langchou/keel/releases/download/v0.4.23/Keel.dmg"
            ),
            "https://mirror.example.com/github.com/langchou/keel/releases/download/v0.4.23/Keel.dmg"
        );
    }

    #[test]
    fn test_validate_outbound_url_blocks_downgrade_and_ssrf() {
        let https_cdn = url::Url::parse(
            "https://objects.githubusercontent.com/github-production-release-asset/asset.tar.gz",
        )
        .unwrap();
        assert!(validate_outbound_url(&https_cdn, true, false).is_ok());

        // HTTPS -> HTTP downgrade must be rejected
        let http_downgrade = url::Url::parse("http://objects.githubusercontent.com/a.tar.gz").unwrap();
        assert!(validate_outbound_url(&http_downgrade, true, false).is_err());

        // Public update source must block loopback and cloud metadata SSRF targets
        for blocked in [
            "https://127.0.0.1/secret",
            "https://localhost/secret",
            "https://localhost./secret",
            "https://169.254.169.254/latest/meta-data/",
            "https://100.100.100.200/latest/meta-data/",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://metadata.google.internal./computeMetadata/v1/",
            "https://metadata.goog/computeMetadata/v1/",
            "https://metadata.goog./computeMetadata/v1/",
            "https://[::1]/secret",
            "https://[fe80::1]/secret",
            "https://[fd00:ec2::254]/latest/meta-data/",
            "https://[::127.0.0.1]/secret",
            "file:///etc/passwd",
        ] {
            let parsed = url::Url::parse(blocked).unwrap();
            assert!(
                validate_outbound_url(&parsed, false, false).is_err(),
                "expected {blocked} to be rejected for public source"
            );
        }

        // Malicious manifest.tag path traversal must be rejected before html_url construction
        let ep = ResolvedUpdateEndpoints::from_base_and_repo(
            "https://github.com".to_string(),
            "langchou/keel".to_string(),
        );
        let malicious_manifest = StaticLatestManifestDto {
            version: "0.9.9".to_string(),
            tag: Some("../../../../evil/repo".to_string()),
            notes: String::new(),
            pub_date: None,
            platforms: HashMap::new(),
        };
        assert!(static_manifest_to_check_result(
            malicious_manifest,
            &ep,
            &HashMap::new(),
            "0.1.0",
            "none".to_string(),
            "2026-12-21T00:00:00Z".to_string(),
        )
        .is_err());

        // Loopback source (unit tests / local dev) is allowed to hit loopback
        let local_ok = url::Url::parse("http://127.0.0.1:8080/asset.tar.gz").unwrap();
        assert!(validate_outbound_url(&local_ok, false, true).is_ok());
    }

    fn current_platform_manifest_key() -> &'static str {
        target_manifest_platform_keys(std::env::consts::OS, std::env::consts::ARCH)
            .first()
            .copied()
            .unwrap_or("darwin-aarch64")
    }

    #[tokio::test]
    async fn test_github_static_latest_json_zero_api_calls_cdn_redirect_and_sha256_rollback() {
        use std::sync::atomic::AtomicUsize;

        let asset_name = current_platform_test_asset_name();
        let platform_key = current_platform_manifest_key();
        let payload = build_valid_test_tar_gz();
        let good_hash = hex::encode(Sha256::digest(&payload));

        // 1. Spawn separate mock CDN server (different port -> cross-origin host!)
        // Tracks whether ANY Authorization header ever leaked onto the CDN.
        #[derive(Clone)]
        struct MockCdnState {
            payload: Vec<u8>,
            leaked_auth: Arc<AtomicBool>,
            hits: Arc<AtomicUsize>,
        }
        let cdn_leaked_auth = Arc::new(AtomicBool::new(false));
        let cdn_hits = Arc::new(AtomicUsize::new(0));
        let cdn_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cdn_url = format!("http://{}", cdn_listener.local_addr().unwrap());
        let cdn_state = MockCdnState {
            payload: payload.clone(),
            leaked_auth: cdn_leaked_auth.clone(),
            hits: cdn_hits.clone(),
        };
        let cdn_app = Router::new()
            .route(
                "/github-release-assets/pkg",
                get({
                    move |AxumState(st): AxumState<MockCdnState>, headers: HeaderMap| async move {
                        st.hits.fetch_add(1, AtomicOrdering::SeqCst);
                        if headers.contains_key(axum::http::header::AUTHORIZATION) {
                            st.leaked_auth.store(true, AtomicOrdering::SeqCst);
                        }
                        (StatusCode::OK, st.payload)
                    }
                }),
            )
            .with_state(cdn_state);
        let cdn_handle = tokio::spawn(async move {
            let _ = axum::serve(cdn_listener, cdn_app).await;
        });

        // 2. Spawn mock GitHub Web + API server
        #[derive(Clone)]
        struct MockGhState {
            web_base: String,
            cdn_url: String,
            asset_name: String,
            platform_key: String,
            payload_len: u64,
            sha256: Arc<Mutex<String>>,
            api_calls: Arc<AtomicUsize>,
            static_calls: Arc<AtomicUsize>,
            origin_saw_auth: Arc<AtomicBool>,
        }
        let api_calls = Arc::new(AtomicUsize::new(0));
        let static_calls = Arc::new(AtomicUsize::new(0));
        let origin_saw_auth = Arc::new(AtomicBool::new(false));
        let sha_cell = Arc::new(Mutex::new(good_hash.clone()));

        let gh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gh_base = format!("http://{}", gh_listener.local_addr().unwrap());
        let gh_state = MockGhState {
            web_base: gh_base.clone(),
            cdn_url: cdn_url.clone(),
            asset_name: asset_name.clone(),
            platform_key: platform_key.to_string(),
            payload_len: payload.len() as u64,
            sha256: sha_cell.clone(),
            api_calls: api_calls.clone(),
            static_calls: static_calls.clone(),
            origin_saw_auth: origin_saw_auth.clone(),
        };

        let gh_app = Router::new()
            .route(
                "/langchou/keel/releases/latest/download/latest.json",
                get({
                    move |AxumState(st): AxumState<MockGhState>| async move {
                        st.static_calls.fetch_add(1, AtomicOrdering::SeqCst);
                        let sha = st.sha256.lock().unwrap().clone();
                        let dl_url = format!(
                            "{}/langchou/keel/releases/download/v0.2.0/{}",
                            st.web_base, st.asset_name
                        );
                        (
                            StatusCode::OK,
                            Json(json!({
                                "version": "0.2.0",
                                "tag": "v0.2.0",
                                "notes": "### 新增\n- 支持 GitHub 静态 latest.json 更新通道",
                                "pub_date": "2026-12-21T08:00:00Z",
                                "platforms": {
                                    st.platform_key: {
                                        "name": st.asset_name,
                                        "url": dl_url,
                                        "size": st.payload_len,
                                        "sha256": sha
                                    }
                                }
                            })),
                        )
                    }
                }),
            )
            .route(
                "/langchou/keel/releases/download/v0.2.0/latest.json",
                get({
                    move |AxumState(st): AxumState<MockGhState>| async move {
                        st.static_calls.fetch_add(1, AtomicOrdering::SeqCst);
                        let sha = st.sha256.lock().unwrap().clone();
                        let dl_url = format!(
                            "{}/langchou/keel/releases/download/v0.2.0/{}",
                            st.web_base, st.asset_name
                        );
                        (
                            StatusCode::OK,
                            Json(json!({
                                "version": "0.2.0",
                                "tag": "v0.2.0",
                                "notes": "### 新增\n- 指定 Tag 同样优先静态 latest.json",
                                "pub_date": "2026-12-21T08:00:00Z",
                                "platforms": {
                                    st.platform_key: {
                                        "name": st.asset_name,
                                        "url": dl_url,
                                        "size": st.payload_len,
                                        "sha256": sha
                                    }
                                }
                            })),
                        )
                    }
                }),
            )
            .route(
                "/langchou/keel/releases/download/v0.2.0/{asset}",
                get({
                    move |AxumState(st): AxumState<MockGhState>, headers: HeaderMap| async move {
                        if headers.contains_key(axum::http::header::AUTHORIZATION) {
                            st.origin_saw_auth.store(true, AtomicOrdering::SeqCst);
                        }
                        (
                            StatusCode::FOUND,
                            [(
                                axum::http::header::LOCATION,
                                format!("{}/github-release-assets/pkg", st.cdn_url),
                            )],
                            "",
                        )
                    }
                }),
            )
            .route(
                "/repos/langchou/keel/releases",
                get({
                    move |AxumState(st): AxumState<MockGhState>, headers: HeaderMap| async move {
                        st.api_calls.fetch_add(1, AtomicOrdering::SeqCst);
                        let accept = headers
                            .get(axum::http::header::ACCEPT)
                            .and_then(|v| v.to_str().ok());
                        let api_ver = headers
                            .get("x-github-api-version")
                            .and_then(|v| v.to_str().ok());
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok());
                        if accept != Some(GITHUB_API_ACCEPT)
                            || api_ver != Some(GITHUB_API_VERSION)
                            || auth != Some("Bearer test-gh-bearer-tok")
                        {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({ "message": "missing github headers or bearer token" })),
                            );
                        }
                        (
                            StatusCode::OK,
                            Json(json!([
                                {
                                    "tag_name": "v0.4.0-draft",
                                    "name": "Draft",
                                    "body": "draft",
                                    "draft": true,
                                    "prerelease": false,
                                    "assets": []
                                },
                                {
                                    "tag_name": "v0.3.0-rc.1",
                                    "name": "Keel v0.3.0-rc.1",
                                    "body": "### 新增\n- Prerelease candidate",
                                    "draft": false,
                                    "prerelease": true,
                                    "published_at": "2026-12-21T09:00:00Z",
                                    "html_url": "https://github.com/langchou/keel/releases/tag/v0.3.0-rc.1",
                                    "assets": [
                                        {
                                            "name": st.asset_name,
                                            "browser_download_url": format!("{}/langchou/keel/releases/download/v0.2.0/{}", st.web_base, st.asset_name),
                                            "size": st.payload_len
                                        }
                                    ]
                                }
                            ])),
                        )
                    }
                }),
            )
            .route(
                "/repos/langchou/keel/releases/tags/v0.2.5",
                get({
                    move |AxumState(st): AxumState<MockGhState>, headers: HeaderMap| async move {
                        st.api_calls.fetch_add(1, AtomicOrdering::SeqCst);
                        let accept = headers
                            .get(axum::http::header::ACCEPT)
                            .and_then(|v| v.to_str().ok());
                        let api_ver = headers
                            .get("x-github-api-version")
                            .and_then(|v| v.to_str().ok());
                        if accept != Some(GITHUB_API_ACCEPT) || api_ver != Some(GITHUB_API_VERSION) {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({ "message": "missing github api headers" })),
                            );
                        }
                        (
                            StatusCode::OK,
                            Json(json!({
                                "tag_name": "v0.2.5",
                                "name": "Keel v0.2.5",
                                "body": "Specific tag release",
                                "draft": false,
                                "prerelease": false,
                                "published_at": "2026-12-21T10:00:00Z",
                                "html_url": "https://github.com/langchou/keel/releases/tag/v0.2.5",
                                "assets": []
                            })),
                        )
                    }
                }),
            )
            .with_state(gh_state);

        let gh_handle = tokio::spawn(async move {
            let _ = axum::serve(gh_listener, gh_app).await;
        });

        let make_endpoints = || ResolvedUpdateEndpoints {
            kind: UpdateSourceKind::Github,
            base_url: "https://github.com".to_string(),
            repo: "langchou/keel".to_string(),
            github_web_base: gh_base.clone(),
            github_api_base: gh_base.clone(),
            mirror_rewrite: None,
            is_direct_manifest_url: false,
        };

        // A. Anonymous stable check via static latest.json -> strictly 0 GitHub API calls!
        let mut anon_settings = AppSettings::default();
        anon_settings.update_gitea_url = "https://github.com".to_string();
        anon_settings.update_gitea_repo = "langchou/keel".to_string();
        anon_settings.update_gitea_token = None;

        let check = check_for_updates_with_endpoints(
            &anon_settings,
            "0.1.0",
            None,
            make_endpoints(),
        )
        .await;
        assert_eq!(check.error, None);
        assert!(check.has_update);
        assert_eq!(check.source_kind, Some(UpdateSourceKind::Github));
        assert_eq!(check.latest_version, "0.2.0");
        assert_eq!(check.release_tag, "v0.2.0");
        assert_eq!(api_calls.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(static_calls.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(
            check.matched_asset.as_ref().and_then(|a| a.sha256.as_deref()),
            Some(good_hash.as_str())
        );

        // B. Anonymous install follows 302 redirect to cross-origin CDN and verifies SHA-256
        let tmp_anon = tempfile::tempdir().unwrap();
        let anon_install = install_update_internal(
            &anon_settings,
            tmp_anon.path(),
            "0.1.0",
            None,
            Arc::new(RecordingSink::new()),
            false,
            None,
            Some(make_endpoints()),
        )
        .await
        .expect("anonymous GitHub CDN redirect download must succeed");
        assert!(anon_install.ok);
        assert!(anon_install.sha256_verified);
        assert_eq!(cdn_hits.load(AtomicOrdering::SeqCst), 1);
        assert!(!cdn_leaked_auth.load(AtomicOrdering::SeqCst));
        assert_eq!(api_calls.load(AtomicOrdering::SeqCst), 0);

        // B2. Explicit tag install (v0.2.0) ALSO uses static latest.json -> still 0 GitHub API calls!
        let tmp_tag = tempfile::tempdir().unwrap();
        let tag_install = install_update_internal(
            &anon_settings,
            tmp_tag.path(),
            "0.1.0",
            Some(UpdateInstallRequest {
                release_tag: Some("v0.2.0".to_string()),
            }),
            Arc::new(RecordingSink::new()),
            false,
            None,
            Some(make_endpoints()),
        )
        .await
        .expect("explicit tag stable install must use static latest.json with 0 API calls");
        assert!(tag_install.ok);
        assert!(tag_install.sha256_verified);
        assert_eq!(api_calls.load(AtomicOrdering::SeqCst), 0);

        // C. Authenticated install (token set in settings) MUST NOT leak Authorization to cross-origin CDN!
        let mut auth_settings = anon_settings.clone();
        auth_settings.update_gitea_token = Some("test-gh-bearer-tok".to_string());
        let tmp_auth = tempfile::tempdir().unwrap();
        let auth_install = install_update_internal(
            &auth_settings,
            tmp_auth.path(),
            "0.1.0",
            None,
            Arc::new(RecordingSink::new()),
            false,
            None,
            Some(make_endpoints()),
        )
        .await
        .expect("authenticated GitHub CDN redirect download must succeed");
        assert!(auth_install.ok);
        assert!(auth_install.sha256_verified);
        assert!(origin_saw_auth.load(AtomicOrdering::SeqCst));
        assert!(
            !cdn_leaked_auth.load(AtomicOrdering::SeqCst),
            "Authorization header MUST NEVER leak to redirected cross-host CDN!"
        );

        // D. Prerelease enabled -> uses GitHub API with Accept, X-GitHub-Api-Version, and Bearer token
        let mut pre_settings = auth_settings.clone();
        pre_settings.update_include_prerelease = true;
        let pre_res = check_for_updates_with_endpoints(
            &pre_settings,
            "0.2.0",
            None,
            make_endpoints(),
        )
        .await;
        assert_eq!(pre_res.error, None);
        assert!(pre_res.has_update);
        assert_eq!(pre_res.release_tag, "v0.3.0-rc.1");
        assert_eq!(api_calls.load(AtomicOrdering::SeqCst), 1);

        // E. Explicit release_tag -> uses GitHub API /releases/tags/{tag}
        let tag_res = check_for_updates_with_endpoints(
            &anon_settings,
            "0.2.0",
            Some(UpdateCheckRequest {
                force: Some(true),
                release_tag: Some("v0.2.5".to_string()),
            }),
            make_endpoints(),
        )
        .await;
        assert_eq!(tag_res.error, None);
        assert_eq!(tag_res.release_tag, "v0.2.5");
        assert_eq!(api_calls.load(AtomicOrdering::SeqCst), 2);

        // F. SHA-256 mismatch on GitHub static latest.json -> fails safely & cleans up .part
        *sha_cell.lock().unwrap() = "f".repeat(64);
        let tmp_bad = tempfile::tempdir().unwrap();
        let err = install_update_internal(
            &anon_settings,
            tmp_bad.path(),
            "0.1.0",
            None,
            Arc::new(RecordingSink::new()),
            false,
            None,
            Some(make_endpoints()),
        )
        .await
        .expect_err("tampered SHA-256 must fail and clean up");
        assert!(err.to_string().contains("SHA-256"));
        let bad_dir = tmp_bad.path().join("updates/0.2.0");
        assert!(!bad_dir.join(&asset_name).exists());
        assert!(!bad_dir.join(format!("{asset_name}.part")).exists());

        gh_handle.abort();
        cdn_handle.abort();
    }

    #[tokio::test]
    async fn test_github_mirror_prefix_rewrites_manifest_urls_and_installs() {
        let asset_name = current_platform_test_asset_name();
        let platform_key = current_platform_manifest_key();
        let payload = build_valid_test_tar_gz();
        let good_hash = hex::encode(Sha256::digest(&payload));

        #[derive(Clone)]
        struct MirrorState {
            asset_name: String,
            platform_key: String,
            payload: Vec<u8>,
            good_hash: String,
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mirror_origin = format!("http://{}", listener.local_addr().unwrap());
        let state = MirrorState {
            asset_name: asset_name.clone(),
            platform_key: platform_key.to_string(),
            payload: payload.clone(),
            good_hash: good_hash.clone(),
        };

        let app = Router::new()
            .route(
                "/https://github.com/langchou/keel/releases/latest/download/latest.json",
                get({
                    move |AxumState(st): AxumState<MirrorState>| async move {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "version": "0.2.0",
                                "tag": "v0.2.0",
                                "notes": "Mirror release notes",
                                "pub_date": "2026-12-21T08:00:00Z",
                                "platforms": {
                                    st.platform_key: {
                                        "name": st.asset_name,
                                        "url": format!("https://github.com/langchou/keel/releases/download/v0.2.0/{}", st.asset_name),
                                        "size": st.payload.len() as u64,
                                        "sha256": st.good_hash
                                    }
                                }
                            })),
                        )
                    }
                }),
            )
            .route(
                "/https://github.com/langchou/keel/releases/download/v0.2.0/{asset}",
                get({
                    move |AxumState(st): AxumState<MirrorState>| async move {
                        (StatusCode::OK, st.payload)
                    }
                }),
            )
            .with_state(state);

        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut settings = AppSettings::default();
        settings.update_gitea_url = format!("{mirror_origin}/https://github.com");
        settings.update_gitea_repo = "langchou/keel".to_string();
        settings.update_gitea_token = None;

        let check = check_for_updates(&settings, "0.1.0", None).await;
        assert_eq!(check.error, None);
        assert_eq!(check.source_kind, Some(UpdateSourceKind::GithubMirror));
        assert!(check.has_update);
        let matched = check.matched_asset.expect("matched mirror asset");
        assert!(
            matched
                .download_url
                .starts_with(&format!("{mirror_origin}/https://github.com/")),
            "expected download URL rewritten through mirror prefix, got: {}",
            matched.download_url
        );

        let tmp = tempfile::tempdir().unwrap();
        let install_res = install_update_internal(
            &settings,
            tmp.path(),
            "0.1.0",
            None,
            Arc::new(RecordingSink::new()),
            false,
            None,
            None,
        )
        .await
        .expect("mirror install should succeed");
        assert!(install_res.ok);
        assert!(install_res.sha256_verified);

        handle.abort();
    }

    #[tokio::test]
    async fn test_github_mirror_prerelease_never_leaks_mirror_token_to_github_api() {
        let leaked_token = Arc::new(AtomicBool::new(false));
        let leaked_clone = leaked_token.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_base = format!("http://{}", listener.local_addr().unwrap());

        let app = Router::new().route(
            "/repos/langchou/keel/releases",
            get(move |headers: HeaderMap| {
                let leaked = leaked_clone.clone();
                async move {
                    if headers.contains_key(axum::http::header::AUTHORIZATION) {
                        leaked.store(true, AtomicOrdering::SeqCst);
                    }
                    (
                        StatusCode::OK,
                        Json(json!([
                            {
                                "tag_name": "v0.3.0-rc.1",
                                "name": "Keel v0.3.0-rc.1",
                                "body": "prerelease",
                                "draft": false,
                                "prerelease": true,
                                "assets": []
                            }
                        ])),
                    )
                }
            }),
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut settings = AppSettings::default();
        settings.update_gitea_url = "https://mirror.example.com/https://github.com".to_string();
        settings.update_gitea_repo = "langchou/keel".to_string();
        settings.update_gitea_token = Some("mirror-only-secret-token".to_string());
        settings.update_include_prerelease = true;

        let endpoints = ResolvedUpdateEndpoints {
            kind: UpdateSourceKind::GithubMirror,
            base_url: settings.update_gitea_url.clone(),
            repo: "langchou/keel".to_string(),
            github_web_base: "https://github.com".to_string(),
            github_api_base: api_base,
            mirror_rewrite: infer_mirror_rewrite_rule(&settings.update_gitea_url),
            is_direct_manifest_url: false,
        };

        let res = check_for_updates_with_endpoints(&settings, "0.2.0", None, endpoints).await;
        assert_eq!(res.error, None);
        assert_eq!(res.release_tag, "v0.3.0-rc.1");
        assert!(
            !leaked_token.load(AtomicOrdering::SeqCst),
            "mirror-only Bearer token MUST NEVER be sent to api.github.com"
        );

        handle.abort();
    }
}

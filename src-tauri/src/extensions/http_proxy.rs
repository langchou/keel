use crate::extensions::grants::{
    manifest_network_cap, origin_approval_detail, parse_approved_origins,
};
use crate::extensions::keyring_store::SecretStoreBackend;
use crate::extensions::manifest::{
    extract_url_origin, is_ssrf_blocked_host, is_ssrf_blocked_ip, normalize_http_origin,
    strip_ipv6_brackets, validate_http_method, ExtError, ExtensionManifestV1,
};
use crate::extensions::storage_settings::ExtensionDataStore;
use crate::security::redact_secrets;
use crate::store::Store;
use crate::traits::EventSink;
use base64::Engine;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE, LOCATION};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use url::Url;

pub const MAX_FETCH_CONCURRENCY_PER_EXT: usize = 4;
pub const MAX_FETCH_REQUEST_BODY_BYTES: usize = 256 * 1024;
pub const MAX_FETCH_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_FETCH_TIMEOUT_MS: u64 = 15_000;
pub const MIN_FETCH_TIMEOUT_MS: u64 = 1_000;
pub const MAX_FETCH_TIMEOUT_MS: u64 = 30_000;
pub const MAX_SAME_ORIGIN_REDIRECTS: usize = 3;
const DNS_RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
const SSRF_DNS_ERR_MARKER: &str = "__KEEL_ERR_SSRF_BLOCKED__";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtNetworkSecretAuth {
    pub mode: String, // "bearer" | "basic"
    pub secret_key: String,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtNetworkFetchParams {
    pub url: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub secret_auth: Option<ExtNetworkSecretAuth>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtNetworkFetchResult {
    pub status: u16,
    pub status_text: String,
    pub headers: HashMap<String, String>,
    pub body_text: String,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub struct TestHostPin {
    pub host: String,
    pub addrs: Vec<SocketAddr>,
    pub enforce_ssrf: bool,
}

struct SsrfDnsError(String);

impl std::fmt::Debug for SsrfDnsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SsrfDnsError({}: {})", SSRF_DNS_ERR_MARKER, self.0)
    }
}

impl std::fmt::Display for SsrfDnsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", SSRF_DNS_ERR_MARKER, self.0)
    }
}

impl std::error::Error for SsrfDnsError {}

/// Custom `reqwest` DNS resolver that validates every resolved IP address against
/// `is_ssrf_blocked_ip` immediately before TCP dial — preserving HTTP/TLS connection pooling
/// across requests while closing DNS Rebinding TOCTOU windows.
struct SsrfValidatingResolver {
    #[cfg(test)]
    test_host_pins: Arc<Mutex<Vec<TestHostPin>>>,
}

impl Resolve for SsrfValidatingResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = strip_ipv6_brackets(name.as_str()).to_ascii_lowercase();
        #[cfg(test)]
        let pins = self.test_host_pins.clone();

        Box::pin(async move {
            if is_ssrf_blocked_host(&host) {
                return Err(Box::new(SsrfDnsError(format!(
                    "目标主机 '{host}' 命中 SSRF 封禁规则"
                ))) as Box<dyn std::error::Error + Send + Sync>);
            }

            #[cfg(test)]
            {
                let pinned = {
                    let guard = pins.lock().unwrap_or_else(|p| p.into_inner());
                    guard
                        .iter()
                        .find(|p| p.host == host)
                        .map(|p| (p.addrs.clone(), p.enforce_ssrf))
                };
                if let Some((addrs, enforce_ssrf)) = pinned {
                    if enforce_ssrf {
                        for addr in &addrs {
                            if is_ssrf_blocked_ip(addr.ip()) {
                                return Err(Box::new(SsrfDnsError(format!(
                                    "目标主机 '{host}' 解析到封禁地址，已阻断"
                                ))) as Box<dyn std::error::Error + Send + Sync>);
                            }
                        }
                    }
                    let iter: Addrs = Box::new(addrs.into_iter());
                    return Ok(iter);
                }
            }

            if let Ok(ip) = host.parse::<IpAddr>() {
                if is_ssrf_blocked_ip(ip) {
                    return Err(Box::new(SsrfDnsError(format!(
                        "目标地址 '{host}' 命中 SSRF 封禁规则"
                    ))) as Box<dyn std::error::Error + Send + Sync>);
                }
                let iter: Addrs = Box::new(std::iter::once(SocketAddr::new(ip, 0)));
                return Ok(iter);
            }

            let lookup_res =
                tokio::time::timeout(DNS_RESOLVE_TIMEOUT, tokio::net::lookup_host((host.as_str(), 0)))
                    .await
                    .map_err(|_| {
                        std::io::Error::new(std::io::ErrorKind::TimedOut, "DNS 解析超时")
                    })?;
            let resolved: Vec<SocketAddr> = lookup_res?.collect();
            if resolved.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    "域名未解析出有效地址",
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            for addr in &resolved {
                if is_ssrf_blocked_ip(addr.ip()) {
                    return Err(Box::new(SsrfDnsError(format!(
                        "目标主机 '{host}' 解析到封禁地址，已阻断"
                    ))) as Box<dyn std::error::Error + Send + Sync>);
                }
            }
            let iter: Addrs = Box::new(resolved.into_iter());
            Ok(iter)
        })
    }
}

/// Controlled HTTP(S) proxy enforcing per-extension concurrency quotas, user-approved origins,
/// full-IP SSRF/DNS-rebinding defenses via a shared pooled `reqwest::Client`, same-origin
/// redirect caps, Rust-side `secretAuth`, 4 MiB streaming body caps, and error redaction.
pub struct ExtHttpProxy {
    client: reqwest::Client,
    semaphores: Mutex<HashMap<String, Arc<Semaphore>>>,
    #[cfg(test)]
    test_host_pins: Arc<Mutex<Vec<TestHostPin>>>,
}

impl ExtHttpProxy {
    pub fn new() -> Self {
        ensure_rustls_provider();
        #[cfg(test)]
        let test_host_pins = Arc::new(Mutex::new(Vec::new()));

        let resolver = Arc::new(SsrfValidatingResolver {
            #[cfg(test)]
            test_host_pins: test_host_pins.clone(),
        });

        let client = reqwest::Client::builder()
            .dns_resolver(resolver)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .pool_max_idle_per_host(4)
            .build()
            .expect("failed to build shared extension HTTP proxy client");

        Self {
            client,
            semaphores: Mutex::new(HashMap::new()),
            #[cfg(test)]
            test_host_pins,
        }
    }

    #[cfg(test)]
    pub fn register_test_host_pin(&self, host: impl Into<String>, addr: SocketAddr) {
        let mut guard = self
            .test_host_pins
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.push(TestHostPin {
            host: host.into().to_ascii_lowercase(),
            addrs: vec![addr],
            enforce_ssrf: false,
        });
    }

    #[cfg(test)]
    pub fn register_test_host_pin_ssrf_enforced(&self, host: impl Into<String>, addr: SocketAddr) {
        let mut guard = self
            .test_host_pins
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.push(TestHostPin {
            host: host.into().to_ascii_lowercase(),
            addrs: vec![addr],
            enforce_ssrf: true,
        });
    }

    pub fn remove_extension_state(&self, ext_id: &str) {
        let mut guard = self.semaphores.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(ext_id);
    }

    fn semaphore_for(&self, ext_id: &str) -> Arc<Semaphore> {
        let mut guard = self.semaphores.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .entry(ext_id.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_FETCH_CONCURRENCY_PER_EXT)))
            .clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch(
        &self,
        store: &Arc<Store>,
        data_store: &Arc<ExtensionDataStore>,
        secret_store: &Arc<dyn SecretStoreBackend>,
        events: &dyn EventSink,
        manifest: &ExtensionManifestV1,
        params: ExtNetworkFetchParams,
    ) -> Result<ExtNetworkFetchResult, ExtError> {
        let (allow_setting_origins, allow_static_origins, declared_methods) =
            manifest_network_cap(manifest).ok_or_else(|| {
                ExtError::new(
                    "ERR_CAPABILITY_DENIED",
                    format!("扩展 '{}' 未声明 network:http 能力", manifest.id),
                )
            })?;

        let parsed_url = Url::parse(params.url.trim()).map_err(|err| {
            ExtError::new("ERR_INVALID_PARAMS", format!("非法请求 URL: {err}"))
        })?;
        if parsed_url.scheme() != "http" && parsed_url.scheme() != "https" {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                format!("仅允许 http/https 请求，收到 '{}'", parsed_url.scheme()),
            ));
        }
        if !parsed_url.username().is_empty() || parsed_url.password().is_some() {
            return Err(ExtError::new(
                "ERR_INVALID_PARAMS",
                "URL 禁止内嵌用户名或密码，请改用 secretAuth",
            ));
        }

        // SSRF host & literal IP check runs immediately so loopback / link-local / cloud metadata
        // targets always fail closed with `ERR_SSRF_BLOCKED`.
        if let Some(host) = parsed_url.host_str() {
            if is_ssrf_blocked_host(host) {
                return Err(ExtError::new(
                    "ERR_SSRF_BLOCKED",
                    format!("目标主机 '{host}' 命中 SSRF 封禁规则"),
                ));
            }
        } else {
            return Err(ExtError::new("ERR_INVALID_PARAMS", "URL 缺少合法主机名"));
        }

        let initial_origin = extract_url_origin(&parsed_url)?;
        let method_str = validate_http_method(params.method.as_deref().unwrap_or("GET"))?;
        if !declared_methods
            .iter()
            .any(|m| m.trim().eq_ignore_ascii_case(&method_str))
        {
            return Err(ExtError::new(
                "ERR_METHOD_NOT_ALLOWED",
                format!("方法 '{method_str}' 不在扩展声明的 network:http.methods 中"),
            ));
        }

        if let Some(ref body) = params.body {
            if body.len() > MAX_FETCH_REQUEST_BODY_BYTES {
                return Err(ExtError::new(
                    "ERR_QUOTA_EXCEEDED",
                    format!(
                        "请求体大小超出 {} 字节上限",
                        MAX_FETCH_REQUEST_BODY_BYTES
                    ),
                ));
            }
        }

        // Offload blocking settings.json, SQLite grant lookup, and OS Keychain read off async workers.
        let store_bg = store.clone();
        let data_store_bg = data_store.clone();
        let secret_store_bg = secret_store.clone();
        let manifest_bg = manifest.clone();
        let initial_origin_bg = initial_origin.clone();
        let method_str_bg = method_str.clone();
        let secret_auth_bg = params.secret_auth.clone();
        let allow_setting_origins_owned = allow_setting_origins.to_vec();
        let allow_static_origins_owned = allow_static_origins.to_vec();
        let declared_upper: Vec<String> = declared_methods
            .iter()
            .map(|m| m.trim().to_ascii_uppercase())
            .collect();
        let declared_upper_bg = declared_upper.clone();

        enum AuthCheckOutcome {
            Approved {
                approved_methods: Vec<String>,
                auth_header_value: Option<HeaderValue>,
                scrub_secrets: Vec<String>,
            },
            OriginApprovalNeeded {
                setting_key: Option<String>,
                emit_prompt: bool,
                message: String,
            },
        }

        let auth_outcome = tokio::task::spawn_blocking(move || -> Result<AuthCheckOutcome, ExtError> {
            let mut matched_setting_key: Option<String> = None;
            let mut allowed_by_manifest = allow_static_origins_owned.iter().any(|s| {
                normalize_http_origin(s)
                    .map(|o| o == initial_origin_bg)
                    .unwrap_or(false)
            });
            if !allowed_by_manifest && !allow_setting_origins_owned.is_empty() {
                let merged_settings =
                    data_store_bg.load_merged_settings(&manifest_bg.id, &manifest_bg)?;
                for skey in &allow_setting_origins_owned {
                    if let Some(raw_val) = merged_settings
                        .get(skey)
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Ok(norm) = normalize_http_origin(raw_val) {
                            if norm == initial_origin_bg {
                                allowed_by_manifest = true;
                                matched_setting_key = Some(skey.clone());
                                break;
                            }
                        }
                    }
                }
            }

            if !allowed_by_manifest {
                return Ok(AuthCheckOutcome::OriginApprovalNeeded {
                    setting_key: None,
                    emit_prompt: false,
                    message: format!("目标 Origin '{initial_origin_bg}' 未在扩展配置或清单中允许"),
                });
            }

            let grant_row = store_bg
                .get_extension_grant(&manifest_bg.id)
                .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取域名授权失败: {e}")))?;
            let approved_origins = parse_approved_origins(grant_row.as_ref());
            let Some(entry) = approved_origins.iter().find(|e| e.origin == initial_origin_bg)
            else {
                return Ok(AuthCheckOutcome::OriginApprovalNeeded {
                    setting_key: matched_setting_key,
                    emit_prompt: true,
                    message: format!("目标 Origin '{initial_origin_bg}' 尚未获用户二次授权"),
                });
            };
            if !entry
                .methods
                .iter()
                .any(|m| m.trim().eq_ignore_ascii_case(&method_str_bg))
            {
                return Err(ExtError::new(
                    "ERR_METHOD_NOT_ALLOWED",
                    format!(
                        "方法 '{method_str_bg}' 未获 Origin '{initial_origin_bg}' 授权"
                    ),
                ));
            }

            let mut scrub_secrets: Vec<String> = Vec::new();
            let auth_header_value: Option<HeaderValue> = if let Some(ref sa) = secret_auth_bg {
                let has_secrets_cap = manifest_bg.capabilities.iter().any(|c| {
                    matches!(c, crate::extensions::manifest::ManifestCapability::SecretsOwn)
                });
                if !has_secrets_cap {
                    return Err(ExtError::new(
                        "ERR_CAPABILITY_DENIED",
                        "使用 secretAuth 需要声明 secrets:own 能力",
                    ));
                }
                let secret_val = secret_store_bg
                    .get_secret(&manifest_bg.id, &sa.secret_key)?
                    .ok_or_else(|| {
                        ExtError::new(
                            "ERR_INVALID_PARAMS",
                            format!("钥匙串中未找到密钥 '{}'", sa.secret_key),
                        )
                    })?;
                let header_str = match sa.mode.trim().to_ascii_lowercase().as_str() {
                    "bearer" => {
                        scrub_secrets.push(secret_val.clone());
                        format!("Bearer {secret_val}")
                    }
                    "basic" => {
                        let user = sa.username.as_deref().unwrap_or("");
                        let encoded = base64::engine::general_purpose::STANDARD
                            .encode(format!("{user}:{secret_val}"));
                        scrub_secrets.push(secret_val);
                        scrub_secrets.push(encoded.clone());
                        format!("Basic {encoded}")
                    }
                    other => {
                        return Err(ExtError::new(
                            "ERR_INVALID_PARAMS",
                            format!("不支持的 secretAuth.mode '{other}'（可选 bearer / basic）"),
                        ));
                    }
                };
                let hv = HeaderValue::from_str(&header_str).map_err(|_| {
                    ExtError::new("ERR_INVALID_PARAMS", "密钥包含非法 HTTP 头字符")
                })?;
                Some(hv)
            } else {
                None
            };

            let _ = declared_upper_bg;
            Ok(AuthCheckOutcome::Approved {
                approved_methods: entry.methods.clone(),
                auth_header_value,
                scrub_secrets,
            })
        })
        .await
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("校验网络授权任务异常: {e}")))??;

        let (approved_methods, auth_header_value, scrub_secrets) = match auth_outcome {
            AuthCheckOutcome::Approved {
                approved_methods,
                auth_header_value,
                scrub_secrets,
            } => (approved_methods, auth_header_value, scrub_secrets),
            AuthCheckOutcome::OriginApprovalNeeded {
                setting_key,
                emit_prompt,
                message,
            } => {
                if emit_prompt {
                    events.emit_json(
                        "ext:origin_approval_needed",
                        json!({
                            "extId": manifest.id,
                            "extName": manifest.name,
                            "origin": initial_origin,
                            "settingKey": setting_key,
                            "methods": declared_upper,
                        }),
                    );
                }
                return Err(ExtError::with_detail(
                    "ERR_ORIGIN_APPROVAL_REQUIRED",
                    message,
                    origin_approval_detail(&initial_origin, setting_key.as_deref(), &declared_upper),
                ));
            }
        };

        // Build clean caller headers (strip forbidden hop-by-hop headers).
        let mut req_headers = HeaderMap::new();
        for (k, v) in &params.headers {
            let lower = k.trim().to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "proxy-authorization"
            ) {
                continue;
            }
            if lower == "authorization" && auth_header_value.is_some() {
                continue;
            }
            let name = HeaderName::from_bytes(k.trim().as_bytes()).map_err(|_| {
                ExtError::new("ERR_INVALID_PARAMS", format!("非法请求头名 '{k}'"))
            })?;
            let val = HeaderValue::from_str(v).map_err(|_| {
                ExtError::new("ERR_INVALID_PARAMS", format!("请求头 '{k}' 包含非法值"))
            })?;
            req_headers.insert(name, val);
        }
        if let Some(auth_val) = auth_header_value {
            req_headers.insert(AUTHORIZATION, auth_val);
        }

        // Enforce per-extension max concurrency (4).
        let sem = self.semaphore_for(&manifest.id);
        let _permit = sem.try_acquire_owned().map_err(|_| {
            ExtError::new(
                "ERR_QUOTA_EXCEEDED",
                format!(
                    "扩展 '{}' 并发网络请求数达到上限 ({MAX_FETCH_CONCURRENCY_PER_EXT})",
                    manifest.id
                ),
            )
        })?;

        let timeout_ms = params
            .timeout_ms
            .unwrap_or(DEFAULT_FETCH_TIMEOUT_MS)
            .clamp(MIN_FETCH_TIMEOUT_MS, MAX_FETCH_TIMEOUT_MS);
        let total_timeout = Duration::from_millis(timeout_ms);

        let initial_method = reqwest::Method::from_bytes(method_str.as_bytes())
            .map_err(|_| ExtError::new("ERR_METHOD_NOT_ALLOWED", "非法 HTTP 方法"))?;
        let client = self.client.clone();
        let initial_body = params.body;

        // Enforce single total wall-clock timeout across DNS + redirects + body streaming.
        let fut = async move {
            let mut current_url = parsed_url;
            let mut current_method = initial_method;
            let mut current_body = initial_body;
            let mut current_headers = req_headers;
            let mut hops = 0usize;

            loop {
                let mut rb = client
                    .request(current_method.clone(), current_url.clone())
                    .headers(current_headers.clone());
                if let Some(ref b) = current_body {
                    rb = rb.body(b.clone());
                }

                let mut resp = rb.send().await.map_err(|err| {
                    map_reqwest_error(&err, &scrub_secrets)
                })?;

                let status = resp.status();
                if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                    if let Some(loc_val) = resp.headers().get(LOCATION) {
                        let loc_str = loc_val.to_str().map_err(|_| {
                            ExtError::new("ERR_SSRF_BLOCKED", "重定向 Location 头包含非法字符")
                        })?;
                        let next_url = current_url.join(loc_str).map_err(|_| {
                            ExtError::new("ERR_SSRF_BLOCKED", "无法解析重定向目标地址")
                        })?;
                        if next_url.scheme() != "http" && next_url.scheme() != "https" {
                            return Err(ExtError::new(
                                "ERR_SSRF_BLOCKED",
                                "重定向至非 http/https 协议，已阻断",
                            ));
                        }
                        if !next_url.username().is_empty() || next_url.password().is_some() {
                            return Err(ExtError::new(
                                "ERR_SSRF_BLOCKED",
                                "重定向目标包含内嵌凭据，已阻断",
                            ));
                        }
                        let next_host = next_url.host_str().unwrap_or("");
                        if is_ssrf_blocked_host(next_host) {
                            return Err(ExtError::new(
                                "ERR_SSRF_BLOCKED",
                                "重定向目标命中 SSRF 封禁规则，已阻断",
                            ));
                        }
                        let next_origin = extract_url_origin(&next_url)?;
                        if next_origin != initial_origin {
                            return Err(ExtError::new(
                                "ERR_SSRF_BLOCKED",
                                format!(
                                    "禁止跨 Origin 重定向（{} -> {}），已阻断",
                                    initial_origin, next_origin
                                ),
                            ));
                        }
                        if hops >= MAX_SAME_ORIGIN_REDIRECTS {
                            return Err(ExtError::new(
                                "ERR_UPSTREAM_HTTP",
                                format!("同源重定向次数超过上限 ({MAX_SAME_ORIGIN_REDIRECTS})"),
                            ));
                        }
                        let should_switch_to_get = (status.as_u16() == 303
                            && current_method != reqwest::Method::HEAD)
                            || (matches!(status.as_u16(), 301 | 302)
                                && current_method == reqwest::Method::POST);
                        if should_switch_to_get {
                            if !approved_methods
                                .iter()
                                .any(|m| m.trim().eq_ignore_ascii_case("GET"))
                            {
                                return Err(ExtError::new(
                                    "ERR_METHOD_NOT_ALLOWED",
                                    "重定向转 GET 未获授权",
                                ));
                            }
                            current_method = reqwest::Method::GET;
                            current_body = None;
                            current_headers.remove(CONTENT_TYPE);
                            current_headers.remove(reqwest::header::CONTENT_ENCODING);
                            current_headers.remove(reqwest::header::CONTENT_LANGUAGE);
                            current_headers.remove(reqwest::header::CONTENT_LOCATION);
                        }
                        current_url = next_url;
                        hops += 1;
                        continue;
                    }
                }

                if let Some(cl) = resp.content_length() {
                    if cl as usize > MAX_FETCH_RESPONSE_BODY_BYTES {
                        return Err(ExtError::new(
                            "ERR_QUOTA_EXCEEDED",
                            format!(
                                "上游响应体超出 {} 字节上限",
                                MAX_FETCH_RESPONSE_BODY_BYTES
                            ),
                        ));
                    }
                }

                let mut resp_headers: HashMap<String, String> = HashMap::new();
                for (name, val) in resp.headers() {
                    if let Ok(v) = val.to_str() {
                        let key = name.as_str().to_ascii_lowercase();
                        resp_headers
                            .entry(key)
                            .and_modify(|existing| {
                                existing.push_str(", ");
                                existing.push_str(v);
                            })
                            .or_insert_with(|| v.to_string());
                    }
                }

                let cap = resp
                    .content_length()
                    .map(|l| (l as usize).min(MAX_FETCH_RESPONSE_BODY_BYTES))
                    .unwrap_or(0);
                let mut body_buf = Vec::with_capacity(cap);
                while let Some(chunk) = resp
                    .chunk()
                    .await
                    .map_err(|err| map_reqwest_error(&err, &scrub_secrets))?
                {
                    if body_buf.len().saturating_add(chunk.len()) > MAX_FETCH_RESPONSE_BODY_BYTES {
                        return Err(ExtError::new(
                            "ERR_QUOTA_EXCEEDED",
                            format!(
                                "上游响应体流式读取超出 {} 字节上限，已中止",
                                MAX_FETCH_RESPONSE_BODY_BYTES
                            ),
                        ));
                    }
                    body_buf.extend_from_slice(&chunk);
                }

                let body_text = String::from_utf8_lossy(&body_buf).to_string();
                return Ok(ExtNetworkFetchResult {
                    status: status.as_u16(),
                    status_text: status.canonical_reason().unwrap_or("").to_string(),
                    headers: resp_headers,
                    body_text,
                });
            }
        };

        tokio::time::timeout(total_timeout, fut).await.map_err(|_| {
            ExtError::new(
                "ERR_NETWORK_TIMEOUT",
                format!("网络请求超过总超时上限 ({timeout_ms} ms)"),
            )
        })?
    }
}

impl Default for ExtHttpProxy {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(deprecated)]
fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn has_ssrf_dns_error_in_chain(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if e.downcast_ref::<SsrfDnsError>().is_some() {
            return true;
        }
        cur = e.source();
    }
    false
}

fn map_reqwest_error(err: &reqwest::Error, scrub_secrets: &[String]) -> ExtError {
    let raw = format!("{err:?}");
    if has_ssrf_dns_error_in_chain(err) || raw.contains(SSRF_DNS_ERR_MARKER) {
        return ExtError::new("ERR_SSRF_BLOCKED", "目标域名解析命中 SSRF 封禁规则，已阻断");
    }
    let code = if err.is_timeout() || raw.contains("TimedOut") {
        "ERR_NETWORK_TIMEOUT"
    } else {
        "ERR_UPSTREAM_HTTP"
    };
    ExtError::new(code, sanitize_error_text(&err.to_string(), scrub_secrets))
}

fn sanitize_error_text(raw: &str, secrets: &[String]) -> String {
    let mut scrubbed = redact_secrets(raw).redacted_text;
    for secret in secrets {
        if !secret.is_empty() {
            scrubbed = scrubbed.replace(secret.as_str(), "[REDACTED]");
        }
    }
    scrubbed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::grants::{approve_extension_capabilities, approve_or_revoke_origin};
    use crate::extensions::keyring_store::MemoryKeyringBackend;
    use crate::extensions::manifest::{
        parse_and_validate_manifest_bytes, ExtApproveOriginRequest,
    };
    use crate::traits::NoopEventSink;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sample_net_manifest() -> ExtensionManifestV1 {
        let raw = r#"{
            "manifestVersion": 1,
            "id": "proxy-test",
            "name": "Proxy Test",
            "version": "1.0.0",
            "execution": "web-worker",
            "entry": { "worker": "worker.js" },
            "settings": [
                { "key": "baseUrl", "title": "Base URL", "type": "string", "format": "http-origin", "default": "" }
            ],
            "capabilities": [
                { "kind": "settings:own" },
                { "kind": "secrets:own" },
                { "kind": "network:http", "allowSettingOrigins": ["baseUrl"], "methods": ["GET", "POST"] }
            ]
        }"#;
        parse_and_validate_manifest_bytes(raw.as_bytes(), None).unwrap()
    }

    async fn spawn_stub_http_server() -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 8192];
                    let n = sock.read(&mut req_buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    if path == "/redirect-ssrf" {
                        let resp = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:8790/v1/mesh/rpc\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path == "/huge" {
                        let chunk = vec![b'A'; 64 * 1024];
                        let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(header.as_bytes()).await;
                        for _ in 0..72 {
                            let sz = format!("{:x}\r\n", chunk.len());
                            if sock.write_all(sz.as_bytes()).await.is_err()
                                || sock.write_all(&chunk).await.is_err()
                                || sock.write_all(b"\r\n").await.is_err()
                            {
                                return;
                            }
                        }
                        let _ = sock.write_all(b"0\r\n\r\n").await;
                    } else if path == "/echo-auth" {
                        let auth_line = req
                            .lines()
                            .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                            .unwrap_or("none");
                        let body = format!("{{\"auth\":\"{}\"}}", auth_line.trim());
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else {
                        let body = "{\"ok\":true}";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });
        (addr, handle)
    }

    #[tokio::test]
    async fn test_ssrf_unapproved_redirect_and_4mib_streaming_limits() {
        let tmp = TempDir::new().unwrap();
        let data_dir = tmp.path().join(".keel");
        let store = Arc::new(Store::open_in_dir(data_dir.clone()).unwrap());
        let ds = Arc::new(ExtensionDataStore::new(data_dir));
        let secrets: Arc<dyn SecretStoreBackend> = Arc::new(MemoryKeyringBackend::new());
        let events = NoopEventSink;
        let proxy = ExtHttpProxy::new();
        let manifest = sample_net_manifest();
        approve_extension_capabilities(&store, &manifest).unwrap();

        // 1. All blocked SSRF targets MUST fail with ERR_SSRF_BLOCKED in both approve & fetch
        let blocked_targets = [
            "http://127.0.0.1:8790",
            "http://127.0.0.1:8791",
            "http://[::1]:8080",
            "http://localhost/api",
            "http://0.0.0.0",
            "http://169.254.169.254/latest/meta-data",
            "http://[64:ff9b::127.0.0.1]/api",
            "http://[fd00:ec2::254]/latest/meta-data",
        ];
        for url in blocked_targets {
            let approve_err = approve_or_revoke_origin(
                &store,
                &manifest,
                &ExtApproveOriginRequest {
                    ext_id: manifest.id.clone(),
                    origin: url.to_string(),
                    setting_key: Some("baseUrl".into()),
                    methods: vec!["GET".into()],
                    revoke: false,
                },
            )
            .await
            .unwrap_err();
            assert_eq!(approve_err.code, "ERR_SSRF_BLOCKED", "approve failed for {url}");

            let fetch_err = proxy
                .fetch(
                    &store,
                    &ds,
                    &secrets,
                    &events,
                    &manifest,
                    ExtNetworkFetchParams {
                        url: url.to_string(),
                        method: Some("GET".into()),
                        headers: HashMap::new(),
                        body: None,
                        timeout_ms: Some(3_000),
                        secret_auth: None,
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(fetch_err.code, "ERR_SSRF_BLOCKED", "fetch failed for {url}");
        }

        // 2. Unapproved external origin MUST fail with ERR_ORIGIN_APPROVAL_REQUIRED
        ds.settings_set(
            &store,
            &manifest.id,
            &manifest,
            "baseUrl",
            serde_json::Value::String("https://wiki.example.test".into()),
        )
        .unwrap();
        let unapproved = proxy
            .fetch(
                &store,
                &ds,
                &secrets,
                &events,
                &manifest,
                ExtNetworkFetchParams {
                    url: "https://wiki.example.test/rest/api/content".into(),
                    method: Some("GET".into()),
                    headers: HashMap::new(),
                    body: None,
                    timeout_ms: Some(3_000),
                    secret_auth: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(unapproved.code, "ERR_ORIGIN_APPROVAL_REQUIRED");

        // 3. Spin up real local stub server pinned under an approved RFC 2606 origin
        let (addr, server_handle) = spawn_stub_http_server().await;
        let stub_origin = format!("http://stub.example.test:{}", addr.port());
        proxy.register_test_host_pin("stub.example.test", addr);

        ds.settings_set(
            &store,
            &manifest.id,
            &manifest,
            "baseUrl",
            serde_json::Value::String(stub_origin.clone()),
        )
        .unwrap();
        approve_or_revoke_origin(
            &store,
            &manifest,
            &ExtApproveOriginRequest {
                ext_id: manifest.id.clone(),
                origin: stub_origin.clone(),
                setting_key: Some("baseUrl".into()),
                methods: vec!["GET".into()],
                revoke: false,
            },
        )
        .await
        .unwrap();

        // 3a. 302 redirect to http://127.0.0.1:8790/v1/mesh/rpc MUST return ERR_SSRF_BLOCKED
        let redir_err = proxy
            .fetch(
                &store,
                &ds,
                &secrets,
                &events,
                &manifest,
                ExtNetworkFetchParams {
                    url: format!("{stub_origin}/redirect-ssrf"),
                    method: Some("GET".into()),
                    headers: HashMap::new(),
                    body: None,
                    timeout_ms: Some(3_000),
                    secret_auth: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(redir_err.code, "ERR_SSRF_BLOCKED");

        // 3b. > 4 MiB chunked response MUST abort with ERR_QUOTA_EXCEEDED
        let huge_err = proxy
            .fetch(
                &store,
                &ds,
                &secrets,
                &events,
                &manifest,
                ExtNetworkFetchParams {
                    url: format!("{stub_origin}/huge"),
                    method: Some("GET".into()),
                    headers: HashMap::new(),
                    body: None,
                    timeout_ms: Some(5_000),
                    secret_auth: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(huge_err.code, "ERR_QUOTA_EXCEEDED");

        // 3c. Approved request with Rust-side secretAuth bearer token injection succeeds
        secrets
            .set_secret(&manifest.id, "pat", "test-pat-value-123")
            .unwrap();
        let ok_resp = proxy
            .fetch(
                &store,
                &ds,
                &secrets,
                &events,
                &manifest,
                ExtNetworkFetchParams {
                    url: format!("{stub_origin}/echo-auth"),
                    method: Some("GET".into()),
                    headers: HashMap::new(),
                    body: None,
                    timeout_ms: Some(3_000),
                    secret_auth: Some(ExtNetworkSecretAuth {
                        mode: "bearer".into(),
                        secret_key: "pat".into(),
                        username: None,
                    }),
                },
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status, 200);
        assert!(ok_resp.body_text.contains("Bearer test-pat-value-123"));

        // 3d. Basic auth base64 token is scrubbed by sanitize_error_text
        let basic_b64 = base64::engine::general_purpose::STANDARD.encode("dev_user:my-secret");
        let redacted = sanitize_error_text(
            &format!("upstream failed with Basic {basic_b64}"),
            &["my-secret".to_string(), basic_b64.clone()],
        );
        assert!(!redacted.contains(&basic_b64));
        assert!(!redacted.contains("my-secret"));

        // 3e. DNS-resolved SSRF / rebinding to 127.0.0.1 through SsrfValidatingResolver MUST return ERR_SSRF_BLOCKED (R3 P1-1)
        let rebind_origin = format!("http://rebind.example.test:{}", addr.port());
        ds.settings_set(
            &store,
            &manifest.id,
            &manifest,
            "baseUrl",
            serde_json::Value::String(rebind_origin.clone()),
        )
        .unwrap();
        let mut rebind_grant = store.get_extension_grant(&manifest.id).unwrap().unwrap();
        let mut origins: Vec<crate::extensions::manifest::ApprovedOriginEntry> =
            serde_json::from_str(&rebind_grant.approved_origins_json).unwrap();
        origins.push(crate::extensions::manifest::ApprovedOriginEntry {
            origin: rebind_origin.clone(),
            methods: vec!["GET".to_string()],
            setting_key: Some("baseUrl".to_string()),
            approved_at: "2026-01-01T00:00:00Z".to_string(),
        });
        rebind_grant.approved_origins_json = serde_json::to_string(&origins).unwrap();
        store.upsert_extension_grant(&rebind_grant).unwrap();
        proxy.register_test_host_pin_ssrf_enforced("rebind.example.test", addr);

        let rebind_err = proxy
            .fetch(
                &store,
                &ds,
                &secrets,
                &events,
                &manifest,
                ExtNetworkFetchParams {
                    url: format!("{rebind_origin}/ok"),
                    method: Some("GET".into()),
                    headers: HashMap::new(),
                    body: None,
                    timeout_ms: Some(3_000),
                    secret_auth: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(
            rebind_err.code, "ERR_SSRF_BLOCKED",
            "DNS-resolved loopback SSRF must map to ERR_SSRF_BLOCKED, got {:?}",
            rebind_err
        );

        server_handle.abort();
    }
}
